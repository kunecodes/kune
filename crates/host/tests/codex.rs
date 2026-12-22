// The Codex adapter's process handling. This binary is its own fake `codex`: run as
// `codex app-server`, it plays the part described by files in its working directory (see
// `fake_app_server`); `login` and `logout` succeed, `update` fails; otherwise it runs the
// tests below.

mod common;

use std::{
    collections::HashSet,
    io::{BufRead, Write},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use common::{fake_cli::*, *};
use host::{
    AutoCompact, Codex, GenerateOptions, Harness, HarnessError, HarnessInput, HarnessOutput,
    HarnessSession, StartOptions,
};
use protocol::{
    Command, EndReason, GoalVerdict, HarnessAccount, HarnessId, HostEvent, ItemKind, ItemStatus,
    Reply, RunConfig, Skill, SkillScope, ThreadEvent, ThreadId, ThreadState,
};
use serde_json::{Value, json};

// The thread `plain` started and `resume` resumed.
const RECORDED_THREAD: &str = "01a27f00-3403-7fc2-b7e5-60ed728642f7";
const RECORDED_MODEL: &str = "gpt-6-sol";

const TESTS: &[(&str, Test)] = &[
    ("a_session_replays_a_recording_and_stops_on_request", || {
        Box::pin(a_session_replays_a_recording_and_stops_on_request())
    }),
    ("a_resumed_session_resumes_the_codex_thread", || {
        Box::pin(a_resumed_session_resumes_the_codex_thread())
    }),
    ("the_compaction_point_overrides_the_users", || {
        Box::pin(the_compaction_point_overrides_the_users())
    }),
    ("reports_its_version_and_account", || {
        Box::pin(reports_its_version_and_account())
    }),
    ("signs_in_and_out_and_updates", || {
        Box::pin(signs_in_and_out_and_updates())
    }),
    ("generates_text_on_a_thread_of_its_own", || {
        Box::pin(generates_text_on_a_thread_of_its_own())
    }),
    ("lists_the_skills_codex_finds_for_the_folder", || {
        Box::pin(lists_the_skills_codex_finds_for_the_folder())
    }),
    ("the_host_lists_codex_models_once_started", || {
        Box::pin(the_host_lists_codex_models_once_started())
    }),
    ("exits_completed_or_crashed", || {
        Box::pin(exits_completed_or_crashed())
    }),
    ("stopping_kills_a_session_that_ignores_stdin", || {
        Box::pin(stopping_kills_a_session_that_ignores_stdin())
    }),
    ("a_thread_saves_the_codex_thread_and_resumes_it", || {
        Box::pin(a_thread_saves_the_codex_thread_and_resumes_it())
    }),
    ("a_generated_image_is_kept_for_clients", || {
        Box::pin(a_generated_image_is_kept_for_clients())
    }),
];

// Costs a few tokens: `cargo test -p host --test codex -- --ignored`.
const IGNORED: &[(&str, Test)] = &[
    ("the_real_cli_reaches_and_clears_a_goal", || {
        Box::pin(the_real_cli_reaches_and_clears_a_goal())
    }),
    ("the_real_cli_suggests_a_prompt", || {
        Box::pin(the_real_cli_suggests_a_prompt())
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
    match args.first().map(String::as_str) {
        Some("--version") => {
            println!("codex-cli 9.9.9");
            ExitCode::SUCCESS
        }
        Some("app-server") => {
            // Only for sessions: the others run wherever the test does.
            if std::path::Path::new("behavior").exists() {
                append(std::path::Path::new("args"), &args.join(" "));
            }
            fake_app_server()
        }
        Some("login") => {
            println!("Starting local login server on http://localhost:1455.");
            println!("If your browser did not open, navigate to this URL to authenticate:\n");
            println!("{SIGN_IN_URL}\n");
            std::thread::sleep(Duration::from_millis(200));
            println!("Successfully logged in");
            ExitCode::SUCCESS
        }
        Some("logout") => {
            println!("Successfully logged out");
            ExitCode::SUCCESS
        }
        Some("update") => {
            eprintln!("Could not detect the Codex installation method.");
            ExitCode::FAILURE
        }
        _ => run_tests(&args, TESTS, IGNORED),
    }
}

const SIGN_IN_URL: &str = "https://auth.openai.com/oauth/authorize?client_id=x&state=y";

// Acts on `behavior`, logging what it reads to `stdin`:
// - `replay`: prints `recording.jsonl`, holding each reply back until it has read the request
//   with that ID; then reads stdin to the end
// - `exit`: reads a line, then exits
// - `crash`: reads a line, prints two lines to stderr, exits with 3
// - `hang`: ignores stdin for 30 s
// - none: answers `initialize` and `account/read`, refuses anything else; logs nothing (it
//   runs wherever the test does)
fn fake_app_server() -> ExitCode {
    let dir = std::env::current_dir().unwrap();
    let behavior = std::fs::read_to_string(dir.join("behavior")).ok();
    let mut lines = std::io::stdin().lock().lines().map_while(Result::ok);
    let mut stdout = std::io::stdout().lock();
    let log = |line: &str| append(&dir.join("stdin"), line);
    match behavior.as_deref().map(str::trim) {
        Some("replay") => {
            let recording = std::fs::read_to_string(dir.join("recording.jsonl")).unwrap();
            let mut requested = HashSet::new();
            for out in recording.lines() {
                let message: Value = serde_json::from_str(out).unwrap();
                if message.get("method").is_none()
                    && let Some(id) = message["id"].as_i64()
                {
                    while !requested.contains(&id) {
                        let Some(line) = lines.next() else {
                            return ExitCode::SUCCESS;
                        };
                        log(&line);
                        let request: Value = serde_json::from_str(&line).unwrap();
                        if let (Some(id), Some(_)) = (request["id"].as_i64(), request.get("method"))
                        {
                            requested.insert(id);
                        }
                    }
                }
                writeln!(stdout, "{out}").unwrap();
                stdout.flush().unwrap();
            }
            lines.for_each(|line| log(&line));
        }
        Some("exit") => {
            let _ = lines.next();
        }
        Some("crash") => {
            let _ = lines.next();
            eprintln!("first");
            eprintln!("boom");
            return ExitCode::from(3);
        }
        Some("hang") => std::thread::sleep(Duration::from_secs(30)),
        _ => {
            for line in lines {
                let request: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = request.get("id") else {
                    continue;
                };
                let reply = match request["method"].as_str() {
                    Some("initialize") => {
                        json!({ "id": id, "result": { "userAgent": "kune/9.9.9" } })
                    }
                    Some("account/read") => json!({ "id": id, "result": ACCOUNT.clone() }),
                    Some("model/list") => json!({ "id": id, "result": MODELS.clone() }),
                    // Generating text: only on a thread started as Kune does for it.
                    Some("thread/start") => {
                        let params = &request["params"];
                        let as_generation = params["ephemeral"] == true
                            && params["sandbox"] == "read-only"
                            && params["approvalPolicy"] == "never"
                            && params["baseInstructions"].is_string();
                        let thread = if as_generation { "generation" } else { "other" };
                        json!({ "id": id, "result": { "thread": { "id": thread } } })
                    }
                    Some("turn/start") if request["params"]["threadId"] == "generation" => {
                        let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
                        let effort = request["params"]["effort"].as_str().unwrap_or("none");
                        let reply = json!({ "id": id, "result": { "turn": { "id": "turn" } } });
                        let text = format!("A title for {prompt} at {effort}");
                        let lines = [
                            reply,
                            json!({ "method": "item/completed", "params": { "threadId": "generation", "item": { "type": "agentMessage", "id": "m", "text": text } } }),
                            json!({ "method": "turn/completed", "params": { "threadId": "generation", "turn": { "id": "turn", "status": "completed", "error": null } } }),
                        ];
                        for line in lines {
                            writeln!(stdout, "{line}").unwrap();
                        }
                        stdout.flush().unwrap();
                        continue;
                    }
                    Some("skills/list") => {
                        let cwd = &request["params"]["cwds"][0];
                        let skills = json!([
                            { "name": "deploy", "description": format!("Ships {}", cwd.as_str().unwrap()), "scope": "repo", "enabled": true },
                            { "name": "pdf:pdf", "description": "PDFs", "scope": "user", "enabled": true },
                            { "name": "off", "description": "Off", "scope": "user", "enabled": false },
                        ]);
                        json!({ "id": id, "result": { "data": [{ "cwd": cwd, "skills": skills, "errors": [] }] } })
                    }
                    _ => json!({ "id": id, "error": { "code": -32601, "message": "no" } }),
                };
                writeln!(stdout, "{reply}").unwrap();
                stdout.flush().unwrap();
            }
        }
    }
    ExitCode::SUCCESS
}

static ACCOUNT: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    json!({
        "account": { "type": "chatgpt", "email": "fake@example.com", "planType": "plus" },
        "requiresOpenaiAuth": true,
    })
});

static MODELS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    let efforts = json!([{ "reasoningEffort": "low" }, { "reasoningEffort": "high" }]);
    json!({
        "data": [
            {
                "model": "big", "displayName": "Big", "supportedReasoningEfforts": efforts,
                "defaultReasoningEffort": "low", "additionalSpeedTiers": ["fast"], "isDefault": true,
            },
            { "model": "small", "displayName": "Small", "isDefault": false },
        ],
        "nextCursor": null,
    })
});

