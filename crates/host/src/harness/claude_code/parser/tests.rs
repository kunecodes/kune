use protocol::{Seq, ThreadId, ThreadState};

use super::*;

// Claude's recorded stdout, and what Kune wrote to its stdin.
struct Fixture {
    stdout: &'static str,
    stdin: &'static str,
    // The line of the session's log Claude's verdict on a goal is in.
    log: Option<&'static str>,
}

macro_rules! fixture {
    ($name:literal) => {
        Fixture {
            stdout: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/claude_code/",
                $name,
                ".jsonl"
            )),
            stdin: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/claude_code/",
                $name,
                ".stdin.jsonl"
            )),
            log: None,
        }
    };
}

const PLAIN: Fixture = fixture!("plain");
const TOOL: Fixture = fixture!("tool_call");
const APPROVAL: Fixture = fixture!("approval");
const INTERRUPT: Fixture = fixture!("interrupt");
const INTERRUPT_APPROVAL: Fixture = fixture!("interrupt_approval");
const ERROR: Fixture = fixture!("error");
const RESUME: Fixture = fixture!("resume");
const SUBAGENT: Fixture = fixture!("subagent");
const SUBAGENT_BACKGROUND: Fixture = fixture!("subagent_background");
const BACKGROUND_COMMAND: Fixture = fixture!("background_command");
const GOAL: Fixture = Fixture {
    log: Some(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/claude_code/goal.log.jsonl"
    ))),
    ..fixture!("goal")
};

// A recording replayed through the parser, playing Kune's side from the recorded stdin.
struct Replay {
    outputs: Vec<HarnessOutput>,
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

    fn outcomes(&self) -> Vec<TurnOutcome> {
        self.events()
            .filter_map(|e| match e {
                ThreadEvent::TurnCompleted { outcome, .. } => Some(*outcome),
                _ => None,
            })
            .collect()
    }

    fn costs(&self) -> Vec<f64> {
        self.events()
            .filter_map(|e| match e {
                ThreadEvent::TurnCompleted { usage, .. } => usage.cost_usd,
                _ => None,
            })
            .collect()
    }

    fn kinds(&self) -> Vec<&ItemKind> {
        self.state.items.iter().map(|i| &i.kind).collect()
    }

    fn assistant_texts(&self) -> Vec<&str> {
        self.state
            .items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::AssistantMessage { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn tool_calls(&self) -> Vec<(&Item, &ToolCall)> {
        self.state
            .items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::ToolCall(call) => Some((i, call)),
                _ => None,
            })
            .collect()
    }

    fn approvals(&self) -> Vec<(&Approval, ApprovalDecision)> {
        self.events()
            .filter_map(|e| match e {
                ThreadEvent::ApprovalRequested(approval) => Some(approval),
                _ => None,
            })
            .map(|approval| {
                let decision = self
                    .events()
                    .find_map(|e| match e {
                        ThreadEvent::ApprovalResolved {
                            approval_id,
                            decision,
                            ..
                        } if *approval_id == approval.id => Some(*decision),
                        _ => None,
                    })
                    .expect("every approval is resolved");
                (approval, decision)
            })
            .collect()
    }

    fn session_infos(&self) -> Vec<(Option<&str>, Option<&str>)> {
        self.outputs
            .iter()
            .filter_map(|o| match o {
                HarnessOutput::SessionInfo {
                    harness_session_id,
                    model,
                } => Some((harness_session_id.as_deref(), model.as_deref())),
                _ => None,
            })
            .collect()
    }
}

fn json(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn decision(response: &Value) -> ApprovalDecision {
    match response["behavior"].as_str() {
        Some("allow") if response.get("updatedPermissions").is_some() => {
            ApprovalDecision::AllowForSession
        }
        Some("allow") => ApprovalDecision::Allow,
        _ => ApprovalDecision::Deny,
    }
}

// Feeds the recorded stdout through a parser, sending each recorded user message before the `init`
// that opens its turn, answering approvals as recorded, and interrupting where the
// recording did. Every line Kune writes must match the recorded stdin.
fn replay(fixture: &Fixture, resume: Option<&str>) -> Replay {
    let session_id = SessionId::generate();
    let mut parser = Parser::new(session_id, resume.map(str::to_owned));
    let mut recorded: Vec<Option<Value>> = fixture.stdin.lines().map(|l| Some(json(l))).collect();
    let mut outputs = Vec::new();
    let mut written = Vec::new();
    let mut take = |kind: &str, request_id: Option<&str>| -> Option<Value> {
        let slot = recorded.iter_mut().find(|slot| {
            slot.as_ref().is_some_and(|v| match kind {
                "user" => v["type"] == "user",
                "interrupt" => v["request"]["subtype"] == "interrupt",
                _ => v["response"]["request_id"].as_str() == request_id,
            })
        })?;
        slot.take()
    };

    for line in fixture.stdout.lines() {
        let value = json(line);
        // With no message left, Claude starts the turn itself.
        if value["subtype"] == "init"
            && parser.turn.is_none()
            && let Some(message) = take("user", None)
        {
            let content = serde_json::from_value(message["message"]["content"].clone()).unwrap();
            let sent = parser.send(ItemId::generate(), content, None);
            outputs.extend(sent.outputs);
            written.push((sent.stdin, message));
        }
        if (value["type"] == "control_cancel_request" || value["type"] == "control_response")
            && let Some(request) = take("interrupt", None)
        {
            written.push((parser.interrupt().stdin, request));
        }
        let actions = parser.line(line);
        assert!(actions.stdin.is_empty(), "unexpected stdin for {line}");
        let requested = actions.outputs.iter().find_map(|o| match o {
            HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval)) => Some(approval.id),
            _ => None,
        });
        outputs.extend(actions.outputs);
        if actions.lookup.is_some() {
            let found = parser.looked_up(fixture.log.map(str::to_owned));
            outputs.extend(found.outputs);
        }
        if let Some(approval_id) = requested
            && let Some(response) = take("response", value["request_id"].as_str())
        {
            let resolved = parser.resolve(
                approval_id,
                decision(&response["response"]["response"]),
                Vec::new(),
            );
            outputs.extend(resolved.outputs);
            written.push((resolved.stdin, response));
        }
    }

    assert!(
        recorded.iter().all(Option::is_none),
        "unused stdin: {recorded:?}"
    );
    for (lines, expected) in &written {
        assert_eq!(lines.len(), 1);
        let mut line = json(&lines[0]);
        // The recordings are from before messages had one.
        line.as_object_mut().unwrap().remove("uuid");
        assert_eq!(line, *expected);
    }
    apply(outputs)
}

fn apply(outputs: Vec<HarnessOutput>) -> Replay {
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
            _ => {}
        }
    }
    Replay {
        outputs,
        state,
        deltas_applied,
    }
}

