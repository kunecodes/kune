//! The Claude Code adapter's process handling, against a shell script that plays recorded
//! output in place of `claude`.
#![cfg(unix)]

mod common;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use common::*;
use host::{
    ClaudeCode, FakeHarness, Harness, HarnessInput, HarnessOutput, HarnessSession, Host,
    HostConfig, StartOptions,
};
use identity::Identity;
use protocol::{
    Command, ContentBlock, EndReason, HarnessId, HostMessage, ItemKind, SessionId, Stream,
    ThreadEvent, ThreadId,
};
use tempfile::TempDir;
use tokio::sync::mpsc;

/// The session ID in the recordings; the script swaps in the one it was started with.
const RECORDED_ID: &str = "d9b5850d-dcfa-471e-aca6-32d45f1051ab";
const TIMEOUT: Duration = Duration::from_secs(10);

/// A fake `claude` in `dir` that reports version 9.9.9, or logs its arguments and working
/// directory and runs `body`.
fn script(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("claude");
    let log = dir.display();
    let text = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "9.9.9 (Claude Code)"; exit 0; fi
echo "$@" >> "{log}/args"
pwd -P > "{log}/cwd"
for arg in "$@"; do
  if [ "$prev" = "--session-id" ] || [ "$prev" = "--resume" ]; then SID="$arg"; fi
  prev="$arg"
done
{body}
"#
    );
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// A fake `claude` that answers each stdin message with the next turn of `fixture`.
fn replaying(dir: &Path, fixture: &str) -> PathBuf {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/claude_code/{fixture}")),
    )
    .unwrap();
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
    let log = dir.display();
    script(
        dir,
        &format!(
            r#"for turn in "{log}"/turn*.jsonl; do
  read -r line || exit 0
  printf '%s\n' "$line" >> "{log}/stdin"
  sed "s/{RECORDED_ID}/$SID/g" "$turn"
done
cat > /dev/null"#
        ),
    )
}

fn options(cwd: &Path) -> StartOptions {
    StartOptions {
        session_id: SessionId::generate(),
        thread_id: ThreadId::generate(),
        cwd: cwd.to_owned(),
        resume: None,
        model: None,
    }
}

fn message(text: &str) -> HarnessInput {
    HarnessInput::UserMessage(vec![ContentBlock::Text { text: text.into() }])
}

/// Outputs up to and including the first one that matches.
async fn until(
    output: &mut mpsc::Receiver<HarnessOutput>,
    done: impl Fn(&HarnessOutput) -> bool,
) -> Vec<HarnessOutput> {
    let mut outputs = Vec::new();
    loop {
        let output = tokio::time::timeout(TIMEOUT, output.recv())
            .await
            .expect("timed out")
            .expect("output closed");
        let last = done(&output);
        outputs.push(output);
        if last {
            return outputs;
        }
    }
}

fn turn_completed(output: &HarnessOutput) -> bool {
    matches!(
        output,
        HarnessOutput::Event(ThreadEvent::TurnCompleted { .. })
    )
}

fn exited(output: &HarnessOutput) -> bool {
    matches!(output, HarnessOutput::Exited(_))
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_default()
}

#[tokio::test]
async fn sessions_replay_a_recording_and_stop_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let claude = ClaudeCode::new(Some(&replaying(dir.path(), "plain.jsonl")));
    let opts = options(&work);
    let id = opts.session_id.to_string();
    let mut session = claude.start(opts).unwrap();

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
        "--permission-prompts host --permission-prompt-tool stdio --permission-mode manual"
    ));
    assert!(args.trim_end().ends_with(&format!("--session-id {id}")));
    assert_eq!(
        read(dir.path(), "cwd").trim(),
        work.canonicalize().unwrap().to_str().unwrap()
    );
    let stdin: Vec<serde_json::Value> = read(dir.path(), "stdin")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(stdin.len(), 2);
    assert_eq!(stdin[0]["message"]["content"][0]["text"], "first");
}

#[tokio::test]
async fn resumed_sessions_pass_the_saved_id_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(Some(&script(dir.path(), "cat > /dev/null")));
    let opts = StartOptions {
        resume: Some("abc".into()),
        model: Some("sonnet".into()),
        ..options(dir.path())
    };
    let HarnessSession { input, mut output } = claude.start(opts).unwrap();
    let first = output.recv().await.unwrap();
    assert_eq!(
        first,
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
    assert!(read(dir.path(), "args").contains("--resume abc --model sonnet"));
}

