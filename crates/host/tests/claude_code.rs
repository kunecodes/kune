// The Claude Code adapter's process handling. This binary is its own fake `claude`: run
// with Claude's flags, it plays the part described by files in its working directory (see
// `fake_claude`); otherwise it runs the tests below.

mod common;

use std::{
    io::{BufRead, Write},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use common::{fake_cli::*, *};
use host::{
    ClaudeCode, Harness, HarnessError, HarnessInput, HarnessOutput, HarnessSession, StartOptions,
};
use protocol::{
    Access, ApprovalDecision, Command, Effort, EndReason, HarnessAccount, HarnessId, HostMessage,
    ItemKind, ItemStatus, Reply, RunConfig, Seq, ThreadEvent, ThreadId, ThreadState,
};

// The session ID in the recordings; the fake swaps in the one it was started with.
const RECORDED_ID: &str = "d9b5850d-dcfa-471e-aca6-32d45f1051ab";
const VERSION: &str = "9.9.9 (Claude Code)";

const TESTS: &[(&str, Test)] = &[
    ("a_session_replays_a_recording_and_stops_on_request", || {
        Box::pin(a_session_replays_a_recording_and_stops_on_request())
    }),
    ("a_resumed_session_passes_the_saved_id_and_model", || {
        Box::pin(a_resumed_session_passes_the_saved_id_and_model())
    }),
    ("suggestions_are_asked_for_only_when_wanted", || {
        Box::pin(suggestions_are_asked_for_only_when_wanted())
    }),
    ("access_changes_reach_the_live_session", || {
        Box::pin(access_changes_reach_the_live_session())
    }),
    ("reports_its_version_and_exits_completed_or_crashed", || {
        Box::pin(reports_its_version_and_exits_completed_or_crashed())
    }),
    ("stopping_kills_a_session_that_ignores_stdin", || {
        Box::pin(stopping_kills_a_session_that_ignores_stdin())
    }),
    ("list_harnesses_reports_claude_code", || {
        Box::pin(list_harnesses_reports_claude_code())
    }),
    ("a_thread_saves_the_claude_session_and_resumes_it", || {
        Box::pin(a_thread_saves_the_claude_session_and_resumes_it())
    }),
    ("approvals_reach_claude_as_control_responses", || {
        Box::pin(approvals_reach_claude_as_control_responses())
    }),
    ("the_cli_reports_its_account_and_signs_in_and_out", || {
        Box::pin(the_cli_reports_its_account_and_signs_in_and_out())
    }),
];

// Costs a few tokens: `cargo test -p host --test claude_code -- --ignored`.
const IGNORED: &[(&str, Test)] = &[
    ("the_real_cli_suggests_a_prompt", || {
        Box::pin(the_real_cli_suggests_a_prompt())
    }),
    ("the_real_cli_reaches_and_clears_a_goal", || {
        Box::pin(the_real_cli_reaches_and_clears_a_goal())
    }),
    ("the_real_cli_answers_and_stops", || {
        Box::pin(the_real_cli_answers_and_stops())
    }),
    ("the_real_cli_hands_conversations_over", || {
        Box::pin(the_real_cli_hands_conversations_over())
    }),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--version") {
        println!("{VERSION}");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|arg| arg == "--input-format") {
        return fake_claude(&args);
    }
    if matches!(args.first().map(String::as_str), Some("auth" | "update")) {
        return fake_cli(&args);
    }
    run_tests(&args, TESTS, IGNORED)
}

