use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use protocol::{
    Access, ActionRequest, Approval, ApprovalDecision, ApprovalId, ContentBlock, EndReason,
    Handoff, HandoffReason, HarnessInfo, HostMessage, Item, ItemId, ItemKind, ItemStatus,
    ProjectId, RunConfig, Secret, SecretRequest, Seq, Session, SessionId, ThreadDelta, ThreadEvent,
    ThreadId, ThreadState, ThreadStatus, Timestamp, TurnId, TurnOutcome,
};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    time::Instant,
};

use crate::{
    HostError,
    checkpoints::Checkpoints,
    handoff::{self, Agent, Inherited},
    harness::{AutoCompact, GeneratedImage, HarnessInput, HarnessOutput},
    images,
    secrets::{SecretFile, Secrets},
    shared::{Setup, Shared},
    subagent,
    warm::{self, LaunchSpec},
};

const LIVE_CAPACITY: usize = 1024;
// Streamed text is sent in batches: a delta waits up to this long for more of the same item.
const DELTA_WINDOW: Duration = Duration::from_millis(16);
const DELTA_CAP: usize = 16 * 1024;
// How long before its cache expires an idle thread is compacted, in ms: the compaction has to
// read the context while it's still cached.
const COMPACT_LEAD: i64 = 2 * 60_000;

#[derive(Debug)]
pub(crate) enum ThreadCommand {
    SendMessage {
        message_id: Option<ItemId>,
        content: Vec<ContentBlock>,
        // Into the running turn, if there is one.
        steer: bool,
        suggest: bool,
    },
    Interrupt {
        take_back: bool,
    },
    Withdraw {
        message_id: ItemId,
    },
    StopBackground {
        call: ItemId,
    },
    ClearGoal,
    ResolveApproval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
    },
    ProvideSecret {
        approval_id: ApprovalId,
        secret: SecretAnswer,
    },
    // A message is being written: have a session waiting for it.
    Prepare {
        suggest: bool,
    },
    // The thread's access changed: pass it on to the live session, if there is one.
    SyncAccess,
}

#[derive(Debug)]
pub(crate) enum SecretAnswer {
    Value(Secret),
    // The file of one the project has.
    Saved(PathBuf),
}

// One of Kune's own tools asking the user, on the approval card of the session that called it.
#[derive(Debug)]
pub(crate) struct Ask {
    pub session_id: SessionId,
    // The tool's name on Kune's MCP server; what "allow for session" remembers.
    pub tool: &'static str,
    pub title: String,
    pub detail: Option<String>,
    // Set for what the agent itself wants a yes to, which is always asked.
    pub action: Option<ActionRequest>,
    // Whether to use the device's apps, which clients ask in their own way.
    pub computer_use: bool,
}

#[derive(Debug)]
enum Asked {
    // Full access, or allowed for the session already.
    Allowed,
    Pending {
        approval_id: ApprovalId,
        answer: oneshot::Receiver<ApprovalDecision>,
    },
}

// Who waits for an answer to one of Kune's own questions.
enum Waiter {
    Approval {
        tool: &'static str,
        reply: oneshot::Sender<ApprovalDecision>,
    },
    // Gets the path of the file with the value; dropped when the user declines.
    Secret(oneshot::Sender<PathBuf>),
}

// Withdraws the approval if whoever waits for it stops waiting first (the agent's call timed
// out or its connection closed).
struct Withdraw {
    handle: ThreadHandle,
    approval_id: Option<ApprovalId>,
}

impl Drop for Withdraw {
    fn drop(&mut self) {
        if let Some(approval_id) = self.approval_id.take() {
            let _ = self.handle.send(Msg::Withdraw { approval_id });
        }
    }
}

pub(crate) struct Subscription {
    pub initial: Vec<HostMessage>,
    pub live: broadcast::Receiver<HostMessage>,
}

type Reply = oneshot::Sender<Result<(), HostError>>;

enum Msg {
    Subscribe {
        since: Option<Seq>,
        reply: oneshot::Sender<Subscription>,
    },
    Command {
        command: ThreadCommand,
        reply: Reply,
    },
    // Answered once the session has ended.
    Stop {
        reply: Reply,
    },
    // Ends the session without waiting for the harness, which goes with the host.
    StopForUpdate {
        reply: oneshot::Sender<bool>,
    },
    State {
        reply: oneshot::Sender<ThreadState>,
    },
    Ask {
        ask: Ask,
        reply: oneshot::Sender<Result<Asked, HostError>>,
    },
    AskSecret {
        ask: Ask,
        request: SecretRequest,
        reply: oneshot::Sender<Result<(ApprovalId, oneshot::Receiver<PathBuf>), HostError>>,
    },
    Withdraw {
        approval_id: ApprovalId,
    },
}

// The host's way into a thread's owner. `Core` keeps the only lasting one; the owner runs
// until it's dropped, when the thread is removed, or the runtime stops.
#[derive(Clone)]
pub(crate) struct ThreadHandle {
    thread_id: ThreadId,
    tx: mpsc::UnboundedSender<Msg>,
}

pub(crate) struct OwnerSpec {
    pub thread_id: ThreadId,
    pub project_id: ProjectId,
    pub cwd: PathBuf,
    pub attachments_dir: PathBuf,
    pub secrets: Secrets,
    pub status: ThreadStatus,
    pub state: ThreadState,
    pub stop_grace: Duration,
    pub idle_timeout: Duration,
    pub mcp: Option<mcp::Server>,
}

