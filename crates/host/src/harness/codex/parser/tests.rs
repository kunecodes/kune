use protocol::{
    Attachment, AttachmentKind, GoalVerdict, HostPath, Seq, ThreadId, ThreadState, ToolCall,
    ToolKind,
};

use super::*;
use crate::harness::GeneratedImage;

// What `codex app-server` printed, and what was written to its stdin.
struct Fixture {
    stdout: &'static str,
    stdin: &'static str,
}

macro_rules! fixture {
    ($name:literal) => {
        Fixture {
            stdout: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/codex/",
                $name,
                ".jsonl"
            )),
            stdin: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/codex/",
                $name,
                ".stdin.jsonl"
            )),
        }
    };
}

const PLAIN: Fixture = fixture!("plain");
const RESUME: Fixture = fixture!("resume");
const REASONING: Fixture = fixture!("reasoning");
const TOOL: Fixture = fixture!("tool_call");
const APPROVAL: Fixture = fixture!("approval");
const INTERRUPT: Fixture = fixture!("interrupt");
const INTERRUPT_APPROVAL: Fixture = fixture!("interrupt_approval");
const ERROR: Fixture = fixture!("error");
const IMAGE: Fixture = fixture!("image");
const IMAGE_GENERATION: Fixture = fixture!("image_generation");
const COMPACT: Fixture = fixture!("compact");
const QUESTION: Fixture = fixture!("question");
const REVIEW: Fixture = fixture!("review");
const SUBAGENT: Fixture = fixture!("subagent");
const BACKGROUND: Fixture = fixture!("background");
const GOAL: Fixture = fixture!("goal");

// The recordings ran here.
const CWD: &str = "C:\\repo";

struct Replay {
    outputs: Vec<HarnessOutput>,
    // Everything Kune wrote.
    written: Vec<Value>,
    state: ThreadState,
    // Every delta landed on an in-progress item.
    deltas_applied: bool,
}

impl Replay {
    fn events(&self) -> impl Iterator<Item = &ThreadEvent> {
        self.outputs.iter().filter_map(|o| match o {
            HarnessOutput::Event(event) => Some(event),
            _ => None,
        })
    }

    fn texts(&self) -> Vec<&str> {
        (self.state.items.iter())
            .filter_map(|i| match &i.kind {
                ItemKind::AssistantMessage { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn usages(&self) -> Vec<Usage> {
        self.events()
            .filter_map(|e| match e {
                ThreadEvent::TurnCompleted { usage, .. } => Some(*usage),
                _ => None,
            })
            .collect()
    }
}

fn json(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn requests(lines: &[Value]) -> impl Iterator<Item = &Value> {
    (lines.iter()).filter(|line| line.get("id").is_some() && line.get("method").is_some())
}

// The message a recorded `turn/start` sent, as Kune would have it.
fn content(input: &Value) -> Vec<ContentBlock> {
    (input.as_array().unwrap().iter())
        .filter_map(|part| match part["type"].as_str()? {
            "text" => Some(ContentBlock::Text {
                text: part["text"].as_str()?.to_owned(),
            }),
            "localImage" => {
                let path = part["path"].as_str()?;
                Some(ContentBlock::Attachment(Attachment {
                    kind: AttachmentKind::Image,
                    name: path.rsplit(['/', '\\']).next()?.to_owned(),
                    path: HostPath::from(path),
                    media_type: "image/png".into(),
                    size: 0,
                }))
            }
            _ => None,
        })
        .collect()
}

// How the recording answered Codex's request `id`, as the user's decision.
fn recorded_decision(recorded: &[Value], id: &Value) -> Option<ApprovalDecision> {
    let answer =
        (recorded.iter()).find(|line| line.get("method").is_none() && line["id"] == *id)?;
    Some(match answer["result"]["decision"].as_str()? {
        "accept" => ApprovalDecision::Allow,
        "acceptForSession" => ApprovalDecision::AllowForSession,
        _ => ApprovalDecision::Deny,
    })
}

// Feeds the recorded stdout through a parser. Before each reply to a request Kune hasn't
// made, it plays the user's part the recording did (a message, `/compact`, a goal, an interrupt);
// requests that aren't Kune's are left out. An approval Kune asks for is answered as the
// recording did; a question with the text the recording steered into the turn. Every request
// Kune makes must be the recording's with that ID: the same method, thread, turn and folder;
// every answer the recording gave too, Kune's the same.
fn replay(fixture: &Fixture) -> Replay {
    let recorded: Vec<Value> = fixture.stdin.lines().map(json).collect();
    let resume = (requests(&recorded))
        .find(|r| r["method"] == "thread/resume")
        .map(|r| r["params"]["threadId"].as_str().unwrap().to_owned());
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig::default(),
        resume,
    );
    let mut outputs = Vec::new();
    let mut written: Vec<Value> = Vec::new();
    let mut take = |actions: Actions, outputs: &mut Vec<HarnessOutput>| {
        assert_eq!(actions.crash, None);
        written.extend(actions.stdin.iter().map(|line| json(line)));
        outputs.extend(actions.outputs);
    };
    take(parser.handshake(), &mut outputs);
    for line in fixture.stdout.lines() {
        let value = json(line);
        if value.get("method").is_none()
            && let Some(id) = value["id"].as_i64()
            && !parser.requests.contains_key(&id)
            && let Some(request) = requests(&recorded).find(|r| r["id"] == id)
        {
            match request["method"].as_str().unwrap() {
                "turn/start" => {
                    let content = content(&request["params"]["input"]);
                    take(parser.send(ItemId::generate(), content, None), &mut outputs);
                }
                "thread/compact/start" => {
                    let content = vec![ContentBlock::Text {
                        text: "/compact".into(),
                    }];
                    take(parser.send(ItemId::generate(), content, None), &mut outputs);
                }
                "review/start" => {
                    let content = vec![ContentBlock::Text {
                        text: "/review".into(),
                    }];
                    take(parser.send(ItemId::generate(), content, None), &mut outputs);
                }
                "thread/settings/update" => {
                    let objective = (requests(&recorded))
                        .find(|r| r["method"] == "thread/goal/set" && r["id"].as_i64() > Some(id))
                        .and_then(|r| r["params"]["objective"].as_str())
                        .expect("the settings are a goal's");
                    let content = said(&format!("/goal {objective}"));
                    take(parser.send(ItemId::generate(), content, None), &mut outputs);
                }
                "thread/goal/clear" => take(parser.clear_goal(), &mut outputs),
                "turn/interrupt" => take(parser.interrupt(), &mut outputs),
                _ => {}
            }
        }
        let from = outputs.len();
        take(parser.line(line), &mut outputs);
        let asked = outputs[from..].iter().find_map(|output| match output {
            HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval)) => Some(approval),
            _ => None,
        });
        match asked {
            Some(approval) if !approval.questions.is_empty() => {
                let steered = (requests(&recorded))
                    .find(|r| r["method"] == "turn/steer")
                    .and_then(|r| r["params"]["input"][0]["text"].as_str())
                    .expect("the recording answers the question");
                let answers = vec![vec![steered.to_owned()]];
                let id = approval.id;
                take(
                    parser.resolve(id, ApprovalDecision::Allow, answers),
                    &mut outputs,
                );
            }
            Some(approval) => {
                if let Some(decision) = recorded_decision(&recorded, &value["id"]) {
                    let id = approval.id;
                    take(parser.resolve(id, decision, Vec::new()), &mut outputs);
                }
            }
            None => {}
        }
    }

    let answers = |lines: &[Value]| -> Vec<Value> {
        (lines.iter())
            .filter(|line| line.get("method").is_none() && line.get("id").is_some())
            .cloned()
            .collect()
    };
    let recorded_answers = answers(&recorded);
    for answer in answers(&written) {
        if let Some(expected) = recorded_answers.iter().find(|r| r["id"] == answer["id"]) {
            assert_eq!(answer, *expected);
        }
    }
    for request in requests(&written) {
        let expected = (requests(&recorded))
            .find(|r| r["id"] == request["id"])
            .unwrap_or_else(|| panic!("not in the recording: {request}"));
        assert_eq!(request["method"], expected["method"], "{request}");
        for key in [
            "threadId",
            "turnId",
            "expectedTurnId",
            "cwd",
            "objective",
            "status",
        ] {
            assert_eq!(request["params"][key], expected["params"][key], "{request}");
        }
        if let Some(text) = expected["params"]["input"][0]["text"].as_str() {
            let sent = request["params"]["input"][0]["text"].as_str().unwrap();
            assert!(sent.starts_with(text), "{sent:?} isn't {text:?}");
        }
    }
    apply(outputs, written)
}

fn apply(outputs: Vec<HarnessOutput>, written: Vec<Value>) -> Replay {
    let mut state = ThreadState::new(ThreadId::generate());
    let mut seq = Seq::ZERO;
    let mut deltas_applied = true;
    for output in &outputs {
        match output {
            HarnessOutput::Event(event) => {
                seq = seq.next();
                state.apply(seq, event).unwrap();
            }
            HarnessOutput::Delta(delta) => deltas_applied &= state.apply_delta(delta),
            HarnessOutput::GeneratedImage { item, .. } => {
                seq = seq.next();
                (state.apply(seq, &ThreadEvent::ItemCompleted(item.clone()))).unwrap();
            }
            _ => {}
        }
    }
    Replay {
        outputs,
        written,
        state,
        deltas_applied,
    }
}

// The outputs as short labels, with each run of deltas folded into one `delta`.
fn labels(outputs: &[HarnessOutput]) -> Vec<String> {
    fn kind(item: &Item) -> &'static str {
        match &item.kind {
            ItemKind::UserMessage { .. } => "user",
            ItemKind::AssistantMessage { .. } => "assistant",
            ItemKind::Reasoning { .. } => "reasoning",
            ItemKind::ToolCall(_) => "tool",
            ItemKind::Error { .. } => "error",
            ItemKind::Compaction(_) => "compaction",
            ItemKind::BackgroundEnded(_) => "background",
            ItemKind::GoalChecked(_) => "goal",
            ItemKind::Handoff(_) | ItemKind::Unknown => "unknown",
        }
    }
    let mut labels: Vec<String> = Vec::new();
    for output in outputs {
        let label = match output {
            HarnessOutput::Delta(_) if labels.last().is_some_and(|l| l == "delta") => continue,
            HarnessOutput::Delta(_) => "delta".into(),
            HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            } => format!(
                "session_info{}{}",
                if harness_session_id.is_some() {
                    " id"
                } else {
                    ""
                },
                if model.is_some() { " model" } else { "" }
            ),
            HarnessOutput::Lost => "lost".into(),
            HarnessOutput::Exited(reason) => format!("exited {reason:?}"),
            HarnessOutput::GeneratedImage { .. } => "image".into(),
            HarnessOutput::Event(event) => match event {
                ThreadEvent::TurnStarted { .. } => "turn_started".into(),
                ThreadEvent::TurnCompleted { outcome, .. } => {
                    format!("turn_completed {outcome:?}")
                }
                ThreadEvent::ItemStarted(item) => format!("started {}", kind(item)),
                ThreadEvent::ItemCompleted(item) if item.status == ItemStatus::Completed => {
                    format!("completed {}", kind(item))
                }
                ThreadEvent::ItemCompleted(item) => {
                    format!("completed {} {:?}", kind(item), item.status)
                }
                // Checked in `context_follows_token_usage`.
                ThreadEvent::ContextUpdated { .. } => continue,
                ThreadEvent::ApprovalRequested(_) => "approval".into(),
                ThreadEvent::ApprovalResolved { decision, .. } => format!("resolved {decision:?}"),
                ThreadEvent::SubagentUpdated(subagent) => {
                    format!("subagent {:?}", subagent.status)
                }
                ThreadEvent::SubagentItem { item, .. } => {
                    format!("subagent {} {:?}", kind(item), item.status)
                }
                ThreadEvent::BackgroundStarted(task) => {
                    format!("background started {}", task.label)
                }
                ThreadEvent::BackgroundFinished { .. } => "background finished".into(),
                other => format!("{other:?}"),
            },
        };
        labels.push(label);
    }
    labels
}

