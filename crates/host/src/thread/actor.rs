use std::{path::PathBuf, sync::Arc, time::Duration};

use protocol::{
    EndReason, HarnessId, Reply, Session, SessionId, ThreadEvent, ThreadId, ThreadState,
    ThreadStatus, Timestamp,
};
use tokio::{sync::mpsc, time::Instant};

use super::{ThreadCommand, ThreadEnv, ThreadMsg, ThreadSpec, log::ThreadLog};
use crate::{
    HostError,
    harness::{Harness, HarnessInput, HarnessOutput, HarnessSession, StartOptions},
    host::HostSender,
    store::{StoreError, StoreHandle},
};

/// How long a stopping actor waits for its session to exit before recording it as stopped.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

enum Next {
    Message(Option<ThreadMsg>),
    Output(Option<HarnessOutput>),
    Idle,
}

/// Handles messages and session output until the host drops the handle, then stops the
/// session. After `idle_timeout` with no activity, no subscribers and no session, it tells the
/// host once, and the host drops the handle; messages already queued are still handled first.
pub(super) async fn run(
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
    tracing::debug!(?thread_id, seq = %actor.log.state().seq, "thread actor started");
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
    store: StoreHandle,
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
            store: env.store.clone(),
            session: None,
            status: spec.status,
            host: env.host.clone(),
        };
        actor.update_status();
        Ok(actor)
    }

    fn state(&self) -> &ThreadState {
        self.log.state()
    }

    /// Writes and broadcasts the event, then reports a status change to the host.
    async fn emit(&mut self, event: ThreadEvent) -> Result<(), StoreError> {
        self.log.emit(event).await?;
        self.update_status();
        Ok(())
    }

    fn update_status(&mut self) {
        let status = status_of(self.state());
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

    async fn command(&mut self, command: ThreadCommand) -> Result<Reply, HostError> {
        let turn_running = self.state().active_turn.is_some();
        let input = match command {
            ThreadCommand::SendMessage { content } => {
                if turn_running {
                    return Err(HostError::invalid_state("a turn is already running"));
                }
                if self.session.is_none() {
                    self.start_session().await?;
                }
                HarnessInput::UserMessage(content)
            }
            ThreadCommand::Interrupt => {
                if self.session.is_none() || !turn_running {
                    return Err(HostError::invalid_state("nothing is running"));
                }
                HarnessInput::Interrupt
            }
            ThreadCommand::Stop => {
                if self.session.is_none() {
                    return Ok(Reply::Ok);
                }
                HarnessInput::Stop
            }
            ThreadCommand::ResolveApproval {
                approval_id,
                decision,
            } => {
                if !self
                    .state()
                    .pending_approvals
                    .iter()
                    .any(|a| a.id == approval_id)
                {
                    return Err(HostError::not_found(format!("approval {approval_id}")));
                }
                HarnessInput::ResolveApproval {
                    approval_id,
                    decision,
                }
            }
        };
        self.send_input(input).await?;
        Ok(Reply::Ok)
    }

    /// Starts a session, resuming the harness's last session ID if there is one, and records
    /// `SessionStarted`.
    async fn start_session(&mut self) -> Result<(), HostError> {
        let Some(harness) = self.harness.clone() else {
            return Err(HostError::invalid_state(format!(
                "harness {} is not available",
                self.harness_id
            )));
        };
        let resume = self
            .state()
            .sessions
            .iter()
            .rev()
            .find_map(|s| s.harness_session_id.clone());
        let session_id = SessionId::generate();
        let HarnessSession { input, output } = harness.start(StartOptions {
            session_id,
            thread_id: self.thread_id,
            cwd: self.cwd.clone(),
            resume,
            model: None,
        })?;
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
            let _ = input.try_send(HarnessInput::Stop);
            return Err(error.into());
        }
        self.session = Some(RunningSession {
            session,
            input,
            output,
        });
        Ok(())
    }

    async fn send_input(&mut self, input: HarnessInput) -> Result<(), HostError> {
        let Some(session) = &self.session else {
            return Err(HostError::invalid_state("no session is running"));
        };
        session
            .input
            .send(input)
            .await
            .map_err(|_| HostError::invalid_state("the session has ended"))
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
            Some(HarnessOutput::Event(event)) => self.emit(event).await,
            Some(HarnessOutput::Delta(delta)) => {
                self.log.delta(delta);
                Ok(())
            }
            Some(HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            }) => self.update_session(harness_session_id, model).await,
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

    /// Records what the harness reported about its session, if it changed anything.
    async fn update_session(
        &mut self,
        harness_session_id: Option<String>,
        model: Option<String>,
    ) -> Result<(), StoreError> {
        let Some(running) = &mut self.session else {
            return Ok(());
        };
        let session = &mut running.session;
        let changed = replace_with_some(&mut session.harness_session_id, harness_session_id)
            | replace_with_some(&mut session.model, model);
        if !changed {
            return Ok(());
        }
        let session = session.clone();
        self.record_session(session).await
    }

    async fn end_session(&mut self, reason: EndReason) -> Result<(), StoreError> {
        let Some(RunningSession { mut session, .. }) = self.session.take() else {
            return Ok(());
        };
        let at = Timestamp::now();
        session.ended_at = Some(at);
        session.end_reason = Some(reason.clone());
        self.save_session(&session).await?;
        self.emit(ThreadEvent::SessionEnded {
            session_id: session.id,
            reason,
            at,
        })
        .await
    }

    /// Saves the session row and emits `SessionStarted` with it; the reducer replaces an
    /// earlier copy, so this also records a new `harness_session_id`.
    async fn record_session(&mut self, session: Session) -> Result<(), StoreError> {
        self.save_session(&session).await?;
        self.emit(ThreadEvent::SessionStarted(session)).await
    }

    async fn save_session(&self, session: &Session) -> Result<(), StoreError> {
        let session = session.clone();
        self.store.call(move |s| s.put_session(&session)).await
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

/// Stores `value` if it's `Some` and differs from `field`. Returns whether it did.
fn replace_with_some(field: &mut Option<String>, value: Option<String>) -> bool {
    match value {
        Some(value) if field.as_ref() != Some(&value) => {
            *field = Some(value);
            true
        }
        _ => false,
    }
}

/// A pending approval outranks the turn it interrupts; a crash only shows once nothing is
/// running.
fn status_of(state: &ThreadState) -> ThreadStatus {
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

#[cfg(test)]
mod tests {
    use protocol::{Approval, ApprovalId, ContentBlock, ErrorCode, Seq, TurnId};
    use tokio::sync::oneshot;

    use super::*;
    use crate::{
        harness::{FakeHarness, FakeStep},
        host::HostMsg,
        subscription::ThreadUpdate,
        test_support::{session, store_with_thread},
        thread::ThreadHandle,
    };

    const SHORT: Duration = Duration::from_millis(50);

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

    async fn command(handle: &ThreadHandle, command: ThreadCommand) -> Result<Reply, HostError> {
        let (reply, rx) = oneshot::channel();
        handle.command(command, reply);
        rx.await.unwrap()
    }

    fn message(text: &str) -> ThreadCommand {
        ThreadCommand::SendMessage {
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    #[test]
    fn status_follows_the_state() {
        let thread_id = ThreadId::generate();
        let mut state = ThreadState::new(thread_id);
        assert_eq!(status_of(&state), ThreadStatus::Idle);

        let session = session(thread_id, false);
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
                ThreadEvent::SessionStarted(self::session(thread_id, false)),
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
        let (store, thread_id) = store_with_thread();
        let (env, mut host) = env(store);
        let mut actor = ThreadActor::start(spec(thread_id, None), &env)
            .await
            .unwrap();
        let session = session(thread_id, false);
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
    async fn idle_actors_ask_to_stop_only_without_subscribers() {
        let (store, thread_id) = store_with_thread();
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

    #[tokio::test]
    async fn commands_without_a_session_are_refused() {
        let (store, thread_id) = store_with_thread();
        let (env, _host) = env(store);
        let handle = ThreadHandle::spawn(spec(thread_id, None), 1, env);
        let err = command(&handle, ThreadCommand::Interrupt)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::InvalidState);
        let err = command(&handle, message("hi")).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::InvalidState);
        assert_eq!(
            command(&handle, ThreadCommand::Stop).await.unwrap(),
            Reply::Ok
        );
        handle.stop().await;
    }

    #[tokio::test]
    async fn a_session_runs_and_is_recorded() {
        let (store, thread_id) = store_with_thread();
        let (env, mut host) = env(store.clone());
        let fake = Arc::new(FakeHarness::new());
        fake.push_turn([
            FakeStep::SessionId("abc".into()),
            FakeStep::Text("hi".into()),
        ]);
        let handle = ThreadHandle::spawn(spec(thread_id, Some(fake.clone())), 1, env);

        let (reply, rx) = oneshot::channel();
        handle.subscribe(None, reply);
        let mut updates = rx.await.unwrap().live;
        assert_eq!(command(&handle, message("hello")).await.unwrap(), Reply::Ok);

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