impl ThreadHandle {
    // Must be called inside the host runtime.
    pub fn spawn(spec: OwnerSpec, shared: Shared) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let thread_id = spec.thread_id;
        let owner = Owner {
            thread_id,
            project_id: spec.project_id,
            checkpoints: Checkpoints::new(thread_id, spec.cwd.clone()),
            cwd: spec.cwd,
            attachments_dir: spec.attachments_dir,
            secrets: spec.secrets,
            shared,
            errored: spec.status == ThreadStatus::Errored,
            status: spec.status,
            state: spec.state,
            live: broadcast::channel(LIVE_CAPACITY).0,
            session: None,
            turn_requested: false,
            sent: None,
            take_back: false,
            answered: HashSet::new(),
            asks: HashMap::new(),
            allowed: HashSet::new(),
            stop_grace: spec.stop_grace,
            stopping: None,
            idle_timeout: spec.idle_timeout,
            unused_since: None,
            ending_unused: false,
            pending: None,
            mcp: spec.mcp,
            idle_compaction: None,
            idle_checked: None,
            lost: HashSet::new(),
            inherited: None,
            outgoing: None,
            resending: false,
        };
        tokio::spawn(owner.run(rx));
        Self { thread_id, tx }
    }

    pub async fn subscribe(&self, since: Option<Seq>) -> Result<Subscription, HostError> {
        let (reply, rx) = oneshot::channel();
        self.send(Msg::Subscribe { since, reply })?;
        rx.await.map_err(|_| self.gone())
    }

    pub async fn command(&self, command: ThreadCommand) -> Result<(), HostError> {
        let (reply, rx) = oneshot::channel();
        self.send(Msg::Command { command, reply })?;
        rx.await.map_err(|_| self.gone())?
    }

    pub async fn stop(&self) -> Result<(), HostError> {
        let (reply, rx) = oneshot::channel();
        self.send(Msg::Stop { reply })?;
        rx.await.map_err(|_| self.gone())?
    }

    // Whether it was working.
    pub async fn stop_for_update(&self) -> Result<bool, HostError> {
        let (reply, rx) = oneshot::channel();
        self.send(Msg::StopForUpdate { reply })?;
        rx.await.map_err(|_| self.gone())
    }

    // Flushed first, so it has the text streamed so far.
    pub async fn state(&self) -> Result<ThreadState, HostError> {
        let (reply, rx) = oneshot::channel();
        self.send(Msg::State { reply })?;
        rx.await.map_err(|_| self.gone())
    }

    // Resolves with the user's answer, or at once when the session may go ahead without
    // asking. Dropping the future withdraws the question (denied).
    pub async fn ask(&self, ask: Ask) -> Result<ApprovalDecision, HostError> {
        let (reply, rx) = oneshot::channel();
        self.send(Msg::Ask { ask, reply })?;
        match rx.await.map_err(|_| self.gone())?? {
            Asked::Allowed => Ok(ApprovalDecision::Allow),
            Asked::Pending {
                approval_id,
                answer,
            } => {
                let mut withdraw = Withdraw {
                    handle: self.clone(),
                    approval_id: Some(approval_id),
                };
                // The session ending drops the question unanswered.
                let decision = answer.await.unwrap_or(ApprovalDecision::Deny);
                withdraw.approval_id = None;
                Ok(decision)
            }
        }
    }

    // Always asks, whatever the access. Resolves with the path of the file the value went to,
    // `None` if the user declined. Dropping the future withdraws the question, like `ask`.
    pub async fn ask_secret(
        &self,
        ask: Ask,
        request: SecretRequest,
    ) -> Result<Option<PathBuf>, HostError> {
        let (reply, rx) = oneshot::channel();
        self.send(Msg::AskSecret {
            ask,
            request,
            reply,
        })?;
        let (approval_id, path) = rx.await.map_err(|_| self.gone())??;
        let mut withdraw = Withdraw {
            handle: self.clone(),
            approval_id: Some(approval_id),
        };
        let path = path.await.ok();
        withdraw.approval_id = None;
        Ok(path)
    }

    fn send(&self, msg: Msg) -> Result<(), HostError> {
        self.tx.send(msg).map_err(|_| self.gone())
    }

    fn gone(&self) -> HostError {
        HostError::NotFound(format!("thread {}", self.thread_id))
    }
}

struct Running {
    session: Session,
    // What it was started with; a message for another config restarts it.
    config: RunConfig,
    suggest: bool,
    auto_compact: AutoCompact,
    computer_use: bool,
    // The conversation it was started to resume or copy.
    continues: Option<String>,
    // It's in a copy of the conversation this thread continues, so it knows all of it.
    copied: bool,
    input: mpsc::Sender<HarnessInput>,
    output: mpsc::Receiver<HarnessOutput>,
    // The agent's way into Kune's MCP server, revoked with the session.
    mcp: Option<mcp::Grant>,
    // What the user gave its agent, deleted with the session.
    secrets: Vec<SecretFile>,
}

impl Running {
    fn needs_restart(&self, setup: &Setup, suggest: bool) -> bool {
        self.session.harness != setup.harness_id
            || self.suggest != suggest
            || self.auto_compact != setup.auto_compact
            || self.computer_use != setup.computer_use
            || self.config.needs_restart(&setup.config)
    }
}

// A message on its way to an agent that may turn out to have lost its conversation, to send again
// then, with the ones sent into its turn since.
struct Outgoing {
    id: ItemId,
    content: Vec<ContentBlock>,
    suggest: bool,
    steers: Vec<(ItemId, Vec<ContentBlock>)>,
}

// The only writer of its thread's events: everything that changes the thread's state comes
// through its loop, one thing at a time.
struct Owner {
    thread_id: ThreadId,
    project_id: ProjectId,
    cwd: PathBuf,
    checkpoints: Checkpoints,
    attachments_dir: PathBuf,
    secrets: Secrets,
    shared: Shared,
    state: ThreadState,
    live: broadcast::Sender<HostMessage>,
    session: Option<Running>,
    // A message went to the harness and its turn hasn't started yet; a second one would
    // queue up behind it.
    turn_requested: bool,
    // The last message passed on to the harness, so a retry of it while its item is still
    // on the way isn't sent twice.
    sent: Option<ItemId>,
    // The running turn is being stopped, and withdrawn if the agent hasn't answered by then.
    take_back: bool,
    // Approvals passed on to the harness that it hasn't resolved yet; answering one twice
    // would reach the harness twice.
    answered: HashSet<ApprovalId>,
    // Kune's own questions on the approval card (`Ask`), answered here, not by the harness.
    asks: HashMap<ApprovalId, Waiter>,
    // Kune's tools the user allowed for the running session.
    allowed: HashSet<&'static str>,
    errored: bool,
    // What the thread record says.
    status: ThreadStatus,
    stop_grace: Duration,
    stopping: Option<Stopping>,
    idle_timeout: Duration,
    // Since when the session has had nothing to do.
    unused_since: Option<Timestamp>,
    ending_unused: bool,
    pending: Option<Pending>,
    mcp: Option<mcp::Server>,
    // The message of the idle compaction that's running. Nobody sent it, so it isn't shown, and
    // the thread still counts as idle: else it would notify that it finished.
    idle_compaction: Option<ItemId>,
    // The cache expiry already acted on, so each gets one try.
    idle_checked: Option<Timestamp>,
    // The harnesses' conversations that turned out to be gone.
    lost: HashSet<String>,
    // What the thread continues, once looked up; kept until its agent has been told.
    inherited: Option<Option<Inherited>>,
    outgoing: Option<Outgoing>,
    // `outgoing` goes to a new session next. The thread counts as running meanwhile.
    resending: bool,
}

// The session was asked to stop and has until `deadline` to exit; then it's dropped.
struct Stopping {
    deadline: Instant,
    waiting: Vec<Reply>,
}

// Deltas not yet applied to `state` or broadcast. Each one is applied and sent as one merged
// delta when flushed, so a snapshot never has text a subscriber would get again as a delta.
struct Pending {
    delta: ThreadDelta,
    deadline: Instant,
}

enum Next {
    Msg(Option<Msg>),
    Output(Option<HarnessOutput>),
    Flush,
    StopOverdue,
    CacheExpiring(Timestamp),
    Unused,
}