// The outputs as short labels, with each run of deltas folded into one `delta`.
fn labels(outputs: &[HarnessOutput]) -> Vec<String> {
    fn kind(item: &Item) -> String {
        match &item.kind {
            ItemKind::UserMessage { .. } => "user".into(),
            ItemKind::AssistantMessage { .. } => "assistant".into(),
            ItemKind::Reasoning { .. } => "reasoning".into(),
            ItemKind::ToolCall(call) => format!("tool {}", call.name),
            ItemKind::Error { .. } => "error".into(),
            ItemKind::Compaction(_) => "compaction".into(),
            ItemKind::BackgroundEnded(_) => "background".into(),
            ItemKind::GoalChecked(check) => format!("goal {:?}", check.verdict),
            ItemKind::Handoff(_) | ItemKind::Unknown => "unknown".into(),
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
                ThreadEvent::ApprovalRequested(_) => "approval_requested".into(),
                ThreadEvent::ApprovalResolved { decision, .. } => {
                    format!("approval_resolved {decision:?}")
                }
                // Checked in `context_follows_each_api_call`.
                ThreadEvent::ContextUpdated { .. } => continue,
                ThreadEvent::GoalUpdated { .. } => "goal".into(),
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
            HarnessOutput::GeneratedImage { .. } => "image".into(),
        };
        labels.push(label);
    }
    labels
}

fn assert_events(fixture: &Fixture, resume: Option<&str>, expected: &[&str]) {
    assert_eq!(labels(&replay(fixture, resume).outputs), expected);
}

#[test]
fn context_follows_each_api_call() {
    let replay = replay(&TOOL, None);
    let reported: Vec<(u64, Option<u64>)> = replay
        .events()
        .filter_map(|e| match e {
            ThreadEvent::ContextUpdated { context, .. } => {
                Some((context.used_tokens, context.window_tokens))
            }
            _ => None,
        })
        .collect();
    let window = Some(1_000_000);
    // Each call's prompt as it starts; at the turn's end the last answer added. The window is
    // there from the first call on.
    assert_eq!(
        reported,
        [
            (23_462, window),
            (26_061, window),
            (26_111, window),
            (26_163, window),
            (26_297, window),
            (26_356, window),
        ]
    );
    let context = replay.state.context.unwrap();
    assert_eq!(
        (context.used_tokens, context.window_tokens),
        (26_356, window)
    );
}

#[test]
fn the_window_claude_reports_outranks_the_known_one() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let init = r#"{"type":"system","subtype":"init","model":"claude-opus-5-6"}"#;
    parser.line(init);
    assert_eq!(parser.context.window_tokens, Some(1_000_000));
    let result = r#"{"type":"result","subtype":"success","is_error":false,"usage":{},"model_usage_since_last_result":{"claude-opus-5-6":{"contextWindow":200000}}}"#;
    feed(&mut parser, &[result]);
    parser.line(init);
    assert_eq!(parser.context.window_tokens, Some(200_000));
}

#[test]
fn the_cache_lasts_an_hour_from_the_last_call() {
    let before = Timestamp::now().0;
    let context = replay(&APPROVAL, None).state.context.unwrap();
    let hour = 60 * 60_000;
    let expected = before + hour..=Timestamp::now().0 + hour;
    assert!(expected.contains(&context.cached_until.unwrap().0));
}

const USER_TURN: [&str; 2] = ["turn_started", "completed user"];
const REPLY: [&str; 3] = ["started assistant", "delta", "completed assistant"];

#[test]
fn each_fixture_produces_the_expected_events() {
    let first = "session_info id model";
    let done = "turn_completed Completed";
    assert_events(
        &PLAIN,
        None,
        &[
            &USER_TURN[..],
            &[first],
            &REPLY,
            &[done],
            &USER_TURN,
            &REPLY,
            &[done],
        ]
        .concat(),
    );
    assert_events(
        &TOOL,
        None,
        &[
            &USER_TURN[..],
            &[first, "started tool Read", "completed tool Read"],
            &REPLY,
            &[done],
            &USER_TURN,
            &["started tool Read", "completed tool Read Failed"],
            &REPLY,
            &[done],
        ]
        .concat(),
    );
    assert_events(
        &APPROVAL,
        None,
        &[
            &USER_TURN[..],
            &[first, "started tool Bash", "approval_requested"],
            &["approval_resolved Allow", "completed tool Bash"],
            &REPLY,
            &[done],
            &USER_TURN,
            &[
                "started tool Bash",
                "approval_requested",
                "approval_resolved Deny",
            ],
            &["completed tool Bash Failed"],
            &REPLY,
            &[done],
            &USER_TURN,
            &["started tool Bash", "approval_requested"],
            &["approval_resolved AllowForSession", "completed tool Bash"],
            &["started tool Bash", "completed tool Bash"],
            &REPLY,
            &[done],
        ]
        .concat(),
    );
    assert_events(
        &INTERRUPT,
        None,
        &[
            &USER_TURN[..],
            &[first],
            &["turn_completed Interrupted"],
            &USER_TURN,
            &REPLY,
            &[done],
        ]
        .concat(),
    );
    assert_events(
        &INTERRUPT_APPROVAL,
        None,
        &[
            &USER_TURN[..],
            &[first, "started tool Bash", "approval_requested"],
            &["approval_resolved Deny", "completed tool Bash Failed"],
            &["turn_completed Interrupted"],
            &USER_TURN,
            &REPLY,
            &[done],
        ]
        .concat(),
    );
    assert_events(
        &ERROR,
        None,
        &[
            &USER_TURN[..],
            &[first, "completed error", "turn_completed Failed"],
        ]
        .concat(),
    );
    assert_events(
        &RESUME,
        Some("d9b5850d-dcfa-471e-aca6-32d45f1051ab"),
        &[&USER_TURN[..], &["session_info model"], &REPLY, &[done]].concat(),
    );
}

#[test]
fn a_subagent_has_its_own_timeline() {
    let replay = replay(&SUBAGENT, None);
    assert_settled(&replay);
    assert_eq!(
        labels(&replay.outputs),
        [
            &USER_TURN[..],
            &["session_info id model", "started tool Agent"],
            &["subagent InProgress", "subagent user Completed"],
            &["subagent tool Read InProgress"],
            &["subagent tool Read Completed"],
            &["subagent assistant Completed", "subagent Completed"],
            &["completed tool Agent"],
            &REPLY,
            &["turn_completed Completed"],
        ]
        .concat()
    );
    let (item, call) = replay.tool_calls()[0];
    assert_eq!(call.title, "Find the magic word");
    let [subagent] = &replay.state.subagents[..] else {
        panic!("{:?}", replay.state.subagents);
    };
    assert_eq!(subagent.subagent.call, item.id);
    let prompt = call.input["prompt"].as_str().unwrap();
    assert!(
        matches!(&subagent.items[0].kind, ItemKind::UserMessage { content }
            if *content == [ContentBlock::Text { text: prompt.into() }])
    );
    let turn_id = Some(subagent.subagent.turn_id);
    assert!(subagent.items.iter().all(|item| item.turn_id == turn_id));
    assert!(
        replay
            .state
            .items
            .iter()
            .all(|item| item.turn_id != turn_id)
    );
}

