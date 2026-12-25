use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use protocol::{
    Access, Approval, ApprovalDecision, ApprovalId, BackgroundEnded, BackgroundTask, ContentBlock,
    ContextUsage, EndReason, Goal, GoalCheck, GoalVerdict, HarnessAccount, HarnessId, HarnessInfo,
    HarnessStatus, Item, ItemId, ItemKind, ItemStatus, SessionId, Skill, Subagent, ThreadDelta,
    ThreadEvent, Timestamp, ToolCall, ToolKind, TurnId, TurnOutcome, Usage, UsageLimit,
};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, oneshot},
    task::AbortHandle,
};

use super::{
    CodeSubmitter, GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture,
    HarnessInput, HarnessOutput, HarnessSession, SignIn, StartOptions,
};

pub struct FakeHarness {
    id: HarnessId,
    forgetful: bool,
    reply: String,
    generated: String,
    hold: bool,
    silent: bool,
    ask: bool,
    insist: Option<String>,
    calls: Vec<ToolCall>,
    subagent: Option<Vec<ItemKind>>,
    background: Option<(ItemStatus, BackgroundEnded)>,
    left: Vec<(String, ToolCall)>,
    ignore_stop: bool,
    fail_updates: bool,
    usage: Vec<UsageLimit>,
    skills: Vec<Skill>,
    suggestion: Option<String>,
    context: Option<(u64, Duration)>,
    cli: Arc<FakeCli>,
    sessions: Arc<FakeSessions>,
}

// How many sessions a `FakeHarness` has started, and how many are still up.
#[derive(Default)]
pub struct FakeSessions {
    started: AtomicUsize,
    running: AtomicUsize,
    // The last one's way into Kune's MCP server.
    mcp: Mutex<Option<mcp::Endpoint>>,
    forgotten: Mutex<Vec<ItemId>>,
    opened: Mutex<Vec<(Option<String>, bool)>>,
    histories: Mutex<Vec<Option<String>>>,
    task: Mutex<Option<AbortHandle>>,
}

// Counts a session until it's dropped, so also when the host's runtime goes.
struct Running(Arc<FakeSessions>);

impl Running {
    fn new(sessions: Arc<FakeSessions>) -> Self {
        sessions.started.fetch_add(1, Ordering::SeqCst);
        sessions.running.fetch_add(1, Ordering::SeqCst);
        Self(sessions)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

impl FakeSessions {
    pub fn started(&self) -> usize {
        self.started.load(Ordering::SeqCst)
    }

    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }

    // The messages they were told to forget.
    pub fn forgotten(&self) -> Vec<ItemId> {
        lock(&self.forgotten).clone()
    }

    // For each session, the conversation it was to resume and whether in a copy of it.
    pub fn opened(&self) -> Vec<(Option<String>, bool)> {
        lock(&self.opened).clone()
    }

    // The history that came with each message.
    pub fn histories(&self) -> Vec<Option<String>> {
        lock(&self.histories).clone()
    }

    // Drops the last one's task, as the host's runtime does when it goes.
    pub fn vanish(&self) {
        if let Some(task) = lock(&self.task).take() {
            task.abort();
        }
    }

    // Calls one of Kune's tools over HTTP as the last session's agent, and blocks until it
    // answers; gives back its `CallToolResult`.
    pub fn call_tool(&self, name: &str, arguments: Value) -> Value {
        let endpoint = lock(&self.mcp).clone().expect("no session with MCP");
        let call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        });
        let answer = ureq::post(&endpoint.url)
            .header("Authorization", endpoint.authorization())
            .header("Content-Type", "application/json")
            .send(call.to_string())
            .and_then(|mut response| response.body_mut().read_to_string())
            .expect("the MCP server didn't answer");
        let mut answer: Value = serde_json::from_str(&answer).expect("not JSON");
        answer["result"].take()
    }
}

