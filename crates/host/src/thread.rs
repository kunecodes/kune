use std::time::Duration;

use protocol::{
    ApprovalDecision, ApprovalId, ContentBlock, EndReason, ErrorCode, ItemStatus, ProtocolError,
    Reply, Seq, ThreadDelta, ThreadEvent, ThreadId, ThreadState, ThreadStatus, Timestamp,
};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};

use crate::{
    Start,
    host::HostSender,
    store::{StoreError, StoreHandle},
};

const UPDATE_BUFFER: usize = 1024;

#[derive(Clone, Debug)]
pub(crate) enum ThreadUpdate {
    Event { seq: Seq, event: ThreadEvent },
    Delta(ThreadDelta),
}

pub(crate) struct ThreadSubscription {
    pub start: Start<ThreadState, ThreadEvent>,
    pub updates: broadcast::Receiver<ThreadUpdate>,
}

/// The commands the host routes to a thread's actor.
#[derive(Debug)]
#[expect(dead_code, reason = "harness sessions will read the fields")]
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

enum ThreadMsg {
    Subscribe {
        since: Option<Seq>,
        reply: oneshot::Sender<ThreadSubscription>,
    },
    Command {
        command: ThreadCommand,
        reply: oneshot::Sender<Result<Reply, ProtocolError>>,
    },
}

/// What every thread actor needs from the host.
#[derive(Clone)]
pub(crate) struct ThreadEnv {
    pub store: StoreHandle,
    pub host: HostSender,
    /// How long an actor waits without messages or subscribers before asking to stop.
    pub idle_timeout: Duration,
}

/// The host's handle to one thread's actor. `generation` tells a stale actor's messages apart
/// from those of the one that replaced it.
pub(crate) struct ThreadHandle {
    generation: u64,
    tx: mpsc::UnboundedSender<ThreadMsg>,
    task: JoinHandle<()>,
}

impl ThreadHandle {
    /// Must be called inside the host runtime. `status` is what the host currently shows; the
    /// actor reports any difference once it has loaded. If loading fails it logs the error and
    /// exits.
    pub fn spawn(
        thread_id: ThreadId,
        generation: u64,
        status: ThreadStatus,
        env: ThreadEnv,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(thread_id, generation, status, env, rx));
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
    pub fn command(
        &self,
        command: ThreadCommand,
        reply: oneshot::Sender<Result<Reply, ProtocolError>>,
    ) {
        let _ = self.tx.send(ThreadMsg::Command { command, reply });
    }

    pub fn is_stopped(&self) -> bool {
        self.tx.is_closed()
    }

    /// Closes the actor's inbox and waits for it to exit.
    pub async fn stop(self) {
        drop(self.tx);
        let _ = self.task.await;
    }
}

/// Handles messages until the host drops the handle. When the actor has been idle (no messages,
/// no subscribers) for `idle_timeout`, it tells the host once, and the host drops the handle;
/// messages already queued are still handled first.
async fn run(
    thread_id: ThreadId,
    generation: u64,
    status: ThreadStatus,
    env: ThreadEnv,
    mut rx: mpsc::UnboundedReceiver<ThreadMsg>,
) {
    let mut actor = match ThreadActor::start(thread_id, status, &env).await {
        Ok(actor) => actor,
        Err(error) => {
            tracing::error!(?thread_id, %error, "failed to load thread");
            return;
        }
    };
    tracing::debug!(?thread_id, seq = %actor.log.state.seq, "thread actor started");
    let mut idle_reported = false;
    loop {
        let msg = if idle_reported {
            rx.recv().await
        } else {
            match tokio::time::timeout(env.idle_timeout, rx.recv()).await {
                Ok(msg) => msg,
                Err(_) => {
                    if actor.is_idle() {
                        env.host.thread_idle(thread_id, generation);
                        idle_reported = true;
                    }
                    continue;
                }
            }
        };
        let Some(msg) = msg else {
            break;
        };
        actor.handle(msg).await;
    }
    tracing::debug!(?thread_id, "thread actor stopped");
}

struct ThreadActor {
    thread_id: ThreadId,
    log: ThreadLog,
    /// The status the host was last told about.
    status: ThreadStatus,
    host: HostSender,
}

impl ThreadActor {
    async fn start(
        thread_id: ThreadId,
        status: ThreadStatus,
        env: &ThreadEnv,
    ) -> Result<Self, StoreError> {
        let log = ThreadLog::load(thread_id, env.store.clone()).await?;
        let mut actor = Self {
            thread_id,
            log,
            status,
            host: env.host.clone(),
        };
        actor.end_orphaned_sessions().await?;
        actor.update_status();
        Ok(actor)
    }

