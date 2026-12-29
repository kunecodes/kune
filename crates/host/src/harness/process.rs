use std::{
    collections::VecDeque,
    fmt,
    pin::Pin,
    process::ExitStatus,
    sync::{Arc, Mutex},
    time::Duration,
};

use protocol::{EndReason, ThreadEvent, ThreadId};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStderr, ChildStdin, ChildStdout},
    sync::mpsc,
    task::{JoinHandle, JoinSet},
};

use super::timing::{Mark, Timing};
use crate::harness::{HarnessInput, HarnessOutput, SessionIo};

// How long a stopped session gets to exit after its stdin closes before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(2);
const STDERR_FLUSH: Duration = Duration::from_secs(1);
const STDERR_TAIL_LINES: usize = 20;
// `DBG_TERMINATE_PROCESS`: Windows ended it to shut down or sign out, often before Kune is told
// to quit.
pub(crate) const ENDED_BY_WINDOWS: i32 = 0x4001_0004;

// What a protocol wants done: lines for the CLI's stdin, outputs for the host, and `crash`
// to end the session (the CLI is killed and the session ends as crashed with this message).
#[derive(Default, Debug)]
pub(super) struct Actions {
    pub(super) outputs: Vec<HarnessOutput>,
    pub(super) stdin: Vec<String>,
    pub(super) crash: Option<String>,
    // For the log.
    pub(super) marks: Vec<Mark>,
    pub(super) lookup: Option<Lookup>,
}

// Something the protocol wants read from elsewhere than the CLI's output, which it gets in
// `looked_up`. It runs beside everything else and goes with the process.
pub(super) struct Lookup(Pin<Box<dyn Future<Output = Option<String>> + Send>>);

impl Lookup {
    pub(super) fn new(found: impl Future<Output = Option<String>> + Send + 'static) -> Self {
        Self(Box::pin(found))
    }
}

impl fmt::Debug for Lookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Lookup")
    }
}

impl Actions {
    pub(super) fn event(&mut self, event: ThreadEvent) {
        self.outputs.push(HarnessOutput::Event(event));
    }
}

// A CLI session's side of the conversation, without I/O: inputs and stdout lines in, actions
// out.
pub(super) trait Protocol: Send + 'static {
    // Before any input, e.g. a handshake.
    fn start(&mut self) -> Actions {
        Actions::default()
    }

    // Every input but `Stop`, which the process handles.
    fn input(&mut self, input: HarnessInput) -> Actions;

    fn line(&mut self, line: &str) -> Actions;

    fn looked_up(&mut self, _found: Option<String>) -> Actions {
        Actions::default()
    }
}

// The host stopped listening.
struct Gone;

pub(super) struct Process<P> {
    // The CLI, for logs and messages.
    name: &'static str,
    protocol: P,
    timing: Timing,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr: JoinHandle<()>,
    tail: StderrTail,
    // What came before the CLI was started.
    held: VecDeque<HarnessInput>,
    input: mpsc::Receiver<HarnessInput>,
    output: mpsc::Sender<HarnessOutput>,
    lookups: JoinSet<Option<String>>,
}

