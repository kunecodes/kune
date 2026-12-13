mod forward;

use std::{collections::HashMap, future::Future, sync::Arc};

use identity::Identity;
use protocol::{ClientMessage, ErrorCode, HostMessage, ProtocolError, ProtocolVersion, Stream};
use tokio::{sync::mpsc, task::AbortHandle};

use crate::host::HostSender;

const CHANNEL_CAPACITY: usize = 256;

/// A client's end of a connection to the host: the protocol over two channels. This is the
/// in-process transport; other transports bridge their framing onto one of these.
pub struct Connection {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

/// The host's end of a `Connection`.
pub(crate) struct Peer {
    rx: mpsc::Receiver<ClientMessage>,
    tx: mpsc::Sender<HostMessage>,
}

impl Connection {
    pub(crate) fn pair() -> (Connection, Peer) {
        let (client_tx, client_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let (host_tx, host_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let connection = Connection {
            tx: client_tx,
            rx: host_rx,
        };
        let peer = Peer {
            rx: client_rx,
            tx: host_tx,
        };
        (connection, peer)
    }
}

/// The client went away.
struct Closed;

/// The host's sending half, failing with `Closed` once the client is gone.
#[derive(Clone)]
struct Outbox(mpsc::Sender<HostMessage>);

impl Outbox {
    async fn send(&self, message: HostMessage) -> Result<(), Closed> {
        self.0.send(message).await.map_err(|_| Closed)
    }
}

/// Serves one connection until the client drops its end or the host stops.
pub(crate) async fn serve(peer: Peer, host: HostSender, identity: Arc<Identity>) {
    let Peer { mut rx, tx } = peer;
    let outbox = Outbox(tx);
    let Some(hello) = rx.recv().await else {
        return;
    };
    let ClientMessage::Hello {
        version,
        device_id,
        client_name,
        client_version,
    } = hello
    else {
        let error = ProtocolError::new(ErrorCode::InvalidRequest, "expected hello");
        let _ = outbox.send(HostMessage::Rejected { error }).await;
        return;
    };
    if let Err(error) = ProtocolVersion::CURRENT.check(&version) {
        let _ = outbox.send(HostMessage::Rejected { error }).await;
        return;
    }
    let welcome = HostMessage::Welcome {
        version: ProtocolVersion::CURRENT,
        host_id: identity.id(),
        host_name: identity.name().to_owned(),
        host_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    if outbox.send(welcome).await.is_err() {
        return;
    }
    tracing::info!(?device_id, client_name, client_version, "client connected");

    let mut client = Client {
        outbox,
        host,
        subscriptions: HashMap::new(),
    };
    while let Some(message) = rx.recv().await {
        if client.handle(message).await.is_err() {
            break;
        }
    }
    for (_, subscription) in client.subscriptions.drain() {
        subscription.abort();
    }
    tracing::info!(?device_id, "client disconnected");
}

/// A connection after its handshake.
struct Client {
    outbox: Outbox,
    host: HostSender,
    /// One forwarding task per subscribed stream.
    subscriptions: HashMap<Stream, AbortHandle>,
}

impl Client {
    async fn handle(&mut self, message: ClientMessage) -> Result<(), Closed> {
        match message {
            ClientMessage::Request { id, command } => {
                let host = self.host.clone();
                let outbox = self.outbox.clone();
                tokio::spawn(async move {
                    let result = host.request(command).await.map_err(ProtocolError::from);
                    let _ = outbox.send(HostMessage::Response { id, result }).await;
                });
            }
            ClientMessage::Subscribe { stream, since } => {
                let (host, outbox) = (self.host.clone(), self.outbox.clone());
                match stream {
                    Stream::Host => self.subscribe(stream, forward::host(host, outbox, since)),
                    Stream::Thread { thread_id } => {
                        self.subscribe(stream, forward::thread(host, outbox, thread_id, since))
                    }
                    Stream::Unknown => {}
                }
            }
            ClientMessage::Unsubscribe { stream } => {
                if let Some(subscription) = self.subscriptions.remove(&stream) {
                    subscription.abort();
                }
            }
            ClientMessage::Ping => self.outbox.send(HostMessage::Pong).await?,
            ClientMessage::Hello { .. } => tracing::warn!("ignoring a second hello"),
            ClientMessage::Unknown => {}
        }
        Ok(())
    }

    /// Replaces any existing subscription to the same stream.
    fn subscribe(
        &mut self,
        stream: Stream,
        forward: impl Future<Output = Result<(), Closed>> + Send + 'static,
    ) {
        let task = tokio::spawn(async move {
            let _ = forward.await;
        });
        if let Some(old) = self.subscriptions.insert(stream, task.abort_handle()) {
            old.abort();
        }
    }
}
