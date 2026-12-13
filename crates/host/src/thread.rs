//! Thread actors: one tokio task per active thread, owning its event log and harness session.

mod actor;
mod log;

use std::{path::PathBuf, sync::Arc, time::Duration};

use protocol::{
    ApprovalDecision, ApprovalId, Command, ContentBlock, HarnessId, Reply, Seq, ThreadId,
    ThreadStatus,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

use crate::{
    HostError, harness::Harness, host::HostSender, store::StoreHandle,
    subscription::ThreadSubscription,
};

/// The commands the host routes to a thread's actor.
#[derive(Debug)]
pub(crate) enum ThreadCommand {
    SendMessage {
        content: Vec<ContentBlock>,
    },
    Interrupt,
    Stop,
    ResolveApproval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
    },
}

impl ThreadCommand {
    /// Splits off the commands a thread's actor handles; the rest come back unchanged.
    pub fn route(command: Command) -> Result<(ThreadId, Self), Command> {
        Ok(match command {
            Command::SendMessage { thread_id, content } => {
                (thread_id, Self::SendMessage { content })
            }
            Command::Interrupt { thread_id } => (thread_id, Self::Interrupt),
            Command::StopThread { thread_id } => (thread_id, Self::Stop),
            Command::ResolveApproval {
                thread_id,
                approval_id,
                decision,
            } => (
                thread_id,
                Self::ResolveApproval {
                    approval_id,
                    decision,
                },
            ),
            command => return Err(command),
        })
    }
}

pub(crate) type CommandReply = oneshot::Sender<Result<Reply, HostError>>;

enum ThreadMsg {
    Subscribe {
        since: Option<Seq>,
        reply: oneshot::Sender<ThreadSubscription>,
    },
    Command {
        command: ThreadCommand,
        reply: CommandReply,
    },
}

/// What every thread actor needs from the host.
#[derive(Clone)]
pub(crate) struct ThreadEnv {
    pub store: StoreHandle,
    pub host: HostSender,
    /// How long an actor waits without messages, subscribers or a session before asking to
    /// stop.
    pub idle_timeout: Duration,
}

/// What a thread actor needs to know about its thread.
pub(crate) struct ThreadSpec {
    pub thread_id: ThreadId,
    /// What the host currently shows; the actor reports any difference once it has loaded.
    pub status: ThreadStatus,
    pub harness_id: HarnessId,
    /// `None` if the host has no harness with that ID.
    pub harness: Option<Arc<dyn Harness>>,
    /// The worktree, or the project folder.
    pub cwd: PathBuf,
}

/// The host's handle to one thread's actor. `generation` tells a stale actor's messages apart
/// from those of the one that replaced it.
pub(crate) struct ThreadHandle {
    generation: u64,
    tx: mpsc::UnboundedSender<ThreadMsg>,
    task: JoinHandle<()>,
}

impl ThreadHandle {
    /// Must be called inside the host runtime. If loading the thread fails, the actor logs the
    /// error and exits.
    pub fn spawn(spec: ThreadSpec, generation: u64, env: ThreadEnv) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(actor::run(spec, generation, env, rx));
        Self {
            generation,
            tx,
            task,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The reply is dropped if the actor has stopped.
    pub fn subscribe(&self, since: Option<Seq>, reply: oneshot::Sender<ThreadSubscription>) {
        let _ = self.tx.send(ThreadMsg::Subscribe { since, reply });
    }

    /// The reply is dropped if the actor has stopped.
    pub fn command(&self, command: ThreadCommand, reply: CommandReply) {
        let _ = self.tx.send(ThreadMsg::Command { command, reply });
    }

    pub fn is_stopped(&self) -> bool {
        self.tx.is_closed()
    }

    /// Closes the actor's inbox and waits for it to stop its session and exit.
    pub async fn stop(self) {
        let _ = self.close().await;
    }

    /// Closes the actor's inbox; it stops its session and exits. Await the task to wait for
    /// that, so several actors can stop at once.
    pub fn close(self) -> JoinHandle<()> {
        let Self { tx, task, .. } = self;
        drop(tx);
        task
    }
}