// `auth status` is signed in; `auth login` shows a page, then takes `good#code` and
// refuses anything else.
fn fake_cli(args: &[String]) -> ExitCode {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["auth", "status", ..] => println!("{ACCOUNT}"),
        ["auth", "logout"] => println!("Successfully logged out from your Anthropic account."),
        ["auth", "login"] => {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "Opening browser to sign in…").unwrap();
            writeln!(stdout, "If the browser didn't open, visit: {SIGN_IN_URL}\n").unwrap();
            write!(stdout, "Paste code here if prompted > ").unwrap();
            stdout.flush().unwrap();
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if line.trim() == "good#code" {
                    writeln!(stdout, "Login successful.").unwrap();
                    return ExitCode::SUCCESS;
                }
                writeln!(stdout, "Invalid code. Try again.").unwrap();
                stdout.flush().unwrap();
            }
            return ExitCode::FAILURE;
        }
        ["update"] => println!("Successfully updated."),
        _ => return ExitCode::FAILURE,
    }
    ExitCode::SUCCESS
}

const SIGN_IN_URL: &str = "https://claude.com/cai/oauth/authorize?code=true";
const ACCOUNT: &str = r#"{
  "loggedIn": true,
  "authMethod": "claude.ai",
  "apiProvider": "firstParty",
  "email": "fake@example.com",
  "orgName": "fake@example.com's Organization",
  "subscriptionType": "max",
  "planTier": "max_20x"
}"#;

// Logs its arguments to `args`, then acts on `behavior`:
// - `replay`: for each `turnN.jsonl`, reads a stdin line (logged to `stdin`) and prints the
//   turn, reading (and logging) an answer after each `control_request`; then reads stdin to
//   the end
// - `exit`: exits at once
// - `crash`: reads a line, prints two lines to stderr, exits with 3
// - `shutdown`: exits as if Windows ended it to shut down
// - `hang`: ignores stdin for 30 s
// - anything else: reads (and logs) stdin to the end
fn fake_claude(args: &[String]) -> ExitCode {
    let dir = std::env::current_dir().unwrap();
    append(&dir.join("args"), &args.join(" "));
    let session_id = (args.windows(2))
        .find(|pair| pair[0] == "--session-id" || pair[0] == "--resume")
        .map(|pair| pair[1].clone())
        .unwrap_or_default();
    let behavior = std::fs::read_to_string(dir.join("behavior")).unwrap_or_default();
    let mut lines = std::io::stdin().lock().lines();
    match behavior.trim() {
        "replay" => {
            for n in 1.. {
                let Ok(turn) = std::fs::read_to_string(dir.join(format!("turn{n}.jsonl"))) else {
                    break;
                };
                let Some(Ok(line)) = lines.next() else {
                    return ExitCode::SUCCESS;
                };
                append(&dir.join("stdin"), &line);
                let mut stdout = std::io::stdout().lock();
                for out in turn.replace(RECORDED_ID, &session_id).lines() {
                    writeln!(stdout, "{out}").unwrap();
                    if out.contains(r#""type":"control_request""#) {
                        stdout.flush().unwrap();
                        let Some(Ok(answer)) = lines.next() else {
                            return ExitCode::SUCCESS;
                        };
                        append(&dir.join("stdin"), &answer);
                    }
                }
                stdout.flush().unwrap();
            }
            lines.for_each(drop);
        }
        "exit" => {}
        "crash" => {
            let _ = lines.next();
            eprintln!("first");
            eprintln!("boom");
            return ExitCode::from(3);
        }
        "shutdown" => std::process::exit(0x4001_0004),
        "hang" => std::thread::sleep(Duration::from_secs(30)),
        _ => lines
            .map_while(Result::ok)
            .for_each(|line| append(&dir.join("stdin"), &line)),
    }
    ExitCode::SUCCESS
}

fn fake() -> ClaudeCode {
    ClaudeCode::new(Some(&std::env::current_exe().unwrap()))
}