#[test]
fn a_background_subagent_works_on_after_its_call() {
    let replay = replay(&SUBAGENT_BACKGROUND, None);
    assert_settled(&replay);
    let labels = labels(&replay.outputs);
    let at = |label: &str| labels.iter().position(|l| l == label).expect(label);
    assert!(at("subagent InProgress") < at("completed tool Agent"));
    assert!(at("completed assistant") < at("subagent tool Read InProgress"));
    assert!(at("subagent tool Read Completed") < at("subagent reasoning Completed"));
    assert!(at("subagent assistant Completed") < at("subagent Completed"));
    let [subagent] = &replay.state.subagents[..] else {
        panic!("{:?}", replay.state.subagents);
    };
    assert_eq!(subagent.items.len(), 4);
    assert_eq!(replay.assistant_texts().len(), 2);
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
fn background_commands_say_how_they_ended() {
    let replay = replay(&BACKGROUND_COMMAND, None);
    assert_settled(&replay);
    let ended = |label: &str, exit_code, duration_ms| BackgroundEnded {
        label: label.into(),
        tool: ToolKind::Shell,
        exit_code,
        duration_ms: Some(duration_ms),
    };
    let ends = background_ends(&replay.outputs);
    let ends: Vec<_> = (ends.into_iter())
        .map(|(item, ended)| (item.turn_id, item.status, ended.clone()))
        .collect();
    assert_eq!(
        ends,
        [
            (
                None,
                ItemStatus::Completed,
                ended("Build the app", None, 6131)
            ),
            (
                None,
                ItemStatus::Failed,
                ended("Run the tests", Some(3), 12144)
            ),
        ]
    );
    let labels = labels(&replay.outputs);
    let at = labels.iter().position(|l| l == "completed background");
    assert_eq!(labels[at.unwrap() + 1], "turn_started");
    assert_eq!(labels[at.unwrap() - 1], "background finished");
    for task in ["Build the app", "Run the tests"] {
        assert!(labels.contains(&format!("background started {task}")));
    }
    assert!(replay.state.background.is_empty());
}

#[test]
fn only_the_agents_own_background_work_is_told_of() {
    let ended = |id: &str| {
        json!({
            "type": "system",
            "subtype": "task_notification",
            "tool_use_id": id,
            "status": "completed",
            "usage": { "duration_ms": 2000 },
        })
        .to_string()
    };
    let mut parser = delegating(false);
    assert!(background_ends(&parser.line(&ended("a")).outputs).is_empty());

    let mut parser = delegating(true);
    let call =
        json!({ "type": "tool_use", "id": "b", "name": "Bash", "input": { "command": "ls" } });
    parser.line(&message(Some("a"), "m2", call));
    let nested = json!({
        "type": "system",
        "subtype": "task_started",
        "tool_use_id": "b",
        "task_type": "local_bash",
        "is_backgrounded": true,
    });
    parser.line(&nested.to_string());
    assert!(background_ends(&parser.line(&ended("b")).outputs).is_empty());

    let outputs = parser.line(&ended("a")).outputs;
    let [(item, end)] = background_ends(&outputs)[..] else {
        panic!("{outputs:?}");
    };
    assert_eq!(item.turn_id, parser.turn.as_ref().map(|turn| turn.id));
    assert_eq!((end.tool, end.duration_ms), (ToolKind::Task, Some(2000)));
    assert_eq!(end.label, "Agent");
    assert!(background_ends(&parser.line(&ended("a")).outputs).is_empty());
}

#[test]
fn a_background_task_is_listed_and_stopped_by_its_call() {
    assert!(delegating(false).background.is_empty());

    let mut parser = delegating(true);
    let call = parser.turn.as_ref().unwrap().tools["a"];
    let other = parser.stop_background(ItemId::generate());
    assert!(other.stdin.is_empty());
    let [stop] = &parser.stop_background(call).stdin[..] else {
        panic!("no request");
    };
    let stop: Value = serde_json::from_str(stop).unwrap();
    assert_eq!(
        stop["request"],
        json!({ "subtype": "stop_task", "task_id": "t-a" })
    );

    let started = |background: bool| {
        json!({
            "type": "system",
            "subtype": "task_started",
            "task_id": "t-b",
            "tool_use_id": "a",
            "task_type": "local_agent",
            "is_backgrounded": background,
        })
        .to_string()
    };
    let foreground = labels(&parser.line(&started(false)).outputs);
    assert!(foreground.contains(&"background finished".to_owned()));
    assert!(parser.stop_background(call).stdin.is_empty());
    let again = labels(&parser.line(&started(true)).outputs);
    assert!(again.contains(&"background started Agent".to_owned()));
    assert!(parser.stop_background(call).stdin[0].contains("t-b"));
}

fn goals(outputs: &[HarnessOutput]) -> Vec<Option<&Goal>> {
    (outputs.iter())
        .filter_map(|output| match output {
            HarnessOutput::Event(ThreadEvent::GoalUpdated { goal, .. }) => Some(goal.as_ref()),
            _ => None,
        })
        .collect()
}

fn checks(outputs: &[HarnessOutput]) -> Vec<(Option<TurnId>, &GoalCheck)> {
    (outputs.iter())
        .filter_map(|output| match output {
            HarnessOutput::Event(ThreadEvent::ItemCompleted(item)) => Some(item),
            _ => None,
        })
        .filter_map(|item| match &item.kind {
            ItemKind::GoalChecked(check) => Some((item.turn_id, check)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_goal_is_followed_until_the_log_says_it_is_met() {
    let replay = replay(&GOAL, None);
    assert_eq!(
        replay.outcomes(),
        [TurnOutcome::Completed, TurnOutcome::Completed]
    );
    let [Some(set), Some(checked), None] = goals(&replay.outputs)[..] else {
        panic!("{:?}", goals(&replay.outputs));
    };
    assert!(
        set.condition
            .starts_with("The files one.txt and two.txt exist")
    );
    assert_eq!((set.checks, &set.reason), (0, &None));
    assert_eq!((checked.checks, &checked.condition), (1, &set.condition));
    let reason = checked.reason.as_deref().unwrap();
    assert!(reason.starts_with("Only one.txt exists"), "{reason}");

    let [(first, not_met), (last, met)] = checks(&replay.outputs)[..] else {
        panic!("{:?}", checks(&replay.outputs));
    };
    assert_eq!(not_met.verdict, GoalVerdict::NotMet);
    assert_eq!(not_met.reason.as_deref(), Some(reason));
    assert_eq!(met.verdict, GoalVerdict::Met);
    assert_eq!((met.checks, met.duration_ms), (Some(2), Some(13411)));
    assert!(first.is_some() && first == last, "both in the goal's turn");
    let texts = replay.assistant_texts();
    assert!(
        !texts.iter().any(|text| text.starts_with("Goal set")),
        "{texts:?}"
    );
    assert_eq!(
        texts.last(),
        Some(&"No goal set. Usage: `/goal <condition>`")
    );
}

fn answered(text: &str) -> String {
    json!({
        "type": "assistant",
        "message": { "id": "c", "content": [{ "type": "text", "text": text }] },
        "local_command_source": "",
    })
    .to_string()
}

fn ended() -> String {
    json!({ "type": "result", "subtype": "success" }).to_string()
}

fn logged(status: Value) -> String {
    let mut attachment = json!({ "type": "goal_status", "condition": "It works" });
    (attachment.as_object_mut().unwrap()).extend(status.as_object().unwrap().clone());
    json!({ "type": "attachment", "attachment": attachment }).to_string()
}

fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

fn pursuing() -> Parser {
    let mut parser = Parser::new(SessionId::generate(), Some("a".into()));
    parser.send(ItemId::generate(), text("/goal It works"), None);
    let set = parser.line(&answered("Goal set: It works"));
    assert_eq!(goals(&set.outputs).len(), 1);
    assert_eq!(labels(&set.outputs), ["goal"], "no message");
    parser
}

#[test]
fn a_turn_ends_once_the_goals_verdict_is_known() {
    let mut parser = pursuing();
    let held = parser.line(&ended());
    assert!(held.lookup.is_some() && held.outputs.is_empty());
    let failed = logged(json!({ "met": false, "failed": true, "reason": "Can't" }));
    let found = parser.looked_up(Some(failed));
    assert_eq!(
        labels(&found.outputs),
        [
            "goal",
            "completed goal Impossible",
            "turn_completed Completed"
        ]
    );

    // Without one the goal goes on.
    let mut parser = pursuing();
    parser.line(&ended());
    let found = parser.looked_up(None);
    assert_eq!(labels(&found.outputs), ["turn_completed Completed"]);
    assert!(parser.goal.is_some());

    // Neither does what comes next wait for it.
    let mut parser = pursuing();
    parser.line(&ended());
    let next = json!({
        "type": "stream_event",
        "event": { "type": "message_start", "message": { "id": "m" } },
    });
    assert_eq!(
        labels(&parser.line(&next.to_string()).outputs),
        ["turn_completed Completed", "turn_started"]
    );
}

#[test]
fn a_turn_that_gave_up_on_its_goal_ends_at_once() {
    let mut parser = pursuing();
    let told = json!({
        "type": "user",
        "message": { "content": [{
            "type": "text",
            "text": "Stop hook feedback:\n[It works]: It doesn't.",
        }] },
        "goal_not_met": true,
    });
    parser.line(&told.to_string());
    let end = parser.line(&ended());
    assert!(end.lookup.is_none());
    assert_eq!(labels(&end.outputs), ["turn_completed Completed"]);
    assert_eq!(parser.goal.as_ref().unwrap().checks, 1);
}

#[test]
fn clearing_a_goal_stops_its_turn_and_shows_nothing_of_the_command() {
    let mut parser = pursuing();
    let cleared = parser.clear_goal();
    assert_eq!(goals(&cleared.outputs), [None]);
    let [clear, interrupt] = &cleared.stdin[..] else {
        panic!("{:?}", cleared.stdin);
    };
    assert_eq!(json(clear)["message"]["content"][0]["text"], "/goal clear");
    assert_eq!(json(interrupt)["request"]["subtype"], "interrupt");
    assert!(parser.clear_goal().stdin.is_empty(), "already on its way");

    let end = parser.line(&ended());
    assert_eq!(labels(&end.outputs), ["turn_completed Interrupted"]);
    // The user's next message is sent before Claude gets to the command.
    parser.send(ItemId::generate(), text("Next"), None);
    assert!(
        parser
            .line(&answered("Goal cleared: It works"))
            .outputs
            .is_empty()
    );
    assert!(
        parser.line(&ended()).outputs.is_empty(),
        "not the message's"
    );
    assert_eq!(
        labels(&parser.line(&ended()).outputs),
        ["turn_completed Completed"]
    );
}

#[test]
fn a_goal_goes_with_the_message_that_set_it() {
    let mut parser = pursuing();
    let message = parser.last_message.unwrap();
    parser.interrupt();
    parser.line(&ended());
    assert_eq!(parser.forget(ItemId::generate()).stdin.len(), 1);
    let forgotten = parser.forget(message);
    assert_eq!(forgotten.stdin.len(), 2);
    assert_eq!(goals(&forgotten.outputs), [None]);
}

#[test]
fn a_resumed_conversation_still_has_its_goal() {
    let mut fresh = Parser::new(SessionId::generate(), None);
    assert!(fresh.start().lookup.is_none());
    let mut parser = Parser::new(SessionId::generate(), None).continuing(Some("a".into()));
    assert!(parser.start().lookup.is_some());
    let active = logged(json!({ "met": false, "reason": "One fails" }));
    let found = parser.looked_up(Some(active));
    let [Some(goal)] = goals(&found.outputs)[..] else {
        panic!("{:?}", found.outputs);
    };
    assert_eq!(goal.condition, "It works");
    assert_eq!(goal.reason.as_deref(), Some("One fails"));
}

fn delegating(background: bool) -> Parser {
    let mut parser = Parser::new(SessionId::generate(), None);
    let call =
        json!({ "type": "tool_use", "id": "a", "name": "Agent", "input": { "prompt": "Go" } });
    parser.line(&message(None, "m1", call));
    let started = json!({
        "type": "system",
        "subtype": "task_started",
        "task_id": "t-a",
        "tool_use_id": "a",
        "task_type": "local_agent",
        "is_backgrounded": background,
    });
    parser.line(&started.to_string());
    parser
}

fn message(parent: Option<&str>, id: &str, block: Value) -> String {
    json!({
        "type": "assistant",
        "parent_tool_use_id": parent,
        "message": { "id": id, "content": [block] },
    })
    .to_string()
}

#[test]
fn the_turns_end_stops_only_what_it_waited_for() {
    let result = json!({ "type": "result", "subtype": "error", "is_error": true }).to_string();
    let call =
        json!({ "type": "tool_use", "id": "b", "name": "Bash", "input": { "command": "ls" } });

    let mut parser = delegating(false);
    parser.line(&message(Some("a"), "m2", call.clone()));
    assert_eq!(
        labels(&parser.line(&result).outputs),
        [
            "completed tool Agent Failed",
            "subagent tool Bash Failed",
            "subagent Failed",
            "turn_completed Failed"
        ]
    );

    let mut parser = delegating(true);
    parser.line(&message(Some("a"), "m2", call));
    assert_eq!(
        labels(&parser.line(&result).outputs),
        ["completed tool Agent Failed", "turn_completed Failed"]
    );
    let late = json!({ "type": "text", "text": "done" });
    let late = parser.line(&message(Some("a"), "m3", late));
    assert_eq!(labels(&late.outputs), ["subagent assistant Completed"]);
    let stopped = json!({
        "type": "system",
        "subtype": "task_notification",
        "tool_use_id": "a",
        "status": "stopped",
    });
    assert_eq!(
        labels(&parser.line(&stopped.to_string()).outputs),
        [
            "subagent tool Bash Interrupted",
            "subagent Interrupted",
            "background finished",
            "completed background Interrupted"
        ]
    );
}

#[test]
fn subagents_start_their_own_and_ask_for_their_calls() {
    let mut parser = delegating(false);
    let call = json!({ "type": "tool_use", "id": "b", "name": "Agent", "input": {} });
    let outputs = parser.line(&message(Some("a"), "m2", call)).outputs;
    let nested = match &outputs[..] {
        [HarnessOutput::Event(ThreadEvent::SubagentItem { item, .. })] => item.id,
        other => panic!("{other:?}"),
    };
    let call =
        json!({ "type": "tool_use", "id": "c", "name": "Bash", "input": { "command": "ls" } });
    let outputs = parser.line(&message(Some("b"), "m3", call)).outputs;
    let asking = match &outputs[..] {
        [
            HarnessOutput::Event(ThreadEvent::SubagentUpdated(subagent)),
            HarnessOutput::Event(ThreadEvent::SubagentItem { call, item }),
        ] => {
            assert_eq!((subagent.call, *call), (nested, nested));
            item.id
        }
        other => panic!("{other:?}"),
    };
    let request = json!({
        "type": "control_request",
        "request_id": "r",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "input": { "command": "ls" },
            "tool_use_id": "c",
        },
    });
    let outputs = parser.line(&request.to_string()).outputs;
    assert!(matches!(&outputs[..],
        [HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))]
            if approval.item_id == Some(asking)));
}

fn assert_settled(replay: &Replay) {
    assert!(replay.deltas_applied, "a delta missed its item");
    assert!(replay.state.active_turn.is_none());
    assert!(replay.state.pending_approvals.is_empty());
    assert!(
        replay
            .state
            .items
            .iter()
            .all(|i| i.status != ItemStatus::InProgress),
        "{:#?}",
        replay.state.items
    );
    assert!(
        replay
            .state
            .subagents
            .iter()
            .all(|s| !s.subagent.is_running())
    );
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn plain_answers_stream_into_one_item_per_block() {
    let replay = replay(&PLAIN, None);
    assert_settled(&replay);
    assert_eq!(replay.assistant_texts(), ["hello", "bye"]);
    assert_eq!(replay.outcomes(), [TurnOutcome::Completed; 2]);
    assert!(matches!(replay.kinds()[0], ItemKind::UserMessage { .. }));
    assert_eq!(
        replay.session_infos(),
        [(
            Some("d9b5850d-dcfa-471e-aca6-32d45f1051ab"),
            Some("claude-haiku-5-5")
        )]
    );
    let costs = replay.costs();
    assert!(approx(costs[0], 0.0024051800000000003));
    assert!(approx(costs[0] + costs[1], 0.0046686));
    assert_eq!(replay.state.usage.output_tokens, 8);
}

#[test]
fn tool_calls_complete_with_their_results() {
    let replay = replay(&TOOL, None);
    assert_settled(&replay);
    let calls = replay.tool_calls();
    assert_eq!(calls.len(), 2);
    let (item, call) = calls[0];
    assert_eq!(item.status, ItemStatus::Completed);
    assert_eq!(call.tool, ToolKind::Read);
    assert_eq!(call.title, "/tmp/repo/README.md");
    assert!(call.output.as_deref().unwrap().contains("# Demo"));
    let (item, call) = calls[1];
    assert_eq!(item.status, ItemStatus::Failed);
    assert!(
        call.output
            .as_deref()
            .unwrap()
            .contains("File does not exist")
    );
    assert_eq!(replay.outcomes(), [TurnOutcome::Completed; 2]);
}

#[test]
fn approvals_answer_with_control_responses() {
    let replay = replay(&APPROVAL, None);
    assert_settled(&replay);
    let approvals = replay.approvals();
    let decisions: Vec<_> = approvals.iter().map(|(_, d)| *d).collect();
    assert_eq!(
        decisions,
        [
            ApprovalDecision::Allow,
            ApprovalDecision::Deny,
            ApprovalDecision::AllowForSession
        ]
    );
    let (approval, _) = approvals[0];
    assert_eq!(approval.title, "Bash: touch approved.txt");
    assert_eq!(
        approval.detail.as_deref(),
        Some("Create empty file approved.txt")
    );

    let calls = replay.tool_calls();
    let statuses: Vec<_> = calls.iter().map(|(i, _)| i.status).collect();
    assert_eq!(
        statuses,
        [
            ItemStatus::Completed,
            ItemStatus::Failed,
            ItemStatus::Completed,
            ItemStatus::Completed
        ]
    );
    assert_eq!(approval.item_id, Some(calls[0].0.id));
    assert_eq!(calls[0].1.tool, ToolKind::Shell);
    assert_eq!(calls[0].1.title, "touch approved.txt");
}

#[test]
fn interrupts_end_the_turn_as_interrupted() {
    let replay = replay(&INTERRUPT, None);
    assert_settled(&replay);
    assert_eq!(
        replay.outcomes(),
        [TurnOutcome::Interrupted, TurnOutcome::Completed]
    );
    assert!(
        !(replay.kinds().iter()).any(|k| matches!(k, ItemKind::Reasoning { .. })),
        "the recorded thinking is empty, so it leaves no items"
    );
    assert_eq!(replay.assistant_texts(), ["ok"]);
}

#[test]
fn a_message_taken_back_is_rewound_by_its_id() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let message = ItemId::generate();
    let sent = parser.send(message, text_content("hi"), None);
    assert_eq!(json(&sent.stdin[0])["uuid"], json!(message));
    parser.interrupt();
    parser.line(r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#);
    let forgotten = parser.forget(message);
    assert!(forgotten.outputs.is_empty());
    assert_eq!(
        json(&forgotten.stdin[0]),
        json!({
            "type": "control_request",
            "request_id": "kune_2",
            "request": { "subtype": "rewind_conversation", "target_message_uuid": message },
        })
    );
}

#[test]
fn interrupt_survives_a_final_assistant_line_and_success_result() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let mut outputs = parser
        .send(ItemId::generate(), text_content("hi"), None)
        .outputs;
    parser.interrupt();
    for line in [
        r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"partial"}]}}"#,
        r#"{"type":"result","subtype":"success"}"#,
    ] {
        outputs.extend(parser.line(line).outputs);
    }
    let replay = apply(outputs);
    assert_settled(&replay);
    assert_eq!(replay.assistant_texts(), ["partial"]);
    assert_eq!(replay.outcomes(), [TurnOutcome::Interrupted]);
    let turn = replay.state.items[0].turn_id.unwrap();
    assert!(replay.state.interrupted_turns.contains(&turn));
}