fn fake() -> Codex {
    Codex::new(Some(&std::env::current_exe().unwrap()))
}

fn replaying(dir: &Path, fixture: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/codex")
        .join(format!("{fixture}.jsonl"));
    std::fs::copy(path, dir.join("recording.jsonl")).unwrap();
    behave(dir, "replay");
}

fn methods(written: &[Value]) -> Vec<&str> {
    written
        .iter()
        .filter_map(|l| l["method"].as_str())
        .collect()
}

fn answered(outputs: &[HarnessOutput], text: &str) -> bool {
    outputs.iter().any(|o| {
        matches!(
            o,
            HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
                if item.kind == ItemKind::AssistantMessage { text: text.into() }
        )
    })
}

async fn a_session_replays_a_recording_and_stops_on_request() {
    let dir = tempfile::tempdir().unwrap();
    replaying(dir.path(), "plain");
    let mut session = fake().start(options(dir.path())).unwrap();

    session.input.send(message("first")).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert!(outputs.contains(&HarnessOutput::SessionInfo {
        harness_session_id: Some(RECORDED_THREAD.into()),
        model: Some(RECORDED_MODEL.into()),
    }));
    assert!(answered(&outputs, "hello"));

    session.input.send(message("second")).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert!(answered(&outputs, "bye"));
    session.input.send(HarnessInput::Stop).await.unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Stopped))
    );

    let written = read_json(dir.path(), "stdin");
    assert_eq!(
        methods(&written),
        [
            "initialize",
            "initialized",
            "thread/start",
            "turn/start",
            "turn/start"
        ]
    );
    assert_eq!(written[3]["params"]["threadId"], RECORDED_THREAD);
    assert_eq!(written[3]["params"]["input"][0]["text"], "first");
    assert_eq!(written[4]["params"]["input"][0]["text"], "second");
}