async fn the_cli_reports_its_account_and_signs_in_and_out() {
    let claude = fake().without_update_check();
    let check = claude.check().await;
    assert_eq!(check.error, None);
    assert_eq!(
        check.account,
        Some(HarnessAccount {
            signed_in: true,
            email: Some("fake@example.com".into()),
            method: Some("Claude account".into()),
            plan: Some("Max 20×".into()),
            organization: None,
        })
    );
    let info = claude.info();
    assert_eq!(info.version.as_deref(), Some("9.9.9"));
    let exe = std::env::current_exe().unwrap();
    assert!(same_dir(info.status.path.unwrap().as_path(), exe.as_path()));
    assert_eq!(claude.latest_version().await.unwrap(), None);

    let sign_in = claude.sign_in().await.unwrap();
    assert_eq!(sign_in.url.as_deref(), Some(SIGN_IN_URL));
    let code = sign_in.code.unwrap();
    for bad in ["no-state", "bad#code"] {
        let error = code(bad.into()).await.unwrap_err();
        assert!(matches!(error, HarnessError::InvalidCode(_)), "{error:?}");
    }
    code("good#code".into()).await.unwrap();
    sign_in.done.await.unwrap();

    claude.sign_out().await.unwrap();
    claude.update().await.unwrap();

    claude.set_path(Some("/nonexistent/claude".into()));
    assert!(!claude.info().available);
    let check = claude.check().await;
    assert_eq!(check.account, None);
    assert!(check.error.unwrap().contains("wasn't found"));
    assert!(matches!(
        claude.sign_in().await,
        Err(HarnessError::NotInstalled(_))
    ));
}

// Splits a recording into one file per turn, each ending with its `result`.
fn replaying(dir: &Path, fixture: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude_code")
        .join(format!("{fixture}.jsonl"));
    let text = std::fs::read_to_string(path).unwrap();
    let mut turn = String::new();
    let mut count = 0;
    for line in text.lines() {
        turn.push_str(line);
        turn.push('\n');
        if line.contains(r#""type":"result""#) {
            count += 1;
            std::fs::write(dir.join(format!("turn{count}.jsonl")), &turn).unwrap();
            turn.clear();
        }
    }
    behave(dir, "replay");
}

async fn a_session_replays_a_recording_and_stops_on_request() {
    let dir = tempfile::tempdir().unwrap();
    replaying(dir.path(), "plain");
    let options = options(dir.path());
    let id = options.session_id.to_string();
    let mut session = fake().start(options).unwrap();

    session.input.send(message("first")).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert_eq!(
        outputs[0],
        HarnessOutput::SessionInfo {
            harness_session_id: Some(id.clone()),
            model: None
        }
    );
    assert!(outputs.contains(&HarnessOutput::SessionInfo {
        harness_session_id: None,
        model: Some("claude-haiku-5-5".into())
    }));
    assert!(outputs.iter().any(|o| matches!(
        o,
        HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
            if item.kind == ItemKind::AssistantMessage { text: "hello".into() }
    )));

    session.input.send(message("second")).await.unwrap();
    until(&mut session.output, turn_completed).await;
    session.input.send(HarnessInput::Stop).await.unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Stopped))
    );

    let args = read(dir.path(), "args");
    assert!(args.contains("-p --input-format stream-json --output-format stream-json"));
    assert!(args.contains(
        "--permission-prompts host --permission-prompt-tool stdio --allow-dangerously-skip-permissions"
    ));
    assert!(args.contains("--thinking-display summarized"));
    assert!((args.trim_end()).ends_with(&format!("--session-id {id} --permission-mode manual")));
    let stdin: Vec<serde_json::Value> = read(dir.path(), "stdin")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(stdin.len(), 2);
    assert_eq!(stdin[0]["message"]["content"][0]["text"], "first");
}

async fn a_resumed_session_passes_the_saved_id_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        resume: Some("abc".into()),
        config: RunConfig {
            model: Some("sonnet".into()),
            effort: Some(Effort::Low),
            fast_mode: false,
            access: Some(Access::AcceptEdits),
        },
        ..options(dir.path())
    };
    let HarnessSession { input, mut output } = fake().start(options).unwrap();
    assert_eq!(
        output.recv().await.unwrap(),
        HarnessOutput::SessionInfo {
            harness_session_id: Some("abc".into()),
            model: None
        }
    );
    drop(input);
    let outputs = until(&mut output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Stopped))
    );
    assert!(
        read(dir.path(), "args")
            .contains("--resume abc --permission-mode acceptEdits --model sonnet --effort low")
    );
}