#[test]
fn thinking_gets_an_item_only_with_text_and_cut_off_items_are_interrupted() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let mut outputs = parser
        .send(ItemId::generate(), text_content("hi"), None)
        .outputs;
    let stream = |event: Value| json!({ "type": "stream_event", "event": event }).to_string();
    let block = |index: usize, block: Value| {
        stream(json!({ "type": "content_block_start", "index": index, "content_block": block }))
    };
    let delta = |index: usize, delta: Value| {
        stream(json!({ "type": "content_block_delta", "index": index, "delta": delta }))
    };
    let assistant = |block: Value| {
        json!({ "type": "assistant", "message": { "id": "m1", "content": [block] } }).to_string()
    };
    let thinking = |text: &str| json!({ "type": "thinking", "thinking": text });
    let lines = [
        stream(json!({ "type": "message_start", "message": { "id": "m1" } })),
        block(0, thinking("")),
        delta(0, json!({ "type": "thinking_delta", "thinking": "hmm" })),
        assistant(thinking("hmm")),
        block(1, thinking("")),
        delta(1, json!({ "type": "thinking_delta", "thinking": "" })),
        delta(1, json!({ "type": "signature_delta", "signature": "abc" })),
        assistant(thinking("")),
        block(2, json!({ "type": "text", "text": "" })),
        delta(2, json!({ "type": "text_delta", "text": "par" })),
    ];
    for line in &lines {
        outputs.extend(parser.line(line).outputs);
    }
    let interrupt = parser.interrupt();
    assert_eq!(json(&interrupt.stdin[0])["request"]["subtype"], "interrupt");
    let result = r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#;
    outputs.extend(parser.line(result).outputs);

    assert_eq!(
        labels(&outputs),
        [
            "turn_started",
            "completed user",
            "started reasoning",
            "delta",
            "completed reasoning",
            "started assistant",
            "delta",
            "completed assistant Interrupted",
            "turn_completed Interrupted",
        ]
    );
    let replay = apply(outputs);
    assert_settled(&replay);
    assert_eq!(
        replay.state.items[1].kind,
        ItemKind::Reasoning { text: "hmm".into() }
    );
    assert_eq!(replay.assistant_texts(), ["par"]);
}

