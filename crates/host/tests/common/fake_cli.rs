// For test binaries that double as a fake CLI (`harness = false`), so they run their own tests.

use std::{
    future::Future,
    io::Write,
    panic::{self, AssertUnwindSafe},
    path::Path,
    pin::Pin,
    process::ExitCode,
};

use host::{HarnessInput, HarnessOutput, StartOptions};
use protocol::{ContentBlock, ItemId, RunConfig, SessionId, ThreadEvent, ThreadId};
use serde_json::Value;
use tokio::sync::mpsc;

use super::TIMEOUT;

// Set for everything the tests start.
const RUNNING: &str = "KUNE_FAKE_CLI_TESTS";

pub type Test = fn() -> Pin<Box<dyn Future<Output = ()>>>;

// Takes libtest's filters, `--ignored` and `--list`.
pub fn run_tests(args: &[String], tests: &[(&str, Test)], ignored: &[(&str, Test)]) -> ExitCode {
    // The fake got a command it doesn't know. Running the tests for it would have each of them
    // start more fakes, until the computer gives out.
    if std::env::var_os(RUNNING).is_some() {
        eprintln!("the fake CLI doesn't know: {args:?}");
        return ExitCode::FAILURE;
    }
    // SAFETY: no other thread has started yet.
    unsafe { std::env::set_var(RUNNING, "1") };
    let filters: Vec<&str> = (args.iter())
        .filter(|arg| !arg.starts_with('-'))
        .map(String::as_str)
        .collect();
    let tests = if args.iter().any(|arg| arg == "--ignored") {
        ignored
    } else {
        tests
    };
    if args.iter().any(|arg| arg == "--list") {
        for (name, _) in tests {
            println!("{name}: test");
        }
        return ExitCode::SUCCESS;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let selected = (tests.iter())
        .filter(|(name, _)| filters.is_empty() || filters.iter().any(|f| name.contains(f)));
    let (mut passed, mut failed) = (0, Vec::new());
    for (name, test) in selected {
        let result = panic::catch_unwind(AssertUnwindSafe(|| runtime.block_on(test())));
        if result.is_ok() {
            println!("test {name} ... ok");
            passed += 1;
        } else {
            println!("test {name} ... FAILED");
            failed.push(*name);
        }
    }
    let status = if failed.is_empty() { "ok" } else { "FAILED" };
    println!(
        "\ntest result: {status}. {passed} passed; {} failed",
        failed.len()
    );
    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// What the fake does when started in `dir`.
pub fn behave(dir: &Path, behavior: &str) {
    std::fs::write(dir.join("behavior"), behavior).unwrap();
}

pub fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_default()
}

pub fn read_json(dir: &Path, file: &str) -> Vec<Value> {
    (read(dir, file).lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub fn options(cwd: &Path) -> StartOptions {
    StartOptions {
        session_id: SessionId::generate(),
        thread_id: ThreadId::generate(),
        cwd: cwd.to_owned(),
        add_dirs: Vec::new(),
        resume: None,
        fork: false,
        config: RunConfig::default(),
        mcp: None,
        suggest: false,
        auto_compact: Default::default(),
    }
}

pub fn message(text: &str) -> HarnessInput {
    HarnessInput::UserMessage {
        id: ItemId::generate(),
        content: vec![ContentBlock::Text { text: text.into() }],
        history: None,
    }
}

// Outputs up to and including the first that matches.
pub async fn until(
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

pub fn turn_completed(output: &HarnessOutput) -> bool {
    matches!(
        output,
        HarnessOutput::Event(ThreadEvent::TurnCompleted { .. })
    )
}

pub fn suggested(output: &HarnessOutput) -> bool {
    matches!(
        output,
        HarnessOutput::Event(ThreadEvent::PromptSuggested { .. })
    )
}

pub fn exited(output: &HarnessOutput) -> bool {
    matches!(output, HarnessOutput::Exited(_))
}

pub fn append(path: &Path, line: &str) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{line}").unwrap();
}