#[test]
fn a_subagents_thread_is_its_own_timeline() {
    let replay = assert_events(
        &SUBAGENT,
        &[
            "session_info id model",
            "turn_started",
            "completed user",
            "started assistant",
            "delta",
            "completed assistant",
            "started tool",
            "subagent InProgress",
            "completed tool",
            "started tool",
            "subagent tool InProgress",
            "delta",
            "subagent tool Completed",
            "subagent assistant InProgress",
            "delta",
            "subagent assistant Completed",
            "subagent Completed",
            "completed tool",
            "started assistant",
            "delta",
            "completed assistant",
            "turn_completed Completed",
        ],
    );
    let calls = tool_calls(&replay);
    assert_eq!(calls[0].0.title, "Read magic word");
    assert_eq!(calls[0].0.tool, ToolKind::Task);
    let [subagent] = &replay.state.subagents[..] else {
        panic!("{:?}", replay.state.subagents);
    };
    assert_eq!(subagent.items.len(), 2);
    assert!(matches!(&subagent.items[1].kind,
        ItemKind::AssistantMessage { text } if text == "heron"));
}

fn spawning() -> Parser {
    let mut parser = running(RunConfig::default());
    let spawn = json!({
        "type": "collabAgentToolCall",
        "id": "c1",
        "tool": "spawnAgent",
        "prompt": "Find the bug",
        "status": "completed",
        "receiverThreadIds": ["t2"],
    });
    let params = json!({ "threadId": "t1", "item": spawn });
    let spawned = parser.line(&line(json!({ "method": "item/started", "params": params })));
    assert_eq!(
        labels(&spawned.outputs),
        [
            "started tool",
            "subagent InProgress",
            "subagent user Completed"
        ]
    );
    let command = json!({
        "type": "commandExecution",
        "id": "e2",
        "command": "bash -lc 'git push'",
        "status": "inProgress",
        "commandActions": [],
    });
    let params = json!({ "threadId": "t2", "item": command });
    parser.line(&line(json!({ "method": "item/started", "params": params })));
    parser
}

#[test]
fn a_subagents_approval_names_its_call_and_outlasts_the_turn() {
    let mut parser = spawning();
    let params = json!({ "threadId": "t2", "itemId": "e2", "command": "git push" });
    let asked = parser.line(&line(
        json!({ "id": 90, "method": COMMAND_APPROVAL, "params": params }),
    ));
    let approval = match &asked.outputs[..] {
        [HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))] => approval.clone(),
        other => panic!("{other:?}"),
    };
    assert!(approval.item_id.is_some());
    assert!(!labels(&end_turn(&mut parser).outputs).contains(&"resolved Deny".to_owned()));
    let answered = parser.resolve(approval.id, ApprovalDecision::Allow, Vec::new());
    assert_eq!(sent(&answered)[0]["id"], 90);
}

#[test]
fn a_subagent_sent_more_work_starts_again_and_a_closed_one_is_interrupted() {
    let mut parser = spawning();
    let mut notify = |method: &str, params: Value| {
        let actions = parser.line(&line(json!({ "method": method, "params": params })));
        assert!(actions.stdin.is_empty());
        labels(&actions.outputs)
    };
    let turn = |id: &str, status: &str| json!({ "threadId": "t2", "turn": { "id": id, "status": status } });
    assert!(notify("turn/started", turn("v1", "inProgress")).is_empty());
    assert_eq!(
        notify("turn/completed", turn("v1", "completed")),
        ["subagent tool Failed", "subagent Completed"]
    );
    assert_eq!(
        notify("turn/started", turn("v2", "inProgress")),
        ["subagent InProgress"]
    );
    assert_eq!(
        notify("thread/closed", json!({ "threadId": "t2" })),
        ["subagent Interrupted"]
    );
    assert!(
        notify(
            "turn/started",
            json!({ "threadId": "t9", "turn": { "id": "x" } })
        )
        .is_empty()
    );
}

fn assert_events(fixture: &Fixture, expected: &[&str]) -> Replay {
    let replay = replay(fixture);
    assert_eq!(labels(&replay.outputs), expected);
    assert!(replay.deltas_applied);
    replay
}

const ANSWER: &[&str] = &[
    "turn_started",
    "completed user",
    "started assistant",
    "delta",
    "completed assistant",
    "turn_completed Completed",
];

fn with(first: &[&str], rest: &[&[&str]]) -> Vec<String> {
    let mut all: Vec<String> = first.iter().map(|s| s.to_string()).collect();
    for part in rest {
        all.extend(part.iter().map(|s| s.to_string()));
    }
    all
}

#[test]
fn plain_answers() {
    let expected = with(&["session_info id model"], &[ANSWER, ANSWER]);
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    let replay = assert_events(&PLAIN, &expected);
    assert_eq!(replay.texts(), ["hello", "bye"]);
    assert_eq!(replay.state.active_turn, None);

    let methods: Vec<&str> = (replay.written.iter())
        .filter_map(|line| line["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "thread/start",
            "turn/start",
            "turn/start"
        ]
    );
    let start = &replay.written[2]["params"];
    assert_eq!(start["approvalPolicy"], SUPERVISED_POLICY);
    assert_eq!(start.get("sandbox"), None, "the user's own");
    assert_eq!(start.get("config"), None);
    let turn = &replay.written[3]["params"];
    assert_eq!(turn["approvalPolicy"], SUPERVISED_POLICY);
    assert_eq!(turn["sandboxPolicy"]["type"], "workspaceWrite");
    assert_eq!(replay.written[0]["params"]["clientInfo"]["name"], "kune");
}

#[test]
fn the_thread_gets_kunes_mcp_server() {
    let endpoint = mcp::Endpoint {
        url: "http://127.0.0.1:1234/mcp".into(),
        token: "t".into(),
    };
    for resume in [None, Some("thread-1".to_owned())] {
        let mut parser = Parser::new(
            SessionId::generate(),
            PathBuf::from(CWD),
            RunConfig::default(),
            resume,
        )
        .with_mcp(Some(endpoint.clone()));
        parser.handshake();
        let actions = opened(&mut parser);
        let open = json(actions.stdin.last().unwrap());
        assert_eq!(
            open["params"]["config"],
            json!({
                "mcp_servers.kune.url": "http://127.0.0.1:1234/mcp",
                "mcp_servers.kune.http_headers": { "Authorization": "Bearer t" },
                "mcp_servers.kune.default_tools_approval_mode": "approve",
                "mcp_servers.kune.tool_timeout_sec": 86_400,
            }),
            "{}",
            open["method"]
        );
    }
}

#[test]
fn each_turn_counts_its_own_tokens() {
    let usages = replay(&PLAIN).usages();
    assert_eq!(
        usages,
        [
            Usage {
                input_tokens: 14_367,
                output_tokens: 5,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_usd: None,
            },
            Usage {
                input_tokens: 14_384 - 14_364,
                output_tokens: 5,
                cache_read_tokens: 14_364,
                cache_write_tokens: 0,
                cost_usd: None,
            },
        ]
    );
}

#[test]
fn a_resumed_thread_keeps_its_id_and_counts_from_where_it_was() {
    let expected = with(&["session_info model"], &[ANSWER]);
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    let replay = assert_events(&RESUME, &expected);
    assert_eq!(replay.texts(), ["hello"]);
    let resume = &replay.written[3];
    assert_eq!(resume["method"], "thread/resume");
    assert_eq!(resume["params"]["excludeTurns"], true);
    let usage = replay.usages()[0];
    assert!(usage.input_tokens + usage.cache_read_tokens < 20_000);
}

#[test]
fn context_follows_token_usage() {
    let replay = replay(&PLAIN);
    let reported: Vec<(u64, Option<u64>)> = replay
        .events()
        .filter_map(|e| match e {
            ThreadEvent::ContextUpdated { context, .. } => {
                Some((context.used_tokens, context.window_tokens))
            }
            _ => None,
        })
        .collect();
    assert_eq!(reported, [(14_372, Some(258_400)), (14_389, Some(258_400))]);
}

fn tool_calls(replay: &Replay) -> Vec<(&ToolCall, ItemStatus)> {
    (replay.state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::ToolCall(call) => Some((call, item.status)),
            _ => None,
        })
        .collect()
}

#[test]
fn commands_are_tool_calls_with_their_output() {
    let replay = assert_events(
        &TOOL,
        &[
            "session_info id model",
            "turn_started",
            "completed user",
            "started assistant",
            "delta",
            "completed assistant",
            "started tool",
            "delta",
            "completed tool Failed",
            "started tool",
            "delta",
            "completed tool Failed",
            "started tool",
            "completed tool",
            "started assistant",
            "delta",
            "completed assistant",
            "turn_completed Completed",
        ],
    );
    assert_eq!(replay.texts().len(), 2);
    let calls: Vec<(&str, ToolKind, ItemStatus)> = (tool_calls(&replay).into_iter())
        .map(|(call, status)| (call.title.as_str(), call.tool, status))
        .collect();
    assert_eq!(
        calls,
        [
            ("git status --short", ToolKind::Shell, ItemStatus::Failed),
            (
                "cat does-not-exist.txt",
                ToolKind::Shell,
                ItemStatus::Failed
            ),
            (
                "Set-Content -LiteralPath notes.txt -Value 'hi'",
                ToolKind::Shell,
                ItemStatus::Completed
            ),
        ]
    );
    let (failed, _) = tool_calls(&replay)[1];
    let output = failed.output.as_deref().unwrap();
    assert!(
        output.starts_with("Exit code 1\ncat : Cannot find path"),
        "{output}"
    );
}