impl Owner {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        self.end_stale_sessions().await;
        self.sync_status().await;
        loop {
            let expiry = self.cache_expiry();
            let unused_until = self.unused_until();
            let next = tokio::select! {
                msg = rx.recv() => Next::Msg(msg),
                output = next_output(&mut self.session) => Next::Output(output),
                () = flush_deadline(&self.pending) => Next::Flush,
                () = stop_deadline(&self.stopping) => Next::StopOverdue,
                expiry = cache_expiring(expiry) => Next::CacheExpiring(expiry),
                () = reached(unused_until) => Next::Unused,
            };
            match next {
                Next::Msg(Some(Msg::Subscribe { since, reply })) => {
                    let _ = reply.send(self.subscribe(since).await);
                }
                Next::Msg(Some(Msg::Command { command, reply })) => {
                    self.unused_since = None;
                    let _ = reply.send(self.command(command).await);
                }
                Next::Msg(Some(Msg::Stop { reply })) => self.stop(reply).await,
                Next::Msg(Some(Msg::StopForUpdate { reply })) => {
                    let _ = reply.send(self.stop_for_update().await);
                }
                Next::Msg(Some(Msg::State { reply })) => {
                    self.flush();
                    let _ = reply.send(self.state.clone());
                }
                Next::Msg(Some(Msg::Ask { ask, reply })) => {
                    let _ = reply.send(self.ask(ask).await);
                }
                Next::Msg(Some(Msg::AskSecret {
                    ask,
                    request,
                    reply,
                })) => {
                    let _ = reply.send(self.ask_secret(ask, request).await);
                }
                Next::Msg(Some(Msg::Withdraw { approval_id })) => {
                    self.answer_ask(approval_id, ApprovalDecision::Deny).await;
                }
                Next::Msg(None) => break,
                // The runtime took the session, which isn't a crash. The next start ends it.
                Next::Output(None | Some(HarnessOutput::Exited(_))) if self.shared.is_closing() => {
                    break;
                }
                Next::Output(output) => self.on_output(output).await,
                Next::Flush => self.flush(),
                Next::CacheExpiring(expiry) => self.compact_idle(expiry).await,
                Next::Unused => self.end_unused_session().await,
                Next::StopOverdue => {
                    tracing::warn!(thread_id = %self.thread_id, "the session didn't stop in time; dropping it");
                    self.end_session(EndReason::Stopped).await;
                }
            }
            if self.resending {
                self.resend().await;
            }
        }
        self.flush();
        self.shared.computer.forget(self.thread_id);
        if let Some(running) = self.session.take() {
            let _ = running.input.try_send(HarnessInput::Stop);
        }
    }

    // Of a thread with nothing going on and a context worth compacting.
    fn cache_expiry(&self) -> Option<Timestamp> {
        let idle = self.session.is_some()
            && self.stopping.is_none()
            && !self.turn_requested
            && self.state.active_turn.is_none()
            && self.current_status() == ThreadStatus::Idle;
        let expiry = self.state.context.filter(|_| idle)?.costly_after()?;
        (self.idle_checked != Some(expiry)).then_some(expiry)
    }

    async fn compact_idle(&mut self, expiry: Timestamp) {
        self.idle_checked = Some(expiry);
        // Late if the device slept; what still works in the background reports to the next turn.
        let subagents = &self.state.subagents;
        if Timestamp::now() >= expiry
            || (self.state.all_items()).any(|item| item.status == ItemStatus::InProgress)
            || (subagents.iter()).any(|s| s.subagent.status == ItemStatus::InProgress)
        {
            return;
        }
        let thread_id = self.thread_id;
        let wanted = self.shared.with(move |core| core.compacts_idle(thread_id));
        if !wanted.await.unwrap_or(false) {
            return;
        }
        // The cache is the running session's; another model's would read it all anew.
        let Ok(setup) = self.setup().await else {
            return;
        };
        if (self.session.as_ref()).is_none_or(|running| {
            running.session.harness != setup.harness_id
                || running.config.needs_restart(&setup.config)
        }) {
            return;
        }
        let id = ItemId::generate();
        let content = vec![ContentBlock::Text {
            text: "/compact".into(),
        }];
        let message = HarnessInput::UserMessage {
            id,
            content,
            history: None,
        };
        match self.send_input(message) {
            Ok(()) => {
                tracing::info!(%thread_id, "compacting an idle thread");
                self.idle_compaction = Some(id);
                self.turn_requested = true;
            }
            Err(error) => tracing::warn!(%thread_id, %error, "couldn't compact an idle thread"),
        }
    }

    // When to end a session that has nothing to do and can be resumed. The secrets it was given
    // would go with it, and its agent still has their paths.
    fn unused_until(&mut self) -> Option<Timestamp> {
        let unused = (self.session.as_ref()).is_some_and(|running| {
            running.session.harness_session_id.is_some() && running.secrets.is_empty()
        }) && self.stopping.is_none()
            && !self.turn_requested
            && self.state.active_turn.is_none()
            && self.state.pending_approvals.is_empty()
            && self.state.background.is_empty();
        if !unused {
            self.unused_since = None;
            return None;
        }
        let since = *self.unused_since.get_or_insert_with(Timestamp::now);
        Some(Timestamp(since.0 + self.idle_timeout.as_millis() as i64))
    }

    // Each one holds an agent and all its MCP servers in memory. The next message resumes it.
    async fn end_unused_session(&mut self) {
        // If it has to stay, it's looked at again after another timeout.
        self.unused_since = None;
        let Some(running) = &self.session else {
            return;
        };
        let session_id = running.session.id;
        let harness_id = running.session.harness.clone();
        let thread_id = self.thread_id;
        let looked_up = (self.shared)
            .with(move |core| (core.harness(&harness_id), core.compacts_idle(thread_id)))
            .await;
        let Ok((Some(harness), compacts)) = looked_up else {
            return;
        };
        if compacts && self.cache_expiry().is_some() {
            return;
        }
        let subagents = &self.state.subagents;
        let busy = (subagents.iter()).any(|s| s.subagent.status == ItemStatus::InProgress)
            || (self.state.all_items())
                .filter(|item| item.session_id == session_id)
                .any(|item| {
                    item.status == ItemStatus::InProgress
                        || matches!(&item.kind, ItemKind::ToolCall(call) if harness.leaves_waiting(&call.name))
                });
        if busy {
            return;
        }
        tracing::info!(%thread_id, "ending an unused session");
        self.ending_unused = true;
        self.end_idle_session().await;
        self.ending_unused = false;
    }

    // Sessions only live as long as their owner, so any still open in the log ended with
    // the host that ran them.
    async fn end_stale_sessions(&mut self) {
        let open: Vec<SessionId> = (self.state.sessions.iter())
            .filter(|session| session.ended_at.is_none())
            .map(|session| session.id)
            .collect();
        for session_id in open {
            let event = ThreadEvent::SessionEnded {
                session_id,
                reason: EndReason::Stopped,
                at: Timestamp::now(),
            };
            self.emit_logged(event).await;
        }
    }

    // Flushed first, so the snapshot has every delta sent so far and the live receiver only the
    // ones after it.
    async fn subscribe(&mut self, since: Option<Seq>) -> Subscription {
        self.flush();
        let live = self.live.subscribe();
        let initial = match since {
            Some(since) if self.can_replay(since) => self.replay(since).await,
            _ => None,
        };
        let initial = initial.unwrap_or_else(|| {
            vec![HostMessage::ThreadSnapshot {
                thread_id: self.thread_id,
                state: self.state.clone(),
            }]
        });
        Subscription { initial, live }
    }

    // Deltas aren't stored, so an item still streaming can only come back whole in a
    // snapshot.
    fn can_replay(&self, since: Seq) -> bool {
        since <= self.state.seq
            && (self.state.all_items()).all(|item| item.status != ItemStatus::InProgress)
    }

    async fn replay(&self, since: Seq) -> Option<Vec<HostMessage>> {
        let thread_id = self.thread_id;
        let events = self
            .shared
            .with(move |core| core.store.thread_events(thread_id, since))
            .await;
        match events {
            Ok(Ok(events)) => Some(
                events
                    .into_iter()
                    .map(|(seq, event)| HostMessage::ThreadEvent {
                        thread_id,
                        seq,
                        event,
                    })
                    .collect(),
            ),
            Ok(Err(error)) => {
                tracing::error!(%thread_id, %error, "couldn't read events to replay");
                None
            }
            Err(_) => None,
        }
    }

    async fn command(&mut self, command: ThreadCommand) -> Result<(), HostError> {
        if self.stopping.is_some() {
            return match command {
                ThreadCommand::Interrupt { .. }
                | ThreadCommand::Withdraw { .. }
                | ThreadCommand::StopBackground { .. }
                | ThreadCommand::ClearGoal
                | ThreadCommand::SyncAccess
                | ThreadCommand::Prepare { .. } => Ok(()),
                _ => Err(HostError::InvalidState("the session is stopping".into())),
            };
        }
        let turn_running = self.state.active_turn.is_some() || self.turn_requested;
        let (approval_id, input) = match command {
            ThreadCommand::SendMessage {
                message_id,
                content,
                steer,
                suggest,
            } => {
                // A message the thread already has, or that's on its way to the harness, was
                // sent by an earlier try whose reply got lost.
                if let Some(id) = message_id
                    && (self.sent == Some(id) || (self.state.items.iter()).any(|i| i.id == id))
                {
                    return Ok(());
                }
                let id = message_id.unwrap_or_else(ItemId::generate);
                if turn_running && steer && self.session.is_some() {
                    let again = self.outgoing.is_some().then(|| content.clone());
                    self.send_input(HarnessInput::Steer { id, content })?;
                    if let (Some(outgoing), Some(content)) = (&mut self.outgoing, again) {
                        outgoing.steers.push((id, content));
                    }
                    self.sent = Some(id);
                    self.take_back = false;
                    self.idle_compaction = None;
                    self.sync_status().await;
                    return Ok(());
                }
                if turn_running {
                    return Err(HostError::InvalidState("a turn is already running".into()));
                }
                return self.send_message(id, content, suggest).await;
            }
            ThreadCommand::Prepare { suggest } => {
                if !turn_running {
                    self.prepare(suggest).await?;
                }
                return Ok(());
            }
            ThreadCommand::SyncAccess => {
                if self.session.is_some() {
                    let setup = self.setup().await?;
                    if (self.session.as_ref())
                        .is_some_and(|running| running.session.harness == setup.harness_id)
                    {
                        self.set_access(setup.config.access)?;
                    }
                }
                return Ok(());
            }
            ThreadCommand::Interrupt { take_back } => {
                if !turn_running || self.session.is_none() {
                    return Err(HostError::InvalidState("no turn is running".into()));
                }
                self.shared.computer.halt(self.thread_id);
                self.send_input(HarnessInput::Interrupt)?;
                self.outgoing = None;
                self.take_back = take_back;
                return Ok(());
            }
            ThreadCommand::Withdraw { message_id } => {
                if let Some(outgoing) = &mut self.outgoing {
                    outgoing.steers.retain(|(id, _)| *id != message_id);
                }
                let read = (self.state.items.iter()).any(|item| item.id == message_id);
                if !read && self.session.is_some() {
                    self.send_input(HarnessInput::Withdraw {
                        message: message_id,
                    })?;
                }
                return Ok(());
            }
            ThreadCommand::StopBackground { call } => {
                // One that just ended needs no stopping.
                if (self.state.background.iter()).any(|task| task.call == call) {
                    self.send_input(HarnessInput::StopBackground { call })?;
                }
                return Ok(());
            }
            ThreadCommand::ClearGoal => return self.clear_goal().await,
            ThreadCommand::ResolveApproval {
                approval_id,
                decision,
                ..
            } if self.asks.contains_key(&approval_id) => {
                if matches!(self.asks[&approval_id], Waiter::Secret(_))
                    && matches!(
                        decision,
                        ApprovalDecision::Allow | ApprovalDecision::AllowForSession
                    )
                {
                    return Err(HostError::InvalidRequest(
                        "this one needs a value, not permission".into(),
                    ));
                }
                self.answer_ask(approval_id, decision).await;
                return Ok(());
            }
            ThreadCommand::ProvideSecret {
                approval_id,
                secret,
            } => return self.provide_secret(approval_id, secret).await,
            ThreadCommand::ResolveApproval {
                approval_id,
                decision,
                answers,
            } => {
                if !(self.state.pending_approvals.iter()).any(|a| a.id == approval_id) {
                    return Err(HostError::NotFound(format!("approval {approval_id}")));
                }
                if self.answered.contains(&approval_id) {
                    return Err(HostError::InvalidState(format!(
                        "approval {approval_id} is already answered"
                    )));
                }
                let input = HarnessInput::ResolveApproval {
                    approval_id,
                    decision,
                    answers,
                };
                (approval_id, input)
            }
        };
        self.send_input(input)?;
        self.answered.insert(approval_id);
        Ok(())
    }

    // It's part of the harness's conversation, so clearing it takes a session with that.
    async fn clear_goal(&mut self) -> Result<(), HostError> {
        if self.state.goal.is_none() {
            return Ok(());
        }
        if self.session.is_none() {
            let setup = self.setup().await?;
            let agent = setup.agent();
            let last = self.state.sessions.last();
            if !last.is_some_and(|last| last.is_with(&agent.harness, agent.model.as_deref())) {
                let Some(session_id) = last.map(|last| last.id) else {
                    return Ok(());
                };
                let goal = None;
                return (self.emit(ThreadEvent::GoalUpdated { session_id, goal })).await;
            }
            self.start_session(&setup, false).await?;
        }
        self.send_input(HarnessInput::ClearGoal)
    }

    async fn send_message(
        &mut self,
        id: ItemId,
        content: Vec<ContentBlock>,
        suggest: bool,
    ) -> Result<(), HostError> {
        let setup = self.setup().await?;
        if (self.session.as_ref()).is_some_and(|running| running.needs_restart(&setup, suggest)) {
            self.end_idle_session().await;
        }
        // Each round without a session has found one more conversation gone.
        while self.session.is_none() {
            let lost = self.lost.len();
            self.start_session(&setup, suggest).await?;
            if self.lost.len() == lost {
                break;
            }
        }
        self.set_access(setup.config.access)?;
        let history = self.hand_off(&setup).await?;
        let resumes = (self.session.as_ref()).is_some_and(|running| running.continues.is_some());
        let outgoing = resumes.then(|| Outgoing {
            id,
            content: content.clone(),
            suggest,
            steers: Vec::new(),
        });
        self.checkpoints.before_message().await;
        self.send_input(HarnessInput::UserMessage {
            id,
            content,
            history,
        })?;
        self.outgoing = outgoing;
        self.sent = Some(id);
        self.turn_requested = true;
        self.sync_status().await;
        Ok(())
    }

    // What the agent about to get a message missed, with its line in the timeline.
    async fn hand_off(&mut self, setup: &Setup) -> Result<Option<String>, HostError> {
        let Some(running) = &self.session else {
            return Ok(None);
        };
        let session_id = running.session.id;
        let (copied, lookup) = (running.copied, running.mcp.is_some());
        let conversation = running.session.harness_session_id.clone();
        let to = setup.agent();
        let own = |session: &Session| {
            session.id == session_id
                || (conversation.is_some()
                    && session.harness == to.harness
                    && session.harness_session_id == conversation)
        };
        if copied || handoff::knows_any(&self.state, own) {
            self.inherited = None;
        } else {
            self.look_up_inherited().await?;
        }
        let inherited = self.inherited.as_ref().and_then(Option::as_ref);
        let Some(missed) = handoff::missed(&self.state, own, inherited) else {
            return Ok(None);
        };
        let from = missed.from.clone();
        let stayed = from.is(&to);
        let name = match stayed {
            true => None,
            false => {
                let id = from.harness.clone();
                let info = (self.shared).with(move |core| core.harness(&id).map(|h| h.info()));
                Some(agent_name(&from, info.await?.as_ref()))
            }
        };
        let Some(told) = handoff::tell(&missed, name.as_deref(), lookup) else {
            return Ok(None);
        };
        if !stayed || missed.shows() {
            let reason = match missed.inherited {
                true => HandoffReason::Forked,
                false if !stayed => HandoffReason::Switched,
                false => HandoffReason::Lost,
            };
            self.emit_handoff(Handoff {
                reason,
                from: from.harness,
                from_model: from.model,
                to: to.harness,
                to_model: to.model,
                native: false,
                omitted: told.omitted,
            })
            .await?;
        }
        Ok(Some(told.text))
    }

    // Takes the place of one whose message came to nothing. It has a turn to itself, so it can be
    // withdrawn.
    async fn emit_handoff(&mut self, handoff: Handoff) -> Result<(), HostError> {
        let Some(running) = &self.session else {
            return Ok(());
        };
        let mut item = Item::new(
            running.session.id,
            Some(TurnId::generate()),
            ItemStatus::Completed,
            ItemKind::Handoff(handoff),
        );
        if let Some(unused) = handoff::unused(&self.state) {
            item.id = unused.id;
            item.turn_id = unused.turn_id;
        }
        self.emit(ThreadEvent::ItemCompleted(item)).await
    }

    async fn look_up_inherited(&mut self) -> Result<(), HostError> {
        if self.inherited.is_none() {
            let thread_id = self.thread_id;
            let inherited = (self.shared)
                .with(move |core| core.inherited(thread_id))
                .await??;
            self.inherited = Some(inherited);
        }
        Ok(())
    }

    // The message it was sent goes to a new session, which is told what the lost one knew.
    async fn conversation_lost(&mut self) {
        let Some(running) = &self.session else {
            return;
        };
        tracing::warn!(
            thread_id = %self.thread_id,
            conversation = running.continues.as_deref(),
            "the harness no longer has the conversation"
        );
        self.lost.extend(running.continues.clone());
        self.resending = self.outgoing.is_some() && self.stopping.is_none();
        if let Some(turn) = self.state.active_turn
            && (self.resending || self.take_back)
        {
            let turn_id = turn.turn_id;
            self.emit_logged(ThreadEvent::TurnWithdrawn { turn_id })
                .await;
            self.checkpoints.forget().await;
        }
        self.end_session(EndReason::Stopped).await;
    }

    async fn resend(&mut self) {
        let Some(outgoing) = self.outgoing.take() else {
            self.resending = false;
            return;
        };
        let Outgoing {
            id,
            content,
            suggest,
            steers,
        } = outgoing;
        let sent = self.send_message(id, content.clone(), suggest).await;
        self.resending = false;
        if let Err(error) = sent {
            tracing::error!(thread_id = %self.thread_id, %error, "couldn't send a message again");
            return self.unsent(id, content, steers, error).await;
        }
        for (id, content) in steers {
            let again = self.outgoing.is_some().then(|| content.clone());
            match self.send_input(HarnessInput::Steer { id, content }) {
                Ok(()) => {
                    if let (Some(outgoing), Some(content)) = (&mut self.outgoing, again) {
                        outgoing.steers.push((id, content));
                    }
                }
                Err(error) => {
                    tracing::error!(thread_id = %self.thread_id, %error, "couldn't send a message again");
                }
            }
        }
    }

    // Its turn was withdrawn, so without this the messages would be gone.
    async fn unsent(
        &mut self,
        id: ItemId,
        content: Vec<ContentBlock>,
        steers: Vec<(ItemId, Vec<ContentBlock>)>,
        error: HostError,
    ) {
        let Some(session_id) = self.state.sessions.last().map(|session| session.id) else {
            return;
        };
        let turn_id = Some(TurnId::generate());
        let item = |kind| Item::new(session_id, turn_id, ItemStatus::Completed, kind);
        let mut items: Vec<Item> = (std::iter::once((id, content)).chain(steers))
            .map(|(id, content)| Item {
                id,
                ..item(ItemKind::UserMessage { content })
            })
            .collect();
        items.push(item(ItemKind::Error {
            message: error.to_string(),
        }));
        for item in items {
            self.emit_logged(ThreadEvent::ItemCompleted(item)).await;
        }
        self.errored = true;
        self.sync_status().await;
    }

    // Only the running session's agent can ask, during one of its turns. Full access, or the
    // tool allowed for the session, goes ahead without asking, unless the agent asks by itself.
    async fn ask(&mut self, ask: Ask) -> Result<Asked, HostError> {
        let running = self.asking_session(&ask)?;
        let allowed =
            running.config.access == Some(Access::FullAccess) || self.allowed.contains(ask.tool);
        if allowed && ask.action.is_none() {
            return Ok(Asked::Allowed);
        }
        let (reply, answer) = oneshot::channel();
        let waiter = Waiter::Approval {
            tool: ask.tool,
            reply,
        };
        let approval_id = self.show_ask(ask, None, waiter).await?;
        Ok(Asked::Pending {
            approval_id,
            answer,
        })
    }

    async fn ask_secret(
        &mut self,
        ask: Ask,
        request: SecretRequest,
    ) -> Result<(ApprovalId, oneshot::Receiver<PathBuf>), HostError> {
        self.asking_session(&ask)?;
        let (reply, path) = oneshot::channel();
        let waiter = Waiter::Secret(reply);
        let approval_id = self.show_ask(ask, Some(request), waiter).await?;
        Ok((approval_id, path))
    }

    fn asking_session(&self, ask: &Ask) -> Result<&Running, HostError> {
        let Some(running) = &self.session else {
            return Err(HostError::InvalidState("no session is running".into()));
        };
        if running.session.id != ask.session_id {
            return Err(HostError::InvalidState("that session has ended".into()));
        }
        Ok(running)
    }

    async fn show_ask(
        &mut self,
        ask: Ask,
        secret: Option<SecretRequest>,
        waiter: Waiter,
    ) -> Result<ApprovalId, HostError> {
        let name = format!("mcp__{}__{}", mcp::NAME, ask.tool);
        let item_id = (self.state.items.iter().rev())
            .find(|item| {
                item.session_id == ask.session_id
                    && item.status == ItemStatus::InProgress
                    && matches!(&item.kind, ItemKind::ToolCall(call) if call.name == name)
            })
            .map(|item| item.id);
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: ask.session_id,
            item_id,
            title: ask.title,
            detail: ask.detail,
            requested_at: Timestamp::now(),
            questions: Vec::new(),
            secret,
            action: ask.action,
            reason: None,
            once: false,
            computer_use: ask.computer_use,
        };
        let approval_id = approval.id;
        self.asks.insert(approval_id, waiter);
        if let Err(error) = self.emit(ThreadEvent::ApprovalRequested(approval)).await {
            self.asks.remove(&approval_id);
            return Err(error);
        }
        Ok(approval_id)
    }

    // The value goes to its file and nowhere else. If it can't be saved, the question stays for
    // another try.
    async fn provide_secret(
        &mut self,
        approval_id: ApprovalId,
        secret: SecretAnswer,
    ) -> Result<(), HostError> {
        match self.asks.get(&approval_id) {
            Some(Waiter::Secret(reply)) if reply.is_closed() => {
                self.answer_ask(approval_id, ApprovalDecision::Deny).await;
                return Err(HostError::InvalidState(
                    "the agent stopped waiting for it".into(),
                ));
            }
            Some(Waiter::Secret(_)) => {}
            None if !(self.state.pending_approvals.iter()).any(|a| a.id == approval_id) => {
                return Err(HostError::NotFound(format!("approval {approval_id}")));
            }
            _ => {
                return Err(HostError::InvalidRequest(
                    "this one needs permission, not a value".into(),
                ));
            }
        }
        let (path, file) = match secret {
            SecretAnswer::Saved(path) => (path, None),
            SecretAnswer::Value(secret) => {
                let secrets = self.secrets.clone();
                let file = tokio::task::spawn_blocking(move || secrets.store(&secret))
                    .await
                    .map_err(|_| HostError::Stopped)?
                    .map_err(HostError::Secret)
                    .inspect_err(|error| {
                        tracing::warn!(thread_id = %self.thread_id, error = ?error, "couldn't save a secret");
                    })?;
                (file.path().to_owned(), Some(file))
            }
        };
        self.emit(ThreadEvent::ApprovalResolved {
            approval_id,
            decision: ApprovalDecision::Allow,
            at: Timestamp::now(),
        })
        .await?;
        if let Some(Waiter::Secret(reply)) = self.asks.remove(&approval_id)
            && let Some(running) = &mut self.session
            && reply.send(path).is_ok()
        {
            running.secrets.extend(file);
        }
        Ok(())
    }

    async fn answer_ask(&mut self, approval_id: ApprovalId, decision: ApprovalDecision) {
        let Some(waiter) = self.asks.remove(&approval_id) else {
            return;
        };
        if let Waiter::Approval { tool, .. } = waiter
            && decision == ApprovalDecision::AllowForSession
        {
            self.allowed.insert(tool);
        }
        let event = ThreadEvent::ApprovalResolved {
            approval_id,
            decision,
            at: Timestamp::now(),
        };
        self.emit_logged(event).await;
        if let Waiter::Approval { reply, .. } = waiter {
            let _ = reply.send(decision);
        }
    }

    // A turn that ends takes its questions with it, as the harnesses do theirs.
    async fn deny_asks(&mut self) {
        let pending: Vec<ApprovalId> = self.asks.keys().copied().collect();
        for approval_id in pending {
            self.answer_ask(approval_id, ApprovalDecision::Deny).await;
        }
    }

    async fn stop(&mut self, reply: Reply) {
        let Some(running) = &self.session else {
            let _ = reply.send(Ok(()));
            return;
        };
        if let Some(stopping) = &mut self.stopping {
            stopping.waiting.push(reply);
            return;
        }
        self.shared.computer.halt(self.thread_id);
        let sent = running.input.try_send(HarnessInput::Stop);
        self.stopping = Some(Stopping {
            deadline: Instant::now() + self.stop_grace,
            waiting: vec![reply],
        });
        if let Err(mpsc::error::TrySendError::Closed(_)) = sent {
            self.end_session(EndReason::Stopped).await;
        }
    }

    async fn stop_for_update(&mut self) -> bool {
        self.flush();
        let working = matches!(
            self.current_status(),
            ThreadStatus::Running | ThreadStatus::AwaitingApproval
        );
        if let Some(running) = &self.session {
            let _ = running.input.try_send(HarnessInput::Stop);
        }
        // Streamed text isn't stored until its item is whole, and nobody will finish these.
        let unfinished = (self.state.items.iter())
            .filter(|item| item.status == ItemStatus::InProgress)
            .cloned()
            .collect::<Vec<_>>();
        for mut item in unfinished {
            item.status = ItemStatus::Interrupted;
            self.emit_logged(ThreadEvent::ItemCompleted(item)).await;
        }
        self.end_session(match working {
            true => EndReason::Updated,
            false => EndReason::Stopped,
        })
        .await;
        working
    }

    // `try_send`: waiting here while the harness waits for us to read its output would hang
    // both.
    fn send_input(&self, input: HarnessInput) -> Result<(), HostError> {
        let Some(running) = &self.session else {
            return Err(HostError::InvalidState("no session is running".into()));
        };
        running.input.try_send(input).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                HostError::InvalidState("the session is busy".into())
            }
            mpsc::error::TrySendError::Closed(_) => {
                HostError::InvalidState("the session has ended".into())
            }
        })
    }

    fn set_access(&mut self, access: Option<Access>) -> Result<(), HostError> {
        let Some(running) = &self.session else {
            return Ok(());
        };
        let Some(access) = access.filter(|access| running.config.access != Some(*access)) else {
            return Ok(());
        };
        self.send_input(HarnessInput::SetAccess(access))?;
        if let Some(running) = &mut self.session {
            running.config.access = Some(access);
        }
        Ok(())
    }

    // Looked up for each message: the thread may have gone to another model since the last.
    async fn setup(&self) -> Result<Setup, HostError> {
        let thread_id = self.thread_id;
        (self.shared.with(move |core| core.setup(thread_id)).await?)
            .ok_or_else(|| HostError::NotFound(format!("thread {thread_id}")))
    }

    // Between turns, so nothing is cut short; waits up to the stop grace for it to exit.
    async fn end_idle_session(&mut self) {
        let Some(running) = &self.session else {
            return;
        };
        let _ = running.input.try_send(HarnessInput::Stop);
        let deadline = Instant::now() + self.stop_grace;
        while self.session.is_some() {
            tokio::select! {
                output = next_output(&mut self.session) => self.on_output(output).await,
                () = flush_deadline(&self.pending) => self.flush(),
                () = tokio::time::sleep_until(deadline) => {
                    self.end_session(EndReason::Stopped).await;
                }
            }
        }
    }

    // A session up on an old config goes now rather than at the message, unless something in
    // it still waits for the user.
    async fn prepare(&mut self, suggest: bool) -> Result<(), HostError> {
        let setup = self.setup().await?;
        if let Some(running) = &self.session {
            if !running.needs_restart(&setup, suggest) || !self.state.pending_approvals.is_empty() {
                return Ok(());
            }
            self.end_idle_session().await;
        }
        let spec = self.launch_spec(&setup, suggest).await?;
        warm::prepare(&self.shared, spec, false).await
    }

    async fn launch_spec(&mut self, setup: &Setup, suggest: bool) -> Result<LaunchSpec, HostError> {
        let Some(harness) = setup.harness.clone() else {
            return Err(HostError::InvalidState(format!(
                "harness {} is not available",
                setup.harness_id
            )));
        };
        let (resume, fork) = self.conversation(&setup.agent()).await?;
        Ok(LaunchSpec {
            thread_id: self.thread_id,
            project_id: self.project_id,
            harness_id: setup.harness_id.clone(),
            harness,
            cwd: self.cwd.clone(),
            attachments_dir: self.attachments_dir.clone(),
            resume,
            fork,
            config: setup.config.clone(),
            mcp: self.mcp.clone(),
            suggest,
            auto_compact: setup.auto_compact,
            computer_use: setup.computer_use,
        })
    }

    // The model's conversation to go on with, and whether in a copy of it: its last one here, or
    // the one this thread continues if nothing has been said here yet.
    async fn conversation(&mut self, agent: &Agent) -> Result<(Option<String>, bool), HostError> {
        let last = (self.state.sessions.iter().rev())
            .filter(|session| session.is_with(&agent.harness, agent.model.as_deref()))
            .filter_map(|session| session.harness_session_id.as_ref())
            .find(|id| !self.lost.contains(*id));
        if let Some(last) = last {
            return Ok((Some(last.clone()), false));
        }
        if handoff::started(&self.state) {
            return Ok((None, false));
        }
        self.look_up_inherited().await?;
        let native = (self.inherited.as_ref().and_then(Option::as_ref))
            .filter(|inherited| inherited.agent.is(agent))
            .and_then(|inherited| inherited.native.clone())
            .filter(|id| !self.lost.contains(id));
        let fork = native.is_some();
        Ok((native, fork))
    }

    async fn start_session(&mut self, setup: &Setup, suggest: bool) -> Result<(), HostError> {
        let spec = self.launch_spec(setup, suggest).await?;
        let (continues, copied) = (spec.resume.clone(), spec.fork);
        let (launched, early) = warm::take_or_launch(&self.shared, spec).await?;
        tracing::info!(
            thread_id = %self.thread_id,
            harness = %setup.harness_id,
            early_ms = early.then(|| launched.at.elapsed().as_millis() as u64),
            "session started"
        );
        let mut output = launched.output;
        let mut session = Session {
            id: launched.session_id,
            thread_id: self.thread_id,
            harness: setup.harness_id.clone(),
            harness_session_id: None,
            model: None,
            picked_model: launched.config.model.clone(),
            started_at: Timestamp::now(),
            ended_at: None,
            end_reason: None,
        };
        // What the harness already knows goes into the first `SessionStarted` rather than a
        // second one; any other output waits until the session is recorded.
        let mut said = launched.said;
        said.extend(std::iter::from_fn(|| output.try_recv().ok()));
        let mut later = Vec::new();
        for output in said {
            match output {
                HarnessOutput::SessionInfo {
                    harness_session_id,
                    model,
                } => merge_info(&mut session, harness_session_id, model),
                other => later.push(other),
            }
        }
        self.emit(ThreadEvent::SessionStarted(session.clone()))
            .await?;
        self.session = Some(Running {
            session,
            config: launched.config,
            suggest: launched.suggest,
            auto_compact: launched.auto_compact,
            computer_use: launched.computer_use,
            continues,
            copied,
            input: launched.input,
            output,
            mcp: launched.grant,
            secrets: Vec::new(),
        });
        for output in later {
            self.on_output(Some(output)).await;
        }
        if copied && self.session.is_some() {
            let Agent { harness, model } = setup.agent();
            self.emit_handoff(Handoff {
                reason: HandoffReason::Forked,
                from: harness.clone(),
                from_model: model.clone(),
                to: harness,
                to_model: model,
                native: true,
                omitted: 0,
            })
            .await?;
        }
        Ok(())
    }

    async fn on_output(&mut self, output: Option<HarnessOutput>) {
        match output {
            Some(HarnessOutput::Event(
                ThreadEvent::SessionStarted(_) | ThreadEvent::SessionEnded { .. },
            )) => {
                tracing::warn!(thread_id = %self.thread_id, "harness sent a session event; ignored");
            }
            Some(HarnessOutput::Event(ThreadEvent::ItemCompleted(item)))
                if self.idle_compaction == Some(item.id) => {}
            Some(HarnessOutput::Event(event @ ThreadEvent::TurnStarted { turn_id, .. })) => {
                self.shared.computer.begin_turn(self.thread_id);
                self.emit_logged(event).await;
                // Nobody sent the message of an idle compaction, and it changes no files.
                if self.idle_compaction.is_none() {
                    self.checkpoints.start(turn_id).await;
                }
            }
            Some(HarnessOutput::Event(event)) => {
                let ThreadEvent::TurnCompleted {
                    turn_id, outcome, ..
                } = event
                else {
                    return self.emit_logged(event).await;
                };
                self.shared.computer.end_turn(self.thread_id);
                let take_back = std::mem::take(&mut self.take_back);
                let withdrawn = match outcome {
                    TurnOutcome::Interrupted if take_back => self.withdraw(turn_id).await,
                    _ => None,
                };
                // Before the event, so whoever sees the turn end finds both, and what changed.
                match withdrawn {
                    Some(_) => self.checkpoints.forget().await,
                    None => self.end_checkpoints().await,
                }
                self.emit_logged(event).await;
                self.deny_asks().await;
                if let Some(message) = withdrawn
                    && let Err(error) = self.send_input(HarnessInput::Forget { message })
                {
                    tracing::warn!(thread_id = %self.thread_id, %error, "the agent still has a message taken back");
                }
            }
            Some(HarnessOutput::Delta(delta)) => self.buffer_delta(delta),
            Some(HarnessOutput::GeneratedImage { item, image }) => {
                let item = self.keep_image(item, image).await;
                self.emit_logged(ThreadEvent::ItemCompleted(item)).await;
            }
            Some(HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            }) => {
                let Some(running) = &mut self.session else {
                    return;
                };
                let before = running.session.clone();
                merge_info(&mut running.session, harness_session_id, model);
                if running.session != before {
                    let session = running.session.clone();
                    self.emit_logged(ThreadEvent::SessionStarted(session)).await;
                }
            }
            Some(HarnessOutput::Lost) => self.conversation_lost().await,
            Some(HarnessOutput::Exited(reason)) => self.end_session(reason).await,
            None => {
                let reason = EndReason::Crashed {
                    code: None,
                    message: Some("the session ended without saying why".into()),
                };
                self.end_session(reason).await;
            }
        }
    }

    async fn end_checkpoints(&mut self) {
        if let Some((turn_id, changes)) = self.checkpoints.end().await {
            self.emit_logged(ThreadEvent::TurnChanged { turn_id, changes })
                .await;
        }
    }

    // Before the turn's end, so an idle thread never shows it. Gives back its message, unless the
    // agent has answered.
    async fn withdraw(&mut self, turn_id: TurnId) -> Option<ItemId> {
        self.flush();
        let message = self.state.unanswered(turn_id)?.id;
        self.emit(ThreadEvent::TurnWithdrawn { turn_id })
            .await
            .inspect_err(|error| {
                tracing::error!(thread_id = %self.thread_id, %error, "couldn't withdraw a turn");
            })
            .ok()?;
        // Its message is gone, so the next one hands over anew.
        if let Some(Item {
            turn_id: Some(turn_id),
            kind: ItemKind::Handoff(Handoff { native: false, .. }),
            ..
        }) = self.state.items.last()
        {
            let turn_id = *turn_id;
            self.emit_logged(ThreadEvent::TurnWithdrawn { turn_id })
                .await;
        }
        Some(message)
    }

    // One that can't be kept leaves the call as the harness answered it.
    async fn keep_image(&self, mut item: Item, image: GeneratedImage) -> Item {
        let attachments = self.attachments_dir.clone();
        let kept =
            tokio::task::spawn_blocking(move || images::keep_generated(&attachments, &image))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
        match (kept, &mut item.kind) {
            (Ok(shown), ItemKind::ToolCall(call)) => {
                call.output = Some(shown.answer(None).to_string());
            }
            (Err(error), _) => {
                tracing::warn!(thread_id = %self.thread_id, error, "couldn't keep a generated image");
            }
            _ => {}
        }
        item
    }

    async fn end_session(&mut self, reason: EndReason) {
        let Some(running) = self.session.take() else {
            return;
        };
        self.shared.computer.end_session(self.thread_id);
        // The reducer drops the session's approvals; their waiters get no answer, a denial.
        self.asks.clear();
        self.allowed.clear();
        self.take_back = false;
        if !self.resending {
            self.outgoing = None;
        }
        self.end_checkpoints().await;
        let event = ThreadEvent::SessionEnded {
            session_id: running.session.id,
            reason,
            at: Timestamp::now(),
        };
        self.emit_logged(event).await;
        for reply in self.stopping.take().into_iter().flat_map(|s| s.waiting) {
            let _ = reply.send(Ok(()));
        }
    }

    async fn emit_logged(&mut self, event: ThreadEvent) {
        if let Err(error) = self.emit(event).await {
            tracing::error!(thread_id = %self.thread_id, %error, "couldn't record a thread event");
        }
    }

    // Deltas go out before the event that follows them, so an `ItemCompleted` never overtakes
    // its text.
    fn buffer_delta(&mut self, delta: ThreadDelta) {
        let merged = match self.pending.as_mut() {
            Some(pending) => pending.delta.merge(delta),
            None => Err(delta),
        };
        if let Err(delta) = merged {
            self.flush();
            self.pending = Some(Pending {
                delta,
                deadline: Instant::now() + DELTA_WINDOW,
            });
        }
        if (self.pending.as_ref()).is_some_and(|pending| pending.delta.text().len() >= DELTA_CAP) {
            self.flush();
        }
    }

    fn flush(&mut self) {
        let Some(Pending { delta, .. }) = self.pending.take() else {
            return;
        };
        if self.state.apply_delta(&delta) {
            let _ = self.live.send(HostMessage::ThreadDelta {
                thread_id: self.thread_id,
                delta,
            });
        }
    }

    // Stored first, so no client sees an event a crash would lose.
    async fn emit(&mut self, mut event: ThreadEvent) -> Result<(), HostError> {
        self.flush();
        if let ThreadEvent::ItemCompleted(item) = &mut event {
            item.completed_at.get_or_insert_with(Timestamp::now);
        }
        if let ThreadEvent::SubagentItem { item, .. } = &mut event {
            if item.status != ItemStatus::InProgress {
                item.completed_at.get_or_insert_with(Timestamp::now);
            }
            subagent::cut_output(item);
        }
        let thread_id = self.thread_id;
        let seq = self.state.seq.next();
        let stored = event.clone();
        self.shared
            .with(move |core| core.store.append_thread_event(thread_id, seq, &stored))
            .await??;
        if let Err(gap) = self.state.apply(seq, &event) {
            tracing::error!(%thread_id, %gap, "thread state out of step with its events");
        }
        match &event {
            ThreadEvent::TurnStarted { .. } => {
                self.turn_requested = false;
                self.errored = false;
            }
            ThreadEvent::TurnCompleted { outcome, .. } => {
                self.turn_requested = false;
                self.outgoing = None;
                let unasked = self.idle_compaction.take().is_some();
                self.errored = *outcome == TurnOutcome::Failed && !unasked;
            }
            ThreadEvent::SessionEnded { reason, .. } => {
                self.turn_requested = false;
                self.idle_compaction = None;
                // The user didn't end an unused one, so its error stays.
                self.errored = matches!(reason, EndReason::Crashed { .. })
                    || (self.errored && self.ending_unused);
            }
            _ => {}
        }
        let pending = &self.state.pending_approvals;
        self.answered
            .retain(|id| pending.iter().any(|approval| approval.id == *id));
        let _ = self.live.send(HostMessage::ThreadEvent {
            thread_id,
            seq,
            event,
        });
        self.sync_status().await;
        Ok(())
    }

    fn current_status(&self) -> ThreadStatus {
        if !self.state.pending_approvals.is_empty() {
            ThreadStatus::AwaitingApproval
        } else if self.idle_compaction.is_none()
            && (self.state.active_turn.is_some() || self.turn_requested || self.resending)
        {
            ThreadStatus::Running
        } else if self.errored {
            ThreadStatus::Errored
        } else {
            ThreadStatus::Idle
        }
    }

    async fn sync_status(&mut self) {
        let status = self.current_status();
        if status == self.status {
            return;
        }
        self.status = status;
        let thread_id = self.thread_id;
        let result = self
            .shared
            .with(move |core| core.set_thread_status(thread_id, status))
            .await;
        if let Ok(Err(error)) = result {
            tracing::error!(%thread_id, %error, "couldn't update the thread's status");
        }
    }
}