async fn a_resumed_session_resumes_the_codex_thread() {
    let dir = tempfile::tempdir().unwrap();
    replaying(dir.path(), "resume");
    let options = StartOptions {
        resume: Some(RECORDED_THREAD.into()),
        config: RunConfig {
            model: Some("gpt-6-luna".into()),
            ..RunConfig::default()
        },
        ..options(dir.path())
    };
    let HarnessSession { input, mut output } = fake().start(options).unwrap();
    assert_eq!(
        output.recv().await.unwrap(),
        HarnessOutput::SessionInfo {
            harness_session_id: Some(RECORDED_THREAD.into()),
            model: None
        }
    );
    input.send(message("again")).await.unwrap();
    let outputs = until(&mut output, turn_completed).await;
    assert!(answered(&outputs, "hello"));
    drop(input);
    until(&mut output, exited).await;

    let written = read_json(dir.path(), "stdin");
    assert_eq!(written[2]["method"], "thread/goal/get");
    let resume = &written[3];
    assert_eq!(resume["method"], "thread/resume");
    assert_eq!(resume["params"]["threadId"], RECORDED_THREAD);
    assert_eq!(resume["params"]["model"], "gpt-6-luna");
    assert_eq!(resume["params"]["excludeTurns"], true);
}

async fn the_compaction_point_overrides_the_users() {
    for (auto_compact, args) in [
        (AutoCompact::HarnessDefault, "app-server"),
        (AutoCompact::Never, "app-server"),
        (
            AutoCompact::At(200_000),
            "app-server -c model_auto_compact_token_limit=200000",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        replaying(dir.path(), "resume");
        let options = StartOptions {
            resume: Some(RECORDED_THREAD.into()),
            auto_compact,
            ..options(dir.path())
        };
        let HarnessSession { input, mut output } = fake().start(options).unwrap();
        drop(input);
        until(&mut output, exited).await;
        assert_eq!(read(dir.path(), "args").trim(), args);
    }
}

async fn reports_its_version_and_account() {
    let codex = fake();
    let check = codex.check().await;
    assert_eq!(check.error, None);
    assert_eq!(
        check.account,
        Some(HarnessAccount {
            signed_in: true,
            email: Some("fake@example.com".into()),
            method: Some("ChatGPT account".into()),
            plan: Some("Plus".into()),
            organization: None,
        })
    );
    let info = codex.info();
    assert!(info.available);
    assert_eq!(info.version.as_deref(), Some("9.9.9"));
    let models: Vec<&str> = info.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(models, ["big", "small"]);
    assert_eq!(info.default_model.as_deref(), Some("big"));
    let exe = std::env::current_exe().unwrap();
    assert!(same_dir(info.status.path.unwrap().as_path(), exe.as_path()));
}

async fn signs_in_and_out_and_updates() {
    let codex = fake().without_update_check();
    assert_eq!(codex.latest_version().await.unwrap(), None);

    let sign_in = codex.sign_in().await.unwrap();
    assert_eq!(sign_in.url.as_deref(), Some(SIGN_IN_URL));
    assert!(sign_in.code.is_none());
    sign_in.done.await.unwrap();
    codex.sign_out().await.unwrap();
    let Err(HarnessError::Failed(error)) = codex.update().await else {
        panic!("the fake's update fails");
    };
    assert_eq!(error, "Could not detect the Codex installation method.");

    let missing = Codex::new(Some(Path::new("/nonexistent/codex")));
    assert!(matches!(
        missing.sign_in().await,
        Err(HarnessError::NotInstalled(_))
    ));
}

async fn generates_text_on_a_thread_of_its_own() {
    let options = GenerateOptions {
        prompt: "hello".into(),
        config: RunConfig {
            effort: Some(protocol::Effort::Low),
            ..RunConfig::default()
        },
    };
    let text = fake().generate(options.clone()).await.unwrap();
    assert_eq!(text, "A title for hello at low");
    let missing = Codex::new(Some(Path::new("/nonexistent/codex")));
    assert!(matches!(
        missing.generate(options).await,
        Err(HarnessError::NotInstalled(_))
    ));
}

async fn lists_the_skills_codex_finds_for_the_folder() {
    let root = tempfile::tempdir().unwrap();
    let skills = fake().skills(root.path().to_owned()).await.unwrap();
    let ships = format!("Ships {}", root.path().display());
    assert_eq!(
        skills,
        [
            Skill {
                name: "deploy".into(),
                description: Some(ships),
                scope: SkillScope::Project,
            },
            Skill {
                name: "pdf:pdf".into(),
                description: Some("PDFs".into()),
                scope: SkillScope::User,
            },
        ]
    );
    assert!(fake().info().skills);
    let missing = Codex::new(Some(Path::new("/nonexistent/codex")));
    assert!(missing.skills(root.path().to_owned()).await.is_err());
}

// No check needed: the host loads them when it starts, and says so with `HarnessUpdated`.
async fn the_host_lists_codex_models_once_started() {
    let (_dir, host) = start_with(|config| config.harness(fake()));
    let mut client = Client::connect(&host).await;
    let mut harnesses = client.subscribe().await.harnesses;
    while harnesses[0].models.is_empty() {
        let HostEvent::HarnessUpdated(info) = client.event().await else {
            continue;
        };
        harnesses = vec![info];
    }
    let codex = &harnesses[0];
    assert_eq!(codex.default_model.as_deref(), Some("big"));
    let config = codex.fit(&RunConfig::default());
    assert_eq!(config.model.as_deref(), Some("big"));
    assert_eq!(config.effort, Some(protocol::Effort::Low));
    assert!(codex.models[0].fast_mode && !codex.models[1].fast_mode);
    host.shutdown().await;
}

async fn exits_completed_or_crashed() {
    let dir = tempfile::tempdir().unwrap();
    behave(dir.path(), "exit");
    let mut session = fake().start(options(dir.path())).unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Completed))
    );

    let dir = tempfile::tempdir().unwrap();
    behave(dir.path(), "crash");
    let mut session = fake().start(options(dir.path())).unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Crashed {
            code: Some(3),
            message: Some("first\nboom".into())
        }))
    );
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

