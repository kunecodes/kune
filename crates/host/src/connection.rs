use std::sync::Arc;

use identity::Identity;
use protocol::{
    ClientMessage, ErrorCode, HostEvent, HostMessage, ProtocolError, ProtocolVersion, Stream,
    ThreadId, ThreadState,
};
use tokio::sync::{
    broadcast::{self, error::RecvError},
    mpsc,
};

use crate::{HostError, commands, shared::Shared};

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

pub(crate) async fn serve(peer: Peer, identity: Arc<Identity>, core: Shared) {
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

    let mut host_events = None;
    loop {
        let reply = tokio::select! {
            message = rx.recv() => {
                let Some(message) = message else { break };
                match message {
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
                    ClientMessage::Subscribe { stream: Stream::Thread { thread_id }, .. } => {
                        match subscribe_thread(&core, thread_id).await {
                            Ok(snapshot) => snapshot,
                            Err(_) => break,
                        }
                    }
                    ClientMessage::Subscribe { .. } | ClientMessage::Unsubscribe { .. } => None,
                    ClientMessage::Ping => Some(HostMessage::Pong),
                    ClientMessage::Hello { .. } => {
                        tracing::warn!("ignoring a second hello");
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

// Threads have no events yet, so a known thread's snapshot is always empty.
async fn subscribe_thread(
    core: &Shared,
    thread_id: ThreadId,
) -> Result<Option<HostMessage>, HostError> {
    let exists = core
        .with(move |core| core.state.threads.iter().any(|t| t.id == thread_id))
        .await?;
    Ok(exists.then(|| HostMessage::ThreadSnapshot {
        thread_id,
        state: ThreadState::new(thread_id),
    }))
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