impl FakeHarness {
    pub const NAME: &str = "Fake";
    pub const VERSION: &str = "0.0.0";
    pub const LATEST_VERSION: &str = "0.0.1";
    pub const EMAIL: &str = "fake@kune.codes";
    pub const PLAN: &str = "Fake plan";
    pub const SIGN_IN_URL: &str = "https://kune.codes/sign-in";
    pub const UPDATE_ERROR: &str = "Couldn't update.";
    pub const DEFAULT_REPLY: &str = "Done.";
    pub const COMMAND: &str = "touch fake.txt";
    pub const SUBAGENT: &str = "Look around";
    // Why a goal isn't met at first. Set with a message that starts with `/goal`, it's met once
    // the turn is done.
    pub const NOT_MET: &str = "Not yet";
    pub const DENIED: &str = "The user denied this.";
    pub const DEFAULT_GENERATED: &str = "Generated text";
    pub const CONTEXT_WINDOW: u64 = 200_000;
    pub const CONTEXT_PER_TURN: u64 = 18_000;

    pub fn id() -> HarnessId {
        HarnessId::new("fake")
    }

    pub fn new() -> Self {
        Self::with_reply(Self::DEFAULT_REPLY)
    }

    pub fn with_reply(reply: impl Into<String>) -> Self {
        Self {
            id: Self::id(),
            forgetful: false,
            reply: reply.into(),
            generated: Self::DEFAULT_GENERATED.into(),
            hold: false,
            silent: false,
            ask: false,
            insist: None,
            calls: Vec::new(),
            subagent: None,
            background: None,
            left: Vec::new(),
            ignore_stop: false,
            fail_updates: false,
            usage: Vec::new(),
            skills: Vec::new(),
            suggestion: None,
            context: None,
            cli: Arc::new(FakeCli {
                signed_in: AtomicBool::new(true),
                version: Mutex::new(Self::VERSION.to_owned()),
            }),
            sessions: Arc::default(),
        }
    }

    pub fn sessions(&self) -> Arc<FakeSessions> {
        self.sessions.clone()
    }

    // Another harness than `id()`, named like its ID.
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = HarnessId::new(id.into());
        self
    }

    // Has no conversation to resume or copy any more: found out at the first message.
    pub fn forgetful(mut self) -> Self {
        self.forgetful = true;
        self
    }

    // What `generate` answers, whatever the prompt.
    pub fn generating(mut self, text: impl Into<String>) -> Self {
        self.generated = text.into();
        self
    }

    // Turns stream the reply, then stay open until interrupted.
    pub fn holding(mut self) -> Self {
        self.hold = true;
        self
    }

    // Turns stay open like `holding`'s, but say nothing.
    pub fn silent(mut self) -> Self {
        self.silent = true;
        self
    }

    // Turns run a `Bash` tool call that needs approval before the reply, until one is
    // allowed for the session or the access is full.
    pub fn asking(mut self) -> Self {
        self.ask = true;
        self
    }

    // Like `asking`, but every time and with full access too, for this reason.
    pub fn insisting(mut self, reason: impl Into<String>) -> Self {
        self.insist = Some(reason.into());
        self
    }

    // Turns make these tool calls, completed as they are, before the reply.
    pub fn calling(mut self, calls: Vec<ToolCall>) -> Self {
        self.calls = calls;
        self
    }

    // Turns start a subagent before the reply, which does these items and finishes; when
    // `holding`, it works on until the interrupt.
    pub fn delegating(mut self, items: Vec<ItemKind>) -> Self {
        self.subagent = Some(items);
        self
    }

    // Each turn leaves something in the background, which ends like this right after it.
    pub fn leaving(mut self, status: ItemStatus, ended: BackgroundEnded) -> Self {
        self.background = Some((status, ended));
        self
    }

    // Turns make this call and leave it running in the background, until it's stopped.
    pub fn backgrounding(mut self, label: impl Into<String>, call: ToolCall) -> Self {
        self.left.push((label.into(), call));
        self
    }

    // What `skills` lists, whatever the root.
    pub fn with_skills(mut self, skills: Vec<Skill>) -> Self {
        self.skills = skills;
        self
    }

    // What each turn's context holds and how long it stays cached, until a `/compact`.
    pub fn with_context(mut self, tokens: u64, cached_for: Duration) -> Self {
        self.context = Some((tokens, cached_for));
        self
    }

    // What completed turns suggest as the next message, in sessions that ask for it.
    pub fn suggesting(mut self, text: impl Into<String>) -> Self {
        self.suggestion = Some(text.into());
        self
    }

    pub fn with_usage(mut self, limits: Vec<UsageLimit>) -> Self {
        self.usage = limits;
        self
    }

    pub fn failing_updates(mut self) -> Self {
        self.fail_updates = true;
        self
    }

    // Sessions only end when the host drops them.
    pub fn ignoring_stop(mut self) -> Self {
        self.ignore_stop = true;
        self
    }
}

