#![allow(dead_code)]

use protocol::*;
use serde_json::json;
use uuid::Uuid;

pub fn uuid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

pub const THREAD: ThreadId = ThreadId::from_uuid(Uuid::from_u128(1));
pub const PROJECT: ProjectId = ProjectId::from_uuid(Uuid::from_u128(2));
pub const SESSION: SessionId = SessionId::from_uuid(Uuid::from_u128(3));
pub const TURN_1: TurnId = TurnId::from_uuid(Uuid::from_u128(4));
pub const TURN_2: TurnId = TurnId::from_uuid(Uuid::from_u128(5));
pub const APPROVAL: ApprovalId = ApprovalId::from_uuid(Uuid::from_u128(6));

pub fn item_id(n: u128) -> ItemId {
    ItemId::from_uuid(uuid(100 + n))
}

pub fn at(n: i64) -> Timestamp {
    Timestamp(1_765_000_000_000 + n)
}

pub enum Step {
    Event(ThreadEvent),
    Delta(ThreadDelta),
}

pub fn item(n: u128, turn: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
    Item {
        id: item_id(n),
        session_id: SESSION,
        turn_id: Some(turn),
        status,
        created_at: at(n as i64),
        kind,
    }
}

pub fn session() -> Session {
    Session {
        id: SESSION,
        thread_id: THREAD,
        harness: HarnessId::CLAUDE_CODE,
        harness_session_id: Some("b2f1c0de".into()),
        model: Some("claude-opus-5-5".into()),
        started_at: at(0),
        ended_at: None,
        end_reason: None,
    }
}

fn tool_call(output: Option<&str>) -> ItemKind {
    ItemKind::ToolCall(ToolCall {
        name: "Bash".into(),
        title: "cargo test".into(),
        tool: ToolKind::Shell,
        input: json!({ "command": "cargo test" }),
        output: output.map(Into::into),
    })
}

fn user(text: &str) -> ItemKind {
    ItemKind::UserMessage {
        content: vec![ContentBlock::Text { text: text.into() }],
    }
}

fn text(item: u128, text: &str) -> Step {
    Step::Delta(ThreadDelta::Text {
        item_id: item_id(item),
        text: text.into(),
    })
}

fn output(item: u128, chunk: &str) -> Step {
    Step::Delta(ThreadDelta::ToolOutput {
        item_id: item_id(item),
        chunk: chunk.into(),
    })
}

/// A Claude Code session: one full turn with reasoning, an approved tool call and a reply,
/// then a second turn cut short by a crash mid-reply.
pub fn fake_session() -> Vec<Step> {
    use ItemStatus::*;
    use Step::Event;
    use ThreadEvent::*;

    vec![
        Event(SessionStarted(session())),
        Event(TurnStarted {
            turn_id: TURN_1,
            session_id: SESSION,
            at: at(1),
        }),
        Event(ItemCompleted(item(
            1,
            TURN_1,
            Completed,
            user("Run the tests"),
        ))),
        Event(ItemStarted(item(
            2,
            TURN_1,
            InProgress,
            ItemKind::Reasoning { text: "".into() },
        ))),
        text(2, "Let me look"),
        text(2, " at the tests."),
        Event(ItemCompleted(item(
            2,
            TURN_1,
            Completed,
            ItemKind::Reasoning {
                text: "Let me look at the tests.".into(),
            },
        ))),
        Event(ItemStarted(item(3, TURN_1, InProgress, tool_call(None)))),
        Event(ApprovalRequested(Approval {
            id: APPROVAL,
            session_id: SESSION,
            item_id: Some(item_id(3)),
            title: "Run cargo test?".into(),
            detail: Some("cargo test".into()),
            requested_at: at(3),
        })),
        Event(ApprovalResolved {
            approval_id: APPROVAL,
            decision: ApprovalDecision::Allow,
            at: at(4),
        }),
        output(3, "running 3 tests\n"),
        output(3, "test result: ok\n"),
        Event(ItemCompleted(item(
            3,
            TURN_1,
            Completed,
            tool_call(Some("running 3 tests\ntest result: ok\n")),
        ))),
        Event(ItemStarted(item(
            4,
            TURN_1,
            InProgress,
            ItemKind::AssistantMessage { text: "".into() },
        ))),
        text(4, "All "),
        text(4, "tests pass."),
        Event(ItemCompleted(item(
            4,
            TURN_1,
            Completed,
            ItemKind::AssistantMessage {
                text: "All tests pass.".into(),
            },
        ))),
        Event(TurnCompleted {
            turn_id: TURN_1,
            outcome: TurnOutcome::Completed,
            usage: Usage {
                input_tokens: 1200,
                output_tokens: 80,
                cache_read_tokens: 4000,
                cache_write_tokens: 300,
                cost_usd: Some(0.5),
            },
            at: at(5),
        }),
        Event(TurnStarted {
            turn_id: TURN_2,
            session_id: SESSION,
            at: at(6),
        }),
        Event(ItemCompleted(item(
            5,
            TURN_2,
            Completed,
            user("Now fix the lint"),
        ))),
        Event(ItemStarted(item(
            6,
            TURN_2,
            InProgress,
            ItemKind::AssistantMessage { text: "".into() },
        ))),
        text(6, "Work"),
        text(6, "ing on it"),
        Event(SessionEnded {
            session_id: SESSION,
            reason: EndReason::Crashed {
                code: Some(137),
                message: Some("killed".into()),
            },
            at: at(7),
        }),
    ]
}

/// The session as the host would send it: events numbered from `Seq(1)`, deltas in between.
pub fn fake_session_messages() -> Vec<HostMessage> {
    let mut seq = Seq::ZERO;
    fake_session()
        .into_iter()
        .map(|step| match step {
            Step::Event(event) => {
                seq = seq.next();
                HostMessage::ThreadEvent {
                    thread_id: THREAD,
                    seq,
                    event,
                }
            }
            Step::Delta(delta) => HostMessage::ThreadDelta {
                thread_id: THREAD,
                delta,
            },
        })
        .collect()
}

/// Applies a `ThreadEvent` or `ThreadDelta` message; panics on anything else or on a gap.
pub fn apply(state: &mut ThreadState, message: &HostMessage) {
    match message {
        HostMessage::ThreadEvent { seq, event, .. } => state.apply(*seq, event).unwrap(),
        HostMessage::ThreadDelta { delta, .. } => {
            state.apply_delta(delta);
        }
        other => panic!("not a thread message: {other:?}"),
    }
}

pub fn play(messages: &[HostMessage]) -> ThreadState {
    let mut state = ThreadState::new(THREAD);
    for message in messages {
        apply(&mut state, message);
    }
    state
}