async fn flush_deadline(pending: &Option<Pending>) {
    match pending {
        Some(pending) => tokio::time::sleep_until(pending.deadline).await,
        None => std::future::pending().await,
    }
}

// Resolves `COMPACT_LEAD` before, or at once if that's past.
async fn cache_expiring(expiry: Option<Timestamp>) -> Timestamp {
    let Some(expiry) = expiry else {
        return std::future::pending().await;
    };
    reached(Some(Timestamp(expiry.0 - COMPACT_LEAD))).await;
    expiry
}

async fn reached(at: Option<Timestamp>) {
    let Some(at) = at else {
        return std::future::pending().await;
    };
    // In steps: the timer may not count the time the device sleeps.
    loop {
        let left = at.0 - Timestamp::now().0;
        if left <= 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(left.min(30_000) as u64)).await;
    }
}

async fn next_output(session: &mut Option<Running>) -> Option<HarnessOutput> {
    match session {
        Some(running) => running.output.recv().await,
        None => std::future::pending().await,
    }
}

// As "Opus 5.5 (Claude Code)".
fn agent_name(agent: &Agent, info: Option<&HarnessInfo>) -> String {
    let harness = info.map_or_else(|| agent.harness.to_string(), |info| info.name.clone());
    let Some(id) = &agent.model else {
        return harness;
    };
    let model = info.and_then(|info| info.models.iter().find(|model| model.id == *id));
    let label = model.map_or(id, |model| &model.label);
    format!("{label} ({harness})")
}

fn merge_info(session: &mut Session, harness_session_id: Option<String>, model: Option<String>) {
    if harness_session_id.is_some() {
        session.harness_session_id = harness_session_id;
    }
    if model.is_some() {
        session.model = model;
    }
}

async fn stop_deadline(stopping: &Option<Stopping>) {
    match stopping {
        Some(stopping) => tokio::time::sleep_until(stopping.deadline).await,
        None => std::future::pending().await,
    }
}
