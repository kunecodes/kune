use std::{collections::HashMap, sync::Arc};

use identity::Identity;
use protocol::{
    ClientMessage, Command, ErrorCode, FileRoot, HostEvent, HostMessage, ProtocolError,
    ProtocolVersion, Seq, Stream, TerminalId, ThreadId,
};
use tokio::{
    sync::{
        broadcast::{self, error::RecvError},
        mpsc,
    },
    task::JoinHandle,
};

use crate::{
    Caller, HostError,
    branches::{self, HeadWatch},
    commands,
    files::{self, Watch},
    policy,
    shared::Shared,
    thread::Subscription,
};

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

pub(crate) async fn serve(peer: Peer, caller: Caller, identity: Arc<Identity>, core: Shared) {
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
    // `device_id` is what the client says it is; only `caller` decides what it may do.
    tracing::info!(
        ?caller,
        ?device_id,
        client_name,
        client_version,
        "client connected"
    );

    let Ok(terminals) = core.with(|core| core.terminals.clone()).await else {
        return;
    };
    let mut host_events = None;
    let mut threads: HashMap<ThreadId, Forward> = HashMap::new();
    let mut terminal_output: HashMap<TerminalId, Forward> = HashMap::new();
    let mut watches: HashMap<FileRoot, Watch> = HashMap::new();
    let mut heads: HashMap<FileRoot, HeadWatch> = HashMap::new();
    loop {
        let reply = tokio::select! {
            message = rx.recv() => {
                let Some(message) = message else { break };
                match message {
                    ClientMessage::Request { id, command } => {
                        match &command {
                            Command::ListDirectory { root, path } => {
                                if let Some(watch) = watches.get_mut(root) {
                                    watch.listed(path);
                                }
                            }
                            Command::ReadFile { root, path } => {
                                if let Some(watch) = watches.get_mut(root) {
                                    watch.listed(path.rsplit_once('/').map_or("", |(dir, _)| dir));
                                }
                            }
                            _ => {}
                        }
                        let (tx, core) = (tx.clone(), core.clone());
                        tokio::spawn(async move {
                            let result = match policy::check(caller, &command) {
                                Ok(()) => commands::handle(&core, command).await,
                                Err(error) => Err(error),
                            };
                            let result = result.map_err(|error| {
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
                    ClientMessage::Subscribe { stream: Stream::Files { root }, .. } => {
                        match watch_files(&core, root, tx.clone()).await {
                            Ok(watch) => _ = watches.insert(root, watch),
                            Err(error) => tracing::debug!(?root, %error, "couldn't watch files"),
                        }
                        None
                    }
                    ClientMessage::Unsubscribe { stream: Stream::Files { root } } => {
                        watches.remove(&root);
                        None
                    }
                    ClientMessage::Subscribe { stream: Stream::Git { root }, .. } => {
                        match branches::watch(&core, root, tx.clone()).await {
                            Ok(watch) => _ = heads.insert(root, watch),
                            Err(error) => tracing::debug!(?root, %error, "couldn't watch HEAD"),
                        }
                        None
                    }
                    ClientMessage::Unsubscribe { stream: Stream::Git { root } } => {
                        heads.remove(&root);
                        None
                    }
                    ClientMessage::Subscribe { stream: Stream::Terminal { terminal_id }, since } => {
                        let forward = terminals.clone().forward(terminal_id, since, tx.clone());
                        terminal_output.insert(terminal_id, Forward(tokio::spawn(forward)));
                        None
                    }
                    ClientMessage::Unsubscribe { stream: Stream::Terminal { terminal_id } } => {
                        terminal_output.remove(&terminal_id);
                        None
                    }
                    ClientMessage::TerminalInput { terminal_id, data } => {
                        terminals.input(terminal_id, data);
                        None
                    }
                    ClientMessage::ResizeTerminal { terminal_id, size } => {
                        terminals.resize(terminal_id, size);
                        None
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

async fn watch_files(
    core: &Shared,
    root: FileRoot,
    tx: mpsc::Sender<HostMessage>,
) -> Result<Watch, HostError> {
    let path = files::root(core, root).await?;
    Watch::start(root, path, tx).map_err(|error| HostError::InvalidState(error.to_string()))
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
