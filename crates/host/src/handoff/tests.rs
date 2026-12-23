use protocol::{
    Attachment, AttachmentKind, Handoff, HandoffReason, Seq, ThreadEvent, Timestamp, TurnId,
};
use serde_json::Value;

use super::*;

const CLAUDE: HarnessId = HarnessId::CLAUDE_CODE;
const CODEX: HarnessId = HarnessId::CODEX;

struct Chat(ThreadState);

impl Chat {
    fn new() -> Self {
        Self(ThreadState::new(ThreadId::generate()))
    }

    fn apply(&mut self, event: ThreadEvent) {
        let seq = Seq(self.0.seq.0 + 1);
        self.0.apply(seq, &event).unwrap();
    }

    fn session(&mut self, harness: HarnessId, conversation: &str) {
        let session = Session {
            id: SessionId::generate(),
            thread_id: self.0.thread_id,
            harness,
            harness_session_id: Some(conversation.into()),
            model: None,
            picked_model: None,
            started_at: Timestamp::now(),
            ended_at: None,
            end_reason: None,
        };
        self.apply(ThreadEvent::SessionStarted(session));
    }

    fn item(&mut self, turn_id: TurnId, kind: ItemKind) -> ItemId {
        let session_id = self.0.sessions.last().unwrap().id;
        let item = Item::new(session_id, Some(turn_id), ItemStatus::Completed, kind);
        let id = item.id;
        self.apply(ThreadEvent::ItemCompleted(item));
        id
    }

    fn turn(&mut self, ask: &str, answer: &str) -> TurnId {
        let turn_id = TurnId::generate();
        self.item(turn_id, user(ask));
        self.item(turn_id, assistant(answer));
        turn_id
    }

    fn missed_by(&self, conversation: &str, inherited: Option<&Inherited>) -> Option<Missed> {
        let own = |session: &Session| session.harness_session_id.as_deref() == Some(conversation);
        missed(&self.0, own, inherited)
    }

    fn parts(&self) -> Vec<Part> {
        vec![Part {
            thread_id: self.0.thread_id,
            items: self.0.items.clone(),
        }]
    }
}

fn user(text: &str) -> ItemKind {
    ItemKind::UserMessage {
        content: vec![ContentBlock::Text { text: text.into() }],
    }
}

fn assistant(text: &str) -> ItemKind {
    ItemKind::AssistantMessage { text: text.into() }
}

fn call(tool: ToolKind, name: &str, title: &str, output: &str) -> ItemKind {
    ItemKind::ToolCall(ToolCall {
        name: name.into(),
        title: title.into(),
        tool,
        input: Value::Null,
        output: Some(output.into()),
    })
}

fn whole(parts: Vec<Part>) -> Missed {
    Missed {
        parts,
        from: Agent {
            harness: CLAUDE,
            model: None,
        },
        inherited: false,
        partly: false,
    }
}

fn text(missed: &Missed) -> String {
    tell(missed, Some("Claude Code"), true).unwrap().text
}

#[test]
fn an_agent_misses_only_what_came_since_its_last_answer() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "c");
    chat.turn("one", "first");
    assert!(chat.missed_by("c", None).is_none(), "it was there");

    let missed = chat.missed_by("x", None).unwrap();
    assert_eq!(missed.from.harness, CLAUDE);
    assert!(!missed.partly && !missed.inherited);
    assert!(text(&missed).contains("User: one\n\nAssistant: first"));

    chat.session(CODEX, "x");
    chat.turn("two", "second");
    chat.session(CODEX, "x");
    chat.turn("three", "third");
    assert!(chat.missed_by("x", None).is_none());
    let missed = chat.missed_by("c", None).unwrap();
    assert_eq!(missed.from.harness, CODEX);
    assert!(missed.partly);
    let text = text(&missed);
    assert!(!text.contains("User: one"));
    assert!(text.contains("User: two\n\nAssistant: second\n\nUser: three\n\nAssistant: third"));
}

#[test]
fn a_message_no_agent_answered_is_passed_on() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "c");
    chat.turn("one", "first");
    chat.session(CODEX, "x");
    chat.item(TurnId::generate(), user("two"));
    let missed = chat.missed_by("c", None).unwrap();
    assert!(!missed.shows());
    assert!(text(&missed).contains("User: two"));
    let missed = chat.missed_by("x", None).unwrap();
    assert!(missed.shows());
    assert!(!missed.partly, "it never answered");
    assert!(text(&missed).contains("User: one"));
}