    /// A session still open in the log was cut off by the host stopping: nothing is running
    /// when an actor starts.
    async fn end_orphaned_sessions(&mut self) -> Result<(), StoreError> {
        let orphaned: Vec<_> = self
            .log
            .state
            .sessions
            .iter()
            .filter(|s| s.ended_at.is_none())
            .map(|s| s.id)
            .collect();
        for session_id in orphaned {
            let reason = EndReason::Crashed {
                code: None,
                message: Some("the host stopped".into()),
            };
            self.emit(ThreadEvent::SessionEnded {
                session_id,
                reason,
                at: Timestamp::now(),
            })
            .await?;
        }
        Ok(())
    }

    /// Writes and broadcasts the event, then reports a status change to the host.
    async fn emit(&mut self, event: ThreadEvent) -> Result<Seq, StoreError> {
        let seq = self.log.emit(event).await?;
        self.update_status();
        Ok(seq)
    }

    fn update_status(&mut self) {
        let status = status_of(&self.log.state);
        if status != self.status {
            self.status = status;
            self.host.thread_status(self.thread_id, status);
        }
    }

    fn is_idle(&self) -> bool {
        self.log.subscriber_count() == 0
    }

    async fn handle(&mut self, msg: ThreadMsg) {
        match msg {
            ThreadMsg::Subscribe { since, reply } => {
                let _ = reply.send(self.log.subscribe(since).await);
            }
            ThreadMsg::Command { command, reply } => {
                tracing::debug!(thread_id = ?self.thread_id, ?command, "thread command");
                let _ = reply.send(Err(ProtocolError::new(
                    ErrorCode::Unsupported,
                    "harness sessions are not implemented yet",
                )));
            }
        }
    }
}

/// A pending approval outranks the turn it interrupts; a crash only shows once nothing is
/// running.
pub(crate) fn status_of(state: &ThreadState) -> ThreadStatus {
    if !state.pending_approvals.is_empty() {
        ThreadStatus::AwaitingApproval
    } else if state.active_turn.is_some() {
        ThreadStatus::Running
    } else if state
        .sessions
        .last()
        .is_some_and(|s| matches!(s.end_reason, Some(EndReason::Crashed { .. })))
    {
        ThreadStatus::Errored
    } else {
        ThreadStatus::Idle
    }
}

/// A thread's event stream: its state, its persisted log and its live subscribers.
pub(crate) struct ThreadLog {
    state: ThreadState,
    store: StoreHandle,
    updates: broadcast::Sender<ThreadUpdate>,
}

impl ThreadLog {
    /// Replays the thread's stored events through the shared reducer.
    pub async fn load(thread_id: ThreadId, store: StoreHandle) -> Result<Self, StoreError> {
        let state = store.call(move |s| s.load_thread(thread_id)).await?;
        let (updates, _) = broadcast::channel(UPDATE_BUFFER);
        Ok(Self {
            state,
            store,
            updates,
        })
    }

    /// Assigns the next `Seq`, writes the event, applies it, then broadcasts it, so no
    /// subscriber sees an event a crash would lose. On a write error nothing changes.
    pub async fn emit(&mut self, event: ThreadEvent) -> Result<Seq, StoreError> {
        let seq = self.state.seq.next();
        let thread_id = self.state.thread_id;
        let stored = event.clone();
        self.store
            .call(move |s| s.append_event(thread_id, seq, &stored, Timestamp::now()))
            .await?;
        self.state.apply(seq, &event).expect("seq is the next one");
        let _ = self.updates.send(ThreadUpdate::Event { seq, event });
        Ok(seq)
    }

    /// Deltas are applied and broadcast but never written.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "harness sessions will emit deltas")
    )]
    pub fn delta(&mut self, delta: ThreadDelta) {
        if self.state.apply_delta(&delta) {
            let _ = self.updates.send(ThreadUpdate::Delta(delta));
        }
    }

    pub fn subscriber_count(&self) -> usize {
        self.updates.receiver_count()
    }

    /// Replays from the store when `since` is known, otherwise a snapshot. Always a snapshot
    /// while an item is in progress: replay can't rebuild streamed text, and a subscriber that
    /// lagged may have missed deltas.
    pub async fn subscribe(&self, since: Option<Seq>) -> ThreadSubscription {
        let updates = self.updates.subscribe();
        let in_progress = self
            .state
            .items
            .iter()
            .any(|item| item.status == ItemStatus::InProgress);
        let start = match since {
            _ if in_progress => Start::Snapshot(self.state.clone()),
            Some(since) if since == self.state.seq => Start::Replay(Vec::new()),
            Some(since) if since < self.state.seq => {
                let thread_id = self.state.thread_id;
                match self
                    .store
                    .call(move |s| s.events_after(thread_id, since))
                    .await
                {
                    Ok(events) => Start::Replay(events),
                    Err(error) => {
                        tracing::warn!(?thread_id, %error, "replay failed, sending a snapshot");
                        Start::Snapshot(self.state.clone())
                    }
                }
            }
            _ => Start::Snapshot(self.state.clone()),
        };
        ThreadSubscription { start, updates }
    }
}