async fn a_thread_saves_the_codex_thread_and_resumes_it() {
    let dir = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let configure = |config: host::HostConfig| config.harness(fake());

    replaying(work.path(), "plain");
    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let project = client.create_project(work.path()).await.unwrap();
    let thread = (client.create_thread_with(project.id, HarnessId::CODEX, None))
        .await
        .unwrap();
    run_turn(&host, thread.id).await;
    host.shutdown().await;

    replaying(work.path(), "resume");
    let host = start_in_with(dir.path(), configure);
    let state = run_turn(&host, thread.id).await;
    host.shutdown().await;

    let first = &state.sessions[0];
    assert_eq!(first.harness_session_id.as_deref(), Some(RECORDED_THREAD));
    assert_eq!(first.model.as_deref(), Some(RECORDED_MODEL));
    assert_eq!(first.end_reason, Some(EndReason::Stopped));
    assert_eq!(
        state.sessions[1].harness_session_id.as_deref(),
        Some(RECORDED_THREAD)
    );
    let written = read_json(work.path(), "stdin");
    let threads: Vec<&Value> = (written.iter())
        .filter(|l| l["method"] == "thread/start" || l["method"] == "thread/resume")
        .collect();
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0]["method"], "thread/start");
    assert_eq!(threads[1]["method"], "thread/resume");
    assert_eq!(threads[1]["params"]["threadId"], RECORDED_THREAD);
}