#[tokio::test]
async fn reports_its_version_and_exits_complete_or_crashed() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(Some(&script(dir.path(), "exit 0")));
    let started = Instant::now();
    while claude.info().version.is_none() && started.elapsed() < TIMEOUT {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(claude.info().version.as_deref(), Some("9.9.9"));
    let mut session = claude.start(options(dir.path())).unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Completed))
    );

    let dir = tempfile::tempdir().unwrap();
    let body = "read -r line\necho first >&2\necho boom >&2\nexit 3";
    let claude = ClaudeCode::new(Some(&script(dir.path(), body)));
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
}

#[tokio::test]
async fn stopping_kills_a_session_that_ignores_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(Some(&script(dir.path(), "exec sleep 30")));
    let mut session = claude.start(options(dir.path())).unwrap();
    let started = Instant::now();
    session.input.send(HarnessInput::Stop).await.unwrap();
    let outputs = until(&mut session.output, exited).await;
    assert_eq!(
        outputs.last(),
        Some(&HarnessOutput::Exited(EndReason::Stopped))
    );
    assert!(started.elapsed() < Duration::from_secs(4));
}

fn start_host(dir: &Path, claude: &Path) -> Host {
    let identity = Identity::load_or_create_in(dir).unwrap();
    Host::start(HostConfig {
        db_file: dir.join("host.db"),
        worktrees_dir: dir.join("worktrees"),
        claude_path: Some(claude.to_owned()),
        harnesses: vec![Arc::new(FakeHarness::new())],
        ..HostConfig::new(identity)
    })
    .unwrap()
}

async fn run_turn(host: &Host, thread_id: Option<ThreadId>, dir: &TempDir) -> ThreadId {
    let mut conn = connect(host).await;
    let thread_id = match thread_id {
        Some(id) => id,
        None => {
            let project = create_project(&mut conn, &repo(dir.path())).await;
            create_thread_with(&mut conn, &project, HarnessId::CLAUDE_CODE, false)
                .await
                .id
        }
    };
    subscribe(&mut conn, Stream::Thread { thread_id }, None).await;
    let command = Command::SendMessage {
        thread_id,
        content: vec![ContentBlock::Text { text: "hi".into() }],
    };
    let (result, _) = request_with(&mut conn, command).await;
    result.unwrap();
    loop {
        let message = tokio::time::timeout(TIMEOUT, recv(&mut conn))
            .await
            .expect("timed out");
        if let HostMessage::ThreadEvent {
            event: ThreadEvent::TurnCompleted { .. },
            ..
        } = message
        {
            return thread_id;
        }
    }
}

#[tokio::test]
async fn threads_save_the_claude_session_and_resume_it() {
    let dir = tempfile::tempdir().unwrap();
    let scripts = tempfile::tempdir().unwrap();
    let claude = replaying(scripts.path(), "plain.jsonl");

    let host = start_host(dir.path(), &claude);
    let thread_id = run_turn(&host, None, &dir).await;
    host.shutdown().await;

    let host = start_host(dir.path(), &claude);
    run_turn(&host, Some(thread_id), &dir).await;
    let mut conn = connect(&host).await;
    subscribe(&mut conn, Stream::Thread { thread_id }, None).await;
    let state = match recv(&mut conn).await {
        HostMessage::ThreadSnapshot { state, .. } => state,
        other => panic!("expected a snapshot, got {other:?}"),
    };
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
    let args = read(scripts.path(), "args");
    let runs: Vec<&str> = args.lines().collect();
    assert!(runs[0].ends_with(&format!("--session-id {id}")));
    assert!(runs[1].ends_with(&format!("--resume {id}")));
}

/// Talks to the real CLI, so it costs a few tokens: `cargo test -p host --test claude_code --
/// --ignored`.
#[tokio::test]
#[ignore = "needs the real claude CLI"]
async fn the_real_cli_answers_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let work = repo(dir.path());
    let claude = ClaudeCode::new(None);
    let opts = StartOptions {
        model: Some("haiku".into()),
        ..options(&work)
    };
    let id = opts.session_id.to_string();
    let mut session = claude.start(opts).unwrap();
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