#[test]
fn steers_show_where_claude_takes_them_in() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let tool_use = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 3"}}]}}"#;
    let mut outputs = feed(&mut parser, &[tool_use]);
    let steer = |parser: &mut Parser, text: &str| {
        let actions = parser.steer(ItemId::generate(), text_content(text));
        assert!(actions.outputs.is_empty());
        json(&actions.stdin[0])
    };
    let a = steer(&mut parser, "a");
    let b = steer(&mut parser, "b");
    assert_eq!(a["message"]["content"][0]["text"], "a");
    let replay = |sent: &Value| {
        json!({ "type": "user", "message": sent["message"], "isReplay": true }).to_string()
    };
    let tool_result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#;
    for line in [tool_result, &replay(&b), &replay(&a)] {
        outputs.extend(parser.line(line).outputs);
    }
    let late = steer(&mut parser, "c");
    for line in [
        r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"done"}]}}"#,
        DONE,
        r#"{"type":"system","subtype":"init"}"#,
        &replay(&late),
        r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"text","text":"ok"}]}}"#,
        DONE,
    ] {
        outputs.extend(parser.line(line).outputs);
    }
    assert_eq!(
        labels(&outputs),
        [
            "turn_started",
            "completed user",
            "started tool Bash",
            "completed tool Bash",
            "completed user",
            "completed user",
            "completed assistant",
            "turn_completed Completed",
            "turn_started",
            "completed user",
            "completed assistant",
            "turn_completed Completed",
        ]
    );
    let replay = apply(outputs);
    assert_settled(&replay);
    let users: Vec<_> = (replay.state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::UserMessage { content } => Some(content.clone()),
            _ => None,
        })
        .collect();
    let texts = ["go", "b", "a", "c"].map(text_content);
    assert_eq!(users, texts);
}