#[cfg(test)]
mod tests {
    use protocol::{
        Approval, HarnessId, Item, ItemId, ItemKind, Project, ProjectId, Session, SessionId,
        Thread, TurnId,
    };

    use super::*;
    use crate::{host::HostMsg, store::Store};

    const SHORT: Duration = Duration::from_millis(50);

    async fn setup() -> (StoreHandle, ThreadId) {
        let store = Store::open_in_memory().unwrap();
        let project = Project {
            id: ProjectId::generate(),
            name: "p".into(),
            root: "/p".into(),
            created_at: Timestamp(0),
        };
        let thread = Thread {
            id: ThreadId::generate(),
            project_id: project.id,
            title: "t".into(),
            harness: HarnessId::CLAUDE_CODE,
            worktree: None,
            status: ThreadStatus::Idle,
            archived: false,
            created_at: Timestamp(0),
            updated_at: Timestamp(0),
        };
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();
        let (handle, _) = StoreHandle::spawn(store).unwrap();
        (handle, thread.id)
    }

    fn item(status: ItemStatus) -> Item {
        Item {
            id: ItemId::generate(),
            session_id: SessionId::generate(),
            turn_id: None,
            status,
            created_at: Timestamp(0),
            kind: ItemKind::AssistantMessage {
                text: String::new(),
            },
        }
    }

    #[tokio::test]
    async fn emitted_events_survive_a_reload() {
        let (store, thread_id) = setup().await;
        let mut log = ThreadLog::load(thread_id, store.clone()).await.unwrap();
        let mut sub = log.subscribe(None).await;
        assert!(matches!(sub.start, Start::Snapshot(ref s) if s.seq == Seq::ZERO));

        let event = ThreadEvent::ItemCompleted(item(ItemStatus::Completed));
        assert_eq!(log.emit(event.clone()).await.unwrap(), Seq(1));
        assert!(matches!(
            sub.updates.recv().await.unwrap(),
            ThreadUpdate::Event { seq: Seq(1), .. }
        ));

        let reloaded = ThreadLog::load(thread_id, store).await.unwrap();
        assert_eq!(reloaded.state, log.state);
    }

    #[tokio::test]
    async fn replays_after_since() {
        let (store, thread_id) = setup().await;
        let mut log = ThreadLog::load(thread_id, store).await.unwrap();
        for _ in 0..3 {
            log.emit(ThreadEvent::ItemCompleted(item(ItemStatus::Completed)))
                .await
                .unwrap();
        }
        let Start::Replay(events) = log.subscribe(Some(Seq(1))).await.start else {
            panic!("expected a replay");
        };
        assert_eq!(
            events.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
            [Seq(2), Seq(3)]
        );
        assert!(matches!(
            log.subscribe(Some(Seq(3))).await.start,
            Start::Replay(ref events) if events.is_empty()
        ));
        assert!(matches!(
            log.subscribe(Some(Seq(9))).await.start,
            Start::Snapshot(_)
        ));
    }

    #[tokio::test]
    async fn in_progress_items_force_a_snapshot_with_deltas() {
        let (store, thread_id) = setup().await;
        let mut log = ThreadLog::load(thread_id, store).await.unwrap();
        let started = item(ItemStatus::InProgress);
        let item_id = started.id;
        log.emit(ThreadEvent::ItemStarted(started)).await.unwrap();
        log.delta(ThreadDelta::Text {
            item_id,
            text: "hello".into(),
        });

        let Start::Snapshot(state) = log.subscribe(Some(Seq::ZERO)).await.start else {
            panic!("expected a snapshot");
        };
        assert_eq!(
            state.items[0].kind,
            ItemKind::AssistantMessage {
                text: "hello".into()
            }
        );
    }

    fn session(thread_id: ThreadId) -> Session {
        Session {
            id: SessionId::generate(),
            thread_id,
            harness: HarnessId::CLAUDE_CODE,
            harness_session_id: None,
            model: None,
            started_at: Timestamp(0),
            ended_at: None,
            end_reason: None,
        }
    }

    fn env(store: StoreHandle) -> (ThreadEnv, mpsc::UnboundedReceiver<HostMsg>) {
        let (host, rx) = HostSender::test_channel();
        let env = ThreadEnv {
            store,
            host,
            idle_timeout: SHORT,
        };
        (env, rx)
    }