async fn suggestions_are_asked_for_only_when_wanted() {
    for suggest in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let options = StartOptions {
            suggest,
            ..options(dir.path())
        };
        let HarnessSession { input, mut output } = fake().start(options).unwrap();
        drop(input);
        until(&mut output, exited).await;
        let args = read(dir.path(), "args");
        assert_eq!(args.contains("--prompt-suggestions true"), suggest);
    }
}

async fn access_changes_reach_the_live_session() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config: RunConfig {
            access: Some(Access::FullAccess),
            ..RunConfig::default()
        },
        ..options(dir.path())
    };
    let HarnessSession { input, mut output } = fake().start(options).unwrap();
    input
        .send(HarnessInput::SetAccess(Access::Auto))
        .await
        .unwrap();
    input
        .send(HarnessInput::SetAccess(Access::Supervised))
        .await
        .unwrap();
    drop(input);
    until(&mut output, exited).await;

    assert!(read(dir.path(), "args").contains("--permission-mode bypassPermissions"));
    let stdin: Vec<serde_json::Value> = read(dir.path(), "stdin")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let modes: Vec<_> = stdin
        .iter()
        .map(|line| {
            assert_eq!(line["type"], "control_request");
            assert_eq!(line["request"]["subtype"], "set_permission_mode");
            line["request"]["mode"].as_str().unwrap()
        })
        .collect();
    assert_eq!(modes, ["auto", "manual"]);
}

async fn reports_its_version_and_exits_completed_or_crashed() {
    let claude = fake();
    let started = Instant::now();
    while claude.info().version.is_none() && started.elapsed() < TIMEOUT {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let info = claude.info();
    assert_eq!(info.version.as_deref(), Some("9.9.9"));
    assert!(info.available);

    let dir = tempfile::tempdir().unwrap();
    behave(dir.path(), "exit");
    let mut session = claude.start(options(dir.path())).unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Completed))
    );

    let dir = tempfile::tempdir().unwrap();
    behave(dir.path(), "crash");
    let mut session = claude.start(options(dir.path())).unwrap();
    session.input.send(message("go")).await.unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert!(matches!(
        outputs[1],
        HarnessOutput::Event(ThreadEvent::TurnStarted { .. })
    ));
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Crashed {
            code: Some(3),
            message: Some("first\nboom".into())
        }))
    );

    // Elsewhere an exit code is a single byte.
    if cfg!(windows) {
        let dir = tempfile::tempdir().unwrap();
        behave(dir.path(), "shutdown");
        let mut session = claude.start(options(dir.path())).unwrap();
        let outputs = until(&mut session.output, exited).await;
        assert_eq!(
            outputs.last(),
            Some(&HarnessOutput::Exited(EndReason::Stopped))
        );
    }
}

async fn stopping_kills_a_session_that_ignores_stdin() {
    let dir = tempfile::tempdir().unwrap();
    behave(dir.path(), "hang");
    let mut session = fake().start(options(dir.path())).unwrap();
    let started = Instant::now();
    session.input.send(HarnessInput::Stop).await.unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Stopped))
    );
    assert!(started.elapsed() < Duration::from_secs(4));
}