async fn a_generated_image_is_kept_for_clients() {
    let dir = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    replaying(work.path(), "image_generation");
    let host = start_in_with(dir.path(), |config| config.harness(fake()));
    let mut client = Client::connect(&host).await;
    let project = client.create_project(work.path()).await.unwrap();
    let thread = (client.create_thread_with(project.id, HarnessId::CODEX, None))
        .await
        .unwrap();
    let state = run_turn(&host, thread.id).await;

    let (item, call) = (state.items.iter())
        .find_map(|item| match &item.kind {
            ItemKind::ToolCall(call) if call.name == "imageGeneration" => Some((item, call)),
            _ => None,
        })
        .unwrap();
    assert_eq!(item.status, ItemStatus::Completed);
    let answer: Value = serde_json::from_str(call.output.as_deref().unwrap()).unwrap();
    let image = &answer["image"];
    assert_eq!(image["name"], "Generated image.png");
    assert_eq!((&image["width"], &image["height"]), (&json!(1), &json!(1)));
    let path = image["path"].as_str().unwrap();
    let reply = client
        .request(Command::GetAttachment { path: path.into() })
        .await
        .unwrap();
    assert!(
        matches!(&reply, Reply::AttachmentData { media_type, .. } if media_type == "image/png"),
        "{reply:?}"
    );
    host.shutdown().await;
}

async fn the_real_cli_answers_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let codex = Codex::new(None);
    let options = StartOptions {
        config: RunConfig {
            model: Some("gpt-6-luna".into()),
            effort: Some(protocol::Effort::Low),
            fast_mode: true,
            ..RunConfig::default()
        },
        ..options(dir.path())
    };
    let mut session = codex.start(options).unwrap();
    session
        .input
        .send(message("Reply with exactly the word: hello"))
        .await
        .unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert!(outputs.iter().any(|o| matches!(
        o,
        HarnessOutput::SessionInfo {
            harness_session_id: Some(_),
            model: Some(_)
        }
    )));
    assert!(outputs.iter().any(|o| matches!(
        o,
        HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
            if matches!(&item.kind, ItemKind::AssistantMessage { text } if text.to_lowercase().contains("hello"))
    )));
    assert!(outputs.iter().any(|o| matches!(
        o,
        HarnessOutput::Event(ThreadEvent::TurnCompleted { usage, .. }) if usage.output_tokens > 0
    )));
    session.input.send(HarnessInput::Stop).await.unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Stopped))
    );
}