impl Default for FakeHarness {
    fn default() -> Self {
        Self::new()
    }
}

impl Harness for FakeHarness {
    fn info(&self) -> HarnessInfo {
        HarnessInfo {
            id: self.id.clone(),
            name: match self.id == Self::id() {
                true => Self::NAME.to_owned(),
                false => self.id.to_string(),
            },
            available: true,
            version: Some(lock(&self.cli.version).clone()),
            models: Vec::new(),
            default_model: None,
            access: vec![Access::Supervised, Access::FullAccess],
            status: HarnessStatus::default(),
            skills: !self.skills.is_empty(),
        }
    }

    fn skills(&self, _root: std::path::PathBuf) -> HarnessFuture<Result<Vec<Skill>, HarnessError>> {
        Box::pin(std::future::ready(Ok(self.skills.clone())))
    }

    // Reports its conversation's ID and the model it was started with, as Claude Code does.
    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError> {
        let (session, io) = HarnessSession::pair();
        let resumed = options.resume.clone().filter(|_| !options.fork);
        let _ = io.output.try_send(HarnessOutput::SessionInfo {
            harness_session_id: Some(resumed.unwrap_or_else(|| options.session_id.to_string())),
            model: options.config.model,
        });
        let lost = self.forgetful && options.resume.is_some();
        lock(&self.sessions.opened).push((options.resume, options.fork));
        let script = Script {
            session_id: options.session_id,
            lost,
            reply: self.reply.clone(),
            hold: self.hold,
            silent: self.silent,
            ask: self.ask,
            insist: self.insist.clone(),
            calls: self.calls.clone(),
            subagent: self.subagent.clone(),
            background: self.background.clone(),
            left: self.left.clone(),
            running: Vec::new(),
            access: options.config.access,
            context_used: 0,
            context: self.context,
            ignore_stop: self.ignore_stop,
            suggestion: self.suggestion.clone().filter(|_| options.suggest),
            input: io.input,
            output: io.output,
            sessions: self.sessions.clone(),
        };
        *lock(&self.sessions.mcp) = options.mcp;
        let running = Running::new(self.sessions.clone());
        let task = tokio::spawn(async move {
            let _running = running;
            script.run().await;
        });
        *lock(&self.sessions.task) = Some(task.abort_handle());
        Ok(session)
    }

    fn generate(&self, _options: GenerateOptions) -> Generation {
        let generated = self.generated.clone();
        Box::pin(async move { Ok(generated) })
    }

    fn check(&self) -> HarnessFuture<HarnessCheck> {
        let signed_in = self.cli.signed_in.load(Ordering::SeqCst);
        let account = HarnessAccount {
            signed_in,
            email: signed_in.then(|| Self::EMAIL.to_owned()),
            plan: signed_in.then(|| Self::PLAN.to_owned()),
            ..HarnessAccount::default()
        };
        Box::pin(std::future::ready(HarnessCheck {
            account: Some(account),
            error: None,
        }))
    }

    fn latest_version(&self) -> HarnessFuture<Result<Option<String>, HarnessError>> {
        Box::pin(std::future::ready(Ok(Some(
            Self::LATEST_VERSION.to_owned(),
        ))))
    }

    fn usage(&self) -> HarnessFuture<Result<Vec<UsageLimit>, HarnessError>> {
        Box::pin(std::future::ready(Ok(self.usage.clone())))
    }

    // Signed in once a code is submitted; a blank one is refused.
    fn sign_in(&self) -> HarnessFuture<Result<SignIn, HarnessError>> {
        let (done_tx, done_rx) = oneshot::channel::<()>();
        let done_tx = Arc::new(Mutex::new(Some(done_tx)));
        let cli = self.cli.clone();
        let code: CodeSubmitter = Arc::new(move |code: String| {
            let result = if code.trim().is_empty() {
                Err(HarnessError::InvalidCode(
                    "Paste the code the page shows.".into(),
                ))
            } else {
                cli.signed_in.store(true, Ordering::SeqCst);
                if let Some(done) = lock(&done_tx).take() {
                    let _ = done.send(());
                }
                Ok(())
            };
            Box::pin(std::future::ready(result))
        });
        let done: HarnessFuture<Result<(), HarnessError>> = Box::pin(async move {
            done_rx
                .await
                .map_err(|_| HarnessError::Failed("The sign-in ended.".into()))
        });
        Box::pin(std::future::ready(Ok(SignIn {
            url: Some(Self::SIGN_IN_URL.to_owned()),
            code: Some(code),
            done,
        })))
    }

