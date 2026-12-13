//! Runs one `claude` process: feeds it Kune's inputs and passes its output through the parser.

use std::{
    collections::VecDeque,
    process::ExitStatus,
    sync::{Arc, Mutex},
    time::Duration,
};

use protocol::EndReason;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStderr, ChildStdin, ChildStdout},
    sync::mpsc,
    task::JoinHandle,
};

use super::parser::{Actions, Parser};
use crate::harness::{HarnessInput, HarnessOutput, SessionIo};

/// How long a stopped session gets to exit after its stdin closes before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(2);
/// How long to wait for the rest of stderr once the process has exited.
const STDERR_FLUSH: Duration = Duration::from_secs(1);
const STDERR_TAIL_LINES: usize = 20;

/// The thread actor stopped listening.
struct Gone;

pub(super) struct Process {
    parser: Parser,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr: JoinHandle<()>,
    tail: StderrTail,
    input: mpsc::Receiver<HarnessInput>,
    output: mpsc::Sender<HarnessOutput>,
}

impl Process {
    /// `child` must have been spawned with piped stdin, stdout and stderr.
    pub fn new(mut child: Child, parser: Parser, io: SessionIo) -> Self {
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let tail = StderrTail::default();
        Self {
            parser,
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout).lines(),
            stderr: tokio::spawn(read_stderr(stderr, tail.clone())),
            tail,
            input: io.input,
            output: io.output,
        }
    }

    pub async fn run(mut self) {
        let reason = loop {
            let actions = tokio::select! {
                input = self.input.recv() => match input {
                    Some(HarnessInput::UserMessage(content)) => self.parser.send(content),
                    Some(HarnessInput::ResolveApproval { approval_id, decision }) => {
                        self.parser.resolve(approval_id, decision)
                    }
                    Some(HarnessInput::Interrupt) => self.parser.interrupt(),
                    Some(HarnessInput::Stop) | None => break self.stop().await,
                },
                line = self.stdout.next_line() => match line {
                    Ok(Some(line)) => self.parser.line(&line),
                    Ok(None) | Err(_) => break self.exited().await,
                },
            };
            if self.apply(actions).await.is_err() {
                return;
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
        let _ = tokio::time::timeout(STDERR_FLUSH, &mut self.stderr).await;
        match status {
            Ok(status) if status.success() => EndReason::Completed,
            Ok(status) => EndReason::Crashed {
                code: status.code(),
                message: Some(self.crash_message(status)),
            },
            Err(error) => EndReason::Crashed {
                code: None,
                message: Some(format!("failed to wait for claude: {error}")),
            },
        }
    }

    fn crash_message(&self, status: ExitStatus) -> String {
        self.tail
            .joined()
            .unwrap_or_else(|| format!("claude exited with {status}"))
    }
}

/// The last `STDERR_TAIL_LINES` lines of stderr, for crash messages.
#[derive(Clone, Default)]
struct StderrTail(Arc<Mutex<VecDeque<String>>>);

impl StderrTail {
    fn push(&self, line: String) {
        let mut lines = self.0.lock().unwrap();
        if lines.len() == STDERR_TAIL_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    fn joined(&self) -> Option<String> {
        let lines = self.0.lock().unwrap();
        (!lines.is_empty()).then(|| Vec::from_iter(lines.iter().map(String::as_str)).join("\n"))
    }
}

async fn read_stderr(stderr: ChildStderr, tail: StderrTail) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::debug!(line, "claude stderr");
        tail.push(line);
    }
}