fn text_content(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

#[test]
fn interrupting_a_pending_approval_denies_it() {
    let replay = replay(&INTERRUPT_APPROVAL, None);
    assert_settled(&replay);
    let approvals = replay.approvals();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].1, ApprovalDecision::Deny);
    assert_eq!(replay.tool_calls()[0].0.status, ItemStatus::Failed);
    assert_eq!(
        replay.outcomes(),
        [TurnOutcome::Interrupted, TurnOutcome::Completed]
    );
}

#[test]
fn api_errors_become_error_items_and_fail_the_turn() {
    let replay = replay(&ERROR, None);
    assert_settled(&replay);
    assert!(replay.kinds().iter().any(|k| matches!(
        k,
        ItemKind::Error { message } if message.contains("no-such-model-kune")
    )));
    assert_eq!(replay.outcomes(), [TurnOutcome::Failed]);
    assert_eq!(replay.costs(), [0.0]);
}

#[test]
fn resumed_sessions_count_only_their_own_cost() {
    let id = "d9b5850d-dcfa-471e-aca6-32d45f1051ab";
    let replay = replay(&RESUME, Some(id));
    assert_settled(&replay);
    assert_eq!(replay.session_infos(), [(None, Some("claude-haiku-5-5"))]);
    assert_eq!(replay.assistant_texts(), ["hello bye"]);
    assert!(approx(replay.costs()[0], 0.0009342900000000001));
}

#[test]
fn unrecognized_lines_are_skipped() {
    let mut parser = Parser::new(SessionId::generate(), None);
    for line in [
        "not json",
        r#"{"type":"something_new","x":1}"#,
        r#"{"type":"system","subtype":"status","status":"requesting"}"#,
        r#"{"type":"stream_event","event":{"type":"brand_new"}}"#,
    ] {
        let actions = parser.line(line);
        assert!(
            actions.outputs.is_empty() && actions.stdin.is_empty(),
            "{line}"
        );
    }
}

