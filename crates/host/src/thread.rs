use std::{path::PathBuf, sync::Arc, time::Duration};

use protocol::{
    ApprovalDecision, ApprovalId, ContentBlock, EndReason, ErrorCode, HarnessId, ItemStatus,
    ProtocolError, Reply, Seq, Session, SessionId, ThreadDelta, ThreadEvent, ThreadId, ThreadState,
    ThreadStatus, Timestamp,
};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
    time::Instant,
};

use crate::{
    Start,
    harness::{Harness, HarnessError, HarnessInput, HarnessOutput, HarnessSession, StartOptions},
    host::HostSender,
    store::{StoreError, StoreHandle},
};

const UPDATE_BUFFER: usize = 1024;
/// How long a stopping actor waits for its session to exit before recording it as stopped.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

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
        let task = tokio::spawn(run(spec, generation, env, rx));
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

    /// Closes the actor's inbox and waits for it to stop its session and exit.
    pub async fn stop(self) {
        drop(self.tx);
        let _ = self.task.await;
    }
}

enum Next {
    Message(Option<ThreadMsg>),
    Output(Option<HarnessOutput>),
    Idle,
}

/// Handles messages and session output until the host drops the handle, then stops the
/// session. After `idle_timeout` with no activity, no subscribers and no session, it tells the
/// host once, and the host drops the handle; messages already queued are still handled first.
async fn run(
    spec: ThreadSpec,
    generation: u64,
    env: ThreadEnv,
    mut rx: mpsc::UnboundedReceiver<ThreadMsg>,
) {
    let thread_id = spec.thread_id;
    let mut actor = match ThreadActor::start(spec, &env).await {
        Ok(actor) => actor,
        Err(error) => {
            tracing::error!(?thread_id, %error, "failed to load thread");
            return;
        }
    };
    tracing::debug!(?thread_id, seq = %actor.log.state.seq, "thread actor started");
    let idle = tokio::time::sleep(env.idle_timeout);
    tokio::pin!(idle);
    let mut idle_reported = false;
    loop {
        let next = tokio::select! {
            message = rx.recv() => Next::Message(message),
            output = actor.next_output() => Next::Output(output),
            () = &mut idle, if !idle_reported => Next::Idle,
        };
        match next {
            Next::Message(None) => break,
            Next::Message(Some(message)) => actor.handle(message).await,
            Next::Output(output) => actor.on_output(output).await,
            Next::Idle => {
                if actor.is_idle() {
                    env.host.thread_idle(thread_id, generation);
                    idle_reported = true;
                }
            }
        }
        idle.as_mut().reset(Instant::now() + env.idle_timeout);
    }
    actor.stop_session().await;
    tracing::debug!(?thread_id, "thread actor stopped");
}

struct RunningSession {
    session: Session,
    input: mpsc::Sender<HarnessInput>,
    output: mpsc::Receiver<HarnessOutput>,
}

struct ThreadActor {
    thread_id: ThreadId,
    harness_id: HarnessId,
    harness: Option<Arc<dyn Harness>>,
    cwd: PathBuf,
    log: ThreadLog,
    session: Option<RunningSession>,
    /// The status the host was last told about.
    status: ThreadStatus,
    host: HostSender,
}

impl ThreadActor {
    async fn start(spec: ThreadSpec, env: &ThreadEnv) -> Result<Self, StoreError> {
        let log = ThreadLog::load(spec.thread_id, env.store.clone()).await?;
        let mut actor = Self {
            thread_id: spec.thread_id,
            harness_id: spec.harness_id,
            harness: spec.harness,
            cwd: spec.cwd,
            log,
            session: None,
            status: spec.status,
            host: env.host.clone(),
        };
        actor.end_orphaned_sessions().await?;
        actor.update_status();
        Ok(actor)
    }