#[test]
fn reads_and_file_changes_are_their_own_calls() {
    let replay = replay(&APPROVAL);
    assert!(replay.deltas_applied);
    let calls: Vec<(&str, ToolKind, ItemStatus)> = (tool_calls(&replay).into_iter())
        .map(|(call, status)| (call.title.as_str(), call.tool, status))
        .collect();
    use ItemStatus::{Completed, Failed};
    use ToolKind::{Read, Shell, Write};
    assert_eq!(
        calls,
        [
            ("git log --oneline -1", Shell, Failed),
            (
                "git -c safe.directory=C:/repo log --oneline -1",
                Shell,
                Failed
            ),
            ("git branch --show-current", Shell, Failed),
            ("C:\\repo\\a.txt", Write, Completed),
            ("git status --short", Shell, Failed),
            ("C:\\repo\\a.txt", Read, Completed),
            ("C:\\repo\\b.txt", Write, Completed),
            ("C:\\repo\\b.txt", Read, Completed),
            ("git status --short", Shell, Failed),
        ]
    );
    let (declined, _) = tool_calls(&replay)[1];
    assert_eq!(declined.output.as_deref(), Some("The user denied this."));
    let (write, _) = tool_calls(&replay)[3];
    assert_eq!(write.input["content"], "a\n");
    let (read, _) = tool_calls(&replay)[5];
    assert_eq!(read.output.as_deref(), Some("a\r\n"));
}

#[test]
fn a_model_without_reasoning_answers_plainly() {
    let expected = with(&["session_info id model"], &[ANSWER]);
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    let replay = assert_events(&REASONING, &expected);
    assert_eq!(replay.texts(), ["No. 391 = 17 × 23."]);
}

#[test]
fn an_interrupt_cuts_the_answer_short() {
    let replay = assert_events(
        &INTERRUPT,
        &[
            "session_info id model",
            "turn_started",
            "completed user",
            "started assistant",
            "delta",
            "completed assistant Interrupted",
            "turn_completed Interrupted",
        ],
    );
    let interrupt = (replay.written.iter())
        .find(|line| line["method"] == "turn/interrupt")
        .unwrap();
    assert_eq!(interrupt["id"], 3);
}

#[test]
fn an_interrupt_withdraws_the_approval_asked() {
    // The replay interrupts as the reply to `turn/interrupt` comes: after Codex declined.
    let replay = assert_events(
        &INTERRUPT_APPROVAL,
        &[
            "session_info id model",
            "turn_started",
            "completed user",
            "started assistant",
            "delta",
            "completed assistant",
            "started tool",
            "approval",
            "completed tool Failed",
            "resolved Deny",
            "turn_completed Interrupted",
        ],
    );
    let cancelled = (replay.written.iter())
        .find(|line| line.get("result").is_some())
        .unwrap();
    assert_eq!(
        *cancelled,
        json!({ "id": 0, "result": { "decision": "cancel" } })
    );
    assert!(replay.state.pending_approvals.is_empty());
}

#[test]
fn a_failed_turn_shows_its_error() {
    let replay = assert_events(
        &ERROR,
        &[
            "session_info id model",
            "turn_started",
            "completed user",
            "completed error",
            "turn_completed Failed",
        ],
    );
    assert!(replay.state.items.iter().any(|item| matches!(
        &item.kind,
        ItemKind::Error { message } if message.contains("'no-such-model-kune' model is not supported")
    )));
}

#[test]
fn an_image_goes_as_a_local_image() {
    let replay = replay(&IMAGE);
    assert_eq!(replay.texts(), ["Red."]);
    let start = (replay.written.iter())
        .find(|line| line["method"] == "turn/start")
        .unwrap();
    assert_eq!(
        start["params"]["input"][1],
        json!({ "type": "localImage", "path": "C:\\repo\\red.png" })
    );
}

#[test]
fn a_generated_image_goes_to_the_host_with_its_call() {
    let replay = replay(&IMAGE_GENERATION);
    let images: Vec<_> = (replay.outputs.iter())
        .filter_map(|output| match output {
            HarnessOutput::GeneratedImage { item, image } => Some((item, image)),
            _ => None,
        })
        .collect();
    let [(item, GeneratedImage::Base64(data))] = images[..] else {
        panic!("unexpected {images:?}");
    };
    assert!(data.starts_with("iVBOR"));
    assert_eq!(item.status, ItemStatus::Completed);
    let started = (replay.events()).any(|event| {
        matches!(event, ThreadEvent::ItemStarted(started)
            if started.id == item.id && started.status == ItemStatus::InProgress)
    });
    assert!(started, "the same item as while it was generating");
    let completed = (replay.events())
        .any(|event| matches!(event, ThreadEvent::ItemCompleted(done) if done.id == item.id));
    assert!(!completed, "the host completes it");
}

#[test]
fn compact_is_a_turn_of_its_own_with_the_context_before_and_after() {
    let expected = with(
        &["session_info id model"],
        &[
            ANSWER,
            &[
                "turn_started",
                "completed user",
                "started compaction",
                "completed compaction",
                "turn_completed Completed",
            ],
        ],
    );
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    let replay = assert_events(&COMPACT, &expected);
    let compaction = (replay.state.items.iter())
        .find_map(|item| match &item.kind {
            ItemKind::Compaction(compaction) => Some(compaction.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        compaction,
        Compaction {
            trigger: Some(CompactionTrigger::Manual),
            tokens_before: Some(14005),
            tokens_after: Some(17044),
        }
    );
    assert_eq!(replay.state.context.unwrap().used_tokens, 17044);
}

#[test]
fn a_review_is_a_turn_answered_with_the_review() {
    let replay = replay(&REVIEW);
    let review = &replay.texts()[1];
    assert_eq!(replay.texts().len(), 2);
    assert!(review.contains("[P1] Divide the sum by the number of values"));
    // The reviewer's own message, started empty and never ended, leaves nothing.
    assert!(!(replay.state.items.iter()).any(|item| matches!(
        &item.kind,
        ItemKind::AssistantMessage { text } if text.is_empty()
    )));
    let user: Vec<&Vec<ContentBlock>> = (replay.state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::UserMessage { content } => Some(content),
            _ => None,
        })
        .collect();
    assert_eq!(user.len(), 2);
    assert!((replay.state.items.iter()).any(|item| matches!(item.kind, ItemKind::ToolCall(_))));
    let review_start = (replay.written.iter())
        .find(|line| line["method"] == "review/start")
        .unwrap();
    assert_eq!(
        review_start["params"]["target"],
        json!({ "type": "uncommittedChanges" })
    );
    assert_eq!(replay.usages().len(), 2);
}

#[test]
fn review_and_init_are_sent_as_codex_runs_them() {
    let text = |text: &str| vec![ContentBlock::Text { text: text.into() }];
    let mut parser = ready();
    let written = parser
        .send(ItemId::generate(), text("/review the auth code"), None)
        .stdin;
    let review = json(&written[0]);
    assert_eq!(review["method"], "review/start");
    assert_eq!(
        review["params"]["target"],
        json!({ "type": "custom", "instructions": "the auth code" })
    );

    let mut parser = ready();
    let actions = parser.send(ItemId::generate(), text("/init"), None);
    let start = json(&actions.stdin[0]);
    assert_eq!(start["method"], "turn/start");
    let sent = start["params"]["input"][0]["text"].as_str().unwrap();
    assert!(sent.starts_with("Create an AGENTS.md file"), "{sent}");
    assert!(actions.outputs.iter().any(|output| matches!(
        output,
        HarnessOutput::Event(ThreadEvent::ItemCompleted(Item { kind: ItemKind::UserMessage { content }, .. }))
            if *content == text("/init")
    )));
}

#[test]
fn a_message_opens_with_its_first_text() {
    let mut parser = ready();
    let notify = |method: &str, params: Value| line(json!({ "method": method, "params": params }));
    let item = |text: &str| json!({ "type": "agentMessage", "id": "m1", "text": text });
    let mut outputs = parser
        .line(&notify(
            "item/started",
            json!({ "threadId": "t1", "item": item("") }),
        ))
        .outputs;
    assert!(outputs.is_empty());
    let delta = json!({ "threadId": "t1", "itemId": "m1", "delta": "hi" });
    outputs.extend(
        parser
            .line(&notify("item/agentMessage/delta", delta))
            .outputs,
    );
    let done = json!({ "threadId": "t1", "item": item("hi") });
    outputs.extend(parser.line(&notify("item/completed", done)).outputs);
    assert_eq!(
        labels(&outputs),
        [
            "turn_started",
            "started assistant",
            "delta",
            "completed assistant"
        ]
    );
}

#[test]
fn a_compaction_codex_starts_is_auto_and_measured_by_the_next_usage() {
    let mut parser = ready();
    let usage = |total: u64| {
        line(
            json!({ "method": "thread/tokenUsage/updated", "params": { "threadId": "t1",
            "tokenUsage": { "last": { "totalTokens": total }, "modelContextWindow": 1000 } } }),
        )
    };
    let item = json!({ "type": "contextCompaction", "id": "c1" });
    let mut outputs = parser.line(&usage(900)).outputs;
    for method in ["item/started", "item/completed"] {
        let notification =
            json!({ "method": method, "params": { "threadId": "t1", "item": item } });
        outputs.extend(parser.line(&line(notification)).outputs);
    }
    outputs.extend(parser.line(&usage(120)).outputs);
    let compactions: Vec<Compaction> = (outputs.iter())
        .filter_map(|output| match output {
            HarnessOutput::Event(ThreadEvent::ItemCompleted(item)) => match &item.kind {
                ItemKind::Compaction(compaction) => Some(compaction.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let auto = |tokens_after| Compaction {
        trigger: Some(CompactionTrigger::Auto),
        tokens_before: Some(900),
        tokens_after,
    };
    assert_eq!(compactions, [auto(None), auto(Some(120))]);
}

#[test]
fn a_question_is_asked_on_the_card_and_answered_into_the_turn() {
    let replay = assert_events(
        &QUESTION,
        &[
            "session_info id model",
            "turn_started",
            "completed user",
            "completed tool",
            "approval",
            "completed tool",
            "resolved Allow",
            "started assistant",
            "delta",
            "completed assistant",
            "turn_completed Completed",
        ],
    );
    assert_eq!(replay.texts(), ["Blue."]);
    let approval = replay.events().find_map(|event| match event {
        ThreadEvent::ApprovalRequested(approval) => Some(approval),
        _ => None,
    });
    let question = &approval.unwrap().questions[0];
    assert_eq!(question.question, "Which color do you prefer?");
    let labels: Vec<&str> = question.options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["Red", "Blue"]);
    let call = (replay.state.items.iter()).find_map(|item| match &item.kind {
        ItemKind::ToolCall(call) => Some(call),
        _ => None,
    });
    let call = call.unwrap();
    assert_eq!(call.tool, ToolKind::Question);
    assert_eq!(call.title, "Which color do you prefer?");
    assert_eq!(
        call.input["answers"],
        json!({ "Which color do you prefer?": "Blue" })
    );
    let steer = (replay.written.iter()).find(|line| line["method"] == "turn/steer");
    assert_eq!(steer.unwrap()["params"]["input"][0]["text"], "Blue");
}

// Two questions on a running turn `u1`, the second answered in the user's own words.
fn ask_questions(parser: &mut Parser) -> ApprovalId {
    let item = json!({
        "type": "agentMessage",
        "id": "q1",
        "text": "Which color?\n- Red\n- Blue\n\nProject name?",
        "phase": "final_answer",
        "delivery": "async",
        "questions": [
            { "title": "Which color?", "options": ["Red", "Blue"] },
            { "title": "Project name?", "options": null },
        ],
    });
    let started = parser.line(&line(
        json!({"method": "item/started", "params": {"threadId": "t1", "item": item}}),
    ));
    assert!(started.outputs.is_empty());
    let completed = parser.line(&line(
        json!({"method": "item/completed", "params": {"threadId": "t1", "item": item}}),
    ));
    assert_eq!(labels(&completed.outputs), ["completed tool", "approval"]);
    let Some(HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))) =
        completed.outputs.last()
    else {
        panic!("not asked");
    };
    approval.id
}

fn end_turn(parser: &mut Parser) -> Actions {
    parser.line(&line(json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "u1", "status": "completed"}}})))
}

