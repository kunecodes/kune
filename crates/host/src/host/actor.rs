use std::{collections::HashMap, path::PathBuf, sync::Arc};

use protocol::{Command, HarnessId, Reply, Seq, ThreadId, ThreadStatus};
use tokio::sync::{mpsc, oneshot};

use super::log::HostLog;
use crate::{
    HostError,
    harness::Harness,
    store::StoreHandle,
    subscription::{HostSubscription, ThreadSubscription},
    thread::{CommandReply, ThreadCommand, ThreadEnv, ThreadHandle, ThreadSpec},
};

pub(crate) enum HostMsg {
    Request {
        command: Command,
        reply: CommandReply,
    },
    SubscribeHost {
        since: Option<Seq>,
        reply: oneshot::Sender<HostSubscription>,
    },
    SubscribeThread {
        thread_id: ThreadId,
        since: Option<Seq>,
        reply: oneshot::Sender<ThreadSubscription>,
    },
    /// From a thread actor, whenever its status changes.
    ThreadStatus {
        thread_id: ThreadId,
        status: ThreadStatus,
    },
    /// From a thread actor that has been idle long enough to stop.
    ThreadIdle {
        thread_id: ThreadId,
        generation: u64,
    },
    Shutdown,
}

/// The cheap, cloneable way for connection tasks and thread actors to reach the host actor.
#[derive(Clone)]
pub(crate) struct HostSender {
    tx: mpsc::UnboundedSender<HostMsg>,
}

impl HostSender {
    pub(super) fn new(tx: mpsc::UnboundedSender<HostMsg>) -> Self {
        Self { tx }
    }

    pub async fn request(&self, command: Command) -> Result<Reply, HostError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(HostMsg::Request { command, reply })
            .map_err(|_| HostError::Stopped)?;
        rx.await.unwrap_or(Err(HostError::Stopped))
    }

    /// `None` once the host is stopping.
    pub async fn subscribe_host(&self, since: Option<Seq>) -> Option<HostSubscription> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(HostMsg::SubscribeHost { since, reply }).ok()?;
        rx.await.ok()
    }

    /// `None` if the thread doesn't exist, can't be loaded, or the host is stopping.
    pub async fn subscribe_thread(
        &self,
        thread_id: ThreadId,
        since: Option<Seq>,
    ) -> Option<ThreadSubscription> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(HostMsg::SubscribeThread {
                thread_id,
                since,
                reply,
            })
            .ok()?;
        rx.await.ok()
    }

    pub fn thread_status(&self, thread_id: ThreadId, status: ThreadStatus) {
        let _ = self.tx.send(HostMsg::ThreadStatus { thread_id, status });
    }

    pub fn thread_idle(&self, thread_id: ThreadId, generation: u64) {
        let _ = self.tx.send(HostMsg::ThreadIdle {
            thread_id,
            generation,
        });
    }

    pub(super) fn shutdown(&self) {
        let _ = self.tx.send(HostMsg::Shutdown);
    }

    #[cfg(test)]
    pub fn test_channel() -> (Self, mpsc::UnboundedReceiver<HostMsg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }
}

/// Owns the host's state and handles its messages one at a time. Commands are in `commands.rs`.
pub(super) struct HostActor {
    pub worktrees_dir: PathBuf,
    pub store: StoreHandle,
    pub env: ThreadEnv,
    pub harnesses: Vec<Arc<dyn Harness>>,
    pub log: HostLog,
    /// Actors of the threads that are active: subscribed to or sent a command.
    pub threads: HashMap<ThreadId, ThreadHandle>,
    pub next_generation: u64,
    pub rx: mpsc::UnboundedReceiver<HostMsg>,
}

