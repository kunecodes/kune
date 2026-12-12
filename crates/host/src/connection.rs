use std::sync::Arc;

use identity::Identity;
use protocol::{
    ClientMessage, ErrorCode, HostEvent, HostMessage, ProtocolError, ProtocolVersion, Seq, Stream,
};
use tokio::sync::{broadcast, mpsc};

use crate::host::{HostSender, HostSubscription};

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
        (
            Connection {
                tx: client_tx,
                rx: host_rx,
            },
            Peer {
                rx: client_rx,
                tx: host_tx,
            },
        )
    }
}

/// Stop serving: the client or the host went away.
struct Closed;

/// Serves one connection until the client drops its end or the host stops.
pub(crate) async fn serve(peer: Peer, host: HostSender, identity: Arc<Identity>) {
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
        reject(&tx, ErrorCode::InvalidRequest, "expected hello").await;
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

    let mut session = Session {
        tx,
        host,
        host_events: None,
    };
    loop {
        let next = tokio::select! {
            message = rx.recv() => Next::Client(message),
            event = next_host_event(&mut session.host_events) => Next::HostEvent(event),
        };
        let result = match next {
            Next::Client(None) => break,
            Next::Client(Some(message)) => session.handle(message).await,
            Next::HostEvent(event) => session.forward(event).await,
        };
        if result.is_err() {
            break;
        }
    }
    tracing::info!(?device_id, "client disconnected");
}

enum Next {
    Client(Option<ClientMessage>),
    HostEvent(Result<(Seq, HostEvent), broadcast::error::RecvError>),
}

async fn reject(tx: &mpsc::Sender<HostMessage>, code: ErrorCode, message: &str) {
    let error = ProtocolError::new(code, message);
    let _ = tx.send(HostMessage::Rejected { error }).await;
}

async fn next_host_event(
    events: &mut Option<broadcast::Receiver<(Seq, HostEvent)>>,
) -> Result<(Seq, HostEvent), broadcast::error::RecvError> {
    match events {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}

struct Session {
    tx: mpsc::Sender<HostMessage>,
    host: HostSender,
    host_events: Option<broadcast::Receiver<(Seq, HostEvent)>>,
}

impl Session {
    async fn send(&self, message: HostMessage) -> Result<(), Closed> {
        self.tx.send(message).await.map_err(|_| Closed)
    }

    async fn handle(&mut self, message: ClientMessage) -> Result<(), Closed> {
        match message {
            ClientMessage::Request { id, command } => {
                let host = self.host.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = host.request(command).await;
                    let _ = tx.send(HostMessage::Response { id, result }).await;
                });
                Ok(())
            }
            // Host events aren't kept for replay yet, so `since` always gets a snapshot.
            ClientMessage::Subscribe {
                stream: Stream::Host,
                since: _,
            } => self.subscribe_host().await,
            ClientMessage::Unsubscribe {
                stream: Stream::Host,
            } => {
                self.host_events = None;
                Ok(())
            }
            ClientMessage::Subscribe { stream, .. } | ClientMessage::Unsubscribe { stream } => {
                tracing::debug!(?stream, "stream not supported yet");
                Ok(())
            }
            ClientMessage::Ping => self.send(HostMessage::Pong).await,
            ClientMessage::Hello { .. } => {
                tracing::warn!("ignoring a second hello");
                Ok(())
            }
            ClientMessage::Unknown => Ok(()),
        }
    }

    async fn subscribe_host(&mut self) -> Result<(), Closed> {
        let Some(HostSubscription { snapshot, events }) = self.host.subscribe_host().await else {
            return Err(Closed);
        };
        self.host_events = Some(events);
        self.send(HostMessage::HostSnapshot { state: snapshot })
            .await
    }

    async fn forward(
        &mut self,
        event: Result<(Seq, HostEvent), broadcast::error::RecvError>,
    ) -> Result<(), Closed> {
        match event {
            Ok((seq, event)) => self.send(HostMessage::HostEvent { seq, event }).await,
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                tracing::warn!(
                    missed,
                    "client fell behind on host events, resending snapshot"
                );
                self.subscribe_host().await
            }
            Err(broadcast::error::RecvError::Closed) => Err(Closed),
        }
    }
}
