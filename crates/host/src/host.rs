use std::{collections::HashMap, future::Future};

use protocol::{Command, ErrorCode, ProtocolError, Reply, ThreadId};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, oneshot},
};

use crate::{HostConfig, HostError, harness::Harness, store::Store, thread::ThreadHandle};

enum HostMsg {
    Request {
        command: Command,
        reply: oneshot::Sender<Result<Reply, ProtocolError>>,
    },
}

/// Opens the store and starts the host on its own thread with its own tokio runtime. The host
/// stops when the handle is dropped or `shutdown` is called.
pub fn start(config: HostConfig) -> Result<HostHandle, HostError> {
    let store = Store::open(&config.db_file)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("kune-host-worker")
        .build()
        .map_err(HostError::Runtime)?;
    let (tx, rx) = mpsc::unbounded_channel();
    let actor = HostActor {
        harnesses: crate::harness::all(&config),
        config,
        store,
        threads: HashMap::new(),
        rx,
    };
    let thread = std::thread::Builder::new()
        .name("kune-host".into())
        .spawn(move || run(runtime, actor))
        .map_err(HostError::Spawn)?;
    Ok(HostHandle { tx, thread })
}

fn run(runtime: Runtime, actor: HostActor) {
    tracing::info!("host started");
    runtime.block_on(actor.run());
    tracing::info!("host stopped");
}

pub struct HostHandle {
    tx: mpsc::UnboundedSender<HostMsg>,
    thread: std::thread::JoinHandle<()>,
}

impl HostHandle {
    /// The returned future works on any executor.
    pub fn request(
        &self,
        command: Command,
    ) -> impl Future<Output = Result<Reply, ProtocolError>> + Send + 'static {
        let (reply, rx) = oneshot::channel();
        let sent = self.tx.send(HostMsg::Request { command, reply }).is_ok();
        async move {
            if !sent {
                return Err(host_stopped());
            }
            rx.await.unwrap_or_else(|_| Err(host_stopped()))
        }
    }

    /// Stops the host and waits for its thread to exit.
    pub fn shutdown(self) {
        drop(self.tx);
        if self.thread.join().is_err() {
            tracing::error!("host thread panicked");
        }
    }
}

fn host_stopped() -> ProtocolError {
    ProtocolError::new(ErrorCode::Internal, "host stopped")
}

struct HostActor {
    #[expect(dead_code, reason = "used once threads get worktrees")]
    config: HostConfig,
    #[expect(dead_code, reason = "used once commands persist")]
    store: Store,
    harnesses: Vec<Box<dyn Harness>>,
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
