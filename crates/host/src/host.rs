use std::{collections::HashMap, sync::Arc, time::Duration};

use identity::Identity;
use protocol::{Command, ErrorCode, HostEvent, HostState, ProtocolError, Reply, Seq, ThreadId};
use tokio::{
    runtime::{self, Runtime},
    sync::{broadcast, mpsc, oneshot},
};

use crate::{
    HostConfig, HostError,
    connection::{self, Connection},
    harness::Harness,
    store::Store,
    thread::ThreadHandle,
};

const HOST_EVENT_BUFFER: usize = 1024;
const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum HostMsg {
    Request {
        command: Command,
        reply: oneshot::Sender<Result<Reply, ProtocolError>>,
    },
    SubscribeHost {
        reply: oneshot::Sender<HostSubscription>,
    },
    Shutdown,
}

pub(crate) struct HostSubscription {
    pub snapshot: HostState,
    pub events: broadcast::Receiver<(Seq, HostEvent)>,
}

/// The cheap, cloneable way for connection tasks to reach the host actor.
#[derive(Clone)]
pub(crate) struct HostSender {
    tx: mpsc::UnboundedSender<HostMsg>,
}

impl HostSender {
    pub async fn request(&self, command: Command) -> Result<Reply, ProtocolError> {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(HostMsg::Request { command, reply }).is_err() {
            return Err(host_stopped());
        }
        rx.await.unwrap_or_else(|_| Err(host_stopped()))
    }

    /// `None` once the host is stopping.
    pub async fn subscribe_host(&self) -> Option<HostSubscription> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(HostMsg::SubscribeHost { reply }).ok()?;
        rx.await.ok()
    }
}

fn host_stopped() -> ProtocolError {
    ProtocolError::new(ErrorCode::Internal, "host stopped")
}

/// A running host. Clients talk to it only through `Connection`s, in the protocol's own
/// messages. Dropping it stops the host without waiting; `shutdown` waits.
pub struct Host {
    sender: HostSender,
    identity: Arc<Identity>,
    runtime: runtime::Handle,
    stopped: Option<oneshot::Receiver<()>>,
}

impl Host {
    /// Opens the store and starts the host actor on its own thread and tokio runtime.
    pub fn start(config: HostConfig) -> Result<Self, HostError> {
        let store = Store::open(&config.db_file)?;
        let runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("kune-host-worker")
            .build()
            .map_err(HostError::Runtime)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let (host_events, _) = broadcast::channel(HOST_EVENT_BUFFER);
        let actor = HostActor {
            harnesses: crate::harness::all(&config),
            worktrees_dir: config.worktrees_dir,
            store,
            state: HostState::default(),
            host_events,
            threads: HashMap::new(),
            rx,
        };
        let handle = runtime.handle().clone();
        let (stopped_tx, stopped_rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("kune-host".into())
            .spawn(move || run(runtime, actor, stopped_tx))
            .map_err(HostError::Spawn)?;
        Ok(Self {
            sender: HostSender { tx },
            identity: Arc::new(config.identity),
            runtime: handle,
            stopped: Some(stopped_rx),
        })
    }

    /// Opens a new in-process connection. The client must send `Hello` first.
    pub fn connect(&self) -> Connection {
        let (connection, client) = Connection::pair();
        self.runtime.spawn(connection::serve(
            client,
            self.sender.clone(),
            self.identity.clone(),
        ));
        connection
    }

    /// Stops every thread and connection and waits for the host thread to exit. Open
    /// connections see their `rx` close. Works on any executor.
    pub async fn shutdown(mut self) {
        let _ = self.sender.tx.send(HostMsg::Shutdown);
        if let Some(stopped) = self.stopped.take()
            && stopped.await.is_err()
        {
            tracing::error!("host thread panicked");
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.sender.tx.send(HostMsg::Shutdown);
    }
}

fn run(runtime: Runtime, actor: HostActor, stopped: oneshot::Sender<()>) {
    tracing::info!("host started");
    runtime.block_on(actor.run());
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    tracing::info!("host stopped");
    let _ = stopped.send(());
}

struct HostActor {
    #[expect(dead_code, reason = "used once threads get worktrees")]
    worktrees_dir: std::path::PathBuf,
    #[expect(dead_code, reason = "used once commands persist")]
    store: Store,
    harnesses: Vec<Box<dyn Harness>>,
    state: HostState,
    host_events: broadcast::Sender<(Seq, HostEvent)>,
    threads: HashMap<ThreadId, ThreadHandle>,
    rx: mpsc::UnboundedReceiver<HostMsg>,
}

impl HostActor {
    async fn run(mut self) {
        while let Some(msg) = self.rx.recv().await {
            match msg {
                HostMsg::Request { command, reply } => {
                    let _ = reply.send(self.handle(command).await);
                }
                HostMsg::SubscribeHost { reply } => {
                    let _ = reply.send(HostSubscription {
                        snapshot: self.state.clone(),
                        events: self.host_events.subscribe(),
                    });
                }
                HostMsg::Shutdown => break,
            }
        }
        for (_, thread) in self.threads.drain() {
            thread.stop().await;
        }
    }

    async fn handle(&mut self, command: Command) -> Result<Reply, ProtocolError> {
        match command {
            Command::ListHarnesses => Ok(Reply::Harnesses {
                harnesses: self.harnesses.iter().map(|h| h.info()).collect(),
            }),
            Command::Unknown => Err(ProtocolError::new(
                ErrorCode::Unsupported,
                "unknown command",
            )),
            _ => Err(ProtocolError::new(
                ErrorCode::Unsupported,
                "not implemented yet",
            )),
        }
    }
}