fn answers(color: &str, name: &str) -> Vec<Vec<String>> {
    vec![vec![color.to_owned()], vec![name.to_owned()]]
}

#[test]
fn a_question_outlasts_its_turn_and_its_answers_start_the_next() {
    let mut parser = running(RunConfig::default());
    let id = ask_questions(&mut parser);
    let ended = end_turn(&mut parser);
    assert!(
        !labels(&ended.outputs)
            .iter()
            .any(|l| l.starts_with("resolved"))
    );

    let answered = parser.resolve(id, ApprovalDecision::Allow, answers("Blue", " Kune "));
    assert_eq!(
        labels(&answered.outputs),
        ["completed tool", "turn_started", "resolved Allow"]
    );
    let Some(HarnessOutput::Event(ThreadEvent::ItemCompleted(item))) = answered.outputs.first()
    else {
        panic!("no answers on the call");
    };
    let ItemKind::ToolCall(call) = &item.kind else {
        panic!("not a call");
    };
    assert_eq!(
        call.input["answers"],
        json!({ "Which color?": "Blue", "Project name?": "Kune" })
    );
    let start = &sent(&answered)[0];
    assert_eq!(start["method"], "turn/start");
    assert_eq!(
        start["params"]["input"][0]["text"],
        "Which color?\nBlue\n\nProject name?\nKune"
    );
}

#[test]
fn skipping_tells_only_a_running_turn() {
    let mut parser = running(RunConfig::default());
    let id = ask_questions(&mut parser);
    let skipped = parser.resolve(id, ApprovalDecision::Deny, Vec::new());
    assert_eq!(labels(&skipped.outputs), ["resolved Deny"]);
    let steer = &sent(&skipped)[0];
    assert_eq!(steer["method"], "turn/steer");
    assert_eq!(steer["params"]["expectedTurnId"], "u1");
    assert_eq!(steer["params"]["input"][0]["text"], SKIPPED);

    let mut parser = running(RunConfig::default());
    let id = ask_questions(&mut parser);
    end_turn(&mut parser);
    let skipped = parser.resolve(id, ApprovalDecision::Allow, answers(" ", ""));
    assert_eq!(labels(&skipped.outputs), ["resolved Allow"]);
    assert!(skipped.stdin.is_empty());
}

#[test]
fn answers_the_turn_missed_start_one() {
    let mut parser = running(RunConfig::default());
    let id = ask_questions(&mut parser);
    let answered = parser.resolve(id, ApprovalDecision::Allow, answers("Red", ""));
    let steer = &sent(&answered)[0];
    assert_eq!(steer["method"], "turn/steer");
    end_turn(&mut parser);
    let refused = parser.line(&line(
        json!({"id": steer["id"], "error": {"code": -32600, "message": "no active turn"}}),
    ));
    assert_eq!(labels(&refused.outputs), ["turn_started"]);
    let start = &sent(&refused)[0];
    assert_eq!(start["method"], "turn/start");
    assert_eq!(start["params"]["input"][0]["text"], "Which color?\nRed");
}

#[test]
fn a_message_instead_of_answers_drops_the_questions() {
    let mut parser = running(RunConfig::default());
    ask_questions(&mut parser);
    end_turn(&mut parser);
    let sent = parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text {
            text: "never mind".into(),
        }],
        None,
    );
    assert_eq!(
        labels(&sent.outputs),
        ["resolved Deny", "turn_started", "completed user"]
    );
}

// Kune's own lines for a thread that's ready: the handshake and `thread/start` answered.
fn ready() -> Parser {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig::default(),
        None,
    );
    parser.handshake();
    parser.line(r#"{"id":0,"result":{}}"#);
    parser.line(r#"{"id":1,"result":{"thread":{"id":"t1"},"model":"m"}}"#);
    parser
}

// `initialize` answered, and that the thread to resume has no goal.
fn opened(parser: &mut Parser) -> Actions {
    let actions = parser.line(r#"{"id":0,"result":{}}"#);
    match json(actions.stdin.last().unwrap())["method"] == "thread/goal/get" {
        true => parser.line(r#"{"id":1,"result":{"goal":null}}"#),
        false => actions,
    }
}

fn line(value: Value) -> String {
    value.to_string()
}

#[test]
fn the_next_app_server_may_start_once_initialize_is_answered() {
    let (started, mut initialized) = tokio::sync::oneshot::channel();
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig::default(),
        None,
    )
    .on_started(started);
    let handshake = parser.handshake();
    assert_eq!(
        json(&handshake.stdin[0])["params"]["capabilities"]["optOutNotificationMethods"],
        json!(["turn/diff/updated", "item/fileChange/outputDelta"])
    );
    assert!(initialized.try_recv().is_err());
    parser.line(r#"{"id":0,"result":{}}"#);
    assert_eq!(initialized.try_recv(), Ok(()));
}

#[test]
fn a_message_waits_for_the_thread() {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig {
            model: Some("gpt-6-luna".into()),
            effort: Some(protocol::Effort::Low),
            ..RunConfig::default()
        },
        None,
    );
    parser.handshake();
    let sent = parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    assert!(sent.stdin.is_empty());
    assert_eq!(labels(&sent.outputs), ["turn_started", "completed user"]);
    let initialized = parser.line(r#"{"id":0,"result":{}}"#);
    let start = json(&initialized.stdin[1]);
    assert_eq!(start["params"]["model"], "gpt-6-luna");
    let ready = parser.line(r#"{"id":1,"result":{"thread":{"id":"t1"},"model":"gpt-6-luna"}}"#);
    let turn = json(&ready.stdin[0]);
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["threadId"], "t1");
    assert_eq!(turn["params"]["model"], "gpt-6-luna");
    assert_eq!(turn["params"]["effort"], "low");
    assert_eq!(turn["params"]["summary"], "auto");
    assert_eq!(turn["params"]["serviceTier"], Value::Null);
    assert_eq!(turn["params"]["input"][0]["text"], "hi");
}

#[test]
fn fast_mode_is_the_fast_tier() {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig {
            fast_mode: true,
            ..RunConfig::default()
        },
        Some("t1".into()),
    );
    parser.handshake();
    let resume = opened(&mut parser);
    let resume = json(resume.stdin.last().unwrap());
    assert_eq!(resume["params"]["serviceTier"], "fast");
    parser.line(r#"{"id":2,"result":{"thread":{"id":"t1"}}}"#);
    let sent = parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    let turn = json(&sent.stdin[0]);
    assert_eq!(turn["params"]["serviceTier"], "fast");
    assert_eq!(turn["params"].get("effort"), None);
}

#[test]
fn interrupting_before_the_thread_is_ready_ends_the_turn_here() {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig::default(),
        None,
    );
    parser.handshake();
    parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    let interrupted = parser.interrupt();
    assert!(interrupted.stdin.is_empty());
    assert_eq!(labels(&interrupted.outputs), ["turn_completed Interrupted"]);
    parser.line(r#"{"id":0,"result":{}}"#);
    let ready = parser.line(r#"{"id":1,"result":{"thread":{"id":"t1"}}}"#);
    assert!(ready.stdin.is_empty());
}

#[test]
fn an_interrupt_waits_for_codex_to_start_the_turn() {
    let mut parser = ready();
    parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    assert!(parser.interrupt().stdin.is_empty());
    let named = parser.line(&line(
        json!({"id": 2, "result": {"turn": {"id": "turn-1"}}}),
    ));
    assert!(named.stdin.is_empty(), "Codex would refuse it");
    let started = parser.line(&line(turn_started("turn-1")));
    let interrupt = json(&started.stdin[0]);
    assert_eq!(interrupt["method"], "turn/interrupt");
    assert_eq!(
        interrupt["params"],
        json!({"threadId": "t1", "turnId": "turn-1"})
    );
}

fn turn_started(id: &str) -> Value {
    json!({"method": "turn/started", "params": {"threadId": "t1", "turn": {"id": id}}})
}

#[test]
fn a_message_taken_back_reverts_its_turn() {
    let mut parser = ready();
    let message = ItemId::generate();
    let hi = || vec![ContentBlock::Text { text: "hi".into() }];
    parser.send(message, hi(), None);
    parser.line(&line(turn_started("turn-1")));
    parser.interrupt();
    assert!(
        parser.forget(ItemId::generate()).stdin.is_empty(),
        "its turn still runs"
    );
    parser.line(&line(
        json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "turn-1", "status": "interrupted"}}}),
    ));
    let forgotten = sent(&parser.forget(ItemId::generate()));
    assert_eq!(forgotten[0]["method"], "thread/revert");
    assert_eq!(
        forgotten[0]["params"],
        json!({"threadId": "t1", "beforeTurnId": "turn-1"})
    );
    assert!(parser.forget(ItemId::generate()).stdin.is_empty(), "once");
}