async fn list_harnesses_reports_claude_code() {
    let (_dir, host) = start_with(|config| config.harness(fake()));
    let mut client = Client::connect(&host).await;
    let started = Instant::now();
    let info = loop {
        let Reply::Harnesses { harnesses } = client.request(Command::ListHarnesses).await.unwrap()
        else {
            panic!("expected harnesses");
        };
        assert_eq!(harnesses.len(), 1);
        if harnesses[0].version.is_some() || started.elapsed() > TIMEOUT {
            break harnesses[0].clone();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(info.id, HarnessId::CLAUDE_CODE);
    assert_eq!(info.name, ClaudeCode::NAME);
    assert!(info.available);
    assert_eq!(info.version.as_deref(), Some("9.9.9"));
    host.shutdown().await;
}

async fn run_turn(host: &host::Host, thread_id: ThreadId) -> ThreadState {
    let mut client = Client::connect(host).await;
    client.subscribe_thread(thread_id, None).await;
    let mut state = client.thread_snapshot().await;
    let items = state.items.len();
    client.send_message(thread_id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| {
            s.active_turn.is_none() && s.items.len() >= items + 2
        })
        .await;
    state
}

async fn a_thread_saves_the_claude_session_and_resumes_it() {
    let dir = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    replaying(work.path(), "plain");
    let configure = |config: host::HostConfig| config.harness(fake());

    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let project = client.create_project(work.path()).await.unwrap();
    let thread = client.create_thread(project.id, None).await.unwrap();
    let state = run_turn(&host, thread.id).await;
    let mut replay = Client::connect(&host).await;
    replay.subscribe_thread(thread.id, Some(Seq::ZERO)).await;
    let mut events = Vec::new();
    for _ in 0..state.seq.0 {
        if let HostMessage::ThreadEvent { event, .. } = replay.next_thread_message().await {
            events.push(event);
        }
    }
    let ThreadEvent::SessionStarted(started) = &events[0] else {
        panic!("expected the session first, got {:?}", events[0]);
    };
    let id = started.id.to_string();
    assert_eq!(
        started.harness_session_id.as_deref(),
        Some(id.as_str()),
        "the ID Claude was started with is in the first SessionStarted"
    );
    assert!(matches!(events[1], ThreadEvent::TurnStarted { .. }));
    host.shutdown().await;

    let host = start_in_with(dir.path(), configure);
    let state = run_turn(&host, thread.id).await;
    host.shutdown().await;

    let first = &state.sessions[0];
    let id = first.id.to_string();
    assert_eq!(first.harness_session_id.as_deref(), Some(id.as_str()));
    assert_eq!(first.model.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(first.end_reason, Some(EndReason::Stopped));
    assert_eq!(
        state.sessions[1].harness_session_id.as_deref(),
        Some(id.as_str())
    );
    let args = read(work.path(), "args");
    let runs: Vec<&str> = args.lines().collect();
    let defaults = "--permission-mode manual --model claude-opus-5-6 --effort high";
    let add_dir = format!("--add-dir {}", dir.path().join("attachments").display());
    assert!(runs[0].ends_with(&format!("--session-id {id} {defaults} {add_dir}")));
    assert!(runs[1].ends_with(&format!("--resume {id} {defaults} {add_dir}")));
}

// Plays the `approval` recording through a thread, answering as the recording did, so what
// Claude gets on stdin must match it line for line, but for the IDs Kune gives the messages.
async fn approvals_reach_claude_as_control_responses() {
    let (_dir, host) = start_with(|config| config.harness(fake()));
    let work = tempfile::tempdir().unwrap();
    replaying(work.path(), "approval");
    let recorded: Vec<serde_json::Value> = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude_code/approval.stdin.jsonl"),
    )
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect();

    let mut client = Client::connect(&host).await;
    let project = client.create_project(work.path()).await.unwrap();
    let thread = client.create_thread(project.id, None).await.unwrap();
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let decisions = [
        ApprovalDecision::Allow,
        ApprovalDecision::Deny,
        ApprovalDecision::AllowForSession,
    ];
    for (turn, decision) in decisions.into_iter().enumerate() {
        let text = recorded[turn * 2]["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        client.send_message(thread.id, &text).await.unwrap();
        client
            .follow(&mut state, |s| !s.pending_approvals.is_empty())
            .await;
        let approval_id = state.pending_approvals[0].id;
        client
            .ok(Command::ResolveApproval {
                thread_id: thread.id,
                approval_id,
                decision,
                answers: Vec::new(),
            })
            .await
            .unwrap();
        client
            .follow(&mut state, |s| {
                s.active_turn.is_none() && s.pending_approvals.is_empty()
            })
            .await;
    }
    host.shutdown().await;

    let mut written: Vec<serde_json::Value> = read(work.path(), "stdin")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let ids: Vec<_> = (written.iter_mut())
        .filter_map(|line| line.as_object_mut().unwrap().remove("uuid"))
        .collect();
    let messages: Vec<_> = (state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
        .map(|item| serde_json::to_value(item.id).unwrap())
        .collect();
    assert_eq!(ids, messages);
    assert_eq!(written, recorded);
    let tools: Vec<ItemStatus> = (state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::ToolCall(_)))
        .map(|item| item.status)
        .collect();
    assert_eq!(
        tools,
        [
            ItemStatus::Completed,
            ItemStatus::Failed,
            ItemStatus::Completed,
            ItemStatus::Completed
        ]
    );
}

async fn the_real_cli_answers_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(None);
    let options = StartOptions {
        config: RunConfig {
            model: Some("haiku".into()),
            ..RunConfig::default()
        },
        ..options(dir.path())
    };
    let id = options.session_id.to_string();
    let mut session = claude.start(options).unwrap();
    session
        .input
        .send(message("Reply with exactly the word: hello"))
        .await
        .unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert!(
        outputs
            .iter()
            .any(|o| matches!(o, HarnessOutput::SessionInfo { model: Some(_), .. }))
    );
    assert!(!outputs.iter().any(|o| matches!(
        o,
        HarnessOutput::SessionInfo { harness_session_id: Some(other), .. } if *other != id
    )));
    assert!(outputs.iter().any(|o| matches!(
        o,
        HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
            if matches!(&item.kind, ItemKind::AssistantMessage { text } if text.to_lowercase().contains("hello"))
    )));
    session.input.send(HarnessInput::Stop).await.unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Stopped))
    );
}