#[test]
fn a_copy_of_the_conversation_knows_it() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "copy");
    let native = Handoff {
        from_model: None,
        to_model: None,
        reason: HandoffReason::Forked,
        from: CLAUDE,
        to: CLAUDE,
        native: true,
        omitted: 0,
    };
    chat.item(TurnId::generate(), ItemKind::Handoff(native));
    let inherited = Inherited {
        parts: Vec::new(),
        agent: Agent {
            harness: CLAUDE,
            model: None,
        },
        native: None,
    };
    assert!(chat.missed_by("copy", Some(&inherited)).is_none());
    let missed = chat.missed_by("x", Some(&inherited)).unwrap();
    assert!(missed.inherited);
}

#[test]
fn a_fork_inherits_up_to_its_turn() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "c");
    let first = chat.turn("one", "first");
    let last = chat.turn("two", "second");
    let inherit =
        |turn, same_dir| Inherited::new(Vec::new(), chat.0.clone(), turn, CLAUDE, same_dir);
    assert_eq!(inherit(last, true).native.as_deref(), Some("c"));
    assert_eq!(inherit(last, false).native, None, "another folder");
    let ended = protocol::BackgroundEnded {
        label: "Run the tests".into(),
        tool: protocol::ToolKind::Shell,
        exit_code: None,
        duration_ms: None,
    };
    let mut later = Chat(chat.0.clone());
    later.item(TurnId::generate(), ItemKind::BackgroundEnded(ended));
    let inherited = Inherited::new(Vec::new(), later.0, last, CLAUDE, true);
    assert_eq!(inherited.native.as_deref(), Some("c"), "nobody said more");
    let earlier = inherit(first, true);
    assert_eq!(earlier.native, None, "the conversation went on");
    assert_eq!(earlier.agent.harness, CLAUDE);

    let mut fork = Chat::new();
    let missed = fork.missed_by("x", Some(&earlier)).unwrap();
    assert!(missed.inherited);
    let text = text(&missed);
    assert!(text.starts_with("<earlier_conversation>\nThis thread continues another one"));
    assert!(text.contains("User: one") && !text.contains("User: two"));

    // Once it has answered, only what comes after counts.
    fork.session(CODEX, "x");
    fork.turn("three", "third");
    assert!(fork.missed_by("x", Some(&earlier)).is_none());
    let missed = fork.missed_by("c2", Some(&earlier)).unwrap();
    assert!(!missed.inherited);
    assert_eq!(missed.from.harness, CODEX);
    assert_eq!(missed.parts.len(), 2);
}

#[test]
fn a_conversation_that_missed_the_last_message_cant_be_copied() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "c");
    chat.turn("one", "first");
    chat.session(CODEX, "x");
    let turn = TurnId::generate();
    chat.item(turn, user("two"));
    let inherited = Inherited::new(Vec::new(), chat.0.clone(), turn, CODEX, true);
    assert_eq!(inherited.agent.harness, CLAUDE);
    assert_eq!(inherited.native, None);
}

#[test]
fn work_is_told_by_what_it_did() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "c");
    let turn = TurnId::generate();
    let file = Attachment {
        kind: AttachmentKind::File,
        name: "log.txt".into(),
        path: "/kept/log.txt".into(),
        media_type: "text/plain".into(),
        size: 3,
    };
    let content = vec![
        ContentBlock::Text {
            text: "look at ".into(),
        },
        ContentBlock::FileRef {
            path: "src/a.rs".into(),
            lines: None,
        },
        ContentBlock::Attachment(file),
    ];
    chat.item(turn, ItemKind::UserMessage { content });
    let reasoning = ItemKind::Reasoning {
        text: "secret thoughts".into(),
    };
    chat.item(turn, reasoning);
    chat.item(turn, call(ToolKind::Read, "Read", "src/a.rs", "file body"));
    chat.item(turn, call(ToolKind::Edit, "Edit", "src/a.rs", "ok"));
    let output = format!("{}\nerror: it broke", "x".repeat(5000));
    chat.item(turn, call(ToolKind::Shell, "Bash", "cargo test", &output));
    chat.item(turn, call(ToolKind::Other, "mcp__x__y", "mcp__x__y", ""));
    let error = ItemKind::Error {
        message: "Overloaded".into(),
    };
    chat.item(turn, error);

    let text = text(&whole(chat.parts()));
    assert!(text.contains("User: look at @src/a.rs\n[attached log.txt: /kept/log.txt]"));
    assert!(text.contains("[Read src/a.rs]\n\n[Edited src/a.rs]"));
    assert!(text.contains("[Ran `cargo test`]\nxxx"));
    assert!(text.contains("error: it broke\n\n[Used mcp__x__y]\n\nError: Overloaded"));
    assert!(!text.contains("secret thoughts") && !text.contains("file body"));
    assert!(text.len() < 4000, "{}", text.len());
}