#[test]
fn a_steered_message_waits_for_codex_to_name_the_turn() {
    let mut parser = ready();
    parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    let steered = parser.steer(
        ItemId::generate(),
        vec![ContentBlock::Text {
            text: "also this".into(),
        }],
    );
    assert!(steered.stdin.is_empty());
    assert_eq!(labels(&steered.outputs), ["completed user"]);
    let started = parser.line(&line(
        json!({"id": 2, "result": {"turn": {"id": "turn-1"}}}),
    ));
    let steer = json(&started.stdin[0]);
    assert_eq!(steer["method"], "turn/steer");
    assert_eq!(steer["params"]["expectedTurnId"], "turn-1");
    assert_eq!(steer["params"]["input"][0]["text"], "also this");

    let again = parser.steer(
        ItemId::generate(),
        vec![ContentBlock::Text {
            text: "and this".into(),
        }],
    );
    assert_eq!(json(&again.stdin[0])["method"], "turn/steer");
}

#[test]
fn a_steer_the_turn_missed_starts_one() {
    let mut parser = running(RunConfig::default());
    let steered = parser.steer(
        ItemId::generate(),
        vec![ContentBlock::Text {
            text: "also this".into(),
        }],
    );
    let steer = &sent(&steered)[0];
    assert_eq!(steer["method"], "turn/steer");
    end_turn(&mut parser);
    let refused = parser.line(&line(
        json!({"id": steer["id"], "error": {"code": -32600, "message": "no active turn"}}),
    ));
    assert_eq!(labels(&refused.outputs), ["turn_started"]);
    let start = &sent(&refused)[0];
    assert_eq!(start["method"], "turn/start");
    assert_eq!(start["params"]["input"][0]["text"], "also this");

    let mut idle = ready();
    let sent = idle.steer(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
    );
    assert_eq!(labels(&sent.outputs), ["turn_started", "completed user"]);
    assert_eq!(json(&sent.stdin[0])["method"], "turn/start");
}

#[test]
fn reasoning_streams_its_summary() {
    let mut parser = ready();
    let mut outputs = parser
        .send(
            ItemId::generate(),
            vec![ContentBlock::Text { text: "hi".into() }],
            None,
        )
        .outputs;
    let lines = [
        json!({"id": 2, "result": {"turn": {"id": "u1"}}}),
        json!({"method": "turn/started", "params": {"threadId": "t1", "turn": {"id": "u1"}}}),
        json!({"method": "item/started", "params": {"threadId": "t1", "item": {"type": "reasoning", "id": "r1", "summary": [], "content": []}}}),
        json!({"method": "item/reasoning/summaryTextDelta", "params": {"threadId": "t1", "itemId": "r1", "delta": "First", "summaryIndex": 0}}),
        json!({"method": "item/reasoning/textDelta", "params": {"threadId": "t1", "itemId": "r1", "delta": "raw", "contentIndex": 0}}),
        json!({"method": "item/reasoning/summaryPartAdded", "params": {"threadId": "t1", "itemId": "r1", "summaryIndex": 1}}),
        json!({"method": "item/reasoning/summaryTextDelta", "params": {"threadId": "t1", "itemId": "r1", "delta": "second", "summaryIndex": 1}}),
        json!({"method": "item/completed", "params": {"threadId": "t1", "item": {"type": "reasoning", "id": "r1", "summary": ["First", "second"], "content": ["raw"]}}}),
        json!({"method": "item/started", "params": {"threadId": "t1", "item": {"type": "reasoning", "id": "r2", "summary": [], "content": []}}}),
        json!({"method": "item/completed", "params": {"threadId": "t1", "item": {"type": "reasoning", "id": "r2", "summary": [], "content": []}}}),
        json!({"method": "item/started", "params": {"threadId": "other", "item": {"type": "agentMessage", "id": "a1", "text": ""}}}),
        json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "u1", "status": "completed"}}}),
    ];
    for value in lines {
        outputs.extend(parser.line(&line(value)).outputs);
    }
    let replay = apply(outputs, Vec::new());
    assert!(replay.deltas_applied);
    let kinds: Vec<&ItemKind> = replay.state.items.iter().map(|i| &i.kind).collect();
    assert_eq!(
        kinds[1..],
        [&ItemKind::Reasoning {
            text: "First\n\nsecond".into()
        }]
    );
}

#[test]
fn tool_calls_stream_and_close_every_part() {
    let mut parser = ready();
    let mut outputs = parser
        .send(
            ItemId::generate(),
            vec![ContentBlock::Text { text: "hi".into() }],
            None,
        )
        .outputs;
    let exec = |status: &str| json!({"type": "commandExecution", "id": "e1", "command": "bash -lc 'make'", "commandActions": [], "status": status, "aggregatedOutput": null, "exitCode": null});
    let change = |path: &str| json!({"path": path, "kind": {"type": "add"}, "diff": "x\n"});
    let lines = [
        json!({"id": 2, "result": {"turn": {"id": "u1"}}}),
        json!({"method": "item/started", "params": {"threadId": "t1", "item": exec("inProgress")}}),
        json!({"method": "item/commandExecution/outputDelta", "params": {"threadId": "t1", "itemId": "e1", "delta": "built\n"}}),
        json!({"method": "item/completed", "params": {"threadId": "t1", "item": exec("completed")}}),
        json!({"method": "item/started", "params": {"threadId": "t1", "item": {"type": "fileChange", "id": "f1", "status": "inProgress", "changes": [change("/w/a"), change("/w/b")]}}}),
        json!({"method": "item/completed", "params": {"threadId": "t1", "item": {"type": "fileChange", "id": "f1", "status": "completed", "changes": [change("/w/a")]}}}),
        json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "u1", "status": "completed"}}}),
    ];
    for value in lines {
        outputs.extend(parser.line(&line(value)).outputs);
    }
    assert_eq!(
        labels(&outputs),
        [
            "turn_started",
            "completed user",
            "started tool",
            "delta",
            "completed tool",
            "started tool",
            "started tool",
            "completed tool",
            "completed tool",
            "turn_completed Completed",
        ]
    );
    let replay = apply(outputs, Vec::new());
    assert!(replay.deltas_applied);
    let calls = tool_calls(&replay);
    assert_eq!(calls[0].0.output.as_deref(), Some("built\n"));
    let paths: Vec<&Value> = calls[1..]
        .iter()
        .map(|(c, _)| &c.input["file_path"])
        .collect();
    assert_eq!(paths, ["/w/a", "/w/b"]);
}

#[test]
fn a_rejected_turn_fails_and_a_stale_completion_is_ignored() {
    let mut parser = ready();
    parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    let refused = parser.line(r#"{"id":2,"error":{"code":-32600,"message":"bad input"}}"#);
    assert_eq!(
        labels(&refused.outputs),
        ["completed error", "turn_completed Failed"]
    );

    parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text {
            text: "again".into(),
        }],
        None,
    );
    parser.line(&line(json!({"id": 3, "result": {"turn": {"id": "u2"}}})));
    let stale = parser.line(&line(json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "u1", "status": "completed"}}})));
    assert!(stale.outputs.is_empty());
}

#[test]
fn a_failed_start_ends_the_session() {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig::default(),
        None,
    );
    parser.handshake();
    parser.line(r#"{"id":0,"result":{}}"#);
    let failed = parser.line(r#"{"id":1,"error":{"code":-32600,"message":"not signed in"}}"#);
    assert_eq!(
        failed.crash.as_deref(),
        Some("Codex couldn't start a thread: not signed in")
    );
}

fn sent(actions: &Actions) -> Vec<Value> {
    actions.stdin.iter().map(|line| json(line)).collect()
}

fn full_access() -> RunConfig {
    RunConfig {
        access: Some(Access::FullAccess),
        ..RunConfig::default()
    }
}

#[test]
fn full_access_runs_unsandboxed_until_it_is_switched_off() {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        full_access(),
        None,
    );
    parser.handshake();
    let start = &sent(&parser.line(r#"{"id":0,"result":{}}"#))[1]["params"];
    assert_eq!(start["sandbox"], "danger-full-access");
    assert_eq!(
        start["approvalPolicy"]["granular"]["mcp_elicitations"],
        true
    );
    assert_eq!(
        start["approvalPolicy"]["granular"]["sandbox_approval"],
        false
    );
    let opened = json!({"id": 1, "result": {"thread": {"id": "t1"}, "sandbox": {"type": "dangerFullAccess"}}});
    parser.line(&line(opened));
    let turn = &sent(&parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    ))[0]["params"];
    assert_eq!(turn["sandboxPolicy"], json!({"type": "dangerFullAccess"}));

    // Its own sandbox wasn't the user's: switching off falls back to workspace writes.
    let update = &sent(&parser.input(HarnessInput::SetAccess(Access::Supervised)))[0];
    assert_eq!(update["method"], "thread/settings/update");
    assert_eq!(
        update["params"],
        json!({"threadId": "t1", "approvalPolicy": "untrusted", "sandboxPolicy": {"type": "workspaceWrite"}})
    );
}

#[test]
fn short_of_full_access_is_the_users_own_sandbox() {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig::default(),
        None,
    );
    parser.handshake();
    parser.line(r#"{"id":0,"result":{}}"#);
    let users = json!({"type": "workspaceWrite", "networkAccess": true, "writableRoots": ["/x"]});
    parser.line(&line(
        json!({"id": 1, "result": {"thread": {"id": "t1"}, "sandbox": users}}),
    ));
    let turn = &sent(&parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    ))[0]["params"];
    assert_eq!(turn["sandboxPolicy"], users);
    assert_eq!(turn["approvalPolicy"], "untrusted");

    // Auto asks only for what goes beyond the sandbox.
    let update = &sent(&parser.input(HarnessInput::SetAccess(Access::Auto)))[0];
    assert_eq!(update["params"]["approvalPolicy"], "on-request");
    assert_eq!(update["params"]["sandboxPolicy"], users);
}

// What sandbox the thread opened in, and the policy its first turn then has.
fn first_turn_sandbox(config: RunConfig, opened: Value) -> Value {
    let mut parser = Parser::new(SessionId::generate(), PathBuf::from(CWD), config, None)
        .with_add_dirs(vec![PathBuf::from("/att"), PathBuf::from("/x")]);
    parser.handshake();
    parser.line(r#"{"id":0,"result":{}}"#);
    parser.line(&line(
        json!({"id": 1, "result": {"thread": {"id": "t1"}, "sandbox": opened}}),
    ));
    let turn = sent(&parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    ));
    turn[0]["params"]["sandboxPolicy"].clone()
}

