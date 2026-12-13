//! Harness sessions end to end, driven by the `FakeHarness`.

mod common;

use std::{path::PathBuf, sync::Arc};

use common::*;
use host::{FakeHarness, FakeStep, HarnessInput, Host};
use protocol::{
    ApprovalDecision, ApprovalId, Command, ContentBlock, EndReason, ErrorCode, HostEvent,
    HostMessage, ItemKind, Project, ProtocolError, Reply, Stream, Thread, ThreadEvent, ThreadId,
    ThreadState, ThreadStatus, TurnOutcome,
};
use serde_json::json;
use tempfile::TempDir;

struct Setup {
    dir: TempDir,
    host: Host,
    conn: host::Connection,
    project: Project,
    /// Every message received, in order.
    log: Vec<HostMessage>,
    /// Received messages no wait has matched yet. Thread and host streams are forwarded
    /// separately, so a wait may need one that arrived before an earlier one it waited for.
    pending: Vec<HostMessage>,
}

/// A host with `fake`, a project, and a connection subscribed to the host stream.
async fn setup(fake: &Arc<FakeHarness>) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let host = start_with(dir.path(), fake.clone());
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, &repo(dir.path())).await;
    host_snapshot(&mut conn, None).await;
    Setup {
        dir,
        host,
        conn,
        project,
        log: Vec::new(),
        pending: Vec::new(),
    }
}

impl Setup {
    async fn thread(&mut self, worktree: bool) -> Thread {
        let thread =
            create_thread_with(&mut self.conn, &self.project, FakeHarness::id(), worktree).await;
        subscribe(
            &mut self.conn,
            Stream::Thread {
                thread_id: thread.id,
            },
            None,
        )
        .await;
        self.wait(|m| matches!(m, HostMessage::ThreadSnapshot { .. }))
            .await;
        thread
    }

    async fn request(&mut self, command: Command) -> Result<Reply, ProtocolError> {
        let (result, others) = request_with(&mut self.conn, command).await;
        self.log.extend(others.iter().cloned());
        self.pending.extend(others);
        result
    }

    async fn send(&mut self, thread_id: ThreadId, text: &str) -> Result<Reply, ProtocolError> {
        self.request(Command::SendMessage {
            thread_id,
            content: vec![ContentBlock::Text { text: text.into() }],
        })
        .await
    }

    /// The first pending or new message that matches.
    async fn wait(&mut self, matches: impl Fn(&HostMessage) -> bool) -> HostMessage {
        if let Some(i) = self.pending.iter().position(&matches) {
            return self.pending.remove(i);
        }
        loop {
            let message = recv(&mut self.conn).await;
            self.log.push(message.clone());
            if matches(&message) {
                return message;
            }
            self.pending.push(message);
        }
    }

    async fn wait_event(&mut self, matches: impl Fn(&ThreadEvent) -> bool) -> ThreadEvent {
        match self
            .wait(|m| matches!(m, HostMessage::ThreadEvent { event, .. } if matches(event)))
            .await
        {
            HostMessage::ThreadEvent { event, .. } => event,
            _ => unreachable!(),
        }
    }

    async fn wait_status(&mut self, status: ThreadStatus) {
        self.wait(|m| {
            matches!(
                m,
                HostMessage::HostEvent { event: HostEvent::ThreadUpdated(t), .. } if t.status == status
            )
        })
        .await;
    }

    async fn turn_completed(&mut self) -> TurnOutcome {
        match self
            .wait_event(|e| matches!(e, ThreadEvent::TurnCompleted { .. }))
            .await
        {
            ThreadEvent::TurnCompleted { outcome, .. } => outcome,
            _ => unreachable!(),
        }
    }

