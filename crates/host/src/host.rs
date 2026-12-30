use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    sync::Mutex,
    time::Duration,
};

use identity::Identity;
use protocol::HarnessId;
use tokio::{
    runtime::{self, Runtime},
    sync::oneshot,
};

use crate::{
    AutoCompact, Caller, ComputerUse, HostConfig, HostError, Shell, Store, WorktreeConfig,
    computer,
    connection::{self, Connection},
    mcp_backend::McpBackend,
    providers,
    secrets::Secrets,
    shared::{Core, Shared},
    usage,
};

const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Dropping it stops the host without waiting; `shutdown` waits.
pub struct Host {
    identity: Arc<Identity>,
    core: Shared,
    runtime: runtime::Handle,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    stopped: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Host {
    pub fn start(config: HostConfig) -> Result<Self, HostError> {
        let store = Store::open(&config.db_path)?;
        if let Err(error) = std::fs::create_dir_all(&config.attachments_dir) {
            tracing::warn!(%error, "couldn't create the attachments folder");
        }
        let secrets = Secrets::new(config.secrets_dir, config.project_secrets_dir);
        if let Err(error) = secrets.clear() {
            tracing::warn!(%error, "couldn't delete the secrets left from last time");
        }
        let mcp = mcp::bind()
            .inspect_err(|error| {
                tracing::warn!(%error, "couldn't start the MCP server; agents go without Kune's tools")
            })
            .ok();
        let mut core = Core::load(
            store,
            config.harnesses,
            config.attachments_dir,
            secrets,
            config.worktrees,
            config.stop_grace,
            mcp.as_ref().map(|(server, _)| server.clone()),
        )?;
        core.harnesses_off = config.harnesses_off;
        core.auto_compact = config.auto_compact;
        core.compact_idle = config.compact_idle;
        core.idle_timeout = config.idle_timeout;
        core.shell = config.shell;
        core.computer.set(config.computer_use);
        let core = Shared::new(core);
        let identity = Arc::new(config.identity);
        let runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("kune-host-worker")
            .build()
            .map_err(HostError::Runtime)?;
        if let Some((_, listener)) = mcp {
            runtime.spawn(listener.serve(McpBackend::new(identity.clone(), core.clone())));
        }
        if config.watch_usage {
            runtime.spawn(usage::watch(core.clone()));
        }
        runtime.spawn(computer::stop_on_escape(core.clone()));
        let handle = runtime.handle().clone();
        let (stop_tx, stop_rx) = oneshot::channel();
        let (stopped_tx, stopped_rx) = oneshot::channel();
        let run_core = core.clone();
        std::thread::Builder::new()
            .name("kune-host".into())
            .spawn(move || {
                run(runtime, stop_rx, run_core);
                let _ = stopped_tx.send(());
            })
            .map_err(HostError::Spawn)?;
        Ok(Self {
            identity,
            core,
            runtime: handle,
            stop: Mutex::new(Some(stop_tx)),
            stopped: Mutex::new(Some(stopped_rx)),
        })
    }

    // This device's own app: `connect_as(Caller::Local)`.
    pub fn connect(&self) -> Connection {
        self.connect_as(Caller::Local)
    }

    // The client must send `Hello` first. What it may do follows `caller`, whatever its
    // `Hello` says. After `shutdown` the connection closes immediately.
    pub fn connect_as(&self, caller: Caller) -> Connection {
        let (connection, peer) = Connection::pair();
        self.runtime.spawn(connection::serve(
            peer,
            caller,
            self.identity.clone(),
            self.core.clone(),
        ));
        connection
    }

    /// `None` looks the harness's CLI up on `PATH`. Checks it again afterwards.
    pub fn set_harness_path(&self, harness: HarnessId, path: Option<PathBuf>) {
        let core = self.core.clone();
        self.runtime.spawn(async move {
            let id = harness.clone();
            let found = core
                .with(move |core| {
                    let found = core.harness(&id)?;
                    found.set_path(path);
                    core.update_status(&id, |_| {});
                    Some(found)
                })
                .await;
            if matches!(found, Ok(Some(_))) {
                providers::refresh_one(core, harness).await;
            }
        });
    }

    // For the worktrees made from now on.
    pub fn set_worktrees(&self, worktrees: WorktreeConfig) {
        let core = self.core.clone();
        self.runtime.spawn(async move {
            let _ = core.with(move |core| core.worktrees = worktrees).await;
        });
    }

    pub fn set_harnesses_off(&self, harnesses_off: HashSet<HarnessId>) {
        let core = self.core.clone();
        self.runtime.spawn(async move {
            let _ = (core.with(move |core| core.harnesses_off = harnesses_off)).await;
        });
    }

    // Open threads follow at their next message.
    pub fn set_auto_compact(&self, auto_compact: HashMap<HarnessId, AutoCompact>) {
        let core = self.core.clone();
        self.runtime.spawn(async move {
            let _ = (core.with(move |core| core.auto_compact = auto_compact)).await;
        });
    }

    pub fn set_compact_idle(&self, compact_idle: bool) {
        let core = self.core.clone();
        self.runtime.spawn(async move {
            let _ = (core.with(move |core| core.compact_idle = compact_idle)).await;
        });
    }

    // `None` is off, which stops agents using apps at once. Open threads get or lose the tools at
    // their next message.
    pub fn set_computer_use(&self, computer_use: Option<ComputerUse>) {
        self.core.computer.set(computer_use);
    }

    // For the terminals opened from now on.
    pub fn set_shell(&self, shell: Option<Shell>) {
        let core = self.core.clone();
        self.runtime.spawn(async move {
            let _ = core.with(move |core| core.shell = shell).await;
        });
    }

    // Before a `shutdown` for an update: marks the threads that were working, and says how many.
    pub async fn stop_threads_for_update(&self) -> usize {
        let core = self.core.clone();
        let stopping = self.runtime.spawn(async move {
            let owners = core
                .with(|core| {
                    (core.state.threads.iter())
                        .filter_map(|thread| core.started_owner(thread.id))
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default();
            let mut stopped = 0;
            for owner in owners {
                match owner.stop_for_update().await {
                    Ok(working) => stopped += usize::from(working),
                    Err(error) => tracing::warn!(%error, "couldn't stop a thread for the update"),
                }
            }
            stopped
        });
        stopping.await.unwrap_or_default()
    }

    /// Works on any executor. Takes `&self` so a shared host can be stopped; only the first
    /// call waits.
    pub async fn shutdown(&self) {
        self.signal_stop();
        let stopped = take(&self.stopped);
        if let Some(stopped) = stopped
            && stopped.await.is_err()
        {
            tracing::error!("host thread panicked");
        }
    }

    fn signal_stop(&self) {
        if let Some(stop) = take(&self.stop) {
            let _ = stop.send(());
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.signal_stop();
    }
}

fn take<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Shutting the runtime down drops every connection task, which closes the clients' `rx`.
fn run(runtime: Runtime, stop: oneshot::Receiver<()>, core: Shared) {
    tracing::info!("host started");
    runtime.spawn(providers::load(core.clone()));
    runtime.block_on(async {
        let _ = stop.await;
    });
    core.close();
    core.close_terminals();
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    core.close_store();
    tracing::info!("host stopped");
}