#[test]
fn extra_folders_are_writable_in_a_workspace_sandbox() {
    let users = json!({"type": "workspaceWrite", "networkAccess": true, "writableRoots": ["/x"]});
    assert_eq!(
        first_turn_sandbox(RunConfig::default(), users),
        json!({"type": "workspaceWrite", "networkAccess": true, "writableRoots": ["/x", "/att"]})
    );
    let read_only = json!({"type": "readOnly"});
    assert_eq!(
        first_turn_sandbox(RunConfig::default(), read_only.clone()),
        read_only
    );
    assert_eq!(
        first_turn_sandbox(full_access(), json!({"type": "dangerFullAccess"})),
        json!({"type": "dangerFullAccess"})
    );
}

#[test]
fn an_interrupt_stops_the_commands_still_running() {
    let mut parser = ready();
    parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    parser.line(&line(json!({"id": 2, "result": {"turn": {"id": "u1"}}})));
    parser.line(&line(turn_started("u1")));
    let command = |id: &str, process: &str| json!({"method": "item/started", "params": {"threadId": "t1", "item": {"type": "commandExecution", "id": id, "command": "sleep 100", "processId": process, "status": "inProgress", "commandActions": []}}});
    parser.line(&line(command("e1", "p1")));
    parser.line(&line(command("e2", "p2")));
    parser.line(&line(json!({"method": "item/completed", "params": {"threadId": "t1", "item": {"type": "commandExecution", "id": "e1", "command": "sleep 100", "status": "completed", "commandActions": []}}})));
    let interrupted = sent(&parser.interrupt());
    let methods: Vec<&Value> = interrupted.iter().map(|line| &line["method"]).collect();
    assert_eq!(
        methods,
        ["turn/interrupt", "thread/backgroundTerminals/terminate"]
    );
    assert_eq!(
        interrupted[1]["params"],
        json!({"threadId": "t1", "processId": "p2"})
    );
}

fn background_ends(outputs: &[HarnessOutput]) -> Vec<(&Item, &BackgroundEnded)> {
    (outputs.iter())
        .filter_map(|output| match output {
            HarnessOutput::Event(ThreadEvent::ItemCompleted(item)) => match &item.kind {
                ItemKind::BackgroundEnded(ended) => Some((item, ended)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn commands_that_outlive_their_turn_end_without_another() {
    let replay = replay(&BACKGROUND);
    assert_eq!(replay.state.active_turn, None);
    let labels = labels(&replay.outputs);
    let turn_end = labels.iter().position(|l| l == "turn_completed Completed");
    assert_eq!(
        labels[turn_end.unwrap() + 1..],
        [
            "background finished",
            "completed tool",
            "completed background",
            "background finished",
            "completed tool Failed",
            "completed background Failed",
        ]
    );
    let before = &labels[..turn_end.unwrap()];
    for command in ["sleep 25; echo built", "sleep 28; exit 3"] {
        assert!(before.contains(&format!("background started {command}")));
    }
    let ends: Vec<_> = (background_ends(&replay.outputs).into_iter())
        .map(|(item, ended)| (item.turn_id, ended.label.as_str(), ended.exit_code))
        .collect();
    assert_eq!(
        ends,
        [
            (None, "sleep 25; echo built", None),
            (None, "sleep 28; exit 3", Some(3)),
        ]
    );
    let calls = tool_calls(&replay);
    assert_eq!(calls.len(), 2, "each keeps its row");
    assert_eq!(calls[0].0.output.as_deref().map(str::trim), Some("built"));
    assert_eq!(calls[1].1, ItemStatus::Failed);
}

#[test]
fn a_background_command_the_user_stops_is_stopped_not_failed() {
    let mut parser = running(RunConfig::default());
    let command = |method: &str, status: &str| {
        let item = json!({
            "type": "commandExecution",
            "id": "e9",
            "command": "sleep 100",
            "processId": "p9",
            "status": status,
            "exitCode": -1,
            "commandActions": [],
        });
        line(json!({ "method": method, "params": { "threadId": "t1", "item": item } }))
    };
    parser.line(&command("item/started", "inProgress"));
    let call = parser.turn.as_ref().unwrap().items["e9"];
    assert!(parser.stop_background(call).stdin.is_empty());
    end_turn(&mut parser);
    let stop = sent(&parser.stop_background(call));
    let [stop] = &stop[..] else {
        panic!("{stop:?}");
    };
    assert_eq!(stop["method"], "thread/backgroundTerminals/terminate");
    assert_eq!(
        stop["params"],
        json!({ "threadId": "t1", "processId": "p9" })
    );
    let outputs = parser.line(&command("item/completed", "failed")).outputs;
    assert_eq!(
        labels(&outputs),
        [
            "background finished",
            "completed tool Interrupted",
            "completed background Interrupted"
        ]
    );
    let [(_, ended)] = background_ends(&outputs)[..] else {
        panic!("{outputs:?}");
    };
    assert_eq!(ended.exit_code, None);
}

#[test]
fn stopping_a_background_subagent_interrupts_its_thread() {
    let mut parser = spawning();
    let call = parser.turn.as_ref().unwrap().items["c1"];
    let started = json!({ "threadId": "t2", "turn": { "id": "v1" } });
    parser.line(&line(
        json!({ "method": "turn/started", "params": started }),
    ));
    let item = json!({
        "type": "commandExecution",
        "id": "e3",
        "command": "sleep 100",
        "processId": "p3",
        "status": "inProgress",
        "commandActions": [],
    });
    let params = json!({ "threadId": "t2", "item": item });
    parser.line(&line(json!({ "method": "item/started", "params": params })));
    let asks = json!({
        "id": 70,
        "method": "item/commandExecution/requestApproval",
        "params": { "threadId": "t2", "turnId": "v1", "itemId": "e3", "command": "sleep 100" },
    });
    parser.line(&line(asks));
    assert_eq!(parser.approvals.len(), 1);
    let left = labels(&end_turn(&mut parser).outputs);
    assert!(left.contains(&"background started Find the bug".to_owned()));

    let stop = parser.stop_background(call);
    assert_eq!(labels(&stop.outputs), ["resolved Deny"]);
    let sent = sent(&stop);
    assert_eq!(sent[0]["id"], 70, "its approval is taken back");
    assert_eq!(sent[1]["method"], "turn/interrupt");
    assert_eq!(
        sent[1]["params"],
        json!({ "threadId": "t2", "turnId": "v1" })
    );
    assert_eq!(sent[2]["params"]["processId"], "p3");

    let turn = json!({ "id": "v1", "status": "interrupted" });
    let ended = json!({ "threadId": "t2", "turn": turn });
    let ended = json!({ "method": "turn/completed", "params": ended });
    let ended = labels(&parser.line(&line(ended)).outputs);
    assert_eq!(
        ended[ended.len() - 2..],
        ["background finished", "completed background Interrupted"]
    );
}

#[test]
fn commands_stopped_with_their_turn_end_in_silence() {
    let mut parser = running(RunConfig::default());
    let command = |method: &str, status: &str| {
        line(
            json!({ "method": method, "params": { "threadId": "t1", "item": {
            "type": "commandExecution",
            "id": "e9",
            "command": "sleep 100",
            "processId": "p9",
            "status": status,
            "commandActions": [],
        } } }),
        )
    };
    parser.line(&command("item/started", "inProgress"));
    parser.interrupt();
    end_turn(&mut parser);
    let late = parser.line(&command("item/completed", "failed"));
    assert!(late.outputs.is_empty(), "{:?}", late.outputs);
}

#[test]
fn a_subagent_tells_of_its_end_once_its_turn_is_over() {
    let end = |parser: &mut Parser| {
        let turn = json!({ "id": "v1", "status": "completed" });
        let params = json!({ "threadId": "t2", "turn": turn });
        let ended = json!({ "method": "turn/completed", "params": params });
        parser.line(&line(ended)).outputs
    };
    assert!(background_ends(&end(&mut spawning())).is_empty());

    let mut parser = spawning();
    end_turn(&mut parser);
    let outputs = end(&mut parser);
    let [(item, ended)] = background_ends(&outputs)[..] else {
        panic!("{outputs:?}");
    };
    assert_eq!((item.turn_id, item.status), (None, ItemStatus::Completed));
    assert_eq!(
        (ended.label.as_str(), ended.tool),
        ("Find the bug", ToolKind::Task)
    );

    let mut parser = spawning();
    parser.interrupt();
    end_turn(&mut parser);
    assert!(background_ends(&end(&mut parser)).is_empty());
}

#[test]
fn a_retried_final_answer_shows_once() {
    let mut parser = ready();
    let mut outputs = parser
        .send(
            ItemId::generate(),
            vec![ContentBlock::Text { text: "hi".into() }],
            None,
        )
        .outputs;
    let item = |method: &str, id: &str, text: &str| json!({"method": method, "params": {"threadId": "t1", "item": {"type": "agentMessage", "id": id, "text": text, "phase": "final_answer"}}});
    let delta = |id: &str, text: &str| json!({"method": "item/agentMessage/delta", "params": {"threadId": "t1", "itemId": id, "delta": text}});
    let lines = [
        item("item/started", "a", ""),
        delta("a", "Done."),
        item("item/completed", "a", "Done."),
        // The stream dropped and Codex retried: the same answer again.
        item("item/started", "b", ""),
        delta("b", "Done."),
        item("item/completed", "b", "Done."),
        // A different one is shown, whole.
        item("item/started", "c", ""),
        delta("c", "More"),
        item("item/completed", "c", "More."),
    ];
    for value in lines {
        outputs.extend(parser.line(&line(value)).outputs);
    }
    let replay = apply(outputs, Vec::new());
    assert!(replay.deltas_applied);
    assert_eq!(replay.texts(), ["Done.", "More."]);
}

#[test]
fn a_closed_thread_or_a_failed_turn_says_why() {
    for (method, params, message) in [
        (
            "thread/closed",
            json!({"threadId": "t1"}),
            "Codex closed the session.",
        ),
        (
            "turn/completed",
            json!({"threadId": "t1", "turn": {"id": "u1", "status": "failed", "error": null}}),
            "Gave up\nstream closed",
        ),
    ] {
        let mut parser = ready();
        parser.send(
            ItemId::generate(),
            vec![ContentBlock::Text { text: "hi".into() }],
            None,
        );
        let error = json!({"method": "error", "params": {"threadId": "t1", "willRetry": false, "error": {"message": "Gave up", "additionalDetails": "stream closed"}}});
        parser.line(&line(error));
        let ended = parser.line(&line(json!({"method": method, "params": params})));
        assert_eq!(
            labels(&ended.outputs),
            ["completed error", "turn_completed Failed"]
        );
        let shown = ended.outputs.iter().find_map(|output| match output {
            HarnessOutput::Event(ThreadEvent::ItemCompleted(Item {
                kind: ItemKind::Error { message },
                ..
            })) => Some(message.as_str()),
            _ => None,
        });
        assert_eq!(shown, Some(message), "{method}");
    }
}

#[test]
fn approvals_are_asked_and_answered_as_recorded() {
    let replay = replay(&APPROVAL);
    let asked: Vec<&Approval> = (replay.events())
        .filter_map(|event| match event {
            ThreadEvent::ApprovalRequested(approval) => Some(approval),
            _ => None,
        })
        .collect();
    let titles: Vec<&str> = asked.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(
        titles[..3],
        [
            "Run git log --oneline -1",
            "Run git -c safe.directory=C:/repo log --oneline -1",
            "Run git branch --show-current",
        ]
    );
    // Each on the call it's about.
    let calls: HashSet<ItemId> = (replay.state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::ToolCall(_)))
        .map(|item| item.id)
        .collect();
    assert!(
        asked
            .iter()
            .all(|a| a.item_id.is_some_and(|id| calls.contains(&id)))
    );
    let decisions: Vec<ApprovalDecision> = (replay.events())
        .filter_map(|event| match event {
            ThreadEvent::ApprovalResolved { decision, .. } => Some(*decision),
            _ => None,
        })
        .collect();
    assert_eq!(
        decisions[..3],
        [
            ApprovalDecision::Allow,
            ApprovalDecision::Deny,
            ApprovalDecision::AllowForSession
        ]
    );
    assert_eq!(decisions.len(), asked.len());
    assert!(replay.state.pending_approvals.is_empty());
}

// A command started in a running turn, and Codex asking about it as request `rpc_id`.
fn asking(parser: &mut Parser, method: &str, params: Value, rpc_id: i64) -> Actions {
    let mut params = params;
    params["threadId"] = json!("t1");
    params["itemId"] = json!("e1");
    parser.line(&line(
        json!({"id": rpc_id, "method": method, "params": params}),
    ))
}

fn running(config: RunConfig) -> Parser {
    let mut parser = Parser::new(SessionId::generate(), PathBuf::from(CWD), config, None);
    parser.handshake();
    parser.line(r#"{"id":0,"result":{}}"#);
    parser.line(r#"{"id":1,"result":{"thread":{"id":"t1"}}}"#);
    parser.send(
        ItemId::generate(),
        vec![ContentBlock::Text { text: "hi".into() }],
        None,
    );
    parser.line(&line(json!({"id": 2, "result": {"turn": {"id": "u1"}}})));
    parser.line(&line(json!({"method": "item/started", "params": {"threadId": "t1", "item": {"type": "commandExecution", "id": "e1", "command": "bash -lc 'git push'", "status": "inProgress", "commandActions": []}}})));
    parser
}

const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";

#[test]
fn the_access_answers_what_it_allows() {
    let mut parser = running(full_access());
    let allowed = asking(
        &mut parser,
        COMMAND_APPROVAL,
        json!({"command": "git push"}),
        9,
    );
    assert!(allowed.outputs.is_empty());
    assert_eq!(
        sent(&allowed),
        [json!({"id": 9, "result": {"decision": "accept"}})]
    );

    let accepting = RunConfig {
        access: Some(Access::AcceptEdits),
        ..RunConfig::default()
    };
    let mut parser = running(accepting);
    let edit = json!({"changes": []});
    let allowed = asking(&mut parser, "item/fileChange/requestApproval", edit, 9);
    assert_eq!(sent(&allowed)[0]["result"]["decision"], "accept");
    let asked = asking(
        &mut parser,
        COMMAND_APPROVAL,
        json!({"command": "git push"}),
        10,
    );
    assert!(asked.stdin.is_empty());
    assert_eq!(labels(&asked.outputs), ["approval"]);
}

#[test]
fn an_answer_goes_back_once() {
    let mut parser = running(RunConfig::default());
    let asked = asking(
        &mut parser,
        COMMAND_APPROVAL,
        json!({"command": "git push"}),
        9,
    );
    let Some(HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))) =
        asked.outputs.first()
    else {
        panic!("not asked: {:?}", asked.outputs);
    };
    assert_eq!(approval.title, "Run git push");
    let answered = parser.resolve(approval.id, ApprovalDecision::AllowForSession, Vec::new());
    assert_eq!(
        sent(&answered),
        [json!({"id": 9, "result": {"decision": "acceptForSession"}})]
    );
    assert_eq!(labels(&answered.outputs), ["resolved AllowForSession"]);
    assert!(
        parser
            .resolve(approval.id, ApprovalDecision::Deny, Vec::new())
            .stdin
            .is_empty()
    );
}

#[test]
fn codex_or_the_turns_end_withdraws_what_was_asked() {
    let mut parser = running(RunConfig::default());
    asking(&mut parser, COMMAND_APPROVAL, json!({"command": "a"}), 9);
    asking(&mut parser, COMMAND_APPROVAL, json!({"command": "b"}), 10);
    let withdrawn = parser.line(&line(
        json!({"method": "serverRequest/resolved", "params": {"threadId": "t1", "requestId": 9}}),
    ));
    assert_eq!(labels(&withdrawn.outputs), ["resolved Deny"]);
    assert!(withdrawn.stdin.is_empty());
    let ended = parser.line(&line(json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "u1", "status": "completed"}}})));
    assert_eq!(
        labels(&ended.outputs),
        [
            "resolved Deny",
            "completed tool Failed",
            "turn_completed Completed"
        ]
    );
}

