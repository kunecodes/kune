use std::sync::Arc;

use identity::Identity;
use protocol::{
    ClientMessage, ErrorCode, HostMessage, HostState, ProtocolError, ProtocolVersion, Stream,
};
use tokio::sync::mpsc;

use crate::HostError;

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

/// Serves one connection until the client drops its end or the host stops.
pub(crate) async fn serve(peer: Peer, identity: Arc<Identity>) {
    let Peer { mut rx, tx } = peer;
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
        let _ = tx.send(HostMessage::Rejected { error }).await;
        return;
    };
    if let Err(error) = ProtocolVersion::CURRENT.check(&version) {
        let _ = tx.send(HostMessage::Rejected { error }).await;
        return;
    }
    let welcome = HostMessage::Welcome {
        version: ProtocolVersion::CURRENT,
        host_id: identity.id(),
        host_name: identity.name().to_owned(),
        host_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    if tx.send(welcome).await.is_err() {
        return;
    }
    tracing::info!(?device_id, client_name, client_version, "client connected");

    while let Some(message) = rx.recv().await {
        let reply = match message {
            ClientMessage::Request { id, command } => {
                let error = HostError::Unsupported(format!("{command:?} is not implemented yet"));
                Some(HostMessage::Response {
                    id,
                    result: Err(error.into()),
                })
            }
            // Nothing is stored yet, so the host stream is an empty snapshot and threads don't
            // exist.
            ClientMessage::Subscribe {
                stream: Stream::Host,
                ..
            } => Some(HostMessage::HostSnapshot {
                state: HostState::default(),
            }),
            ClientMessage::Subscribe { .. } | ClientMessage::Unsubscribe { .. } => None,
            ClientMessage::Ping => Some(HostMessage::Pong),
            ClientMessage::Hello { .. } => {
                tracing::warn!("ignoring a second hello");
                None
            }
            ClientMessage::Unknown => None,
        };
        if let Some(reply) = reply
            && tx.send(reply).await.is_err()
        {
            break;
        }
    }
    tracing::info!(?device_id, "client disconnected");
}