#[test]
fn unsupported_control_requests_get_an_error_reply() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let actions = parser.line(
        r#"{"type":"control_request","request_id":"r1","request":{"subtype":"mcp_message"}}"#,
    );
    assert!(actions.outputs.is_empty());
    let reply = json(&actions.stdin[0]);
    assert_eq!(reply["response"]["subtype"], "error");
    assert_eq!(reply["response"]["request_id"], "r1");
}

const COMPACTING: &str = r#"{"type":"system","subtype":"status","status":"compacting"}"#;
const DONE: &str = r#"{"type":"result","subtype":"success","is_error":false,"usage":{}}"#;

fn feed(parser: &mut Parser, lines: &[&str]) -> Vec<HarnessOutput> {
    let mut outputs = parser
        .send(ItemId::generate(), text_content("go"), None)
        .outputs;
    for line in lines {
        outputs.extend(parser.line(line).outputs);
    }
    outputs
}

fn compactions(replay: &Replay) -> Vec<(ItemStatus, &Compaction)> {
    (replay.state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::Compaction(compaction) => Some((item.status, compaction)),
            _ => None,
        })
        .collect()
}

#[test]
fn compaction_shows_while_running_and_measures_what_it_left() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let outputs = feed(
        &mut parser,
        &[
            COMPACTING,
            r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":182000}}"#,
            r#"{"type":"system","subtype":"status","status":null}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1","usage":{"input_tokens":10,"cache_read_input_tokens":23990}}}}"#,
            DONE,
        ],
    );
    assert_eq!(
        labels(&outputs),
        [
            "turn_started",
            "completed user",
            "started compaction",
            "completed compaction",
            "completed compaction",
            "turn_completed Completed",
        ]
    );
    let replay = apply(outputs);
    let compactions = compactions(&replay);
    assert_eq!(
        compactions,
        [(
            ItemStatus::Completed,
            &Compaction {
                trigger: Some(CompactionTrigger::Manual),
                tokens_before: Some(182000),
                tokens_after: Some(24000),
            }
        )]
    );
    assert!(replay.state.items[1].completed_at.is_some());
}

#[test]
fn a_manual_compaction_reports_what_it_left_without_another_call() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let outputs = feed(
        &mut parser,
        &[
            COMPACTING,
            r#"{"type":"system","subtype":"status","status":null,"compact_result":"success"}"#,
            r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":52321,"post_tokens":10879}}"#,
            DONE,
        ],
    );
    let replay = apply(outputs);
    assert_eq!(
        compactions(&replay),
        [(
            ItemStatus::Completed,
            &Compaction {
                trigger: Some(CompactionTrigger::Manual),
                tokens_before: Some(52321),
                tokens_after: Some(10879),
            }
        )]
    );
    let reported: Vec<u64> = (replay.events())
        .filter_map(|e| match e {
            ThreadEvent::ContextUpdated { context, .. } => Some(context.used_tokens),
            _ => None,
        })
        .collect();
    assert_eq!(reported, [10879]);
}

#[test]
fn an_unfinished_compaction_fails_with_its_turn() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let outputs = feed(&mut parser, &[COMPACTING, COMPACTING, DONE]);
    let replay = apply(outputs);
    assert_eq!(
        compactions(&replay),
        [(ItemStatus::Failed, &Compaction::default())]
    );
}

const ASK_REQUEST: &str = r#"{"type":"control_request","request_id":"q1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Which database?","header":"Database","options":[{"label":"SQLite","description":"Embedded"},{"label":"Postgres"}],"multiSelect":false},{"question":"Which features?","header":"Features","options":[{"label":"Auth"},{"label":"Sync"}],"multiSelect":true}]},"permission_suggestions":[]}}"#;

#[test]
fn questions_come_as_an_approval_and_answers_go_back_in_the_input() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let actions = parser.line(ASK_REQUEST);
    assert!(actions.stdin.is_empty());
    let [HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))] = &actions.outputs[..]
    else {
        panic!("expected one approval: {:?}", actions.outputs);
    };
    assert_eq!(approval.title, "Which database?");
    assert_eq!(approval.questions.len(), 2);
    assert_eq!(approval.questions[0].header.as_deref(), Some("Database"));
    assert_eq!(
        approval.questions[0].options[0].description.as_deref(),
        Some("Embedded")
    );
    assert!(approval.questions[1].multi_select);

    let answers = vec![
        vec!["Postgres".to_owned()],
        vec!["Auth".to_owned(), "Sync".to_owned()],
    ];
    let actions = parser.resolve(approval.id, ApprovalDecision::Allow, answers);
    let reply = json(&actions.stdin[0]);
    assert_eq!(reply["response"]["request_id"], "q1");
    let response = &reply["response"]["response"];
    assert_eq!(response["behavior"], "allow");
    assert_eq!(
        response["updatedInput"]["questions"][0]["header"],
        "Database"
    );
    assert_eq!(
        response["updatedInput"]["answers"],
        json!({ "Which database?": "Postgres", "Which features?": "Auth, Sync" })
    );
}

#[test]
fn answers_are_kept_on_the_question_call() {
    let mut parser = Parser::new(SessionId::generate(), None);
    parser.send(ItemId::generate(), text_content("ask me"), None);
    parser.line(
        r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"AskUserQuestion","input":{"questions":[{"question":"Which?","options":[{"label":"A"},{"label":"B"}]}]}}]}}"#,
    );
    let actions = parser.line(
        r#"{"type":"control_request","request_id":"q1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"t1","input":{"questions":[{"question":"Which?","options":[{"label":"A"},{"label":"B"}]}]}}}"#,
    );
    let [HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))] = &actions.outputs[..]
    else {
        panic!("expected one approval");
    };
    assert!(approval.item_id.is_some());
    parser.resolve(approval.id, ApprovalDecision::Allow, vec![vec!["B".into()]]);
    let actions = parser.line(
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"answered"}]}}"#,
    );
    let [HarnessOutput::Event(ThreadEvent::ItemCompleted(item))] = &actions.outputs[..] else {
        panic!("expected the call to complete: {:?}", actions.outputs);
    };
    let ItemKind::ToolCall(call) = &item.kind else {
        panic!("expected a tool call");
    };
    assert_eq!(call.tool, ToolKind::Question);
    assert_eq!(call.input["answers"], json!({ "Which?": "B" }));
}

