mod actor;
mod commands;
mod log;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use identity::Identity;
use protocol::{HostState, Seq, Thread, ThreadId, ThreadStatus, Timestamp};
use tokio::{
    runtime::{self, Runtime},
    sync::{mpsc, oneshot},
};

#[cfg(test)]
pub(crate) use self::actor::HostMsg;
pub(crate) use self::actor::HostSender;
use self::{actor::HostActor, log::HostLog};
use crate::{
    HostConfig, HostError,
    connection::{self, Connection},
    harness,
    store::{Store, StoreHandle},
    thread::ThreadEnv,
};

const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const THREAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// A running host. Clients talk to it only through `Connection`s, in the protocol's own
/// messages. Dropping it stops the host without waiting; `shutdown` waits.
pub struct Host {
    sender: HostSender,
    identity: Arc<Identity>,
    runtime: runtime::Handle,
    stopped: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Host {
    /// Opens the store, ends the sessions an unclean stop left open, loads projects and
    /// threads, and starts the host actor on its own thread and tokio runtime. Nothing restarts
    /// on its own: a thread's next message starts a session that resumes the harness's.
    pub fn start(config: HostConfig) -> Result<Self, HostError> {
        let store = Store::open(&config.db_file)?;
        let state = recover(&store)?;
        let (store, store_thread) = StoreHandle::spawn(store).map_err(HostError::Spawn)?;
        let runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("kune-host-worker")
            .build()
            .map_err(HostError::Runtime)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let sender = HostSender::new(tx);
        let actor = HostActor {
            harnesses: harness::registry(config.claude_path.as_deref(), config.harnesses),
            worktrees_dir: config.worktrees_dir,
            env: ThreadEnv {
                store: store.clone(),
                host: sender.clone(),
                idle_timeout: THREAD_IDLE_TIMEOUT,
            },
            store,
            log: HostLog::new(state),
            threads: HashMap::new(),
            next_generation: 0,
            rx,
        };
        let handle = runtime.handle().clone();
        let (stopped_tx, stopped_rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("kune-host".into())
            .spawn(move || {
                run(runtime, actor);
                if store_thread.join().is_err() {
                    tracing::error!("store thread panicked");
                }
                tracing::info!("host stopped");
                let _ = stopped_tx.send(());
            })
            .map_err(HostError::Spawn)?;
        Ok(Self {
            sender,
            identity: Arc::new(config.identity),
            runtime: handle,
            stopped: Mutex::new(Some(stopped_rx)),
        })
    }

    /// Opens a new in-process connection. The client must send `Hello` first.
    pub fn connect(&self) -> Connection {
        let (connection, peer) = Connection::pair();
        self.runtime.spawn(connection::serve(
            peer,
            self.sender.clone(),
            self.identity.clone(),
        ));
        connection
    }

    /// Stops every thread and connection, closes the database, and waits for the host thread
    /// to exit. Open connections see their `rx` close. Works on any executor. Takes `&self` so
    /// a shared host can be stopped; only the first call waits.
    pub async fn shutdown(&self) {
        self.sender.shutdown();
        let stopped = self
            .stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(stopped) = stopped
            && stopped.await.is_err()
        {
            tracing::error!("host thread panicked");
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.sender.shutdown();
    }
}

/// Returns once the actor and every task have stopped, so all `StoreHandle`s are dropped.
fn run(runtime: Runtime, actor: HostActor) {
    tracing::info!("host started");
    runtime.block_on(actor.run());
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
}

/// Ends the sessions an unclean stop left open, puts the threads that were running back to
/// `Idle`, and loads the host's state.
fn recover(store: &Store) -> Result<HostState, HostError> {
    let ended = store.end_open_sessions(Timestamp::now())?;
    let mut threads = store.threads()?;
    for thread in &mut threads {
        if reset_after_restart(thread, &ended) {
            store.put_thread(thread)?;
        }
    }
    Ok(HostState {
        seq: initial_host_seq(),
        projects: store.projects()?,
        threads,
    })
}

/// The host stream isn't persisted and restarts with each run. Starting from the current time
/// in microseconds puts every run's `Seq`s above the last run's, so an old client's `since`
/// never matches and it gets a snapshot.
fn initial_host_seq() -> Seq {
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros() as u64);
    Seq(micros)
}

/// Nothing is running right after a start, so a thread that was running, or had a session
/// cut off (`ended`), goes back to `Idle`. Returns whether it changed.
fn reset_after_restart(thread: &mut Thread, ended: &[ThreadId]) -> bool {
    if thread.status == ThreadStatus::Idle {
        return false;
    }
    let cut_off = matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::AwaitingApproval
    ) || ended.contains(&thread.id);
    if cut_off {
        thread.status = ThreadStatus::Idle;
    }
    cut_off
}
