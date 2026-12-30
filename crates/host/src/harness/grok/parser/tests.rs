use protocol::{Attachment, AttachmentKind, Effort, HostPath, Seq, ThreadId, ThreadState};

use super::*;

// What `grok agent stdio` printed, and what was written to its stdin.
struct Fixture {
    stdout: &'static str,
    stdin: &'static str,
}

macro_rules! fixture {
    ($name:literal) => {
        Fixture {
            stdout: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/grok/",
                $name,
                ".jsonl"
            )),
            stdin: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/grok/",
                $name,
                ".stdin.jsonl"
            )),
        }
    };
}

// The recordings ran here.
const CWD: &str = "C:\\repo";

struct Replay {
    outputs: Vec<HarnessOutput>,
    written: Vec<Value>,
    state: ThreadState,
}

impl Replay {
    fn texts(&self) -> Vec<&str> {
        (self.state.items.iter())
            .filter_map(|item| match &item.kind {
                ItemKind::AssistantMessage { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    // The thread's calls, or those of its subagents.
    fn calls(&self) -> Vec<(ItemStatus, &ToolCall)> {
        calls(&self.state.items)
    }

    fn outcomes(&self) -> Vec<(TurnOutcome, Usage)> {
        (self.events())
            .filter_map(|event| match event {
                ThreadEvent::TurnCompleted { outcome, usage, .. } => Some((*outcome, *usage)),
                _ => None,
            })
            .collect()
    }

    fn events(&self) -> impl Iterator<Item = &ThreadEvent> {
        self.outputs.iter().filter_map(|output| match output {
            HarnessOutput::Event(event) => Some(event),
            _ => None,
        })
    }

    fn wrote(&self, method: &str) -> Vec<&Value> {
        (self.written.iter())
            .filter(|line| line["method"] == method)
            .collect()
    }

    fn approvals(&self) -> Vec<&Approval> {
        (self.events())
            .filter_map(|event| match event {
                ThreadEvent::ApprovalRequested(approval) => Some(approval),
                _ => None,
            })
            .collect()
    }
}

fn calls(items: &[Item]) -> Vec<(ItemStatus, &ToolCall)> {
    (items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::ToolCall(call) => Some((item.status, call)),
            _ => None,
        })
        .collect()
}

fn json(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn said(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

fn parser(config: RunConfig, resume: Option<String>) -> Parser {
    Parser::new(SessionId::generate(), PathBuf::from(CWD), config, resume)
}

fn cheap() -> RunConfig {
    RunConfig {
        model: Some("composer-2.5".into()),
        ..RunConfig::default()
    }
}

// Feeds the recorded stdout through a parser, playing the user's part as the recording did: a
// message goes once Grok says it runs one, and what else Kune only asks for when the user does
// something just before what Grok answers it. Requests Kune makes must be the recording's, in its order and with its IDs; so must
// its answers to Grok's.
fn replay(fixture: &Fixture) -> Replay {
    replay_with(fixture, cheap())
}

fn replay_with(fixture: &Fixture, config: RunConfig) -> Replay {
    let recorded: Vec<Value> = fixture.stdin.lines().map(json).collect();
    let resume = (recorded.iter())
        .find(|line| line["method"] == "session/resume")
        .map(|line| line["params"]["sessionId"].as_str().unwrap().to_owned());
    let mut parser = parser(config, resume);
    let mut player = Player {
        outputs: Vec::new(),
        written: Vec::new(),
        steers: Vec::new(),
        messages: Vec::new(),
    };
    player.take(parser.start());
    let cancel_sent = recorded
        .iter()
        .position(|line| line["method"] == "session/cancel");
    let mut cancelled = false;
    let mut prompts = recorded
        .iter()
        .filter(|line| line["method"] == "session/prompt");
    let mut running = Value::Null;
    for line in fixture.stdout.lines() {
        let value = json(&player.steered(line));
        let from = player.outputs.len();
        // Turns Grok starts by itself have a prefix.
        let prompt = &value["params"]["runningPromptId"];
        if prompt.as_str().is_some_and(|id| id.len() == 36)
            && *prompt != running
            && value["params"]["sessionId"].as_str() == parser.grok_id.as_deref()
        {
            running = prompt.clone();
            player.act(&mut parser, prompts.next().unwrap());
        }
        // The user stops the turn before Grok says that it did.
        let ends = value["params"]["update"]["stop_reason"] == "cancelled"
            || value["params"]["state"] == "queued_for_next_turn";
        if cancel_sent.is_some() && !cancelled && ends {
            cancelled = true;
            player.take(parser.interrupt());
        }
        let answers = value
            .get("method")
            .is_none()
            .then(|| value["id"].as_i64())
            .flatten();
        if let Some(id) = answers.filter(|id| !parser.requests.contains_key(id)) {
            let request = (recorded.iter())
                .find(|line| line.get("method").is_some() && line["id"] == id)
                .unwrap();
            player.act(&mut parser, request);
        }
        // These are told of before they're answered.
        if value["params"]["update"]["task_snapshot"]["explicitly_killed"] == true {
            let request = (recorded.iter())
                .find(|line| line["method"] == "_x.ai/task/kill")
                .unwrap();
            player.act(&mut parser, request);
        }
        if value["method"] == "_x.ai/session/interjection" && player.steers.is_empty() {
            let request = (recorded.iter())
                .find(|line| line["method"] == "_x.ai/interject")
                .unwrap();
            player.act(&mut parser, request);
        }
        if value["params"]["state"] == "cancelled" {
            let request = (recorded.iter())
                .find(|line| line["method"] == "_x.ai/interject/withdraw")
                .unwrap();
            player.act(&mut parser, request);
        }
        player.take(parser.line(&player.steered(line)));
        let asked = player.outputs[from..]
            .iter()
            .find_map(|output| match output {
                HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval)) => {
                    Some(approval.clone())
                }
                _ => None,
            });
        if let Some(approval) = asked {
            player.decide(&mut parser, &approval, &recorded, &value["id"]);
        }
    }

    for line in &player.written {
        let same = |other: &&Value| {
            other["id"] == line["id"]
                && other.get("method").is_some() == line.get("method").is_some()
        };
        let Some(expected) = recorded.iter().find(same) else {
            panic!("not in the recording: {line}");
        };
        if line.get("method").is_none() {
            assert_eq!(line, expected);
            continue;
        }
        assert_eq!(line["method"], expected["method"]);
        for key in [
            "sessionId",
            "configId",
            "value",
            "methodId",
            "cwd",
            "taskId",
            "subagentId",
            "prompt",
            "text",
            "targetPromptIndex",
            "mode",
            "force",
        ] {
            assert_eq!(
                line["params"][key], expected["params"][key],
                "{key} of {line}"
            );
        }
    }
    player.finish()
}

struct Player {
    outputs: Vec<HarnessOutput>,
    written: Vec<Value>,
    // Kune's IDs for the messages it steered in, and for all it sent.
    steers: Vec<ItemId>,
    messages: Vec<ItemId>,
}

impl Player {
    fn take(&mut self, actions: Actions) {
        assert_eq!(actions.crash, None);
        self.written
            .extend(actions.stdin.iter().map(|line| json(line)));
        self.outputs.extend(actions.outputs);
    }

    // The line with Kune's ID for the steer in place of the recording's.
    fn steered(&self, line: &str) -> String {
        match self.steers.first() {
            Some(id) => line.replace("steer-1", &id.to_string()),
            None => line.to_owned(),
        }
    }

    fn act(&mut self, parser: &mut Parser, request: &Value) {
        let params = &request["params"];
        let actions = match request["method"].as_str().unwrap() {
            "session/prompt" => {
                let content = (params["prompt"].as_array().unwrap().iter())
                    .map(|block| match block["type"].as_str().unwrap() {
                        "text" => ContentBlock::Text {
                            text: block["text"].as_str().unwrap().into(),
                        },
                        _ => ContentBlock::Image {
                            media_type: block["mimeType"].as_str().unwrap().into(),
                            data: block["data"].as_str().unwrap().into(),
                        },
                    })
                    .collect();
                let id = ItemId::generate();
                self.messages.push(id);
                parser.send(id, content, None)
            }
            "_x.ai/interject" => {
                let id = ItemId::generate();
                self.steers.push(id);
                parser.steer(id, said(params["text"].as_str().unwrap()))
            }
            "_x.ai/interject/withdraw" => parser.withdraw(self.steers[0]),
            "_x.ai/rewind/points" => parser.forget(*self.messages.last().unwrap()),
            "_x.ai/task/kill" | "_x.ai/subagent/cancel" => {
                let call = parser.background[0].item.id;
                parser.stop_background(call)
            }
            other => panic!("nothing the user does sends {other}"),
        };
        self.take(actions);
    }

    fn decide(
        &mut self,
        parser: &mut Parser,
        approval: &Approval,
        recorded: &[Value],
        rpc_id: &Value,
    ) {
        let answer = (recorded.iter())
            .find(|line| line.get("method").is_none() && line["id"] == *rpc_id)
            .unwrap();
        let result = &answer["result"];
        let actions = match result["outcome"].as_str() {
            Some("accepted") => {
                let picked = approval.questions.iter().map(|question| {
                    let picks = result["answers"][&question.question].as_array().unwrap();
                    (picks.iter())
                        .map(|pick| pick.as_str().unwrap().to_owned())
                        .collect()
                });
                parser.resolve(approval.id, ApprovalDecision::Allow, picked.collect())
            }
            Some(_) => parser.resolve(approval.id, ApprovalDecision::Deny, Vec::new()),
            None => match result["outcome"]["optionId"].as_str() {
                Some("allow-once") => {
                    parser.resolve(approval.id, ApprovalDecision::Allow, Vec::new())
                }
                Some(_) => parser.resolve(approval.id, ApprovalDecision::Deny, Vec::new()),
                // Withdrawn as the turn is stopped.
                None => return,
            },
        };
        self.take(actions);
    }

    fn finish(self) -> Replay {
        let mut state = ThreadState::new(ThreadId::generate());
        let mut seq = Seq::ZERO;
        for output in &self.outputs {
            match output {
                HarnessOutput::Event(event) => {
                    seq = seq.next();
                    state.apply(seq, event).unwrap();
                }
                HarnessOutput::Delta(delta) => assert!(state.apply_delta(delta), "{delta:?}"),
                _ => {}
            }
        }
        // Whatever happened, nothing is left open.
        assert!(state.active_turn.is_none());
        assert!(state.pending_approvals.is_empty());
        let open =
            |items: &[Item]| (items.iter()).any(|item| item.status == ItemStatus::InProgress);
        assert!(!open(&state.items), "{:#?}", state.items);
        for subagent in &state.subagents {
            assert!(!subagent.subagent.is_running());
            assert!(!open(&subagent.items), "{:#?}", subagent.items);
        }
        Replay {
            outputs: self.outputs,
            written: self.written,
            state,
        }
    }
}

const DONE: TurnOutcome = TurnOutcome::Completed;

fn outcomes(replay: &Replay) -> Vec<TurnOutcome> {
    (replay.outcomes().iter())
        .map(|(outcome, _)| *outcome)
        .collect()
}

#[test]
fn answers_two_messages_and_counts_tokens() {
    let replay = replay(&fixture!("plain"));
    assert_eq!(replay.texts(), ["hello", "bye"]);
    let info = replay.outputs.iter().find_map(|output| match output {
        HarnessOutput::SessionInfo {
            harness_session_id,
            model,
        } => Some((harness_session_id.is_some(), model.clone())),
        _ => None,
    });
    assert_eq!(info, Some((true, Some("composer-2.5".into()))));
    let turns = replay.outcomes();
    assert_eq!(turns.len(), 2);
    for (outcome, usage) in turns {
        assert_eq!(outcome, DONE);
        assert!(usage.output_tokens > 0 && usage.cache_read_tokens > 0);
    }
    let context = replay.state.context.unwrap();
    assert!(context.used_tokens > 15_000);
    assert_eq!(context.window_tokens, Some(200_000));
}

#[test]
fn resumes_a_session_or_says_its_lost() {
    let resumed = replay(&fixture!("resume"));
    assert_eq!(outcomes(&resumed), [DONE]);
    assert!(resumed.texts()[0].to_lowercase().contains("hello"));
    // Its ID was known already.
    assert!(!resumed.outputs.iter().any(|output| matches!(
        output,
        HarnessOutput::SessionInfo {
            harness_session_id: Some(_),
            ..
        }
    )));

    let gone = replay(&fixture!("resume_gone"));
    assert_eq!(gone.outputs, [HarnessOutput::Lost]);
}

#[test]
fn signed_out_it_says_so() {
    let mut parser = parser(cheap(), None);
    parser.start();
    let first = fixture!("signed_out").stdout.lines().next().unwrap();
    assert_eq!(parser.line(first).crash.as_deref(), Some(SIGNED_OUT));
}

#[test]
fn calls_show_what_they_did() {
    let replay = replay(&fixture!("tool_call"));
    let calls: Vec<_> = (replay.calls().into_iter())
        .filter(|(_, call)| call.name != "ToolSearch")
        .collect();
    let kinds: Vec<ToolKind> = calls.iter().map(|(_, call)| call.tool).collect();
    assert_eq!(
        kinds,
        [
            ToolKind::Shell,
            ToolKind::Shell,
            ToolKind::Read,
            ToolKind::Write,
            ToolKind::Edit
        ]
    );
    let (status, cat) = calls[1];
    assert_eq!(status, ItemStatus::Failed);
    assert_eq!(cat.input["command"], "cat does-not-exist.txt");
    assert!(
        cat.output
            .as_ref()
            .unwrap()
            .starts_with("Exit code 1\ncat: ")
    );
    assert!(calls[2].1.output.as_ref().unwrap().contains("# demo"));
    let (status, edit) = calls[4];
    assert_eq!(status, ItemStatus::Completed);
    assert_eq!(edit.input["old_string"], "hi");
    assert_eq!(edit.input["new_string"], "hello");
    assert_eq!(edit.output, None);
}

#[test]
fn thinking_is_apart_from_the_answer() {
    let config = RunConfig {
        model: Some("grok-4.5".into()),
        effort: Some(Effort::Low),
        ..RunConfig::default()
    };
    let replay = replay_with(&fixture!("reasoning"), config);
    let thought = (replay.state.items.iter())
        .any(|item| matches!(&item.kind, ItemKind::Reasoning { text } if !text.is_empty()));
    assert!(thought);
    assert!(!replay.texts().is_empty());
}

#[test]
fn asks_before_acting_and_goes_on_when_denied() {
    let replay = replay(&fixture!("approval"));
    let titles: Vec<&str> = (replay.approvals().iter())
        .map(|approval| approval.title.as_str())
        .collect();
    assert!(titles[0].starts_with("Run ") && titles[0].ends_with("git tag one"));
    // The recording is from Windows; elsewhere its paths aren't absolute, so not in the project.
    let edit = match cfg!(windows) {
        true => "Edit a.txt",
        false => "Edit C:\\repo\\a.txt",
    };
    assert_eq!(titles[2], edit);
    assert!(
        replay
            .approvals()
            .iter()
            .all(|approval| approval.item_id.is_some())
    );
    let calls = replay.calls();
    let denied: Vec<_> = (calls.iter())
        .filter(|(status, _)| *status == ItemStatus::Failed)
        .collect();
    assert_eq!(denied.len(), 1);
    assert!(
        denied[0]
            .1
            .output
            .as_ref()
            .unwrap()
            .contains("The user denied this.")
    );
    assert_eq!(outcomes(&replay), [DONE, DONE, DONE]);
}

#[test]
fn full_access_asks_nothing() {
    let config = RunConfig {
        access: Some(Access::FullAccess),
        ..cheap()
    };
    let replay = replay_with(&fixture!("tool_call"), config);
    assert_eq!(replay.approvals(), [] as [&Approval; 0]);
}

#[test]
fn allowed_for_the_session_it_isnt_asked_again() {
    let mut parser = parser(cheap(), None);
    let ask = |parser: &mut Parser, command: &str| {
        let request = json!({
            "id": 7,
            "method": "session/request_permission",
            "params": { "toolCall": {
                "toolCallId": "x",
                "rawInput": { "command": command },
                "_meta": { "x.ai/tool": { "name": "run_terminal_command" } },
            }},
        });
        let actions = parser.line(&request.to_string());
        actions.outputs.into_iter().find_map(|output| match output {
            HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval)) => Some(approval.id),
            _ => None,
        })
    };
    let asked = ask(&mut parser, "ls").unwrap();
    parser.resolve(asked, ApprovalDecision::AllowForSession, Vec::new());
    assert_eq!(ask(&mut parser, "ls"), None);
    assert!(ask(&mut parser, "ls; rm -rf /").is_some());
    parser.input(HarnessInput::SetAccess(Access::FullAccess));
    assert_eq!(ask(&mut parser, "rm x"), None);
}

#[test]
fn stopped_it_can_go_on() {
    let interrupted = replay(&fixture!("interrupt"));
    assert_eq!(outcomes(&interrupted), [TurnOutcome::Interrupted, DONE]);
    assert_eq!(interrupted.texts().last(), Some(&"hello"));
    assert_eq!(interrupted.wrote("session/cancel").len(), 1);

    let asking = replay(&fixture!("interrupt_approval"));
    assert_eq!(outcomes(&asking), [TurnOutcome::Interrupted]);
    assert_eq!(asking.calls().last().unwrap().0, ItemStatus::Interrupted);
}

#[test]
fn stopped_before_the_session_is_open_nothing_is_sent() {
    let mut parser = parser(cheap(), None);
    parser.start();
    parser.send(ItemId::generate(), said("hi"), None);
    let actions = parser.interrupt();
    assert_eq!(actions.stdin, [] as [String; 0]);
    assert!(matches!(
        actions.outputs.last(),
        Some(HarnessOutput::Event(ThreadEvent::TurnCompleted {
            outcome: TurnOutcome::Interrupted,
            ..
        }))
    ));
}

fn user_messages(replay: &Replay) -> usize {
    (replay.state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
        .count()
}

#[test]
fn a_steer_shows_once_its_read() {
    for fixture in [fixture!("steer"), fixture!("steer_late")] {
        let replay = replay(&fixture);
        assert_eq!(outcomes(&replay), [DONE]);
        assert_eq!(user_messages(&replay), 2);
        assert_eq!(replay.texts().last(), Some(&"pear"));
    }
}

#[test]
fn a_withdrawn_steer_never_shows() {
    let replay = replay(&fixture!("withdraw"));
    assert_eq!(user_messages(&replay), 1);
    assert_eq!(replay.texts().last(), Some(&"apple"));
}

#[test]
fn a_steer_the_stop_cut_off_starts_the_next_turn() {
    let replay = replay(&fixture!("steer_interrupted"));
    assert_eq!(outcomes(&replay), [TurnOutcome::Interrupted, DONE, DONE]);
    assert_eq!(user_messages(&replay), 3);
    assert_eq!(replay.texts(), ["pear", "hello"]);
}

#[test]
fn a_question_gets_its_answer_or_is_skipped() {
    let answered = replay(&fixture!("question"));
    let approvals = answered.approvals();
    assert_eq!(approvals[0].questions[0].options[0].label, "Red");
    let calls = answered.calls();
    let (_, call) = (calls.iter())
        .find(|(_, call)| call.tool == ToolKind::Question)
        .unwrap();
    assert_eq!(
        call.input["answers"],
        json!({ "Do you prefer red or blue?": "Red" })
    );
    let skipped = replay(&fixture!("question_skipped"));
    assert_eq!(skipped.texts().last(), Some(&"green"));
}

#[test]
fn a_subagents_work_is_its_own() {
    let replay = replay(&fixture!("subagent"));
    assert_eq!(outcomes(&replay), [DONE]);
    let [subagent] = replay.state.subagents.as_slice() else {
        panic!("{:?}", replay.state.subagents);
    };
    assert_eq!(subagent.subagent.status, ItemStatus::Completed);
    let theirs = calls(&subagent.items);
    assert_eq!(theirs.len(), 2);
    let ours = replay.calls();
    let (_, task) = (ours.iter())
        .find(|(_, call)| call.tool == ToolKind::Task)
        .unwrap();
    assert!(task.output.as_ref().unwrap().contains("# demo"));
    assert!(!task.output.as_ref().unwrap().contains("subagent_meta"));
    assert!(ours.iter().all(|(_, call)| call.tool != ToolKind::Shell));
    // Its command was asked about on its own call.
    let command = replay.approvals()[1];
    assert!(
        subagent
            .items
            .iter()
            .any(|item| Some(item.id) == command.item_id)
    );
}

fn background(replay: &Replay) -> (usize, usize, Vec<(ItemStatus, ToolKind)>) {
    let count = |matches: fn(&ThreadEvent) -> bool| replay.events().filter(|e| matches(e)).count();
    let started = count(|event| matches!(event, ThreadEvent::BackgroundStarted(_)));
    let finished = count(|event| matches!(event, ThreadEvent::BackgroundFinished { .. }));
    let ended = (replay.state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::BackgroundEnded(ended) => Some((item.status, ended.tool)),
            _ => None,
        })
        .collect();
    (started, finished, ended)
}

#[test]
fn what_runs_on_in_the_background_reports_back() {
    let command = replay(&fixture!("background"));
    let ended = vec![(ItemStatus::Completed, ToolKind::Shell)];
    assert_eq!(background(&command), (1, 1, ended));
    // Grok took it up by itself.
    assert_eq!(outcomes(&command), [DONE, DONE]);
    let calls = command.calls();
    assert!(
        calls
            .iter()
            .any(|(_, call)| call.output.as_deref() == Some("built\n"))
    );

    let subagent = replay(&fixture!("subagent_background"));
    let ended = vec![(ItemStatus::Completed, ToolKind::Task)];
    assert_eq!(background(&subagent), (1, 1, ended));
    let calls = subagent.calls();
    assert!(
        calls
            .iter()
            .any(|(_, call)| call.output.as_deref() == Some("built"))
    );
}

#[test]
fn background_work_can_be_stopped() {
    let command = replay(&fixture!("kill"));
    let ended = vec![(ItemStatus::Interrupted, ToolKind::Shell)];
    assert_eq!(background(&command), (1, 1, ended));

    let subagent = replay(&fixture!("subagent_stop"));
    let ended = vec![(ItemStatus::Interrupted, ToolKind::Task)];
    assert_eq!(background(&subagent), (1, 1, ended));
}

#[test]
fn kunes_tools_go_by_the_names_the_app_knows() {
    let replay = replay(&fixture!("mcp"));
    assert_eq!(replay.approvals(), [] as [&Approval; 0]);
    let calls = replay.calls();
    let find = |name: &str| calls.iter().find(|(_, call)| call.name == name).unwrap();
    let (status, whoami) = find("mcp__kune__whoami");
    assert_eq!(*status, ItemStatus::Completed);
    assert_eq!(whoami.output.as_deref(), Some("You are a banana."));
    let (status, fail) = find("mcp__kune__fail");
    assert_eq!(*status, ItemStatus::Failed);
    assert_eq!(fail.output.as_deref(), Some("It failed, as it should."));
}

#[test]
fn a_message_taken_back_is_forgotten() {
    let replay = replay(&fixture!("rewind"));
    assert!(
        replay
            .texts()
            .last()
            .unwrap()
            .to_lowercase()
            .contains("mango")
    );
}

#[test]
fn a_message_after_one_taken_back_waits_until_its_gone() {
    let mut parser = parser(cheap(), None);
    parser.grok_id = Some("s".into());
    let first = ItemId::generate();
    parser.send(first, said("one"), None);
    parser.line(r#"{"id":0,"result":{"stopReason":"end_turn","_meta":{}}}"#);
    assert_eq!(parser.forget(first).stdin.len(), 1);
    assert_eq!(
        parser
            .send(ItemId::generate(), said("two"), None)
            .stdin
            .len(),
        0
    );
    let actions = parser.line(r#"{"id":1,"result":{"rewind_points":[{"prompt_index":0}]}}"#);
    assert_eq!(json(&actions.stdin[0])["method"], "_x.ai/rewind/execute");
    let actions = parser.line(r#"{"id":2,"result":{"success":true}}"#);
    assert_eq!(
        json(&actions.stdin[0])["params"]["prompt"][0]["text"],
        "two"
    );
}

#[test]
fn compacting_is_the_users() {
    let replay = replay(&fixture!("compact"));
    let compaction = replay.state.items.iter().find_map(|item| match &item.kind {
        ItemKind::Compaction(compaction) => Some(compaction),
        _ => None,
    });
    let compaction = compaction.unwrap();
    assert_eq!(compaction.trigger, Some(CompactionTrigger::Manual));
    assert_eq!(compaction.tokens_before, Some(15_448));
    // From the next reply: Grok repeats the old count when it's done.
    assert_eq!(compaction.tokens_after, Some(15_982));
    assert_eq!(replay.texts(), ["ok", "again"]);
}

#[test]
fn an_image_goes_along() {
    let replay = replay(&fixture!("image"));
    assert!(replay.texts()[0].to_lowercase().contains("red"));
}

#[test]
fn a_refused_prompt_fails_its_turn() {
    let mut parser = parser(cheap(), None);
    parser.grok_id = Some("s".into());
    parser.send(ItemId::generate(), said("hi"), None);
    let refused =
        json!({ "id": 0, "error": { "message": "Invalid params", "data": "Out of credits" } });
    let actions = parser.line(&refused.to_string());
    let error = actions.outputs.iter().any(|output| matches!(
        output,
        HarnessOutput::Event(ThreadEvent::ItemCompleted(Item { kind: ItemKind::Error { message }, .. }))
            if message == "Out of credits"
    ));
    assert!(error);
}

#[test]
fn a_model_grok_lacks_ends_the_session() {
    let mut parser = parser(cheap(), None);
    parser.requests.insert(5, Request::SetModel);
    let refusal = (fixture!("error").stdout.lines())
        .find(|line| line.contains("Cannot use this model"))
        .unwrap();
    assert_eq!(
        parser.line(refusal).crash.as_deref(),
        Some("Grok can't use the model composer-2.5.")
    );
}

#[test]
fn the_session_opens_with_kunes_server() {
    let endpoint = mcp::Endpoint {
        url: "http://127.0.0.1:1/mcp".into(),
        token: "secret".into(),
    };
    let server = mcp_server(&endpoint);
    assert_eq!(server["name"], "kune");
    assert_eq!(server["headers"][0]["value"], endpoint.authorization());
}

#[test]
fn an_attached_image_steered_in_goes_by_its_path() {
    let mut parser = parser(cheap(), None);
    parser.grok_id = Some("s".into());
    parser.send(ItemId::generate(), said("hi"), None);
    let shot = ContentBlock::Attachment(Attachment {
        kind: AttachmentKind::Image,
        name: "shot.png".into(),
        path: HostPath::from("/tmp/shot.png"),
        media_type: "image/png".into(),
        size: 3,
    });
    let actions = parser.steer(ItemId::generate(), vec![shot]);
    let text = json(&actions.stdin[0])["params"]["text"].clone();
    assert!(text.as_str().unwrap().contains("/tmp/shot.png"));
}