#[test]
fn an_approval_says_why_and_whether_a_yes_can_last() {
    let ask = |extra: Value| {
        let mut request = json!({
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "input": { "command": "cd out && rm -f sheets/*" },
        });
        let fields = request.as_object_mut().unwrap();
        fields.extend(extra.as_object().unwrap().clone());
        let line = json!({ "type": "control_request", "request_id": "r", "request": request });
        let actions = Parser::new(SessionId::generate(), None).line(&line.to_string());
        match &actions.outputs[..] {
            [HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))] => approval.clone(),
            other => panic!("expected one approval: {other:?}"),
        }
    };
    let why = "Dangerous rm operation on 'sheets/*'";
    let guarded = ask(json!({ "decision_reason": why, "permission_suggestions": [] }));
    assert_eq!(guarded.reason.as_deref(), Some(why));
    assert!(!guarded.can_allow_for_session());

    let rule = json!({ "type": "addRules", "rules": [], "behavior": "allow" });
    let plain = ask(json!({ "permission_suggestions": [rule] }));
    assert_eq!(plain.reason, None);
    assert!(plain.can_allow_for_session());
}

#[test]
fn skipped_questions_are_denied() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let actions = parser.line(ASK_REQUEST);
    let [HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))] = &actions.outputs[..]
    else {
        panic!("expected one approval");
    };
    let actions = parser.resolve(approval.id, ApprovalDecision::Deny, Vec::new());
    let response = &json(&actions.stdin[0])["response"]["response"];
    assert_eq!(response["behavior"], "deny");
    assert_eq!(response["message"], SKIPPED);
}

#[test]
fn tools_map_to_kinds_and_titles() {
    assert_eq!(tool_kind("AskUserQuestion"), ToolKind::Question);
    let ask = json!({ "questions": [{ "question": "Which one?", "options": [] }] });
    assert_eq!(tool_title("AskUserQuestion", &ask), "Which one?");
    assert_eq!(tool_kind("MultiEdit"), ToolKind::Edit);
    assert_eq!(tool_kind("Glob"), ToolKind::Search);
    assert_eq!(tool_kind("Agent"), ToolKind::Task);
    assert_eq!(tool_kind("WebFetch"), ToolKind::Fetch);
    assert_eq!(tool_kind("TodoWrite"), ToolKind::Other);
    let input = json!({ "command": "cargo test\ncargo clippy" });
    assert_eq!(tool_title("Bash", &input), "cargo test");
    assert_eq!(tool_title("Bash", &json!({})), "Bash");
    assert_eq!(tool_title("TodoWrite", &input), "TodoWrite");
}

#[test]
fn allow_for_session_prefers_rules_and_falls_back_to_other_suggestions() {
    let set_mode = || json(r#"{"type":"setMode","mode":"acceptEdits","destination":"session"}"#);
    let add_dirs =
        || json(r#"{"type":"addDirectories","directories":["/tmp"],"destination":"session"}"#);
    let add_rules = || {
        json(
            r#"{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"touch a"}],"behavior":"allow","destination":"localSettings"}"#,
        )
    };
    let types = |kept: Vec<Value>| -> Vec<String> {
        assert!(kept.iter().all(|s| s["destination"] == "session"));
        (kept.iter())
            .map(|s| s["type"].as_str().unwrap().to_owned())
            .collect()
    };

    let shell = session_permissions(vec![add_rules(), add_dirs(), set_mode()]);
    assert_eq!(types(shell), ["addRules"]);
    let edit = session_permissions(vec![set_mode()]);
    assert_eq!(types(edit), ["setMode"]);
    let outside = session_permissions(vec![add_dirs()]);
    assert_eq!(types(outside), ["addDirectories"]);
}

const SUGGESTED: &str = r#"{"type":"prompt_suggestion","suggestion":"now step 3, briefly","uuid":"u","session_id":"s","written_at":"2026-12-19T00:58:00.000Z"}"#;

#[test]
fn a_suggestion_follows_the_turn_that_completed() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let outputs = feed(&mut parser, &[DONE, SUGGESTED]);
    let state = apply(outputs).state;
    let suggestion = state.suggestion.unwrap();
    assert_eq!(suggestion.text, "now step 3, briefly");
    assert_eq!(Some(suggestion.turn_id), state.items[0].turn_id);
    assert_eq!(state.active_turn, None);
}

#[test]
fn suggestions_that_follow_no_completed_turn_are_dropped() {
    let mut fresh = Parser::new(SessionId::generate(), None);
    assert!(fresh.line(SUGGESTED).outputs.is_empty());

    let mut running = Parser::new(SessionId::generate(), None);
    feed(&mut running, &[DONE]);
    feed(&mut running, &[]);
    assert!(running.line(SUGGESTED).outputs.is_empty());

    let failed =
        r#"{"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}"#;
    let mut parser = Parser::new(SessionId::generate(), None);
    feed(&mut parser, &[DONE]);
    feed(&mut parser, &[failed]);
    assert!(parser.line(SUGGESTED).outputs.is_empty());

    feed(&mut parser, &[]);
    parser.interrupt();
    parser.line(DONE);
    assert!(parser.line(SUGGESTED).outputs.is_empty());

    feed(&mut parser, &[DONE]);
    let blank = r#"{"type":"prompt_suggestion","suggestion":" "}"#;
    assert!(parser.line(blank).outputs.is_empty());
}

#[test]
fn history_goes_ahead_of_the_message_and_stays_out_of_its_item() {
    let mut parser = Parser::new(SessionId::generate(), None);
    let history = Some("what came before".to_owned());
    let sent = parser.send(ItemId::generate(), text_content("/review"), history);
    let line: Value = serde_json::from_str(&sent.stdin[0]).unwrap();
    assert_eq!(
        line["message"]["content"],
        json!([
            { "type": "text", "text": "what came before" },
            { "type": "text", "text": "/review" },
        ])
    );
    let item = (sent.outputs.iter()).find_map(|output| match output {
        HarnessOutput::Event(ThreadEvent::ItemCompleted(item)) => Some(&item.kind),
        _ => None,
    });
    let content = text_content("/review");
    assert_eq!(item, Some(&ItemKind::UserMessage { content }));
}

#[test]
fn a_conversation_claude_no_longer_has_is_lost() {
    // As Claude Code 2.1.353 answers `--resume` with an ID it doesn't know.
    let result = |extra: Value| {
        let mut line = json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "num_turns": 0,
        });
        for (key, value) in extra.as_object().unwrap() {
            line[key] = value.clone();
        }
        line.to_string()
    };
    let gone = "No conversation found with session ID: 0f0e";
    for (extra, lost) in [
        (
            json!({ "startup_failure_reason": "resume_target_not_found" }),
            true,
        ),
        (json!({ "errors": [gone] }), true),
        (json!({ "errors": ["Overloaded"] }), false),
    ] {
        let mut parser = Parser::new(SessionId::generate(), Some("0f0e".into()));
        parser.send(ItemId::generate(), text_content("hi"), None);
        let outputs = parser.line(&result(extra)).outputs;
        assert_eq!(outputs == [HarnessOutput::Lost], lost, "{outputs:?}");
    }
}