#[test]
fn other_requests_are_refused() {
    let mut parser = ready();
    let refused = parser.line(r#"{"id":7,"method":"item/tool/call","params":{}}"#);
    assert_eq!(
        json(&refused.stdin[0]),
        json!({"id": 7, "error": {"code": -32601, "message": "unsupported by Kune"}})
    );
}

fn suggesting() -> Parser {
    running(RunConfig::default()).with_suggest(true)
}

fn sampled(request: &Value, text: Value) -> String {
    line(json!({"id": request["id"], "result": {
        "sourceTurnId": "u1",
        "responseId": "resp_1",
        "text": text,
        "inputTokens": 14637,
        "cachedInputTokens": 13489,
        "outputTokens": 14,
    }}))
}

#[test]
fn a_completed_turn_asks_for_the_next_message() {
    let mut parser = suggesting();
    let turn_id = parser.turn.as_ref().unwrap().id;
    let sample = &sent(&end_turn(&mut parser))[0];
    assert_eq!(sample["method"], "thread/sample");
    let params = &sample["params"];
    assert_eq!(params["threadId"], "t1");
    assert_eq!(params["expectedTurnId"], "u1");
    assert_eq!(params["turnTrigger"], "automation");
    assert_eq!(params["prompt"], SUGGEST_PROMPT);

    let replied = parser.line(&sampled(sample, json!("Run the tests")));
    assert_eq!(
        replied.outputs,
        [HarnessOutput::Event(ThreadEvent::PromptSuggested {
            turn_id,
            text: "Run the tests".into(),
        })]
    );
}

#[test]
fn only_completed_turns_of_sessions_that_want_it_ask_for_a_suggestion() {
    let mut unwanted = running(RunConfig::default());
    assert!(end_turn(&mut unwanted).stdin.is_empty());

    let mut interrupted = suggesting();
    interrupted.interrupt();
    assert!(end_turn(&mut interrupted).stdin.is_empty());

    let mut failed = suggesting();
    let ended = failed.line(&line(json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "u1", "status": "failed"}}})));
    assert_eq!(
        labels(&ended.outputs).last().unwrap(),
        "turn_completed Failed"
    );
    assert!(ended.stdin.is_empty());

    let mut compacting = suggesting();
    compacting.turn.as_mut().unwrap().compact = true;
    assert!(end_turn(&mut compacting).stdin.is_empty());

    let mut asked = suggesting();
    ask_questions(&mut asked);
    assert!(end_turn(&mut asked).stdin.is_empty());
}

#[test]
fn late_failed_and_empty_suggestions_are_dropped() {
    let mut late = suggesting();
    let sample = &sent(&end_turn(&mut late))[0];
    let content = vec![ContentBlock::Text { text: "hi".into() }];
    late.send(ItemId::generate(), content, None);
    let replied = late.line(&sampled(sample, json!("Run the tests")));
    assert!(replied.outputs.is_empty());

    for text in [json!(null), json!(" ")] {
        let mut parser = suggesting();
        let sample = &sent(&end_turn(&mut parser))[0];
        assert!(parser.line(&sampled(sample, text)).outputs.is_empty());
    }

    let mut refused = suggesting();
    let sample = &sent(&end_turn(&mut refused))[0];
    let error =
        json!({"code": -32600, "message": "sample source turn must be the latest finished turn"});
    let replied = refused.line(&line(json!({"id": sample["id"], "error": error})));
    assert!(replied.outputs.is_empty() && replied.crash.is_none());
}