    fn sign_out(&self) -> HarnessFuture<Result<(), HarnessError>> {
        self.cli.signed_in.store(false, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(())))
    }

    fn update(&self) -> HarnessFuture<Result<(), HarnessError>> {
        if self.fail_updates {
            let error = HarnessError::Failed(Self::UPDATE_ERROR.into());
            return Box::pin(std::future::ready(Err(error)));
        }
        *lock(&self.cli.version) = Self::LATEST_VERSION.to_owned();
        Box::pin(std::future::ready(Ok(())))
    }
}

struct FakeCli {
    signed_in: AtomicBool,
    version: Mutex<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

enum End {
    // The host stopped listening, or dropped the input.
    Gone,
    Stopped,
}

enum Answer {
    Allowed,
    Denied,
    Interrupted,
}

struct Script {
    session_id: SessionId,
    lost: bool,
    reply: String,
    hold: bool,
    silent: bool,
    ask: bool,
    insist: Option<String>,
    calls: Vec<ToolCall>,
    subagent: Option<Vec<ItemKind>>,
    background: Option<(ItemStatus, BackgroundEnded)>,
    left: Vec<(String, ToolCall)>,
    running: Vec<BackgroundTask>,
    access: Option<Access>,
    context_used: u64,
    context: Option<(u64, Duration)>,
    ignore_stop: bool,
    suggestion: Option<String>,
    input: mpsc::Receiver<HarnessInput>,
    output: mpsc::Sender<HarnessOutput>,
    sessions: Arc<FakeSessions>,
}

impl Script {
    async fn run(mut self) {
        let end = loop {
            let result = match self.input.recv().await {
                Some(HarnessInput::UserMessage {
                    id,
                    content,
                    history,
                }) => {
                    if !self.lost {
                        lock(&self.sessions.histories).push(history);
                    }
                    self.turn(id, content).await
                }
                Some(HarnessInput::Steer { id, content }) => self.turn(id, content).await,
                Some(HarnessInput::SetAccess(access)) => {
                    self.access = Some(access);
                    Ok(())
                }
                Some(HarnessInput::StopBackground { call }) => {
                    self.stop_background(None, call).await
                }
                Some(HarnessInput::ClearGoal) => self.set_goal(None).await,
                Some(HarnessInput::Forget { message }) => {
                    lock(&self.sessions.forgotten).push(message);
                    Ok(())
                }
                Some(HarnessInput::Stop) if !self.ignore_stop => Err(End::Stopped),
                Some(_) => Ok(()),
                None => Err(End::Gone),
            };
            if let Err(end) = result {
                break end;
            }
        };
        if let End::Stopped = end {
            let _ = self.send(HarnessOutput::Exited(EndReason::Stopped)).await;
        }
    }