    /// A session still open in the log was cut off by the host stopping: nothing is running
    /// when an actor starts.
    async fn end_orphaned_sessions(&mut self) -> Result<(), StoreError> {
        let orphaned: Vec<Session> = self
            .log
            .state
            .sessions
            .iter()
            .filter(|s| s.ended_at.is_none())
            .cloned()
            .collect();
        for session in orphaned {
            let reason = EndReason::Crashed {
                code: None,
                message: Some("the host stopped".into()),
            };
            self.record_end(session, reason).await?;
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
        self.session.is_none() && self.log.subscriber_count() == 0
    }

    async fn handle(&mut self, msg: ThreadMsg) {
        match msg {
            ThreadMsg::Subscribe { since, reply } => {
                let _ = reply.send(self.log.subscribe(since).await);
            }
            ThreadMsg::Command { command, reply } => {
                let _ = reply.send(self.command(command).await);
            }
        }
    }

    async fn command(&mut self, command: ThreadCommand) -> Result<Reply, ProtocolError> {
        match command {
            ThreadCommand::SendMessage { content } => {
                if self.log.state.active_turn.is_some() {
                    return Err(invalid_state("a turn is already running"));
                }
                if self.session.is_none() {
                    self.start_session().await?;
                }
                self.send_input(HarnessInput::UserMessage(content)).await?;
            }
            ThreadCommand::Interrupt => {
                if self.session.is_none() || self.log.state.active_turn.is_none() {
                    return Err(invalid_state("nothing is running"));
                }
                self.send_input(HarnessInput::Interrupt).await?;
            }
            ThreadCommand::Stop => {
                if self.session.is_some() {
                    self.send_input(HarnessInput::Stop).await?;
                }
            }
            ThreadCommand::ResolveApproval {
                approval_id,
                decision,
            } => {
                if !self
                    .log
                    .state
                    .pending_approvals
                    .iter()
                    .any(|a| a.id == approval_id)
                {
                    return Err(ProtocolError::new(
                        ErrorCode::NotFound,
                        format!("approval {approval_id} not found"),
                    ));
                }
                self.send_input(HarnessInput::ResolveApproval {
                    approval_id,
                    decision,
                })
                .await?;
            }
        }
        Ok(Reply::Ok)
    }

    /// Starts a session, resuming the harness's last session ID if there is one, and records
    /// `SessionStarted`.
    async fn start_session(&mut self) -> Result<(), ProtocolError> {
        let Some(harness) = self.harness.clone() else {
            return Err(invalid_state(format!(
                "harness {} is not available",
                self.harness_id
            )));
        };
        let resume = self
            .log
            .state
            .sessions
            .iter()
            .rev()
            .find_map(|s| s.harness_session_id.clone());
        let session_id = SessionId::generate();
        let opts = StartOptions {
            session_id,
            thread_id: self.thread_id,
            cwd: self.cwd.clone(),
            resume,
            model: None,
        };
        let HarnessSession { input, output } = harness.start(opts).map_err(harness_error)?;
        let session = Session {
            id: session_id,
            thread_id: self.thread_id,
            harness: self.harness_id.clone(),
            harness_session_id: None,
            model: None,
            started_at: Timestamp::now(),
            ended_at: None,
            end_reason: None,
        };
        if let Err(error) = self.record_session(session.clone()).await {
            tracing::error!(thread_id = ?self.thread_id, %error, "failed to record session");
            let _ = input.try_send(HarnessInput::Stop);
            return Err(ProtocolError::new(ErrorCode::Internal, "failed to save"));
        }
        self.session = Some(RunningSession {
            session,
            input,
            output,
        });
        Ok(())
    }

    async fn send_input(&mut self, input: HarnessInput) -> Result<(), ProtocolError> {
        let Some(session) = &self.session else {
            return Err(invalid_state("no session is running"));
        };
        session
            .input
            .send(input)
            .await
            .map_err(|_| invalid_state("the session has ended"))
    }

    /// The next output of the running session; `None` if its output closed. Pending forever
    /// without a session.
    async fn next_output(&mut self) -> Option<HarnessOutput> {
        match &mut self.session {
            Some(session) => session.output.recv().await,
            None => std::future::pending().await,
        }
    }

    async fn on_output(&mut self, output: Option<HarnessOutput>) {
        let result = match output {
            Some(HarnessOutput::Event(event)) => self.emit(event).await.map(drop),
            Some(HarnessOutput::Delta(delta)) => {
                self.log.delta(delta);
                Ok(())
            }
            Some(HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            }) => match &mut self.session {
                Some(running) => {
                    let before = running.session.clone();
                    let session = &mut running.session;
                    if harness_session_id.is_some() {
                        session.harness_session_id = harness_session_id;
                    }
                    if model.is_some() {
                        session.model = model;
                    }
                    if *session == before {
                        Ok(())
                    } else {
                        let session = session.clone();
                        self.record_session(session).await
                    }
                }
                None => Ok(()),
            },
            Some(HarnessOutput::Exited(reason)) => self.end_session(reason).await,
            None => {
                let reason = EndReason::Crashed {
                    code: None,
                    message: Some("the harness stopped without exiting".into()),
                };
                self.end_session(reason).await
            }
        };
        if let Err(error) = result {
            tracing::error!(thread_id = ?self.thread_id, %error, "failed to record harness output");
        }
    }

    async fn end_session(&mut self, reason: EndReason) -> Result<(), StoreError> {
        match self.session.take() {
            Some(running) => self.record_end(running.session, reason).await,
            None => Ok(()),
        }
    }

    /// Saves the session row and emits `SessionStarted` with it; the reducer replaces an
    /// earlier copy, so this also records a new `harness_session_id`.
    async fn record_session(&mut self, session: Session) -> Result<(), StoreError> {
        let stored = session.clone();
        self.log.store.call(move |s| s.put_session(&stored)).await?;
        self.emit(ThreadEvent::SessionStarted(session))
            .await
            .map(drop)
    }

    async fn record_end(
        &mut self,
        mut session: Session,
        reason: EndReason,
    ) -> Result<(), StoreError> {
        let at = Timestamp::now();
        session.ended_at = Some(at);
        session.end_reason = Some(reason.clone());
        let session_id = session.id;
        self.log
            .store
            .call(move |s| s.put_session(&session))
            .await?;
        self.emit(ThreadEvent::SessionEnded {
            session_id,
            reason,
            at,
        })
        .await
        .map(drop)
    }