impl<P: Protocol> Process<P> {
    // `child` must have been spawned with piped stdin, stdout and stderr.
    pub(super) fn new(
        name: &'static str,
        thread_id: ThreadId,
        mut child: Child,
        protocol: P,
        io: SessionIo,
    ) -> Self {
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let tail = StderrTail::default();
        Self {
            name,
            protocol,
            timing: Timing::new(name, thread_id),
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout).lines(),
            stderr: tokio::spawn(read_stderr(name, stderr, tail.clone())),
            tail,
            held: VecDeque::new(),
            input: io.input,
            output: io.output,
            lookups: JoinSet::new(),
        }
    }

    pub(super) fn with_held(mut self, held: VecDeque<HarnessInput>) -> Self {
        self.held = held;
        self
    }

    pub(super) async fn run(mut self) {
        let start = self.protocol.start();
        let reason = match self.apply(start).await {
            Err(Gone) => return,
            Ok(Some(message)) => self.crash(message).await,
            Ok(None) => loop {
                let actions = tokio::select! {
                    input = next_input(&mut self.held, &mut self.input) => match input {
                        Some(HarnessInput::Stop) | None => break self.stop().await,
                        Some(input) => {
                            if matches!(input, HarnessInput::UserMessage { .. }) {
                                self.timing.message();
                            }
                            self.protocol.input(input)
                        }
                    },
                    line = self.stdout.next_line() => match line {
                        Ok(Some(line)) => self.protocol.line(&line),
                        Ok(None) | Err(_) => break self.exited().await,
                    },
                    Some(found) = self.lookups.join_next() => {
                        self.protocol.looked_up(found.ok().flatten())
                    }
                };
                match self.apply(actions).await {
                    Err(Gone) => return,
                    Ok(Some(message)) => break self.crash(message).await,
                    Ok(None) => {}
                }
            },
        };
        let _ = self.output.send(HarnessOutput::Exited(reason)).await;
    }

    // The crash message, if the protocol asked to end the session.
    async fn apply(&mut self, actions: Actions) -> Result<Option<String>, Gone> {
        self.timing.note(&actions.marks, &actions.outputs);
        for line in actions.stdin {
            self.write(&line).await;
        }
        if let Some(Lookup(found)) = actions.lookup {
            self.lookups.spawn(found);
        }
        for output in actions.outputs {
            self.output.send(output).await.map_err(|_| Gone)?;
        }
        Ok(actions.crash)
    }

    // A failed write means the CLI is gone; its exit shows up on stdout.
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
            tracing::debug!(%error, "failed to write to {}", self.name);
            self.stdin = None;
        }
    }

    // Closes stdin and passes on what the CLI still prints; kills it if it hasn't exited
    // within `STOP_GRACE`.
    async fn stop(&mut self) -> EndReason {
        self.stdin = None;
        let drain = async {
            while let Ok(Some(line)) = self.stdout.next_line().await {
                let actions = self.protocol.line(&line);
                if self.apply(actions).await.is_err() {
                    break;
                }
            }
            let _ = self.child.wait().await;
        };
        if tokio::time::timeout(STOP_GRACE, drain).await.is_err() {
            tracing::debug!("killing {} after the stop grace period", self.name);
            let _ = self.child.kill().await;
        }
        EndReason::Stopped
    }

    async fn crash(&mut self, message: String) -> EndReason {
        self.stdin = None;
        let _ = self.child.kill().await;
        EndReason::Crashed {
            code: None,
            message: Some(message),
        }
    }

    async fn exited(&mut self) -> EndReason {
        self.stdin = None;
        let status = self.child.wait().await;
        let _ = tokio::time::timeout(STDERR_FLUSH, &mut self.stderr).await;
        match status {
            Ok(status) if status.success() => EndReason::Completed,
            Ok(status) if status.code() == Some(ENDED_BY_WINDOWS) => EndReason::Stopped,
            Ok(status) => EndReason::Crashed {
                code: status.code(),
                message: Some(self.crash_message(status)),
            },
            Err(error) => EndReason::Crashed {
                code: None,
                message: Some(format!("failed to wait for {}: {error}", self.name)),
            },
        }
    }

    fn crash_message(&self, status: ExitStatus) -> String {
        self.tail
            .joined()
            .unwrap_or_else(|| format!("{} exited with {status}", self.name))
    }
}

async fn next_input(
    held: &mut VecDeque<HarnessInput>,
    input: &mut mpsc::Receiver<HarnessInput>,
) -> Option<HarnessInput> {
    match held.pop_front() {
        Some(input) => Some(input),
        None => input.recv().await,
    }
}

// Does what a session needs before its CLI can start, holding on to what it's told meanwhile.
// `None` when it's stopped first.
pub(super) async fn before_start<T>(
    work: impl Future<Output = T>,
    input: &mut mpsc::Receiver<HarnessInput>,
) -> Option<(T, VecDeque<HarnessInput>)> {
    let mut work = std::pin::pin!(work);
    let mut held = VecDeque::new();
    loop {
        tokio::select! {
            done = &mut work => return Some((done, held)),
            input = input.recv() => match input {
                Some(HarnessInput::Stop) | None => return None,
                Some(input) => held.push_back(input),
            },
        }
    }
}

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

async fn read_stderr(name: &'static str, stderr: ChildStderr, tail: StderrTail) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::trace!(line, "{name} stderr");
        tail.push(line);
    }
}