    async fn turn(&mut self, id: ItemId, content: Vec<ContentBlock>) -> Result<(), End> {
        let turn_id = TurnId::generate();
        self.event(ThreadEvent::TurnStarted {
            turn_id,
            session_id: self.session_id,
            at: Timestamp::now(),
        })
        .await?;
        let compacts = self.context.is_some()
            && matches!(&content[..], [ContentBlock::Text { text }] if text == "/compact");
        let condition = match &content[..] {
            [ContentBlock::Text { text }] => text.strip_prefix("/goal ").map(str::to_owned),
            _ => None,
        };
        let message = Item {
            id,
            ..self.item(
                turn_id,
                ItemStatus::Completed,
                ItemKind::UserMessage { content },
            )
        };
        self.event(ThreadEvent::ItemCompleted(message)).await?;
        let has_goal = condition.is_some();
        if let Some(condition) = condition {
            let goal = Goal {
                condition,
                started_at: Timestamp::now(),
                checks: 1,
                reason: Some(FakeHarness::NOT_MET.into()),
            };
            self.set_goal(Some(goal)).await?;
            self.check_goal(turn_id, GoalVerdict::NotMet).await?;
        }

        if self.lost {
            self.send(HarnessOutput::Lost).await?;
            return Err(End::Gone);
        }

        if compacts {
            self.context = None;
            let kind = ItemKind::Compaction(Default::default());
            let item = self.item(turn_id, ItemStatus::Completed, kind);
            self.event(ThreadEvent::ItemCompleted(item)).await?;
            return self.complete(turn_id, TurnOutcome::Completed).await;
        }

        if self.silent {
            self.wait_for_interrupt(turn_id).await?;
            return self.complete(turn_id, TurnOutcome::Interrupted).await;
        }

        let asks = self.ask && self.access != Some(Access::FullAccess);
        if (asks || self.insist.is_some())
            && let Answer::Interrupted = self.ask_approval(turn_id).await?
        {
            return self.complete(turn_id, TurnOutcome::Interrupted).await;
        }

        for call in self.calls.clone() {
            let tool = self.item(turn_id, ItemStatus::InProgress, ItemKind::ToolCall(call));
            self.event(ThreadEvent::ItemStarted(tool.clone())).await?;
            let status = ItemStatus::Completed;
            self.event(ThreadEvent::ItemCompleted(Item { status, ..tool }))
                .await?;
        }

        for (label, call) in self.left.clone() {
            let tool = call.tool;
            let item = self.item(turn_id, ItemStatus::Completed, ItemKind::ToolCall(call));
            let task = BackgroundTask {
                call: item.id,
                session_id: self.session_id,
                label,
                tool,
                started_at: item.created_at,
            };
            self.event(ThreadEvent::ItemCompleted(item)).await?;
            self.running.push(task.clone());
            self.event(ThreadEvent::BackgroundStarted(task)).await?;
        }

        let subagent = match self.subagent.clone() {
            Some(items) => Some(self.delegate(turn_id, items).await?),
            None => None,
        };

        let started = self.item(
            turn_id,
            ItemStatus::InProgress,
            ItemKind::AssistantMessage {
                text: String::new(),
            },
        );
        self.event(ThreadEvent::ItemStarted(started.clone()))
            .await?;
        for word in self.reply.split_inclusive(' ') {
            let delta = ThreadDelta::Text {
                item_id: started.id,
                text: word.to_owned(),
            };
            self.send(HarnessOutput::Delta(delta)).await?;
        }
        let (status, outcome) = if self.hold {
            self.wait_for_interrupt(turn_id).await?;
            if let Some(subagent) = subagent {
                let stopped = subagent.finished(ItemStatus::Interrupted);
                self.event(ThreadEvent::SubagentUpdated(stopped)).await?;
            }
            (ItemStatus::Interrupted, TurnOutcome::Interrupted)
        } else {
            (ItemStatus::Completed, TurnOutcome::Completed)
        };
        let completed = Item {
            status,
            kind: ItemKind::AssistantMessage {
                text: self.reply.clone(),
            },
            ..started
        };
        self.event(ThreadEvent::ItemCompleted(completed)).await?;
        if has_goal && outcome == TurnOutcome::Completed {
            self.set_goal(None).await?;
            self.check_goal(turn_id, GoalVerdict::Met).await?;
        }
        self.complete(turn_id, outcome).await
    }

    async fn set_goal(&mut self, goal: Option<Goal>) -> Result<(), End> {
        let session_id = self.session_id;
        self.event(ThreadEvent::GoalUpdated { session_id, goal })
            .await
    }

    async fn check_goal(&mut self, turn_id: TurnId, verdict: GoalVerdict) -> Result<(), End> {
        let not_met = verdict == GoalVerdict::NotMet;
        let kind = ItemKind::GoalChecked(GoalCheck {
            verdict,
            reason: not_met.then(|| FakeHarness::NOT_MET.into()),
            duration_ms: None,
            checks: (!not_met).then_some(2),
        });
        let item = self.item(turn_id, ItemStatus::Completed, kind);
        self.event(ThreadEvent::ItemCompleted(item)).await
    }

