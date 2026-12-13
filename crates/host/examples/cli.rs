//! A REPL over the host, for trying the engine before there's a UI. Adds the current
//! directory's repo as a project, reopens its last CLI thread (or creates one), sends each line
//! you type, and prints what comes back as it streams.
//!
//! `cargo run -p host --example cli -- [--fake] [--worktree] [--new]`
//!
//! It uses the app's data directory (`~/.kune.dev` in debug builds, or `KUNE_HOME`).

use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, Write},
    path::Path,
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{
    ApprovalDecision, ClientMessage, Command, ContentBlock, DeviceId, HarnessId, HostMessage,
    HostState, ItemId, ItemKind, ItemStatus, Project, ProtocolVersion, Reply, RequestId, Stream,
    ThreadDelta, ThreadEvent, ThreadId, ThreadState,
};
use tokio::sync::mpsc;

const USAGE: &str = "usage: cli [--fake] [--worktree] [--new]
  --fake      use the scripted fake harness instead of Claude Code
  --worktree  run the thread in its own git worktree
  --new       start a new thread instead of reopening the last one";
const THREAD_TITLE: &str = "CLI";
const HELP: &str =
    "Type a message to send it. /approve [session], /deny, /interrupt, /help, /quit.";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";
const OUTPUT_PREVIEW_LINES: usize = 5;

struct Args {
    fake: bool,
    worktree: bool,
    new: bool,
}

impl Args {
    fn parse() -> Result<Self> {
        let mut args = Self {
            fake: false,
            worktree: false,
            new: false,
        };
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--fake" => args.fake = true,
                "--worktree" => args.worktree = true,
                "--new" => args.new = true,
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                other => bail!("unknown argument {other}\n{USAGE}"),
            }
        }
        Ok(args)
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse()?;
    let _log = logging::init("host-cli");
    paths::ensure_dirs().context("failed to create the data directories")?;
    let identity = Identity::load_or_create().context("failed to load the device identity")?;
    let mut config = HostConfig::new(identity);
    if args.fake {
        config.harnesses.push(Arc::new(FakeHarness::new()));
    }
    let host = Host::start(config).context("failed to start the host")?;
    let result = Repl::start(&host, &args).await;
    let result = match result {
        Ok(mut repl) => repl.run().await,
        Err(error) => Err(error),
    };
    host.shutdown().await;
    result
}

struct Repl {
    conn: host::Connection,
    thread_id: ThreadId,
    state: Option<ThreadState>,
    /// What each pending request was, for its error message.
    requests: HashMap<RequestId, &'static str>,
    /// The item whose text is streaming onto the current line.
    streaming: Option<ItemId>,
    /// Sessions whose model has been printed.
    announced: HashSet<protocol::SessionId>,
}

impl Repl {
    /// Connects, finds or adds the project for the current directory, and reopens the newest
    /// CLI thread with the same harness and worktree setting, or creates one.
    async fn start(host: &Host, args: &Args) -> Result<Self> {
        let mut conn = host.connect();
        conn.tx
            .send(ClientMessage::Hello {
                version: ProtocolVersion::CURRENT,
                device_id: DeviceId::generate(),
                client_name: "host-cli".into(),
                client_version: env!("CARGO_PKG_VERSION").into(),
            })
            .await?;
        match conn.rx.recv().await {
            Some(HostMessage::Welcome { host_name, .. }) => {
                println!("{DIM}connected to {host_name}{RESET}");
            }
            other => bail!("the host refused the connection: {other:?}"),
        }

        let cwd = std::env::current_dir().context("failed to read the current directory")?;
        let root = host::git::toplevel(&cwd)
            .await
            .with_context(|| format!("{} is not in a git repository", cwd.display()))?;
        conn.tx
            .send(ClientMessage::Subscribe {
                stream: Stream::Host,
                since: None,
            })
            .await?;
        let host_state = match conn.rx.recv().await {
            Some(HostMessage::HostSnapshot { state }) => state,
            other => bail!("expected the host snapshot, got {other:?}"),
        };
        let project = match existing_project(&host_state, &root) {
            Some(project) => project,
            None => {
                let root = root.to_string_lossy().into_owned().into();
                match request(&mut conn, Command::CreateProject { root, name: None }).await? {
                    Reply::Project { project } => project,
                    other => bail!("unexpected reply {other:?}"),
                }
            }
        };
        conn.tx
            .send(ClientMessage::Unsubscribe {
                stream: Stream::Host,
            })
            .await?;

        let harness = if args.fake {
            FakeHarness::id()
        } else {
            HarnessId::CLAUDE_CODE
        };
        let previous = host_state
            .threads
            .iter()
            .filter(|t| {
                t.project_id == project.id
                    && t.title == THREAD_TITLE
                    && t.harness == harness
                    && t.worktree.is_some() == args.worktree
                    && !t.archived
            })
            .max_by_key(|t| t.created_at)
            .filter(|_| !args.new)
            .cloned();
        let (thread, verb) = match previous {
            Some(thread) => (thread, "reopened"),
            None => {
                let command = Command::CreateThread {
                    project_id: project.id,
                    harness: harness.clone(),
                    title: Some(THREAD_TITLE.into()),
                    worktree: args.worktree,
                };
                match request(&mut conn, command).await? {
                    Reply::Thread { thread } => (thread, "new"),
                    other => bail!("unexpected reply {other:?}"),
                }
            }
        };
        let place = match &thread.worktree {
            Some(worktree) => format!("worktree {} on {}", worktree.path, worktree.branch),
            None => project.root.to_string(),
        };
        println!(
            "{DIM}{verb} {harness} thread {} in {} ({place}){RESET}",
            thread.id, project.name
        );
        println!("{DIM}{HELP}{RESET}");
        conn.tx
            .send(ClientMessage::Subscribe {
                stream: Stream::Thread {
                    thread_id: thread.id,
                },
                since: None,
            })
            .await?;
        Ok(Self {
            conn,
            thread_id: thread.id,
            state: None,
            requests: HashMap::new(),
            streaming: None,
            announced: HashSet::new(),
        })
    }