#[test]
fn the_budget_keeps_the_latest_and_points_at_the_rest() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "c");
    let turn = TurnId::generate();
    let first = chat.item(turn, user("the goal"));
    let dropped = chat.item(turn, assistant(&format!("a0 {}", "x".repeat(5000))));
    chat.item(turn, call(ToolKind::Shell, "Bash", "ls", "out"));
    for at in 1..20 {
        chat.item(turn, assistant(&format!("a{at} {}", "x".repeat(5000))));
    }
    let told = tell(&whole(chat.parts()), None, true).unwrap();
    assert!(told.text.len() < BUDGET + 2000, "{}", told.text.len());
    assert!(told.text.contains("User: the goal"));
    assert!(told.text.contains("Assistant: a19 "));
    assert!(
        told.text.contains("[Ran `ls`]"),
        "the latest tool call stays"
    );
    assert!(told.text.contains("an earlier session of yours"));
    assert!(told.omitted > 5);
    let thread_id = chat.0.thread_id;
    let hint = format!(
        "[1 entry left out; read with Kune's `read_thread`: \
         {{\"id\":\"{thread_id}\",\"from\":\"{dropped}\",\"limit\":1}}]"
    );
    assert!(told.text.contains(&hint), "{}", &told.text[..1500]);
    let order = |text: &str| told.text.find(text).unwrap();
    assert!(order("the goal") < order("[1 entry left out"));
    assert!(order("[1 entry left out") < order("a18 "));
    assert_ne!(first, dropped);

    let without = tell(&whole(chat.parts()), None, false).unwrap();
    assert!(!without.text.contains("read_thread"));
    assert!(without.text.contains("[1 entry left out]"));
}

#[test]
fn a_long_message_keeps_its_ends() {
    let mut chat = Chat::new();
    chat.session(CLAUDE, "c");
    let long = format!("start {} end", "é".repeat(20_000));
    let id = chat.item(TurnId::generate(), user(&long));
    let text = text(&whole(chat.parts()));
    assert!(text.contains("User: start é") && text.contains("é end"));
    assert!(text.contains("8010 characters left out"));
    assert!(text.contains(&format!("\"item\":\"{id}\"")));
    assert_eq!(tail("héé", 2), "éé");
    assert_eq!(tail("é", 5), "é");
    assert_eq!(head("éa", 1), "é");
}

#[test]
fn nothing_said_is_nothing_to_tell() {
    let mut chat = Chat::new();
    assert!(chat.missed_by("c", None).is_none());
    chat.session(CLAUDE, "c");
    let compaction = ItemKind::Compaction(Default::default());
    chat.item(TurnId::generate(), compaction);
    assert!(chat.missed_by("x", None).is_none());
    assert!(tell(&whole(chat.parts()), None, true).is_none());
}

#[test]
fn a_handoff_is_unused_until_an_agent_answers() {
    let mut chat = Chat::new();
    chat.session(CODEX, "x");
    let handoff = Handoff {
        from_model: None,
        to_model: None,
        reason: HandoffReason::Switched,
        from: CLAUDE,
        to: CODEX,
        native: false,
        omitted: 0,
    };
    let id = chat.item(TurnId::generate(), ItemKind::Handoff(handoff));
    let turn = TurnId::generate();
    chat.item(turn, user("hi"));
    assert_eq!(unused(&chat.0).map(|item| item.id), Some(id));
    assert!(!started(&chat.0));
    chat.item(turn, assistant("hello"));
    assert!(unused(&chat.0).is_none());
    assert!(started(&chat.0));
}