    async fn delegate(&mut self, turn_id: TurnId, items: Vec<ItemKind>) -> Result<Subagent, End> {
        let call = ToolCall {
            name: "Agent".into(),
            title: FakeHarness::SUBAGENT.into(),
            tool: ToolKind::Task,
            input: json!({ "description": FakeHarness::SUBAGENT }),
            output: Some(FakeHarness::DEFAULT_REPLY.into()),
        };
        let tool = self.item(turn_id, ItemStatus::Completed, ItemKind::ToolCall(call));
        let call = tool.id;
        self.event(ThreadEvent::ItemCompleted(tool)).await?;
        let subagent = Subagent::new(call, self.session_id, TurnId::generate());
        self.event(ThreadEvent::SubagentUpdated(subagent)).await?;
        for kind in items {
            let item = self.item(subagent.turn_id, ItemStatus::Completed, kind);
            self.event(ThreadEvent::SubagentItem { call, item }).await?;
        }
        if !self.hold {
            let finished = subagent.finished(ItemStatus::Completed);
            self.event(ThreadEvent::SubagentUpdated(finished)).await?;
        }
        Ok(subagent)
    }

    async fn complete(&mut self, turn_id: TurnId, outcome: TurnOutcome) -> Result<(), End> {
        self.context_used = match self.context {
            Some((tokens, _)) => tokens,
            None => self.context_used + FakeHarness::CONTEXT_PER_TURN,
        };
        let cached_until = (self.context)
            .map(|(_, lasts)| Timestamp(Timestamp::now().0 + lasts.as_millis() as i64));
        self.event(ThreadEvent::ContextUpdated {
            session_id: self.session_id,
            context: ContextUsage {
                used_tokens: self.context_used,
                window_tokens: Some(FakeHarness::CONTEXT_WINDOW),
                cached_until,
            },
        })
        .await?;
        self.event(ThreadEvent::TurnCompleted {
            turn_id,
            outcome,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                ..Usage::default()
            },
            at: Timestamp::now(),
        })
        .await?;
        if let Some((status, ended)) = self.background.clone() {
            let kind = ItemKind::BackgroundEnded(ended);
            let item = Item::new(self.session_id, None, status, kind);
            self.event(ThreadEvent::ItemCompleted(item)).await?;
        }
        match self.suggestion.clone() {
            Some(text) if outcome == TurnOutcome::Completed => {
                self.event(ThreadEvent::PromptSuggested { turn_id, text })
                    .await
            }
            _ => Ok(()),
        }
    }

