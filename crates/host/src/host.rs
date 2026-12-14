use std::{sync::Arc, sync::Mutex, time::Duration};

use identity::Identity;
use tokio::{
    runtime::{self, Runtime},
    sync::oneshot,
};

use crate::{
    HostConfig, HostError, RelayConfig, RelayListener, Store,
    connection::{self, Connection},
    shared::{Core, Shared},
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
        let core = Shared::new(Core::load(
            store,
            config.harnesses,
            config.attachments_dir,
            config.stop_grace,
        )?);
        let runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("kune-host-worker")
            .build()
            .map_err(HostError::Runtime)?;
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
            identity: Arc::new(config.identity),
            core,
            runtime: handle,
            stop: Mutex::new(Some(stop_tx)),
            stopped: Mutex::new(Some(stopped_rx)),
        })
    }

    /// The client must send `Hello` first. After `shutdown` the connection closes immediately.
    pub fn connect(&self) -> Connection {
        let (connection, peer) = Connection::pair();
        self.runtime.spawn(connection::serve(
            peer,
            self.identity.clone(),
            self.core.clone(),
        ));
        connection
    }

    /// Accepts sessions from `config.paired` through the relay, each served like a `connect`,
    /// until the listener is dropped or the host stops. Keeps reconnecting to the relay.
    pub fn listen_on_relay(&self, config: RelayConfig) -> RelayListener {
        RelayListener::spawn(
            &self.runtime,
            config,
            self.identity.clone(),
            self.core.clone(),
        )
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
    runtime.block_on(async {
        let _ = stop.await;
    });
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    core.checkpoint();
    tracing::info!("host stopped");
}
