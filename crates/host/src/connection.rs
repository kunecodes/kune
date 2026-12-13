use std::{collections::HashMap, future::Future, sync::Arc};

use identity::Identity;
use protocol::{
    ClientMessage, ErrorCode, HostMessage, ProtocolError, ProtocolVersion, Seq, Stream, ThreadId,
};
use tokio::{
    sync::{broadcast::error::RecvError, mpsc},
    task::AbortHandle,
};

use crate::{
    Start,
    host::{HostSender, HostSubscription},
    thread::{ThreadSubscription, ThreadUpdate},
};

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

/// The client went away.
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

    let mut session = Session {
        tx,
        host,
        subscriptions: HashMap::new(),
    };
    while let Some(message) = rx.recv().await {
        if session.handle(message).await.is_err() {
            break;
        }
    }
    for (_, subscription) in session.subscriptions.drain() {
        subscription.abort();
    }
    tracing::info!(?device_id, "client disconnected");
}

struct Session {
    tx: mpsc::Sender<HostMessage>,
    host: HostSender,
    /// One forwarding task per subscribed stream.
    subscriptions: HashMap<Stream, AbortHandle>,
}

impl Session {
    async fn handle(&mut self, message: ClientMessage) -> Result<(), Closed> {
        match message {
            ClientMessage::Request { id, command } => {
                let host = self.host.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = host.request(command).await.map_err(ProtocolError::from);
                    let _ = tx.send(HostMessage::Response { id, result }).await;
                });
            }
            ClientMessage::Subscribe { stream, since } => {
                let (host, tx) = (self.host.clone(), self.tx.clone());
                match stream {
                    Stream::Host => self.subscribe(stream, forward_host(host, tx, since)),
                    Stream::Thread { thread_id } => {
                        self.subscribe(stream, forward_thread(host, tx, thread_id, since))
                    }
                    Stream::Unknown => {}
                }
            }
            ClientMessage::Unsubscribe { stream } => {
                if let Some(subscription) = self.subscriptions.remove(&stream) {
                    subscription.abort();
                }
            }
            ClientMessage::Ping => {
                self.tx.send(HostMessage::Pong).await.map_err(|_| Closed)?;
            }
            ClientMessage::Hello { .. } => tracing::warn!("ignoring a second hello"),
            ClientMessage::Unknown => {}
        }
        Ok(())
    }

    /// Replaces any existing subscription to the same stream.
    fn subscribe(&mut self, stream: Stream, forward: impl Future<Output = ()> + Send + 'static) {
        let task = tokio::spawn(forward).abort_handle();
        if let Some(old) = self.subscriptions.insert(stream, task) {
            old.abort();
        }
    }
}

/// Sends the snapshot or replay, then live events. A subscriber that falls behind the broadcast
/// gets a fresh snapshot.
async fn forward_host(host: HostSender, tx: mpsc::Sender<HostMessage>, mut since: Option<Seq>) {
    loop {
        let Some(HostSubscription { start, mut events }) = host.subscribe_host(since).await else {
            return;
        };
        let replay = match start {
            Start::Snapshot(state) => {
                if tx.send(HostMessage::HostSnapshot { state }).await.is_err() {
                    return;
                }
                Vec::new()
            }
            Start::Replay(events) => events,
        };
        for (seq, event) in replay {
            if tx
                .send(HostMessage::HostEvent { seq, event })
                .await
                .is_err()
            {
                return;
            }
        }
        loop {
            match events.recv().await {
                Ok((seq, event)) => {
                    if tx
                        .send(HostMessage::HostEvent { seq, event })
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "client fell behind on host events");
                    since = None;
                    break;
                }
                Err(RecvError::Closed) => return,
            }
        }
    }
}

/// Like `forward_host`, for one thread's events and deltas. If the thread's actor stops (it
/// went idle, or the host replaced it), resubscribes from the last event sent, which starts a
/// new actor; this ends once the thread is gone.
async fn forward_thread(
    host: HostSender,
    tx: mpsc::Sender<HostMessage>,
    thread_id: ThreadId,
    mut since: Option<Seq>,
) {
    loop {
        let Some(ThreadSubscription { start, mut updates }) =
            host.subscribe_thread(thread_id, since).await
        else {
            return;
        };
        let replay = match start {
            Start::Snapshot(state) => {
                since = Some(state.seq);
                let snapshot = HostMessage::ThreadSnapshot { thread_id, state };
                if tx.send(snapshot).await.is_err() {
                    return;
                }
                Vec::new()
            }
            Start::Replay(events) => events,
        };
        for (seq, event) in replay {
            since = Some(seq);
            let message = HostMessage::ThreadEvent {
                thread_id,
                seq,
                event,
            };
            if tx.send(message).await.is_err() {
                return;
            }
        }
        loop {
            let message = match updates.recv().await {
                Ok(ThreadUpdate::Event { seq, event }) => {
                    since = Some(seq);
                    HostMessage::ThreadEvent {
                        thread_id,
                        seq,
                        event,
                    }
                }
                Ok(ThreadUpdate::Delta(delta)) => HostMessage::ThreadDelta { thread_id, delta },
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(?thread_id, missed, "client fell behind on thread updates");
                    since = None;
                    break;
                }
                Err(RecvError::Closed) => break,
            };
            if tx.send(message).await.is_err() {
                return;
            }
        }
    }
}