    // Like Claude Code: an interrupt denies the pending approval and ends the turn.
    async fn ask_approval(&mut self, turn_id: TurnId) -> Result<Answer, End> {
        let call = ToolCall {
            name: "Bash".into(),
            title: FakeHarness::COMMAND.into(),
            tool: ToolKind::Shell,
            input: json!({ "command": FakeHarness::COMMAND }),
            output: None,
        };
        let tool = self.item(turn_id, ItemStatus::InProgress, ItemKind::ToolCall(call));
        self.event(ThreadEvent::ItemStarted(tool.clone())).await?;
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: self.session_id,
            item_id: Some(tool.id),
            title: format!("Bash: {}", FakeHarness::COMMAND),
            detail: Some("Create an empty file".into()),
            requested_at: Timestamp::now(),
            questions: Vec::new(),
            secret: None,
            action: None,
            reason: self.insist.clone(),
            once: self.insist.is_some(),
        };
        let approval_id = approval.id;
        self.event(ThreadEvent::ApprovalRequested(approval)).await?;
        let (decision, answer) = loop {
            match self.input.recv().await {
                Some(HarnessInput::ResolveApproval {
                    approval_id: id,
                    decision,
                    ..
                }) if id == approval_id => match decision {
                    ApprovalDecision::Allow | ApprovalDecision::AllowForSession => {
                        break (decision, Answer::Allowed);
                    }
                    ApprovalDecision::Deny | ApprovalDecision::Unknown => {
                        break (ApprovalDecision::Deny, Answer::Denied);
                    }
                },
                Some(HarnessInput::Interrupt) => {
                    break (ApprovalDecision::Deny, Answer::Interrupted);
                }
                Some(HarnessInput::Steer { id, content }) => {
                    self.steered(turn_id, id, content).await?
                }
                Some(HarnessInput::SetAccess(access)) => self.access = Some(access),
                Some(HarnessInput::Stop) if !self.ignore_stop => return Err(End::Stopped),
                Some(_) => {}
                None => return Err(End::Gone),
            }
        };
        if decision == ApprovalDecision::AllowForSession {
            self.ask = false;
        }
        self.event(ThreadEvent::ApprovalResolved {
            approval_id,
            decision,
            at: Timestamp::now(),
        })
        .await?;
        let (status, output) = match answer {
            Answer::Allowed => (ItemStatus::Completed, String::new()),
            Answer::Denied => (ItemStatus::Failed, FakeHarness::DENIED.to_owned()),
            Answer::Interrupted => (ItemStatus::Interrupted, FakeHarness::DENIED.to_owned()),
        };
        let mut done = Item { status, ..tool };
        if let ItemKind::ToolCall(call) = &mut done.kind {
            call.output = Some(output);
        }
        self.event(ThreadEvent::ItemCompleted(done)).await?;
        Ok(answer)
    }

    async fn stop_background(&mut self, turn: Option<TurnId>, call: ItemId) -> Result<(), End> {
        let Some(at) = self.running.iter().position(|task| task.call == call) else {
            return Ok(());
        };
        let task = self.running.remove(at);
        self.event(ThreadEvent::BackgroundFinished { call }).await?;
        let kind = ItemKind::BackgroundEnded(BackgroundEnded {
            label: task.label,
            tool: task.tool,
            exit_code: None,
            duration_ms: None,
        });
        let item = Item::new(self.session_id, turn, ItemStatus::Interrupted, kind);
        self.event(ThreadEvent::ItemCompleted(item)).await
    }

    async fn wait_for_interrupt(&mut self, turn_id: TurnId) -> Result<(), End> {
        loop {
            match self.input.recv().await {
                Some(HarnessInput::Interrupt) => return Ok(()),
                Some(HarnessInput::ClearGoal) => return self.set_goal(None).await,
                Some(HarnessInput::StopBackground { call }) => {
                    self.stop_background(Some(turn_id), call).await?
                }
                Some(HarnessInput::Steer { id, content }) => {
                    self.steered(turn_id, id, content).await?
                }
                Some(HarnessInput::SetAccess(access)) => self.access = Some(access),
                Some(HarnessInput::Stop) if !self.ignore_stop => return Err(End::Stopped),
                Some(_) => {}
                None => return Err(End::Gone),
            }
        }
    }

    // A message into the running turn: its item, and nothing else changes.
    async fn steered(
        &mut self,
        turn_id: TurnId,
        id: ItemId,
        content: Vec<ContentBlock>,
    ) -> Result<(), End> {
        let kind = ItemKind::UserMessage { content };
        let message = Item {
            id,
            ..self.item(turn_id, ItemStatus::Completed, kind)
        };
        self.event(ThreadEvent::ItemCompleted(message)).await
    }

    fn item(&self, turn_id: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
        Item::new(self.session_id, Some(turn_id), status, kind)
    }

    async fn event(&self, event: ThreadEvent) -> Result<(), End> {
        self.send(HarnessOutput::Event(event)).await
    }

    async fn send(&self, output: HarnessOutput) -> Result<(), End> {
        self.output.send(output).await.map_err(|_| End::Gone)
    }
}

#[cfg(test)]
mod tests {
    use protocol::{Seq, ThreadId, ThreadState};

    use super::*;

    fn start(harness: &FakeHarness) -> (StartOptions, HarnessSession) {
        let options = StartOptions {
            session_id: SessionId::generate(),
            thread_id: ThreadId::generate(),
            cwd: std::env::temp_dir(),
            add_dirs: Vec::new(),
            resume: None,
            fork: false,
            config: Default::default(),
            mcp: None,
            suggest: false,
            auto_compact: Default::default(),
        };
        let session = harness.start(options.clone()).unwrap();
        (options, session)
    }

    fn text(text: &str) -> Vec<ContentBlock> {
        vec![ContentBlock::Text { text: text.into() }]
    }

