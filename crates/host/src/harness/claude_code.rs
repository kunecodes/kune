//! The Claude Code adapter: one long-running `claude -p` per session, speaking `stream-json`
//! on stdin and stdout.

mod parser;
mod wire;

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use protocol::{EndReason, HarnessId, HarnessInfo};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::mpsc,
    task::JoinHandle,
};

use self::parser::{Actions, Parser};
use super::{Harness, HarnessError, HarnessInput, HarnessOutput, HarnessSession, StartOptions};

const NAME: &str = "Claude Code";
/// `--permission-prompt-tool stdio` is undocumented but needed: without it `--permission-prompts
/// host` denies every prompt instead of sending `can_use_tool` requests. The mode is forced to
/// `manual` so a user's default (e.g. `bypassPermissions`) can't skip Kune's approvals.
const ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--permission-prompts",
    "host",
    "--permission-prompt-tool",
    "stdio",
    "--permission-mode",
    "manual",
];
/// How long a stopped session gets to exit after its stdin closes before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(2);
const STDERR_TAIL_LINES: usize = 20;

pub struct ClaudeCode {
    binary: Option<PathBuf>,
    version: Arc<OnceLock<String>>,
}

impl ClaudeCode {
    /// `path` overrides the `PATH` lookup for `claude`. The version is read from
    /// `claude --version` in the background.
    pub fn new(path: Option<&Path>) -> Self {
        let binary = which::which(path.unwrap_or(Path::new("claude"))).ok();
        let version = Arc::new(OnceLock::new());
        if let Some(binary) = binary.clone() {
            let version = version.clone();
            let spawned = std::thread::Builder::new()
                .name("kune-claude-version".into())
                .spawn(move || {
                    if let Some(found) = read_version(&binary) {
                        let _ = version.set(found);
                    }
                });
            if let Err(error) = spawned {
                tracing::warn!(%error, "failed to read the claude version");
            }
        }
        Self { binary, version }
    }

    /// The resolved executable, or `None` if it isn't installed.
    pub fn binary(&self) -> Option<&Path> {
        self.binary.as_deref()
    }
}

impl Harness for ClaudeCode {
    fn info(&self) -> HarnessInfo {
        HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: NAME.to_owned(),
            available: self.binary.is_some(),
            version: self.version.get().cloned(),
        }
    }

    /// A new session gets the Kune session ID as its `--session-id`; a resumed one keeps the
    /// ID it had. Either way the ID is reported first, so it is saved before any output.
    fn start(&self, opts: StartOptions) -> Result<HarnessSession, HarnessError> {
        let Some(binary) = &self.binary else {
            return Err(HarnessError::NotInstalled(NAME.to_owned()));
        };
        let (flag, harness_session_id) = match opts.resume {
            Some(id) => ("--resume", id),
            None => ("--session-id", opts.session_id.to_string()),
        };
        let mut command = Command::new(binary);
        command
            .args(ARGS)
            .arg(flag)
            .arg(&harness_session_id)
            .current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(model) = &opts.model {
            command.arg("--model").arg(model);
        }
        let mut child = command.spawn().map_err(|source| HarnessError::Spawn {
            name: NAME.to_owned(),
            source,
        })?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");

        let (input_tx, input_rx) = mpsc::channel(16);
        let (output_tx, output_rx) = mpsc::channel(256);
        let _ = output_tx.try_send(HarnessOutput::SessionInfo {
            harness_session_id: Some(harness_session_id.clone()),
            model: None,
        });
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let process = Process {
            parser: Parser::new(opts.session_id, Some(harness_session_id)),
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout).lines(),
            stderr: tokio::spawn(read_stderr(stderr, tail.clone())),
            tail,
            input: input_rx,
            output: output_tx,
        };
        tokio::spawn(process.run());
        Ok(HarnessSession {
            input: input_tx,
            output: output_rx,
        })
    }
}

fn read_version(binary: &Path) -> Option<String> {
    let output = std::process::Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let stdout = String::from_utf8(output.stdout).ok()?;
    stdout.split_whitespace().next().map(str::to_owned)
}