    async fn thread_state(&mut self, thread_id: ThreadId) -> ThreadState {
        let mut conn = connect(&self.host).await;
        subscribe(&mut conn, Stream::Thread { thread_id }, None).await;
        match recv(&mut conn).await {
            HostMessage::ThreadSnapshot { state, .. } => state,
            other => panic!("expected a thread snapshot, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_message_runs_a_turn_and_clients_rebuild_the_same_state() {
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([
        FakeStep::Text("Hello there".into()),
        FakeStep::ToolCall {
            name: "Bash".into(),
            input: json!({ "command": "ls" }),
            output: "a\nb".into(),
        },
    ]);
    let mut s = setup(&fake).await;
    let thread = s.thread(false).await;

    assert_eq!(s.send(thread.id, "hi").await, Ok(Reply::Ok));
    s.turn_completed().await;
    s.wait_status(ThreadStatus::Running).await;
    s.wait_status(ThreadStatus::Idle).await;

    // Apply what the client received, in order, the way a client would.
    let mut client = ThreadState::new(thread.id);
    let mut kinds = Vec::new();
    let mut deltas = 0;
    for message in &s.log {
        match message {
            HostMessage::ThreadEvent { seq, event, .. } => {
                client.apply(*seq, event).unwrap();
                kinds.push(match event {
                    ThreadEvent::SessionStarted(_) => "session_started",
                    ThreadEvent::TurnStarted { .. } => "turn_started",
                    ThreadEvent::ItemStarted(_) => "item_started",
                    ThreadEvent::ItemCompleted(_) => "item_completed",
                    ThreadEvent::TurnCompleted { .. } => "turn_completed",
                    _ => "other",
                });
            }
            HostMessage::ThreadDelta { delta, .. } => {
                assert!(client.apply_delta(delta));
                deltas += 1;
            }
            _ => {}
        }
    }
    assert_eq!(
        kinds,
        [
            "session_started",
            "turn_started",
            "item_completed",
            "item_started",
            "item_completed",
            "item_started",
            "item_completed",
            "turn_completed",
        ]
    );
    assert_eq!(deltas, 3);

    let host = s.thread_state(thread.id).await;
    assert_eq!(host, client);
    assert_eq!(host.items.len(), 3);
    assert_eq!(
        host.items[1].kind,
        ItemKind::AssistantMessage {
            text: "Hello there".into()
        }
    );
    assert_eq!(host.usage.input_tokens, 1);
    assert!(host.active_turn.is_none());
    s.host.shutdown().await;
}

#[tokio::test]
async fn later_sessions_resume_the_harness_session() {
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([
        FakeStep::SessionId("abc".into()),
        FakeStep::Text("one".into()),
    ]);
    let mut s = setup(&fake).await;
    let thread = s.thread(false).await;

    s.send(thread.id, "first").await.unwrap();
    s.turn_completed().await;
    let stop = Command::StopThread {
        thread_id: thread.id,
    };
    assert_eq!(s.request(stop).await, Ok(Reply::Ok));
    s.wait_event(|e| {
        matches!(
            e,
            ThreadEvent::SessionEnded {
                reason: EndReason::Stopped,
                ..
            }
        )
    })
    .await;

    s.send(thread.id, "second").await.unwrap();
    s.turn_completed().await;
    let starts = fake.starts();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0].resume, None);
    assert_eq!(starts[1].resume.as_deref(), Some("abc"));
    assert_eq!(starts[0].cwd, PathBuf::from(s.project.root.as_str()));
    assert_ne!(starts[0].session_id, starts[1].session_id);
    s.host.shutdown().await;
}

#[tokio::test]
async fn worktree_threads_run_in_their_worktree() {
    let fake = Arc::new(FakeHarness::new());
    let mut s = setup(&fake).await;
    let thread = s.thread(true).await;
    s.send(thread.id, "hi").await.unwrap();
    s.turn_completed().await;
    let worktree = thread.worktree.unwrap();
    assert_eq!(fake.starts()[0].cwd, PathBuf::from(worktree.path.as_str()));
    s.host.shutdown().await;
}

#[tokio::test]
async fn approvals_pause_the_thread_until_resolved() {
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([
        FakeStep::Approval {
            title: "Run the tests".into(),
        },
        FakeStep::Text("Ran them.".into()),
    ]);
    let mut s = setup(&fake).await;
    let thread = s.thread(false).await;

    s.send(thread.id, "test it").await.unwrap();
    let ThreadEvent::ApprovalRequested(approval) = s
        .wait_event(|e| matches!(e, ThreadEvent::ApprovalRequested(_)))
        .await
    else {
        unreachable!()
    };
    assert_eq!(approval.title, "Run the tests");
    s.wait_status(ThreadStatus::AwaitingApproval).await;

    let resolve = |approval_id| Command::ResolveApproval {
        thread_id: thread.id,
        approval_id,
        decision: ApprovalDecision::Allow,
    };
    let err = s
        .request(resolve(ApprovalId::generate()))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    assert_eq!(s.request(resolve(approval.id)).await, Ok(Reply::Ok));

    assert_eq!(s.turn_completed().await, TurnOutcome::Completed);
    s.wait_status(ThreadStatus::Idle).await;
    assert!(fake.inputs().contains(&HarnessInput::ResolveApproval {
        approval_id: approval.id,
        decision: ApprovalDecision::Allow,
    }));
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_running_turn_can_be_interrupted_but_not_doubled() {
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([FakeStep::Hang]);
    let mut s = setup(&fake).await;
    let thread = s.thread(false).await;
    let interrupt = Command::Interrupt {
        thread_id: thread.id,
    };

    s.send(thread.id, "wait").await.unwrap();
    s.wait_event(|e| matches!(e, ThreadEvent::TurnStarted { .. }))
        .await;
    let err = s.send(thread.id, "again").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);

    assert_eq!(s.request(interrupt.clone()).await, Ok(Reply::Ok));
    assert_eq!(s.turn_completed().await, TurnOutcome::Interrupted);
    let err = s.request(interrupt).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_crash_marks_the_thread_errored_until_the_next_session() {
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([FakeStep::Crash { code: 2 }]);
    let mut s = setup(&fake).await;
    let thread = s.thread(false).await;

    s.send(thread.id, "boom").await.unwrap();
    let ended = s
        .wait_event(|e| matches!(e, ThreadEvent::SessionEnded { .. }))
        .await;
    assert!(matches!(
        ended,
        ThreadEvent::SessionEnded {
            reason: EndReason::Crashed { code: Some(2), .. },
            ..
        }
    ));
    s.wait_status(ThreadStatus::Errored).await;

    s.send(thread.id, "again").await.unwrap();
    assert_eq!(s.turn_completed().await, TurnOutcome::Completed);
    s.wait_status(ThreadStatus::Idle).await;
    assert_eq!(fake.starts().len(), 2);
    s.host.shutdown().await;
}

#[tokio::test]
async fn shutdown_stops_running_sessions_cleanly() {
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([FakeStep::Hang]);
    fake.push_turn([FakeStep::Hang]);
    let mut s = setup(&fake).await;
    let mut threads = Vec::new();
    for _ in 0..2 {
        let thread = s.thread(false).await;
        s.send(thread.id, "wait").await.unwrap();
        s.wait_event(|e| matches!(e, ThreadEvent::TurnStarted { .. }))
            .await;
        threads.push(thread);
    }
    let Setup { dir, host, .. } = s;
    host.shutdown().await;
    let stops = fake
        .inputs()
        .iter()
        .filter(|i| matches!(i, HarnessInput::Stop))
        .count();
    assert_eq!(stops, 2);

    let host = start_with(dir.path(), fake.clone());
    let mut conn = connect(&host).await;
    let state = host_snapshot(&mut conn, None).await;
    assert!(state.threads.iter().all(|t| t.status == ThreadStatus::Idle));
    for thread in &threads {
        subscribe(
            &mut conn,
            Stream::Thread {
                thread_id: thread.id,
            },
            None,
        )
        .await;
        let HostMessage::ThreadSnapshot { state, .. } = recv(&mut conn).await else {
            panic!("expected a thread snapshot");
        };
        assert_eq!(state.sessions.len(), 1);
        assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
        assert!(state.active_turn.is_none());
    }
    host.shutdown().await;
}

#[tokio::test]
async fn archiving_stops_the_session_first() {
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([FakeStep::Hang]);
    let mut s = setup(&fake).await;
    let thread = s.thread(true).await;
    s.send(thread.id, "wait").await.unwrap();
    s.wait_event(|e| matches!(e, ThreadEvent::TurnStarted { .. }))
        .await;

    let archive = Command::ArchiveThread {
        thread_id: thread.id,
        archived: true,
    };
    s.request(archive).await.unwrap();
    assert!(!PathBuf::from(thread.worktree.unwrap().path.as_str()).exists());
    assert!(fake.inputs().contains(&HarnessInput::Stop));
    let state = s.thread_state(thread.id).await;
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
    s.host.shutdown().await;
}