    #[test]
    fn status_follows_the_state() {
        let thread_id = ThreadId::generate();
        let mut state = ThreadState::new(thread_id);
        assert_eq!(status_of(&state), ThreadStatus::Idle);

        let session = session(thread_id);
        let turn_id = TurnId::generate();
        let events = [
            (
                ThreadEvent::SessionStarted(session.clone()),
                ThreadStatus::Idle,
            ),
            (
                ThreadEvent::TurnStarted {
                    turn_id,
                    session_id: session.id,
                    at: Timestamp(1),
                },
                ThreadStatus::Running,
            ),
            (
                ThreadEvent::ApprovalRequested(Approval {
                    id: ApprovalId::generate(),
                    session_id: session.id,
                    item_id: None,
                    title: "Run cargo test".into(),
                    detail: None,
                    requested_at: Timestamp(2),
                }),
                ThreadStatus::AwaitingApproval,
            ),
            (
                ThreadEvent::SessionEnded {
                    session_id: session.id,
                    reason: EndReason::Crashed {
                        code: Some(1),
                        message: None,
                    },
                    at: Timestamp(3),
                },
                ThreadStatus::Errored,
            ),
            (
                ThreadEvent::SessionStarted(self::session(thread_id)),
                ThreadStatus::Idle,
            ),
        ];
        for (i, (event, expected)) in events.iter().enumerate() {
            state.apply(Seq(i as u64 + 1), event).unwrap();
            assert_eq!(status_of(&state), *expected, "after {event:?}");
        }
    }

    #[tokio::test]
    async fn status_changes_are_reported_to_the_host() {
        let (store, thread_id) = setup().await;
        let (env, mut host) = env(store);
        let mut actor = ThreadActor::start(thread_id, ThreadStatus::Idle, &env)
            .await
            .unwrap();
        let session = session(thread_id);
        actor
            .emit(ThreadEvent::SessionStarted(session.clone()))
            .await
            .unwrap();
        actor
            .emit(ThreadEvent::TurnStarted {
                turn_id: TurnId::generate(),
                session_id: session.id,
                at: Timestamp(1),
            })
            .await
            .unwrap();
        assert!(matches!(
            host.try_recv(),
            Ok(HostMsg::ThreadStatus {
                status: ThreadStatus::Running,
                ..
            })
        ));
        assert!(host.try_recv().is_err());
    }

    #[tokio::test]
    async fn sessions_left_open_end_as_crashed_on_start() {
        let (store, thread_id) = setup().await;
        let mut log = ThreadLog::load(thread_id, store.clone()).await.unwrap();
        let session = session(thread_id);
        log.emit(ThreadEvent::SessionStarted(session.clone()))
            .await
            .unwrap();
        log.emit(ThreadEvent::TurnStarted {
            turn_id: TurnId::generate(),
            session_id: session.id,
            at: Timestamp(1),
        })
        .await
        .unwrap();

        let (env, mut host) = env(store.clone());
        let actor = ThreadActor::start(thread_id, ThreadStatus::Idle, &env)
            .await
            .unwrap();
        assert_eq!(actor.log.state.seq, Seq(3));
        assert!(actor.log.state.active_turn.is_none());
        assert!(matches!(
            actor.log.state.sessions[0].end_reason,
            Some(EndReason::Crashed { .. })
        ));
        assert!(matches!(
            host.try_recv(),
            Ok(HostMsg::ThreadStatus {
                status: ThreadStatus::Errored,
                ..
            })
        ));

        let reloaded = ThreadLog::load(thread_id, store).await.unwrap();
        assert_eq!(reloaded.state, actor.log.state);
    }

    #[tokio::test]
    async fn idle_actors_ask_to_stop_only_without_subscribers() {
        let (store, thread_id) = setup().await;
        let (env, mut host) = env(store);
        let handle = ThreadHandle::spawn(thread_id, 7, ThreadStatus::Idle, env);

        let (reply, rx) = oneshot::channel();
        handle.subscribe(None, reply);
        let subscription = rx.await.unwrap();
        tokio::time::sleep(SHORT * 4).await;
        assert!(host.try_recv().is_err());

        drop(subscription);
        let msg = tokio::time::timeout(SHORT * 10, host.recv()).await.unwrap();
        assert!(matches!(
            msg,
            Some(HostMsg::ThreadIdle { generation: 7, .. })
        ));
        assert!(!handle.is_stopped());
        handle.stop().await;
    }

    #[tokio::test]
    async fn commands_get_an_answer() {
        let (store, thread_id) = setup().await;
        let (env, _host) = env(store);
        let handle = ThreadHandle::spawn(thread_id, 1, ThreadStatus::Idle, env);
        let (reply, rx) = oneshot::channel();
        handle.command(ThreadCommand::Interrupt, reply);
        let err = rx.await.unwrap().unwrap_err();
        assert_eq!(err.code, ErrorCode::Unsupported);
        handle.stop().await;
    }
}