fn said(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

#[test]
fn history_goes_ahead_of_the_turns_input() {
    let mut parser = ready();
    let history = || Some("what came before".to_owned());
    let sent = parser.send(ItemId::generate(), said("hi"), history());
    let start = json(&sent.stdin[0]);
    assert_eq!(start["method"], "turn/start");
    assert_eq!(start["params"]["input"][0]["text"], "what came before");
    assert_eq!(start["params"]["input"][1]["text"], "hi");

    let mut parser = ready();
    let sent = parser.send(ItemId::generate(), said("/compact"), history());
    let methods: Vec<Value> = (sent.stdin.iter())
        .map(|line| json(line)["method"].clone())
        .collect();
    assert_eq!(methods, ["thread/inject_items", "thread/compact/start"]);
    let item = &json(&sent.stdin[0])["params"]["items"][0];
    assert_eq!(item["content"][0]["text"], "what came before");
}

#[test]
fn history_waits_for_the_thread_with_its_message() {
    let mut parser = Parser::new(
        SessionId::generate(),
        PathBuf::from(CWD),
        RunConfig::default(),
        None,
    );
    parser.handshake();
    let history = Some("what came before".to_owned());
    let sent = parser.send(ItemId::generate(), said("hi"), history);
    assert!(sent.stdin.is_empty());
    parser.line(r#"{"id":0,"result":{}}"#);
    let ready = parser.line(r#"{"id":1,"result":{"thread":{"id":"t1"},"model":"m"}}"#);
    let start = json(&ready.stdin[0]);
    assert_eq!(start["params"]["input"][0]["text"], "what came before");
    assert_eq!(start["params"]["input"][1]["text"], "hi");
}

#[test]
fn a_copy_gets_an_id_of_its_own_and_a_missing_thread_is_lost() {
    for (fork, method) in [(true, "thread/fork"), (false, "thread/resume")] {
        let open = || {
            let mut parser = Parser::new(
                SessionId::generate(),
                PathBuf::from(CWD),
                RunConfig::default(),
                Some("t0".into()),
            )
            .with_fork(fork);
            parser.handshake();
            let opened = opened(&mut parser);
            let request = json(opened.stdin.last().unwrap());
            (parser, request)
        };
        let (mut parser, request) = open();
        assert_eq!(request["method"], method);
        assert_eq!(request["params"]["threadId"], "t0");
        assert_eq!(request["params"]["excludeTurns"], true);
        let id = if fork { "t1" } else { "t0" };
        let rpc_id = &request["id"];
        let reply = json!({ "id": rpc_id, "result": { "thread": { "id": id }, "model": "m" } });
        let info = HarnessOutput::SessionInfo {
            harness_session_id: fork.then(|| "t1".to_owned()),
            model: Some("m".into()),
        };
        assert_eq!(parser.line(&reply.to_string()).outputs, [info]);

        let (mut parser, _) = open();
        let error = json!({ "code": -32600, "message": "no rollout found" });
        let refused = parser.line(&line(json!({ "id": rpc_id, "error": error })));
        assert_eq!(refused.outputs, [HarnessOutput::Lost]);
        assert!(refused.stdin.is_empty() && refused.crash.is_none());
    }
}

fn goal_checks(replay: &Replay) -> Vec<(GoalVerdict, Option<u32>)> {
    (replay.state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::GoalChecked(check) => Some((check.verdict, check.checks)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_goal_is_one_turn_until_it_is_reached_or_cleared() {
    let replay = replay(&GOAL);
    let turns: Vec<TurnOutcome> = (replay.events())
        .filter_map(|event| match event {
            ThreadEvent::TurnCompleted { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect();
    assert_eq!(
        turns,
        [
            TurnOutcome::Completed,
            TurnOutcome::Interrupted,
            TurnOutcome::Completed
        ]
    );
    let checks = goal_checks(&replay);
    let met = (checks
        .iter()
        .position(|(verdict, _)| *verdict == GoalVerdict::Met))
    .unwrap();
    assert!(met > 0, "{checks:?}");
    assert_eq!(checks[met].1, Some(met as u32 + 1));
    let rest = &checks[met + 1..];
    assert_eq!(rest, [(GoalVerdict::NotMet, None); 2], "until it's cleared");
    assert_eq!(replay.state.goal, None);
    assert!(replay.deltas_applied);
    assert_eq!(replay.texts().last(), Some(&"hello"));
    let last = labels(&replay.outputs);
    assert_eq!(last.last().unwrap(), "turn_completed Completed");
}

fn goal(status: &str) -> String {
    line(
        json!({ "method": "thread/goal/updated", "params": { "threadId": "t1", "goal": {
            "threadId": "t1", "objective": "It works", "status": status, "tokenBudget": null,
            "tokensUsed": 9, "timeUsedSeconds": 7, "createdAt": 100, "updatedAt": 107,
        }}}),
    )
}

fn turn_ended(id: &str, status: &str) -> String {
    line(json!({ "method": "turn/completed", "params": {
        "threadId": "t1", "turn": { "id": id, "status": status, "error": null },
    }}))
}

fn methods(actions: &Actions) -> Vec<String> {
    (sent(actions).iter())
        .map(|request| request["method"].as_str().unwrap().to_owned())
        .collect()
}

// Codex is at its first turn for a goal.
fn pursuing() -> Parser {
    let mut parser = ready();
    let set = parser.send(ItemId::generate(), said("/goal It works"), None);
    assert_eq!(methods(&set), ["thread/settings/update", "thread/goal/set"]);
    parser.line(&goal("active"));
    parser.line(&turn_started("u1").to_string());
    parser
}

#[test]
fn a_goals_turn_ends_when_codex_starts_no_other() {
    let mut parser = pursuing();
    let ended = parser.line(&turn_ended("u1", "completed"));
    assert!(ended.outputs.is_empty() && ended.lookup.is_some());
    // The wait for an earlier turn's successor doesn't count for a later one.
    parser.line(&turn_started("u2").to_string());
    parser.line(&turn_ended("u2", "completed"));
    let stale = Protocol::looked_up(&mut parser, Some("u1".into()));
    assert!(stale.outputs.is_empty());
    let over = Protocol::looked_up(&mut parser, Some("u2".into()));
    assert_eq!(labels(&over.outputs), ["turn_completed Completed"]);
    assert_eq!(sent(&over)[0]["params"]["status"], "paused");
}

#[test]
fn a_paused_goal_goes_on_with_the_next_message() {
    let mut parser = pursuing();
    parser.interrupt();
    let over = parser.line(&turn_ended("u1", "interrupted"));
    assert_eq!(labels(&over.outputs), ["turn_completed Interrupted"]);
    assert_eq!(sent(&over)[0]["params"]["status"], "paused");
    parser.line(&goal("paused"));

    let next = parser.send(ItemId::generate(), said("go on"), None);
    assert_eq!(methods(&next), ["turn/start"]);
    let id = sent(&next)[0]["id"].clone();
    let started = parser.line(&line(
        json!({ "id": id, "result": { "turn": { "id": "u2" } } }),
    ));
    assert_eq!(methods(&started), ["thread/goal/set"]);
    assert_eq!(sent(&started)[0]["params"]["status"], "active");
}

#[test]
fn a_goal_codex_is_stuck_on_stays_and_a_failed_turn_says_why_itself() {
    let mut parser = pursuing();
    parser.line(&goal("blocked"));
    let over = parser.line(&turn_ended("u1", "completed"));
    assert_eq!(
        labels(&over.outputs),
        ["completed goal", "turn_completed Completed"]
    );
    assert!(over.stdin.is_empty(), "it's not active");
    assert!(parser.goal.is_some());

    let mut parser = pursuing();
    parser.line(&goal("blocked"));
    let over = parser.line(&turn_ended("u1", "failed"));
    assert_eq!(labels(&over.outputs), ["turn_completed Failed"]);
    assert!(parser.goal.is_some());
}

#[test]
fn a_message_between_a_goals_turns_goes_into_the_next() {
    let mut parser = pursuing();
    parser.line(&turn_ended("u1", "completed"));
    let steered = parser.steer(ItemId::generate(), said("faster"));
    assert!(steered.stdin.is_empty());
    let next = parser.line(&turn_started("u2").to_string());
    let steer = &sent(&next)[0];
    assert_eq!(steer["method"], "turn/steer");
    assert_eq!(steer["params"]["expectedTurnId"], "u2");

    // One that just missed its turn.
    parser.line(&turn_ended("u2", "completed"));
    let refused = json!({ "id": steer["id"], "error": { "code": -32600, "message": "no" } });
    assert!(parser.line(&line(refused)).stdin.is_empty());
    let next = parser.line(&turn_started("u3").to_string());
    assert_eq!(sent(&next)[0]["params"]["expectedTurnId"], "u3");

    // Refused by the turn it was for, it isn't tried again.
    let id = &sent(&next)[0]["id"];
    let refused = json!({ "id": id, "error": { "code": -32600, "message": "no" } });
    assert!(parser.line(&line(refused)).stdin.is_empty());

    // And no turn came.
    parser.line(&turn_ended("u3", "completed"));
    parser.steer(ItemId::generate(), said("still there?"));
    let own = Protocol::looked_up(&mut parser, Some("u3".into()));
    assert_eq!(methods(&own), ["turn/start"]);
    assert!(own.outputs.is_empty());
}

#[test]
fn clearing_a_goal_stops_its_turn_at_once() {
    let mut parser = pursuing();
    let cleared = parser.clear_goal();
    assert_eq!(methods(&cleared), ["thread/goal/clear", "turn/interrupt"]);
    assert_eq!(parser.line(&goal("active")).outputs, [], "on its way out");

    let mut parser = pursuing();
    parser.line(&turn_ended("u1", "completed"));
    let cleared = parser.clear_goal();
    let reply = json!({ "id": sent(&cleared)[0]["id"], "result": { "cleared": true } });
    let over = parser.line(&line(reply));
    assert_eq!(labels(&over.outputs), ["turn_completed Interrupted"]);
}

#[test]
fn a_goal_taken_back_with_its_message_is_cleared() {
    let mut parser = ready();
    let id = ItemId::generate();
    parser.send(id, said("/goal It works"), None);
    parser.line(&goal("active"));
    parser.line(&turn_started("u1").to_string());
    parser.interrupt();
    parser.line(&turn_ended("u1", "interrupted"));
    let forgotten = parser.forget(id);
    assert_eq!(methods(&forgotten), ["thread/goal/clear", "thread/revert"]);
}

#[test]
fn goal_commands_without_a_goal_are_answered_here() {
    for text in ["/goal", "/goal clear"] {
        let mut parser = ready();
        let sent = parser.send(ItemId::generate(), said(text), None);
        assert_eq!(
            labels(&sent.outputs),
            [
                "turn_started",
                "completed user",
                "completed assistant",
                "turn_completed Completed"
            ]
        );
        assert!(!methods(&sent).iter().any(|method| method == "turn/start"));
    }
    let mut parser = ready();
    let set = parser.send(ItemId::generate(), said("/goal It works"), None);
    let error = json!({ "code": -32600, "message": "goal objective is too long" });
    let refused = json!({ "id": sent(&set)[1]["id"], "error": error });
    let refused = parser.line(&line(refused));
    assert_eq!(
        labels(&refused.outputs),
        ["completed error", "turn_completed Failed"]
    );
}

#[test]
fn only_an_active_goal_is_paused_before_its_thread_is_resumed() {
    let open = |status: &str| {
        let mut parser = Parser::new(
            SessionId::generate(),
            PathBuf::from(CWD),
            RunConfig::default(),
            Some("t1".into()),
        );
        parser.handshake();
        parser.line(r#"{"id":0,"result":{}}"#);
        let found = json!({ "id": 1, "result": { "goal": { "status": status } } });
        let found = parser.line(&line(found));
        (parser, found)
    };
    // Pausing one that's done would bring it back.
    assert_eq!(methods(&open("complete").1), ["thread/resume"]);

    let (mut parser, found) = open("active");
    assert_eq!(methods(&found), ["thread/goal/set"]);
    assert_eq!(sent(&found)[0]["params"]["status"], "paused");
    let paused = parser.line(r#"{"id":2,"result":{}}"#);
    assert_eq!(methods(&paused), ["thread/resume"]);

    // Cleared while it's being resumed.
    let clearing = parser.clear_goal();
    assert!(clearing.stdin.is_empty());
    let resumed = parser.line(r#"{"id":3,"result":{"thread":{"id":"t1"}}}"#);
    assert_eq!(methods(&resumed), ["thread/goal/clear"]);
    assert_eq!(parser.line(&goal("paused")).outputs, []);
}
