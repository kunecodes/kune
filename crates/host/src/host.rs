use std::{sync::Arc, sync::Mutex, time::Duration};

use identity::Identity;
use tokio::{
    runtime::{self, Runtime},
    sync::oneshot,
};

use crate::{
    HostConfig, HostError,
    connection::{self, Connection},
};

const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// A running host on its own thread and tokio runtime. Clients talk to it only through
/// `Connection`s. Dropping it stops the host without waiting; `shutdown` waits.
pub struct Host {
    identity: Arc<Identity>,
    runtime: runtime::Handle,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    stopped: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Host {
    pub fn start(config: HostConfig) -> Result<Self, HostError> {
        let runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("kune-host-worker")
            .build()
            .map_err(HostError::Runtime)?;
        let handle = runtime.handle().clone();
        let (stop_tx, stop_rx) = oneshot::channel();
        let (stopped_tx, stopped_rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("kune-host".into())
            .spawn(move || {
                run(runtime, stop_rx);
                let _ = stopped_tx.send(());
            })
            .map_err(HostError::Spawn)?;
        Ok(Self {
            identity: Arc::new(config.identity),
            runtime: handle,
            stop: Mutex::new(Some(stop_tx)),
            stopped: Mutex::new(Some(stopped_rx)),
        })
    }

    /// Opens a new in-process connection. The client must send `Hello` first. After
    /// `shutdown` the connection closes immediately.
    pub fn connect(&self) -> Connection {
        let (connection, peer) = Connection::pair();
        self.runtime
            .spawn(connection::serve(peer, self.identity.clone()));
        connection
    }

    /// Stops every connection and waits for the host thread to exit. Works on any executor.
    /// Takes `&self` so a shared host can be stopped; only the first call waits.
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
fn run(runtime: Runtime, stop: oneshot::Receiver<()>) {
    tracing::info!("host started");
    runtime.block_on(async {
        let _ = stop.await;
    });
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    tracing::info!("host stopped");
}