impl HostActor {
    /// Runs until `Shutdown`, then stops every thread actor at once and waits for them.
    pub async fn run(mut self) {
        while let Some(msg) = self.rx.recv().await {
            match msg {
                HostMsg::Request { command, reply } => match ThreadCommand::route(command) {
                    Ok((thread_id, command)) => self.route(thread_id, command, reply),
                    Err(command) => {
                        let _ = reply.send(self.handle(command).await);
                    }
                },
                HostMsg::SubscribeHost { since, reply } => {
                    let _ = reply.send(self.log.subscribe(since));
                }
                HostMsg::SubscribeThread {
                    thread_id,
                    since,
                    reply,
                } => self.subscribe_thread(thread_id, since, reply),
                HostMsg::ThreadStatus { thread_id, status } => {
                    self.thread_status(thread_id, status).await
                }
                HostMsg::ThreadIdle {
                    thread_id,
                    generation,
                } => {
                    if self
                        .threads
                        .get(&thread_id)
                        .is_some_and(|t| t.generation() == generation)
                    {
                        self.threads.remove(&thread_id);
                    }
                }
                HostMsg::Shutdown => break,
            }
        }
        let stopping: Vec<_> = self.threads.drain().map(|(_, t)| t.close()).collect();
        for task in stopping {
            let _ = task.await;
        }
    }

    fn subscribe_thread(
        &mut self,
        thread_id: ThreadId,
        since: Option<Seq>,
        reply: oneshot::Sender<ThreadSubscription>,
    ) {
        match self.thread_actor(thread_id) {
            Some(actor) => actor.subscribe(since, reply),
            None => tracing::debug!(?thread_id, "subscribe to unknown thread"),
        }
    }

    /// Hands a thread command to the thread's actor, starting it if needed. The actor replies
    /// directly, so a slow command doesn't hold up the host.
    fn route(&mut self, thread_id: ThreadId, command: ThreadCommand, reply: CommandReply) {
        let archived = match self.log.thread(thread_id) {
            Ok(thread) => thread.archived,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        if archived && matches!(command, ThreadCommand::SendMessage { .. }) {
            let _ = reply.send(Err(HostError::invalid_state("the thread is archived")));
            return;
        }
        if let Some(actor) = self.thread_actor(thread_id) {
            actor.command(command, reply);
        }
    }

    /// The thread's actor, started (or restarted, if it has stopped) on demand. `None` if the
    /// thread doesn't exist.
    fn thread_actor(&mut self, thread_id: ThreadId) -> Option<&ThreadHandle> {
        if self.threads.get(&thread_id).is_some_and(|t| t.is_stopped()) {
            self.threads.remove(&thread_id);
        }
        if !self.threads.contains_key(&thread_id) {
            let spec = self.thread_spec(thread_id)?;
            self.next_generation += 1;
            let actor = ThreadHandle::spawn(spec, self.next_generation, self.env.clone());
            self.threads.insert(thread_id, actor);
        }
        self.threads.get(&thread_id)
    }

    fn thread_spec(&self, thread_id: ThreadId) -> Option<ThreadSpec> {
        let thread = self.log.thread(thread_id).ok()?;
        let project = self.log.project(thread.project_id).ok()?;
        let cwd = match &thread.worktree {
            Some(worktree) => worktree.path.as_path(),
            None => project.root.as_path(),
        };
        Some(ThreadSpec {
            thread_id,
            status: thread.status,
            harness_id: thread.harness.clone(),
            harness: self.harness(&thread.harness),
            cwd: cwd.to_owned(),
        })
    }

    pub fn harness(&self, id: &HarnessId) -> Option<Arc<dyn Harness>> {
        self.harnesses.iter().find(|h| h.info().id == *id).cloned()
    }

    /// Stops the thread's actor, if it has one, and waits for its session to end.
    pub async fn stop_thread(&mut self, thread_id: ThreadId) {
        if let Some(actor) = self.threads.remove(&thread_id) {
            actor.stop().await;
        }
    }

    async fn thread_status(&mut self, thread_id: ThreadId, status: ThreadStatus) {
        let Ok(thread) = self.log.thread(thread_id) else {
            return;
        };
        if thread.status == status {
            return;
        }
        if let Err(error) = self.update_thread(thread_id, |t| t.status = status).await {
            tracing::warn!(?thread_id, %error, "failed to update thread status");
        }
    }
}
