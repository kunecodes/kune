use std::{collections::HashMap, sync::Arc};

use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, ErrorCode, HostEvent, HostMessage, ProtocolError,
    ProtocolVersion, Reply, Seq, Stream, ThreadId,
};
use tokio::{
    sync::{
        broadcast::{self, error::RecvError},
        mpsc,
    },
    task::JoinHandle,
};

use crate::{HostError, PairedDevices, commands, shared::Shared, thread::Subscription};

const CHANNEL_CAPACITY: usize = 256;

pub struct Connection {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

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

#[derive(Clone, Copy, Debug)]
pub(crate) enum Origin {
    // In-process or the local socket (this user only): the client's `Hello` is trusted.
    Local,
    // Proved its paired static key in the relay's Noise handshake; its `Hello` must agree.
    Paired(DeviceId),
}

pub(crate) async fn serve(
    peer: Peer,
    origin: Origin,
    identity: Arc<Identity>,
    core: Shared,
    paired: PairedDevices,
) {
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
    if let Origin::Paired(paired) = origin
        && device_id != paired
    {
        let message = format!("this session belongs to device {paired}, not {device_id}");
        let error = ProtocolError::new(ErrorCode::Unauthorized, message);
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
    tracing::info!(
        ?device_id,
        ?origin,
        client_name,
        client_version,
        "client connected"
    );

    let mut host_events = None;
    let mut threads: HashMap<ThreadId, Forward> = HashMap::new();
    loop {
        let reply = tokio::select! {
            message = rx.recv() => {
                let Some(message) = message else { break };
                match message {
                    ClientMessage::Request { id, command: Command::ListPairedDevices } => {
                        let result = match origin {
                            Origin::Local => Ok(Reply::PairedDevices { devices: paired.list() }),
                            Origin::Paired(_) => Err(ProtocolError::new(
                                ErrorCode::Unauthorized,
                                "only this device can list its paired devices",
                            )),
                        };
                        Some(HostMessage::Response { id, result })
                    }
                    ClientMessage::Request { id, command } => {
                        let (tx, core) = (tx.clone(), core.clone());
                        tokio::spawn(async move {
                            let result = commands::handle(&core, command).await.map_err(|error| {
                                if error.code() == ErrorCode::Internal {
                                    tracing::error!(error = %error_chain(&error), "request failed");
                                }
                                ProtocolError::from(error)
                            });
                            let _ = tx.send(HostMessage::Response { id, result }).await;
                        });
                        None
                    }
                    ClientMessage::Subscribe { stream: Stream::Host, .. } => {
                        match subscribe_host(&core, &mut host_events).await {
                            Ok(snapshot) => Some(snapshot),
                            Err(_) => break,
                        }
                    }
                    ClientMessage::Unsubscribe { stream: Stream::Host } => {
                        host_events = None;
                        None
                    }
                    ClientMessage::Subscribe { stream: Stream::Thread { thread_id }, since } => {
                        let forward = forward_thread(core.clone(), thread_id, since, tx.clone());
                        threads.insert(thread_id, Forward(tokio::spawn(forward)));
                        None
                    }
                    ClientMessage::Unsubscribe { stream: Stream::Thread { thread_id } } => {
                        threads.remove(&thread_id);
                        None
                    }
                    ClientMessage::Subscribe { .. } | ClientMessage::Unsubscribe { .. } => None,
                    ClientMessage::Ping => Some(HostMessage::Pong),
                    ClientMessage::Hello { .. } => {
                        tracing::warn!("ignoring a second hello");
                        None
                    }
                    ClientMessage::Pair { .. } => {
                        tracing::warn!("ignoring a pairing request after hello");
                        None
                    }
                    ClientMessage::Unknown => None,
                }
            }
            event = next_event(&mut host_events) => match event {
                Ok(event) => Some(HostMessage::HostEvent { event }),
                Err(RecvError::Lagged(missed)) => {
                    tracing::debug!(?device_id, missed, "client fell behind, resending the snapshot");
                    match subscribe_host(&core, &mut host_events).await {
                        Ok(snapshot) => Some(snapshot),
                        Err(_) => break,
                    }
                }
                Err(RecvError::Closed) => {
                    host_events = None;
                    None
                }
            },
        };
        if let Some(reply) = reply
            && tx.send(reply).await.is_err()
        {
            break;
        }
    }
    tracing::info!(?device_id, "client disconnected");
}

async fn subscribe_host(
    core: &Shared,
    host_events: &mut Option<broadcast::Receiver<HostEvent>>,
) -> Result<HostMessage, HostError> {
    let (state, events) = core.with(|core| core.subscribe()).await?;
    *host_events = Some(events);
    Ok(HostMessage::HostSnapshot { state })
}

struct Forward(JoinHandle<()>);

impl Drop for Forward {
    fn drop(&mut self) {
        self.0.abort();
    }
}

// Ends quietly for an unknown thread, and when the thread is removed (its owner drops the
// live sender). Falling behind gets a fresh snapshot.
async fn forward_thread(
    core: Shared,
    thread_id: ThreadId,
    mut since: Option<Seq>,
    tx: mpsc::Sender<HostMessage>,
) {
    loop {
        let subscription = match core.owner(thread_id).await {
            Ok(owner) => owner.subscribe(since).await,
            Err(error) => Err(error),
        };
        let Subscription { initial, mut live } = match subscription {
            Ok(subscription) => subscription,
            Err(error) => {
                if error.code() == ErrorCode::Internal {
                    tracing::error!(%thread_id, error = %error_chain(&error), "couldn't subscribe to a thread");
                }
                return;
            }
        };
        for message in initial {
            if tx.send(message).await.is_err() {
                return;
            }
        }
        loop {
            match live.recv().await {
                Ok(message) => {
                    if tx.send(message).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(missed)) => {
                    tracing::debug!(%thread_id, missed, "client fell behind on a thread, resending it");
                    since = None;
                    break;
                }
                Err(RecvError::Closed) => return,
            }
        }
    }
}

async fn next_event(
    events: &mut Option<broadcast::Receiver<HostEvent>>,
) -> Result<HostEvent, RecvError> {
    match events {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut chain = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        chain.push_str(": ");
        chain.push_str(&error.to_string());
        source = error.source();
    }
    chain
}