async fn the_real_cli_reaches_and_clears_a_goal() {
    let dir = tempfile::tempdir().unwrap();
    let config = RunConfig {
        model: Some("gpt-6-luna".into()),
        effort: Some(protocol::Effort::Low),
        ..RunConfig::default()
    };
    let start = |resume: Option<String>| {
        let options = StartOptions {
            config: config.clone(),
            resume,
            ..options(dir.path())
        };
        Codex::new(None).start(options).unwrap()
    };
    let goals = |outputs: &[HarnessOutput]| -> Vec<bool> {
        (outputs.iter())
            .filter_map(|output| match output {
                HarnessOutput::Event(ThreadEvent::GoalUpdated { goal, .. }) => Some(goal.is_some()),
                _ => None,
            })
            .collect()
    };
    let checks = |outputs: &[HarnessOutput]| -> Vec<GoalVerdict> {
        (outputs.iter())
            .filter_map(|output| match output {
                HarnessOutput::Event(ThreadEvent::ItemCompleted(item)) => match &item.kind {
                    ItemKind::GoalChecked(check) => Some(check.verdict),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    };
    let goal_checked = |output: &HarnessOutput| {
        matches!(output, HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
            if matches!(item.kind, ItemKind::GoalChecked(_)))
    };

    let mut session = start(None);
    let goal = message("/goal You have said the word banana. Complete it once you have.");
    session.input.send(goal).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert_eq!(goals(&outputs).first(), Some(&true));
    assert_eq!(goals(&outputs).last(), Some(&false));
    assert_eq!(checks(&outputs).last(), Some(&GoalVerdict::Met));
    let thread = (outputs.iter()).find_map(|output| match output {
        HarnessOutput::SessionInfo {
            harness_session_id, ..
        } => harness_session_id.clone(),
        _ => None,
    });

    let count = "/goal Count to 500, one number per turn: end your turn after every number. \
        No tools but the goal's.";
    session.input.send(message(count)).await.unwrap();
    until(&mut session.output, goal_checked).await;
    session.input.send(HarnessInput::Interrupt).await.unwrap();
    until(&mut session.output, turn_completed).await;
    session.input.send(HarnessInput::Stop).await.unwrap();
    until(&mut session.output, exited).await;

    // Resumed, it waits for a message, then goes on.
    let mut session = start(thread);
    let has_goal = |output: &HarnessOutput| matches!(output, HarnessOutput::Event(ThreadEvent::GoalUpdated { goal, .. }) if goal.is_some());
    until(&mut session.output, has_goal).await;
    let early = tokio::time::timeout(Duration::from_secs(3), session.output.recv()).await;
    assert!(early.is_err(), "{early:?}");
    session.input.send(message("Go on")).await.unwrap();
    until(&mut session.output, goal_checked).await;
    session.input.send(HarnessInput::ClearGoal).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert_eq!(goals(&outputs).last(), Some(&false));

    let next = message("Reply with exactly the word: hello");
    session.input.send(next).await.unwrap();
    let outputs = until(&mut session.output, turn_completed).await;
    assert!(answered(&outputs, "hello"));
    assert!(goals(&outputs).is_empty() && checks(&outputs).is_empty());
}

async fn the_real_cli_suggests_a_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config: RunConfig {
            model: Some("gpt-6-luna".into()),
            effort: Some(protocol::Effort::Low),
            ..RunConfig::default()
        },
        suggest: true,
        ..options(dir.path())
    };
    let mut session = Codex::new(None).start(options).unwrap();
    let text = "I'm building a todo app in React. Give me a three-step plan in three short lines. \
        Don't use tools.";
    session.input.send(message(text)).await.unwrap();
    until(&mut session.output, suggested).await;
}

async fn the_real_cli_hands_conversations_over() {
    let dir = tempfile::tempdir().unwrap();
    let start = |resume: Option<&str>, fork: bool| {
        let options = StartOptions {
            config: RunConfig {
                model: Some("gpt-6-luna".into()),
                effort: Some(protocol::Effort::Low),
                ..RunConfig::default()
            },
            resume: resume.map(str::to_owned),
            fork,
            ..options(dir.path())
        };
        Codex::new(None).start(options).unwrap()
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
    // A command takes no text along, so the history goes in by itself.
    other.input.send(told("/compact", history)).await.unwrap();
    until(&mut other.output, turn_completed).await;
    other.input.send(told(ask, "")).await.unwrap();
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
