use std::{
    fs::{File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use identity::Identity;
use protocol::{PairedDevice, PairingCode};
use tokio::{
    runtime::{self, Runtime},
    sync::oneshot,
};

use crate::{
    HostConfig, HostError, LocalListener, PairedDevices, PairingError, RelayConfig, RelayListener,
    Store,
    connection::{self, Connection, Origin},
    local_listener::LocalConnections,
    pairing,
    shared::{Core, Shared},
};

const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Dropping it stops the host without waiting; `shutdown` waits.
pub struct Host {
    identity: Arc<Identity>,
    core: Shared,
    paired: PairedDevices,
    runtime: runtime::Handle,
    local: Arc<LocalConnections>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    stopped: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Host {
    pub fn start(config: HostConfig) -> Result<Self, HostError> {
        let lock = lock_db(&config.db_path)?;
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
        let paired = PairedDevices::load(core.clone())?;
        let runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("kune-host-worker")
            .build()
            .map_err(HostError::Runtime)?;
        let handle = runtime.handle().clone();
        let (stop_tx, stop_rx) = oneshot::channel();
        let (stopped_tx, stopped_rx) = oneshot::channel();
        let run_core = core.clone();
        let local = LocalConnections::new();
        let run_local = local.clone();
        std::thread::Builder::new()
            .name("kune-host".into())
            .spawn(move || {
                // Held until the store closes with the runtime.
                let _lock = lock;
                run(runtime, stop_rx, run_core, run_local);
                let _ = stopped_tx.send(());
            })
            .map_err(HostError::Spawn)?;
        Ok(Self {
            identity: Arc::new(config.identity),
            core,
            paired,
            runtime: handle,
            local,
            stop: Mutex::new(Some(stop_tx)),
            stopped: Mutex::new(Some(stopped_rx)),
        })
    }

    /// The client must send `Hello` first. After `shutdown` the connection closes immediately.
    pub fn connect(&self) -> Connection {
        let (connection, peer) = Connection::pair();
        self.runtime.spawn(connection::serve(
            peer,
            Origin::Local,
            self.identity.clone(),
            self.core.clone(),
            self.paired.clone(),
        ));
        connection
    }

    pub fn listen_locally(&self, path: &Path) -> io::Result<LocalListener> {
        let listener = {
            let _runtime = self.runtime.enter();
            local_link::listen(path)?
        };
        Ok(LocalListener::spawn(
            &self.runtime,
            listener,
            self.identity.clone(),
            self.core.clone(),
            self.paired.clone(),
            self.local.clone(),
        ))
    }

    pub fn listen_on_relay(&self, config: RelayConfig) -> RelayListener {
        RelayListener::spawn(
            &self.runtime,
            config,
            self.paired.clone(),
            self.identity.clone(),
            self.core.clone(),
        )
    }

    pub fn paired_devices(&self) -> &PairedDevices {
        &self.paired
    }

    /// A new one-time code for pairing a device through the relay, valid for
    /// `PAIRING_CODE_TTL`; it replaces the last one.
    pub fn pairing_code(&self) -> PairingCode {
        PairingCode {
            host_id: self.identity.id(),
            host_key: self.identity.public_key(),
            secret: self.paired.offer(),
        }
    }

    pub fn cancel_pairing_code(&self) {
        self.paired.cancel_offer();
    }

    /// Pairs with the host that showed `code`, storing it here as it stores this device
    /// there. Works on any executor.
    pub fn pair_with(
        &self,
        relay_url: impl Into<String>,
        code: PairingCode,
    ) -> impl Future<Output = Result<PairedDevice, PairingError>> + Send + 'static {
        let join = self.runtime.spawn(pairing::join(
            relay_url.into(),
            code,
            self.identity.clone(),
            self.paired.clone(),
        ));
        async move { join.await.map_err(|_| PairingError::Stopped)? }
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
fn run(runtime: Runtime, stop: oneshot::Receiver<()>, core: Shared, local: Arc<LocalConnections>) {
    tracing::info!("host started");
    runtime.block_on(async {
        let _ = stop.await;
        local.close().await;
    });
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    core.checkpoint();
    tracing::info!("host stopped");
}

// One host per database: the app and a daemon must never both run one.
fn lock_db(db_path: &Path) -> Result<File, HostError> {
    let mut path = db_path.as_os_str().to_owned();
    path.push(".lock");
    let path = PathBuf::from(path);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| HostError::Lock(path.clone(), error))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(HostError::Locked(db_path.to_path_buf())),
        Err(TryLockError::Error(error)) => Err(HostError::Lock(path, error)),
    }
}