// Claude leaves the first turns, and some others, without one.
async fn the_real_cli_suggests_a_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config: RunConfig {
            model: Some("claude-haiku-5-5".into()),
            ..RunConfig::default()
        },
        suggest: true,
        ..options(dir.path())
    };
    let mut session = ClaudeCode::new(None).start(options).unwrap();
    let plan = "I'm building a todo app in React. Give me a six-step plan in six short lines. \
        Don't use tools.";
    let steps = (1..=6).map(|step| format!("Now step {step}, briefly."));
    for text in std::iter::once(plan.to_owned()).chain(steps) {
        session.input.send(message(&text)).await.unwrap();
        until(&mut session.output, turn_completed).await;
        let suggestion = until(&mut session.output, suggested);
        if let Ok(outputs) = tokio::time::timeout(Duration::from_secs(6), suggestion).await {
            println!("after {text:?}: {:?}", outputs.last());
            return;
        }
    }
    panic!("no suggestion in seven turns");
}

async fn the_real_cli_reaches_and_clears_a_goal() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config: RunConfig {
            model: Some("claude-haiku-5-5".into()),
            ..RunConfig::default()
        },
        ..options(dir.path())
    };
    let mut session = ClaudeCode::new(None).start(options).unwrap();
    let goals = |outputs: &[HarnessOutput]| -> Vec<bool> {
        (outputs.iter())
            .filter_map(|output| match output {
                HarnessOutput::Event(ThreadEvent::GoalUpdated { goal, .. }) => Some(goal.is_some()),
                _ => None,
            })
            .collect()
    };
    let goal = message("/goal You have said the word banana.");
    session.input.send(goal).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert_eq!(goals(&outputs), [true, false]);
    assert!(outputs.iter().any(|output| matches!(
        output,
        HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
            if matches!(&item.kind, ItemKind::GoalChecked(check) if check.reason.is_some())
    )));

    let goal = message("/goal Count to 500, one number per reply, as text and without tools.");
    session.input.send(goal).await.unwrap();
    let set = |output: &HarnessOutput| {
        matches!(
            output,
            HarnessOutput::Event(ThreadEvent::GoalUpdated { .. })
        )
    };
    until(&mut session.output, set).await;
    session.input.send(HarnessInput::ClearGoal).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert_eq!(goals(&outputs).last(), Some(&false));

    let next = message("Reply with exactly the word: ok");
    session.input.send(next).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert!(goals(&outputs).is_empty());
    let said = outputs.iter().any(|output| {
        matches!(
            output,
            HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
                if matches!(&item.kind, ItemKind::AssistantMessage { text } if text.contains("ok"))
        )
    });
    assert!(said, "{outputs:?}");
}