    async fn run(&mut self) -> Result<()> {
        let mut lines = stdin_lines();
        loop {
            tokio::select! {
                line = lines.recv() => match line {
                    Some(line) => {
                        if !self.input(line.trim()).await? {
                            return Ok(());
                        }
                    }
                    None => return Ok(()),
                },
                message = self.conn.rx.recv() => match message {
                    Some(message) => self.show(message),
                    None => bail!("the host closed the connection"),
                },
            }
        }
    }

    /// Returns `false` to quit.
    async fn input(&mut self, line: &str) -> Result<bool> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let thread_id = self.thread_id;
        let (label, command) = match words.as_slice() {
            [] => return Ok(true),
            ["/quit"] => return Ok(false),
            ["/help"] => {
                println!("{DIM}{HELP}{RESET}");
                return Ok(true);
            }
            ["/interrupt"] => ("interrupt", Command::Interrupt { thread_id }),
            ["/approve"] | ["/approve", "session"] | ["/deny"] => {
                let decision = match words.as_slice() {
                    ["/approve"] => ApprovalDecision::Allow,
                    ["/approve", _] => ApprovalDecision::AllowForSession,
                    _ => ApprovalDecision::Deny,
                };
                let Some(command) = self.resolve(decision) else {
                    println!("nothing is waiting for approval");
                    return Ok(true);
                };
                ("approval", command)
            }
            [first, ..] if first.starts_with('/') => {
                println!("unknown command {first}. {HELP}");
                return Ok(true);
            }
            _ => (
                "send",
                Command::SendMessage {
                    thread_id,
                    content: vec![ContentBlock::Text { text: line.into() }],
                },
            ),
        };
        let id = RequestId::generate();
        self.requests.insert(id, label);
        self.conn
            .tx
            .send(ClientMessage::Request { id, command })
            .await?;
        Ok(true)
    }

    /// Resolves the newest pending approval with `decision`, if there is one.
    fn resolve(&self, decision: ApprovalDecision) -> Option<Command> {
        let approval = self.state.as_ref()?.pending_approvals.last()?;
        Some(Command::ResolveApproval {
            thread_id: self.thread_id,
            approval_id: approval.id,
            decision,
        })
    }

    fn show(&mut self, message: HostMessage) {
        match message {
            HostMessage::Response { id, result } => {
                let label = self.requests.remove(&id).unwrap_or("request");
                if let Err(error) = result {
                    self.end_line();
                    println!("{label} failed: {}", error.message);
                }
            }
            HostMessage::ThreadSnapshot { state, .. } => {
                if self.state.is_none() {
                    self.history(&state);
                }
                self.state = Some(state);
            }
            HostMessage::ThreadEvent { seq, event, .. } => {
                if let Some(state) = &mut self.state
                    && let Err(gap) = state.apply(seq, &event)
                {
                    println!("{DIM}out of sync ({gap}); resubscribing{RESET}");
                    self.resubscribe();
                }
                self.event(event);
            }
            HostMessage::ThreadDelta { delta, .. } => {
                if let Some(state) = &mut self.state {
                    state.apply_delta(&delta);
                }
                if let ThreadDelta::Text { item_id, text } = delta
                    && self.streaming == Some(item_id)
                {
                    print!("{text}");
                    let _ = std::io::stdout().flush();
                }
            }
            _ => {}
        }
    }

    /// Prints a thread's earlier items when it's first opened.
    fn history(&mut self, state: &ThreadState) {
        if state.items.is_empty() {
            return;
        }
        self.meta(&format!("history ({} events)", state.seq));
        for item in &state.items {
            match &item.kind {
                ItemKind::UserMessage { content } => {
                    for block in content {
                        if let ContentBlock::Text { text } = block {
                            println!("> {text}");
                        }
                    }
                }
                ItemKind::AssistantMessage { text } => println!("{text}"),
                ItemKind::ToolCall(call) => {
                    let mark = match item.status {
                        ItemStatus::Failed => " ✗",
                        ItemStatus::Interrupted => " (interrupted)",
                        _ => "",
                    };
                    println!("⏺ {} {DIM}{}{mark}{RESET}", call.name, call.title);
                }
                ItemKind::Error { message } => println!("error: {message}"),
                ItemKind::Reasoning { .. } | ItemKind::Unknown => {}
            }
        }
        for approval in &state.pending_approvals {
            println!("? {} {DIM}(/approve or /deny){RESET}", approval.title);
        }
        self.meta("end of history");
    }

    fn event(&mut self, event: ThreadEvent) {
        match event {
            ThreadEvent::SessionStarted(session) => {
                if let Some(model) = &session.model
                    && self.announced.insert(session.id)
                {
                    self.meta(&format!("session started ({model})"));
                }
            }
            ThreadEvent::ItemStarted(item) => match &item.kind {
                ItemKind::AssistantMessage { .. } => {
                    self.end_line();
                    self.streaming = Some(item.id);
                }
                ItemKind::Reasoning { .. } => {
                    self.end_line();
                    print!("{DIM}thinking… ");
                    let _ = std::io::stdout().flush();
                    self.streaming = Some(item.id);
                }
                ItemKind::ToolCall(call) => {
                    self.end_line();
                    println!("⏺ {} {DIM}{}{RESET}", call.name, call.title);
                }
                _ => {}
            },
            ThreadEvent::ItemCompleted(item) => {
                let streamed = self.streaming == Some(item.id);
                match &item.kind {
                    ItemKind::AssistantMessage { text } if !streamed => {
                        self.end_line();
                        println!("{text}");
                    }
                    ItemKind::Reasoning { .. } if streamed => print!("{RESET}"),
                    ItemKind::ToolCall(call) => {
                        self.end_line();
                        let mark = if item.status == ItemStatus::Failed {
                            "✗"
                        } else {
                            "⎿"
                        };
                        let output = call.output.as_deref().unwrap_or("");
                        let mut lines = output.lines();
                        for line in lines.by_ref().take(OUTPUT_PREVIEW_LINES) {
                            println!("  {DIM}{mark} {line}{RESET}");
                        }
                        let rest = lines.count();
                        if rest > 0 {
                            println!("  {DIM}  … {rest} more lines{RESET}");
                        }
                    }
                    ItemKind::Error { message } => {
                        self.end_line();
                        println!("error: {message}");
                    }
                    _ => {}
                }
                if streamed {
                    self.end_line();
                }
            }
            ThreadEvent::ApprovalRequested(approval) => {
                self.end_line();
                println!("? {}", approval.title);
                if let Some(detail) = &approval.detail {
                    println!("  {DIM}{detail}{RESET}");
                }
                println!("  {DIM}/approve, /approve session, or /deny{RESET}");
            }
            ThreadEvent::ApprovalResolved { decision, .. } => {
                self.meta(&format!("{decision:?}"));
            }
            ThreadEvent::TurnCompleted { outcome, usage, .. } => {
                let cost = usage
                    .cost_usd
                    .map(|cost| format!(" · ${cost:.4}"))
                    .unwrap_or_default();
                self.meta(&format!(
                    "{outcome:?} · {} in, {} out{cost}",
                    usage.input_tokens + usage.cache_read_tokens + usage.cache_write_tokens,
                    usage.output_tokens
                ));
            }
            ThreadEvent::SessionEnded { reason, .. } => {
                self.meta(&format!("session ended: {reason:?}"));
            }
            _ => {}
        }
    }

    fn meta(&mut self, text: &str) {
        self.end_line();
        println!("{DIM}· {text}{RESET}");
    }

    /// Finishes a streamed line, if one is open.
    fn end_line(&mut self) {
        if self.streaming.take().is_some() {
            println!("{RESET}");
        }
    }

    fn resubscribe(&mut self) {
        self.state = None;
        let message = ClientMessage::Subscribe {
            stream: Stream::Thread {
                thread_id: self.thread_id,
            },
            since: None,
        };
        let _ = self.conn.tx.try_send(message);
    }
}

fn existing_project(state: &HostState, root: &Path) -> Option<Project> {
    let root = root.to_string_lossy();
    state
        .projects
        .iter()
        .find(|p| p.root.as_str() == root)
        .cloned()
}

/// Sends `command` and waits for its response, skipping anything else that arrives first.
async fn request(conn: &mut host::Connection, command: Command) -> Result<Reply> {
    let id = RequestId::generate();
    conn.tx.send(ClientMessage::Request { id, command }).await?;
    loop {
        match conn.rx.recv().await {
            Some(HostMessage::Response { id: got, result }) if got == id => {
                return result.map_err(|error| anyhow::anyhow!(error.message));
            }
            Some(_) => {}
            None => bail!("the host closed the connection"),
        }
    }
}

/// Lines from stdin, read on a plain thread since stdin blocks.
fn stdin_lines() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel(16);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    rx
}
