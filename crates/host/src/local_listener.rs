use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use identity::Identity;
use tokio::sync::{oneshot, watch};

use crate::{
    PairedDevices,
    connection::{self, Connection, Origin},
    shared::Shared,
};

const ACCEPT_RETRY: Duration = Duration::from_millis(100);
const CLOSE_WAIT: Duration = Duration::from_secs(1);

pub struct LocalListener {
    stop: Option<oneshot::Sender<()>>,
}

impl Drop for LocalListener {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl LocalListener {
    pub(crate) fn spawn(
        runtime: &tokio::runtime::Handle,
        listener: local_link::Listener,
        identity: Arc<Identity>,
        core: Shared,
        paired: PairedDevices,
        connections: Arc<LocalConnections>,
    ) -> Self {
        let (stop, stop_rx) = oneshot::channel();
        runtime.spawn(accept(
            listener,
            stop_rx,
            identity,
            core,
            paired,
            connections,
        ));
        Self { stop: Some(stop) }
    }
}

// Closes the local sockets while the runtime still runs: on Windows a pipe dropped with the
// runtime stays open until its cancelled read completes, which a stopped runtime never sees.
pub(crate) struct LocalConnections {
    closing: watch::Sender<bool>,
    alive: Arc<()>,
}

impl LocalConnections {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            closing: watch::channel(false).0,
            alive: Arc::new(()),
        })
    }

    fn until_closed(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut closing = self.closing.subscribe();
        let alive = self.alive.clone();
        async move {
            let _alive = alive;
            let _ = closing.wait_for(|closing| *closing).await;
        }
    }

    pub(crate) async fn close(&self) {
        let _ = self.closing.send(true);
        let deadline = Instant::now() + CLOSE_WAIT;
        while Arc::strong_count(&self.alive) > 1 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

async fn accept(
    listener: local_link::Listener,
    mut stop: oneshot::Receiver<()>,
    identity: Arc<Identity>,
    core: Shared,
    paired: PairedDevices,
    connections: Arc<LocalConnections>,
) {
    let closed = connections.until_closed();
    tokio::pin!(closed);
    loop {
        let stream = tokio::select! {
            stream = local_link::accept(&listener) => stream,
            _ = &mut stop => return,
            _ = &mut closed => return,
        };
        match stream {
            Ok(stream) => {
                let (connection, peer) = Connection::pair();
                tokio::spawn(connection::serve(
                    peer,
                    Origin::Local,
                    identity.clone(),
                    core.clone(),
                    paired.clone(),
                ));
                local_link::spawn_pump(
                    stream,
                    connection.rx,
                    connection.tx,
                    connections.until_closed(),
                );
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't accept a local connection");
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}