async fn the_real_cli_hands_conversations_over() {
    let dir = tempfile::tempdir().unwrap();
    let start = |resume: Option<&str>, fork: bool| {
        let options = StartOptions {
            config: RunConfig {
                model: Some("claude-haiku-5-5".into()),
                effort: Some(protocol::Effort::Low),
                ..RunConfig::default()
            },
            resume: resume.map(str::to_owned),
            fork,
            ..options(dir.path())
        };
        ClaudeCode::new(None).start(options).unwrap()
    };
    let told = |text: &str, history: &str| HarnessInput::UserMessage {
        id: protocol::ItemId::generate(),
        content: vec![protocol::ContentBlock::Text { text: text.into() }],
        history: (!history.is_empty()).then(|| history.to_owned()),
    };
    let ask = "Which word were you asked to remember? Reply with just the word.";
    let says = |outputs: &[HarnessOutput], word: &str| {
        outputs.iter().any(|o| {
            matches!(
                o,
                HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
                    if matches!(&item.kind, ItemKind::AssistantMessage { text } if text.to_lowercase().contains(word))
            )
        })
    };
    let session_id = |outputs: &[HarnessOutput]| {
        outputs.iter().find_map(|o| match o {
            HarnessOutput::SessionInfo {
                harness_session_id, ..
            } => harness_session_id.clone(),
            _ => None,
        })
    };

    let mut first = start(None, false);
    let remember = "Remember the word pelican. Reply with just: ok";
    first.input.send(told(remember, "")).await.unwrap();
    let outputs = until(&mut first.output, turn_completed).await;
    let original = session_id(&outputs).unwrap();
    first.input.send(HarnessInput::Stop).await.unwrap();
    until(&mut first.output, exited).await;

    let mut copy = start(Some(&original), true);
    copy.input.send(told(ask, "")).await.unwrap();
    let outputs = until(&mut copy.output, turn_completed).await;
    assert!(says(&outputs, "pelican"), "{outputs:?}");
    assert_ne!(session_id(&outputs).unwrap(), original);
    copy.input.send(HarnessInput::Stop).await.unwrap();
    until(&mut copy.output, exited).await;

    let history = "<earlier_conversation>\nUser: Remember the word walrus.\n\nAssistant: ok\n</earlier_conversation>";
    let mut other = start(None, false);
    other.input.send(told(ask, history)).await.unwrap();
    let outputs = until(&mut other.output, turn_completed).await;
    assert!(says(&outputs, "walrus"), "{outputs:?}");
    other.input.send(HarnessInput::Stop).await.unwrap();
    until(&mut other.output, exited).await;

    for fork in [false, true] {
        let mut gone = start(Some("0198d1a0-0000-7000-8000-000000000000"), fork);
        gone.input.send(told(ask, "")).await.unwrap();
        until(&mut gone.output, |o| matches!(o, HarnessOutput::Lost)).await;
    }
}