    async fn play_turn(session: &mut HarnessSession, state: &mut ThreadState) {
        loop {
            match session.output.recv().await.expect("session ended") {
                HarnessOutput::Event(event) => {
                    let done = matches!(event, ThreadEvent::TurnCompleted { .. });
                    state.apply(state.seq.next(), &event).unwrap();
                    if done {
                        return;
                    }
                }
                HarnessOutput::Delta(delta) => {
                    assert!(state.apply_delta(&delta));
                }
                HarnessOutput::SessionInfo { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_message_plays_a_turn_that_reduces_into_thread_state() {
        let harness = FakeHarness::with_reply("Hello there friend");
        let (options, mut session) = start(&harness);
        let mut state = ThreadState::new(options.thread_id);

        session
            .input
            .send(HarnessInput::UserMessage {
                id: ItemId::generate(),
                content: text("hi"),
                history: None,
            })
            .await
            .unwrap();
        play_turn(&mut session, &mut state).await;

        assert_eq!(state.seq, Seq(6));
        assert_eq!(state.active_turn, None);
        assert_eq!(state.usage.input_tokens, 1);
        let kinds: Vec<_> = state.items.iter().map(|i| &i.kind).collect();
        assert_eq!(
            kinds,
            [
                &ItemKind::UserMessage {
                    content: text("hi")
                },
                &ItemKind::AssistantMessage {
                    text: "Hello there friend".into()
                },
            ]
        );
        assert!(
            state.items.iter().all(|i| {
                i.session_id == options.session_id && i.status == ItemStatus::Completed
            })
        );

        session
            .input
            .send(HarnessInput::UserMessage {
                id: ItemId::generate(),
                content: text("again"),
                history: None,
            })
            .await
            .unwrap();
        play_turn(&mut session, &mut state).await;
        assert_eq!(state.items.len(), 4);
        assert_eq!(state.usage.input_tokens, 2);
        assert_eq!(
            state.context,
            Some(ContextUsage {
                used_tokens: FakeHarness::CONTEXT_PER_TURN * 2,
                window_tokens: Some(FakeHarness::CONTEXT_WINDOW),
                cached_until: None,
            })
        );
    }

    #[tokio::test]
    async fn a_holding_turn_waits_for_an_interrupt() {
        let harness = FakeHarness::with_reply("Working on it").holding();
        let (options, mut session) = start(&harness);
        let mut state = ThreadState::new(options.thread_id);
        session
            .input
            .send(HarnessInput::UserMessage {
                id: ItemId::generate(),
                content: text("hi"),
                history: None,
            })
            .await
            .unwrap();
        while state.items.len() < 2
            || state.items[1].kind
                != (ItemKind::AssistantMessage {
                    text: "Working on it".into(),
                })
        {
            match session.output.recv().await.unwrap() {
                HarnessOutput::Event(event) => state.apply(state.seq.next(), &event).unwrap(),
                HarnessOutput::Delta(delta) => assert!(state.apply_delta(&delta)),
                HarnessOutput::SessionInfo { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(state.active_turn.is_some());

        session.input.send(HarnessInput::Interrupt).await.unwrap();
        play_turn(&mut session, &mut state).await;
        assert_eq!(state.items[1].status, ItemStatus::Interrupted);
        assert_eq!(state.active_turn, None);

        session
            .input
            .send(HarnessInput::UserMessage {
                id: ItemId::generate(),
                content: text("again"),
                history: None,
            })
            .await
            .unwrap();
        session.input.send(HarnessInput::Stop).await.unwrap();
        let mut outputs = Vec::new();
        while let Some(output) = session.output.recv().await {
            outputs.push(output);
        }
        assert_eq!(
            outputs.last(),
            Some(&HarnessOutput::Exited(EndReason::Stopped))
        );
    }

    #[tokio::test]
    async fn stop_exits_as_stopped() {
        let (_, mut session) = start(&FakeHarness::new());
        session.input.send(HarnessInput::Interrupt).await.unwrap();
        session.input.send(HarnessInput::Stop).await.unwrap();
        session.output.recv().await.expect("its session info");
        assert_eq!(
            session.output.recv().await,
            Some(HarnessOutput::Exited(EndReason::Stopped))
        );
        assert_eq!(session.output.recv().await, None);
    }

    #[tokio::test]
    async fn dropping_the_input_ends_the_session() {
        let (_, HarnessSession { input, mut output }) = start(&FakeHarness::new());
        drop(input);
        output.recv().await.expect("its session info");
        assert_eq!(output.recv().await, None);
    }

    #[test]
    fn info() {
        let info = FakeHarness::new().info();
        assert_eq!(info.id, FakeHarness::id());
        assert!(info.available);
    }
}