    /// Asks the running session to stop and records its output until it exits. If it doesn't
    /// within `STOP_TIMEOUT`, records it as stopped anyway.
    async fn stop_session(&mut self) {
        let Some(running) = &self.session else {
            return;
        };
        let _ = running.input.send(HarnessInput::Stop).await;
        let drain = async {
            while self.session.is_some() {
                let output = self.next_output().await;
                self.on_output(output).await;
            }
        };
        if tokio::time::timeout(STOP_TIMEOUT, drain).await.is_err()
            && let Err(error) = self.end_session(EndReason::Stopped).await
        {
            tracing::error!(thread_id = ?self.thread_id, %error, "failed to record session end");
        }
    }
}

fn invalid_state(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::InvalidState, message)
}

fn harness_error(error: HarnessError) -> ProtocolError {
    match error {
        HarnessError::NotInstalled(_) => invalid_state(error.to_string()),
        HarnessError::Unsupported(_) => {
            ProtocolError::new(ErrorCode::Unsupported, error.to_string())
        }
        HarnessError::Spawn { .. } => {
            tracing::error!(%error, "failed to start harness");
            ProtocolError::new(ErrorCode::Internal, error.to_string())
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
    use crate::{
        harness::{FakeHarness, FakeStep},
        host::HostMsg,
        store::Store,
    };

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

    fn spec(thread_id: ThreadId, harness: Option<Arc<dyn Harness>>) -> ThreadSpec {
        ThreadSpec {
            thread_id,
            status: ThreadStatus::Idle,
            harness_id: FakeHarness::id(),
            harness,
            cwd: PathBuf::from("/"),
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
        let mut actor = ThreadActor::start(spec(thread_id, None), &env)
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
        let actor = ThreadActor::start(spec(thread_id, None), &env)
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
        let handle = ThreadHandle::spawn(spec(thread_id, None), 7, env);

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

    async fn command(
        handle: &ThreadHandle,
        command: ThreadCommand,
    ) -> Result<Reply, ProtocolError> {
        let (reply, rx) = oneshot::channel();
        handle.command(command, reply);
        rx.await.unwrap()
    }

    fn message(text: &str) -> ThreadCommand {
        ThreadCommand::SendMessage {
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    #[tokio::test]
    async fn commands_without_a_session_are_refused() {
        let (store, thread_id) = setup().await;
        let (env, _host) = env(store);
        let handle = ThreadHandle::spawn(spec(thread_id, None), 1, env);
        let err = command(&handle, ThreadCommand::Interrupt)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidState);
        let err = command(&handle, message("hi")).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidState);
        assert_eq!(command(&handle, ThreadCommand::Stop).await, Ok(Reply::Ok));
        handle.stop().await;
    }

    #[tokio::test]
    async fn a_session_runs_and_is_recorded() {
        let (store, thread_id) = setup().await;
        let (env, mut host) = env(store.clone());
        let fake = Arc::new(FakeHarness::new());
        fake.push_turn([
            FakeStep::SessionId("abc".into()),
            FakeStep::Text("hi".into()),
        ]);
        let handle = ThreadHandle::spawn(spec(thread_id, Some(fake.clone())), 1, env);

        let (reply, rx) = oneshot::channel();
        handle.subscribe(None, reply);
        let mut updates = rx.await.unwrap().updates;
        assert_eq!(command(&handle, message("hello")).await, Ok(Reply::Ok));

        let mut events = Vec::new();
        loop {
            match updates.recv().await.unwrap() {
                ThreadUpdate::Event { event, .. } => {
                    let done = matches!(event, ThreadEvent::TurnCompleted { .. });
                    events.push(event);
                    if done {
                        break;
                    }
                }
                ThreadUpdate::Delta(_) => {}
            }
        }
        assert!(
            matches!(events[0], ThreadEvent::SessionStarted(ref s) if s.harness_session_id.is_none())
        );
        assert!(events.iter().any(|e| matches!(e, ThreadEvent::SessionStarted(s) if s.harness_session_id.as_deref() == Some("abc"))));
        assert!(matches!(
            host.recv().await,
            Some(HostMsg::ThreadStatus {
                status: ThreadStatus::Running,
                ..
            })
        ));
        assert!(matches!(
            host.recv().await,
            Some(HostMsg::ThreadStatus {
                status: ThreadStatus::Idle,
                ..
            })
        ));

        handle.stop().await;
        let sessions = store.call(move |s| s.sessions(thread_id)).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].harness_session_id.as_deref(), Some("abc"));
        assert_eq!(sessions[0].end_reason, Some(EndReason::Stopped));
        let state = store.call(move |s| s.load_thread(thread_id)).await.unwrap();
        assert!(state.sessions[0].ended_at.is_some());
        assert_eq!(fake.starts()[0].resume, None);
    }
}