async fn read_stderr(stderr: ChildStderr, tail: Arc<Mutex<VecDeque<String>>>) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::debug!(line, "claude stderr");
        let mut tail = tail.lock().unwrap();
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    }
}

/// The thread actor stopped listening.
struct Gone;

struct Process {
    parser: Parser,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr: JoinHandle<()>,
    tail: Arc<Mutex<VecDeque<String>>>,
    input: mpsc::Receiver<HarnessInput>,
    output: mpsc::Sender<HarnessOutput>,
}

impl Process {
    async fn run(mut self) {
        let reason = loop {
            tokio::select! {
                input = self.input.recv() => {
                    let actions = match input {
                        Some(HarnessInput::UserMessage(content)) => self.parser.send(content),
                        Some(HarnessInput::ResolveApproval { approval_id, decision }) => {
                            self.parser.resolve(approval_id, decision)
                        }
                        Some(HarnessInput::Interrupt) => self.parser.interrupt(),
                        Some(HarnessInput::Stop) | None => break self.stop().await,
                    };
                    if self.apply(actions).await.is_err() {
                        return;
                    }
                }
                line = self.stdout.next_line() => match line {
                    Ok(Some(line)) => {
                        let actions = self.parser.line(&line);
                        if self.apply(actions).await.is_err() {
                            return;
                        }
                    }
                    Ok(None) | Err(_) => break self.exited().await,
                },
            }
        };
        let _ = self.output.send(HarnessOutput::Exited(reason)).await;
    }

    async fn apply(&mut self, actions: Actions) -> Result<(), Gone> {
        for line in actions.stdin {
            self.write(&line).await;
        }
        for output in actions.outputs {
            self.output.send(output).await.map_err(|_| Gone)?;
        }
        Ok(())
    }

    /// A failed write means Claude is gone; its exit shows up on stdout.
    async fn write(&mut self, line: &str) {
        let Some(stdin) = &mut self.stdin else {
            return;
        };
        let written = async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await
        };
        if let Err(error) = written.await {
            tracing::debug!(%error, "failed to write to claude");
            self.stdin = None;
        }
    }

    /// Closes stdin and passes on what Claude still prints; kills it if it hasn't exited
    /// within `STOP_GRACE`.
    async fn stop(&mut self) -> EndReason {
        self.stdin = None;
        let drain = async {
            while let Ok(Some(line)) = self.stdout.next_line().await {
                let actions = self.parser.line(&line);
                if self.apply(actions).await.is_err() {
                    break;
                }
            }
            let _ = self.child.wait().await;
        };
        if tokio::time::timeout(STOP_GRACE, drain).await.is_err() {
            tracing::debug!("killing claude after the stop grace period");
            let _ = self.child.kill().await;
        }
        EndReason::Stopped
    }

    async fn exited(&mut self) -> EndReason {
        self.stdin = None;
        let status = self.child.wait().await;
        let _ = tokio::time::timeout(Duration::from_secs(1), &mut self.stderr).await;
        match status {
            Ok(status) if status.success() => EndReason::Completed,
            Ok(status) => EndReason::Crashed {
                code: status.code(),
                message: self.crash_message(status),
            },
            Err(error) => EndReason::Crashed {
                code: None,
                message: Some(format!("failed to wait for claude: {error}")),
            },
        }
    }

    fn crash_message(&self, status: ExitStatus) -> Option<String> {
        let tail = self.tail.lock().unwrap();
        if tail.is_empty() {
            return Some(format!("claude exited with {status}"));
        }
        Some(Vec::from(tail.clone()).join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use protocol::{SessionId, ThreadId};

    use super::*;

    #[test]
    fn missing_override_is_unavailable() {
        let harness = ClaudeCode::new(Some(Path::new("/nonexistent/claude")));
        assert!(!harness.info().available);
        let opts = StartOptions {
            session_id: SessionId::generate(),
            thread_id: ThreadId::generate(),
            cwd: PathBuf::from("/"),
            resume: None,
            model: None,
        };
        assert!(matches!(
            harness.start(opts),
            Err(HarnessError::NotInstalled(_))
        ));
    }
}
