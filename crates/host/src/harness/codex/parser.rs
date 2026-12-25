use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use protocol::{
    Access, Approval, ApprovalDecision, ApprovalId, BackgroundEnded, BackgroundTask, Compaction,
    CompactionTrigger, ContentBlock, ContextUsage, Item, ItemId, ItemKind, ItemStatus, Question,
    RunConfig, SessionId, ThreadDelta, ThreadEvent, Timestamp, ToolCall, ToolKind, TurnId,
    TurnOutcome, Usage,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

mod goal;
mod subagents;

use self::{goal::Pursued, subagents::Child};
use super::{
    approvals,
    cli::initialize_params,
    commands::{self, Command},
    questions, tools, wire,
};
use crate::harness::{
    HarnessInput, HarnessOutput,
    process::{Actions, Protocol},
    questions::answer_map,
    suggestion,
    timing::Mark,
};

// Short of full access, in the user's own sandbox: supervised (and accepting edits) asks for
// every command Codex doesn't know is safe; auto only for what goes beyond the sandbox.
const SUPERVISED_POLICY: &str = "untrusted";
const AUTO_POLICY: &str = "on-request";
// What fast mode is on models with the `fast` speed tier.
const FAST_TIER: &str = "fast";
// Reasoning summaries as the model likes; some providers refuse `detailed`.
const SUMMARY: &str = "auto";
const SUGGEST_PROMPT: &str = "Predict the user's next message in this conversation, in their own \
    words and under 20 words. Reply with only that message. If there is no clear next step, reply \
    with nothing. Do not use tools.";
const SKIPPED: &str = "The user skipped these questions.";

pub(super) struct Parser {
    session_id: SessionId,
    cwd: PathBuf,
    config: RunConfig,
    // The thread to resume, or with `fork` to go on in a copy of.
    resume: Option<String>,
    fork: bool,
    next_id: i64,
    requests: HashMap<i64, Request>,
    thread_id: Option<String>,
    reported_thread: Option<String>,
    model: Option<String>,
    // A message sent before the thread was ready, for once it is, with its history.
    queued: Option<(Queued, Option<String>)>,
    turn: Option<Turn>,
    context: ContextUsage,
    reported: Option<ContextUsage>,
    // The thread's token counts as of the last usage update: all of it, and its last call.
    total: Option<Tokens>,
    last: Option<Tokens>,
    // The sandbox short of full access: the one the thread opened in, unless that was ours.
    sandbox: Value,
    // Folders outside `cwd` it may write in too, like the attachments.
    add_dirs: Vec<PathBuf>,
    mcp: Option<mcp::Endpoint>,
    // Codex's requests waiting on the user.
    approvals: Vec<Pending>,
    // Questions Codex asked; they don't hold up its turn, so they outlast it.
    questions: Vec<Asked>,
    // The last compaction, until a usage update measures the context it left.
    compacted: Option<Item>,
    // Told once Codex has answered `initialize`, so the next app-server may start.
    started: Option<oneshot::Sender<()>>,
    // Whether to ask for the user's likely next message after each turn.
    suggest: bool,
    // The last turn, if it ran to its end: what a suggestion follows.
    completed: Option<TurnId>,
    // Codex's ID of the last turn, if it got one.
    last_turn: Option<String>,
    children: Vec<Child>,
    // Commands that outlived their turn, by Codex's item ID.
    background: HashMap<String, Background>,
    goal: Option<Pursued>,
    // The message that set it.
    goal_from: Option<ItemId>,
    // The goal was cleared, but Codex hasn't said so yet.
    clearing: bool,
}

struct Background {
    // The call, as its turn's end left it.
    item: Item,
    process: String,
    // The user stopped it, which Codex reports as a failure.
    asked: bool,
    // Its turn was interrupted, and it was stopped with it.
    stopped: bool,
}

enum Queued {
    Turn(Vec<Value>),
    Compact,
    Review(Value),
    Goal(String),
    ClearGoal,
}

struct Pending {
    id: ApprovalId,
    // The JSON-RPC ID to answer.
    rpc_id: Value,
    kind: approvals::Kind,
    // The Codex thread of the subagent that asked; the turn's end doesn't withdraw its.
    subagent: Option<String>,
}

struct Asked {
    id: ApprovalId,
    // Their call, which gets the answers.
    item: Item,
    questions: Vec<Question>,
}

#[derive(Clone, PartialEq, Debug)]
enum Request {
    Initialize,
    StartThread,
    // The goal of the thread to resume.
    FindGoal,
    // Before it's resumed.
    PauseGoal,
    // Or make a copy of it.
    ResumeThread,
    StartTurn,
    Compact,
    SetGoal,
    ClearGoal,
    // An answer for Codex's turn, with its input for the next one if that has ended.
    Steer { turn: String, input: Vec<Value> },
    // The user's likely next message, after this turn.
    Sample(TurnId),
    Other,
}

struct Turn {
    id: TurnId,
    codex_id: Option<String>,
    // Codex said it started; it refuses to interrupt it before.
    started: bool,
    interrupted: bool,
    interrupt_sent: bool,
    // Started by `/compact`, so its compaction is the user's.
    compact: bool,
    // The thread's token counts when the turn started.
    baseline: Option<Tokens>,
    // Codex's item IDs, for the items that got one of ours.
    items: HashMap<String, ItemId>,
    // Started items not yet completed, with the text streamed so far.
    open: Vec<Item>,
    // Which deltas a reasoning item shows: its summary, or else its raw text.
    reasoning: HashMap<String, ReasoningSource>,
    // From an `error` Codex won't retry, for when the turn fails.
    error: Option<String>,
    // Commands still running, by item: their process, stopped with the turn.
    processes: HashMap<String, String>,
    // The turn's final answers; a retry after a dropped stream sends one again under a new
    // ID, which is held back until it's known to be different.
    finals: Vec<String>,
    held: HashSet<String>,
    // Messages for this turn, waiting for Codex to name it.
    steers: Vec<Vec<Value>>,
    // The turn of Codex's that ended, while its next one for the goal is awaited.
    between: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReasoningSource {
    Summary,
    Text,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Tokens {
    input: u64,
    cached: u64,
    cache_write: u64,
    output: u64,
}

impl Tokens {
    fn from_json(value: &Value) -> Option<Self> {
        let count = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
        value.is_object().then(|| Self {
            input: count("inputTokens"),
            cached: count("cachedInputTokens"),
            cache_write: count("cacheWriteInputTokens"),
            output: count("outputTokens"),
        })
    }

    fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            input: self.input.checked_sub(earlier.input)?,
            cached: self.cached.checked_sub(earlier.cached)?,
            cache_write: self.cache_write.checked_sub(earlier.cache_write)?,
            output: self.output.checked_sub(earlier.output)?,
        })
    }

    // OpenAI counts cached input as input too.
    fn usage(self) -> Usage {
        Usage {
            input_tokens: self.input.saturating_sub(self.cached),
            output_tokens: self.output,
            cache_read_tokens: self.cached,
            cache_write_tokens: self.cache_write,
            cost_usd: None,
        }
    }
}

impl Parser {
    // `resume` is the Codex thread to continue, already reported.
    pub(super) fn new(
        session_id: SessionId,
        cwd: PathBuf,
        config: RunConfig,
        resume: Option<String>,
    ) -> Self {
        Self {
            session_id,
            cwd,
            config,
            reported_thread: resume.clone(),
            resume,
            fork: false,
            next_id: 0,
            requests: HashMap::new(),
            thread_id: None,
            model: None,
            queued: None,
            turn: None,
            context: ContextUsage::default(),
            reported: None,
            total: None,
            last: None,
            sandbox: workspace_write(),
            add_dirs: Vec::new(),
            mcp: None,
            approvals: Vec::new(),
            questions: Vec::new(),
            compacted: None,
            started: None,
            suggest: false,
            completed: None,
            last_turn: None,
            children: Vec::new(),
            background: HashMap::new(),
            goal: None,
            goal_from: None,
            clearing: false,
        }
    }

    pub(super) fn with_add_dirs(mut self, add_dirs: Vec<PathBuf>) -> Self {
        self.add_dirs = add_dirs;
        self
    }

    // The copy has an ID of its own, reported once Codex has made it.
    pub(super) fn with_fork(mut self, fork: bool) -> Self {
        if fork {
            self.fork = true;
            self.reported_thread = None;
        }
        self
    }

    pub(super) fn with_mcp(mut self, mcp: Option<mcp::Endpoint>) -> Self {
        self.mcp = mcp;
        self
    }

    pub(super) fn with_suggest(mut self, suggest: bool) -> Self {
        self.suggest = suggest;
        self
    }

    pub(super) fn on_started(mut self, started: oneshot::Sender<()>) -> Self {
        self.started = Some(started);
        self
    }

    pub(super) fn handshake(&mut self) -> Actions {
        let mut actions = Actions::default();
        self.request(
            Request::Initialize,
            "initialize",
            initialize_params(),
            &mut actions,
        );
        actions
    }

    pub(super) fn send(
        &mut self,
        id: ItemId,
        content: Vec<ContentBlock>,
        history: Option<String>,
    ) -> Actions {
        let mut actions = Actions::default();
        // A message instead of answers says what the user wants.
        for asked in std::mem::take(&mut self.questions) {
            actions.event(resolved(asked.id, ApprovalDecision::Deny));
        }
        let queued = queued(&content);
        if matches!(queued, Queued::Goal(_)) {
            self.goal_from = Some(id);
        }
        let turn = self.turn(&mut actions);
        turn.compact = matches!(queued, Queued::Compact);
        let turn_id = turn.id;
        let item = Item {
            id,
            ..self.item(
                turn_id,
                ItemStatus::Completed,
                ItemKind::UserMessage { content },
            )
        };
        actions.event(ThreadEvent::ItemCompleted(item));
        match self.thread_id {
            Some(_) => self.run(queued, history, &mut actions),
            None => self.queued = Some((queued, history)),
        }
        actions
    }

    // Into the running turn with `turn/steer` once Codex has named it, as typed (commands
    // aren't run mid-turn). With no turn it's an ordinary message.
    pub(super) fn steer(&mut self, id: ItemId, content: Vec<ContentBlock>) -> Actions {
        let Some(turn_id) = self.turn.as_ref().map(|turn| turn.id) else {
            return self.send(id, content, None);
        };
        let mut actions = Actions::default();
        for asked in std::mem::take(&mut self.questions) {
            actions.event(resolved(asked.id, ApprovalDecision::Deny));
        }
        let input = wire::user_input(&content);
        let item = Item {
            id,
            ..self.item(
                turn_id,
                ItemStatus::Completed,
                ItemKind::UserMessage { content },
            )
        };
        actions.event(ThreadEvent::ItemCompleted(item));
        if let Some(turn) = &mut self.turn {
            turn.steers.push(input);
        }
        self.send_steers(&mut actions);
        actions
    }

    fn send_steers(&mut self, actions: &mut Actions) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        let (Some(codex_id), Some(thread_id)) = (turn.codex_id.clone(), self.thread_id.clone())
        else {
            return;
        };
        for input in std::mem::take(&mut turn.steers) {
            let params = json!({
                "threadId": thread_id,
                "expectedTurnId": codex_id,
                "input": input,
            });
            let kind = Request::Steer {
                turn: codex_id.clone(),
                input,
            };
            self.request(kind, "turn/steer", params, actions);
        }
    }

    // `history` goes ahead of the turn's input. A command has none to put it in, so there it's
    // added to the thread itself.
    fn run(&mut self, queued: Queued, history: Option<String>, actions: &mut Actions) {
        if let (Some(history), Queued::Compact | Queued::Review(_) | Queued::Goal(_)) =
            (&history, &queued)
        {
            let params = json!({
                "threadId": self.thread_id,
                "items": [{
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": history }],
                }],
            });
            self.request(Request::Other, "thread/inject_items", params, actions);
        }
        match queued {
            Queued::Turn(mut input) => {
                if let Some(history) = history {
                    input.insert(0, wire::text_input(&history));
                }
                self.start_turn(input, actions);
            }
            Queued::Compact => {
                let params = json!({ "threadId": self.thread_id });
                self.request(Request::Compact, "thread/compact/start", params, actions);
            }
            // Its reply names the turn, as `turn/start`'s does.
            Queued::Review(target) => {
                let params = json!({ "threadId": self.thread_id, "target": target });
                self.request(Request::StartTurn, "review/start", params, actions);
            }
            Queued::Goal(objective) => self.set_goal(&objective, actions),
            Queued::ClearGoal => self.goal_cleared_by_message(actions),
        }
    }

    // Asks Codex to stop the running turn, as soon as it has started it. A turn
    // that hasn't reached Codex yet ends here.
    pub(super) fn interrupt(&mut self) -> Actions {
        let mut actions = Actions::default();
        let Some(turn) = &mut self.turn else {
            return actions;
        };
        turn.interrupted = true;
        if self.queued.take().is_some() {
            self.finish_turn(TurnOutcome::Interrupted, None, &mut actions);
            return actions;
        }
        self.withdraw_approvals(|_| true, &mut actions);
        self.send_interrupt(&mut actions);
        actions
    }

    // Takes the last turn out of the thread. One that never reached Codex isn't in it.
    pub(super) fn forget(&mut self, message: ItemId) -> Actions {
        let mut actions = Actions::default();
        if self.goal_from == Some(message) {
            self.drop_goal(&mut actions);
        }
        if self.turn.is_none()
            && let (Some(thread_id), Some(turn_id)) = (&self.thread_id, self.last_turn.take())
        {
            let params = json!({ "threadId": thread_id, "beforeTurnId": turn_id });
            self.request(Request::Other, "thread/revert", params, &mut actions);
        }
        actions
    }

    pub(super) fn line(&mut self, line: &str) -> Actions {
        let mut actions = Actions::default();
        let message = match serde_json::from_str::<Value>(line) {
            Ok(message) => message,
            Err(error) => {
                tracing::debug!(%error, line, "skipping unreadable codex output");
                return actions;
            }
        };
        let method = message.get("method").and_then(Value::as_str);
        let params = message.get("params").unwrap_or(&Value::Null);
        match (message.get("id"), method) {
            (Some(id), Some(method)) => self.server_request(id, method, params, &mut actions),
            (Some(id), None) => self.reply(id, &message, &mut actions),
            (None, Some(method)) => self.notification(method, params, &mut actions),
            (None, None) => {}
        }
        actions
    }

    fn request(&mut self, kind: Request, method: &str, params: Value, actions: &mut Actions) {
        let id = self.next_id;
        self.next_id += 1;
        self.requests.insert(id, kind);
        actions.stdin.push(wire::request(id, method, params));
    }

    fn reply(&mut self, id: &Value, message: &Value, actions: &mut Actions) {
        let Some(kind) = id.as_i64().and_then(|id| self.requests.remove(&id)) else {
            return;
        };
        let error = message.get("error").map(|error| {
            (error.get("message").and_then(Value::as_str))
                .unwrap_or("Codex refused the request.")
                .to_owned()
        });
        let result = message.get("result").unwrap_or(&Value::Null);
        if kind == Request::Initialize
            && let Some(started) = self.started.take()
        {
            let _ = started.send(());
        }
        match (kind, error) {
            (Request::Initialize, Some(error)) => {
                actions.crash = Some(format!("Codex didn't start: {error}"));
            }
            (Request::Initialize, None) => {
                actions.stdin.push(wire::notification("initialized"));
                match self.resume.clone().filter(|_| !self.fork) {
                    Some(thread_id) => {
                        let params = json!({ "threadId": thread_id });
                        self.request(Request::FindGoal, "thread/goal/get", params, actions);
                    }
                    None => self.open_thread(actions),
                }
            }
            (Request::FindGoal, _) => match self.resume.clone() {
                Some(thread_id) if Self::is_pursuing(result) => {
                    self.pause_goal(Request::PauseGoal, &thread_id, actions);
                }
                _ => self.open_thread(actions),
            },
            (Request::PauseGoal, _) => self.open_thread(actions),
            (Request::ResumeThread, Some(error)) => {
                tracing::warn!(%error, "couldn't resume or copy the codex thread");
                actions.outputs.push(HarnessOutput::Lost);
            }
            (Request::StartThread, Some(error)) => {
                actions.crash = Some(format!("Codex couldn't start a thread: {error}"));
            }
            (Request::StartThread | Request::ResumeThread, None) => {
                self.thread_ready(result, actions);
            }
            (Request::ClearGoal, _) => {
                self.clearing = false;
                let between = self.turn.as_ref().and_then(|turn| turn.between.clone());
                if let Some(ended) = between {
                    self.no_next_turn(&ended, actions);
                }
            }
            (Request::StartTurn | Request::Compact | Request::SetGoal, Some(error)) => {
                self.finish_turn(TurnOutcome::Failed, Some(error), actions);
            }
            (Request::StartTurn, None) => {
                let codex_id = result["turn"]["id"].as_str();
                if let Some(turn) = &mut self.turn
                    && turn.codex_id.is_none()
                {
                    turn.codex_id = codex_id.map(str::to_owned);
                }
                self.send_steers(actions);
                self.resume_goal(actions);
            }
            // The turn ended before the answer reached it.
            (Request::Steer { input, .. }, Some(_)) if self.turn.is_none() => {
                self.turn(actions);
                self.start_turn(input, actions);
            }
            // Only Codex's turn did: ours goes on with its next one.
            (
                Request::Steer {
                    turn: codex_id,
                    input,
                },
                Some(_),
            ) if (self.turn.as_ref())
                .is_some_and(|turn| turn.codex_id.as_ref() != Some(&codex_id)) =>
            {
                if let Some(turn) = &mut self.turn {
                    turn.steers.push(input);
                }
                self.send_steers(actions);
            }
            (Request::Sample(turn_id), None) => {
                if self.turn.is_none()
                    && self.completed == Some(turn_id)
                    && let Some(text) = result["text"].as_str().and_then(suggestion::clean)
                {
                    actions.event(ThreadEvent::PromptSuggested { turn_id, text });
                }
            }
            (Request::Steer { .. } | Request::Sample(_) | Request::Other, Some(error)) => {
                tracing::debug!(%error, "codex refused a request");
            }
            (
                Request::Compact | Request::SetGoal | Request::Steer { .. } | Request::Other,
                None,
            ) => {}
        }
    }

    fn open_thread(&mut self, actions: &mut Actions) {
        let mut params = json!({
            "cwd": self.cwd.to_string_lossy(),
            "approvalPolicy": self.approval_policy(),
            "serviceTier": self.service_tier(),
        });
        if self.full_access() {
            params["sandbox"] = json!("danger-full-access");
        }
        if let Some(model) = &self.config.model {
            params["model"] = json!(model);
        }
        if let Some(endpoint) = &self.mcp {
            params["config"] = mcp_config(endpoint);
        }
        match self.resume.clone() {
            Some(thread_id) => {
                params["threadId"] = json!(thread_id);
                params["excludeTurns"] = json!(true);
                let method = match self.fork {
                    true => "thread/fork",
                    false => "thread/resume",
                };
                self.request(Request::ResumeThread, method, params, actions);
            }
            None => self.request(Request::StartThread, "thread/start", params, actions),
        }
    }

    fn thread_ready(&mut self, result: &Value, actions: &mut Actions) {
        let Some(thread_id) = result["thread"]["id"].as_str().map(str::to_owned) else {
            actions.crash = Some("Codex didn't say which thread it started.".into());
            return;
        };
        actions.marks.push(Mark::Ready);
        self.thread_id = Some(thread_id.clone());
        let opened = &result["sandbox"];
        if opened.is_object() && opened["type"] != "dangerFullAccess" {
            self.sandbox = opened.clone();
        }
        let harness_session_id = changed(&mut self.reported_thread, Some(thread_id));
        let model = result["model"].as_str().map(str::to_owned);
        let model = changed(&mut self.model, model);
        if harness_session_id.is_some() || model.is_some() {
            actions.outputs.push(HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            });
        }
        self.send_clear(actions);
        if let Some((queued, history)) = self.queued.take() {
            self.run(queued, history, actions);
        }
    }

    // Codex keeps a turn's settings for the turns after it, so each one carries them all (and
    // full access never outlasts a switch away from it).
    fn start_turn(&mut self, input: Vec<Value>, actions: &mut Actions) {
        let mut params = self.turn_settings();
        params["threadId"] = json!(self.thread_id);
        params["input"] = json!(input);
        self.request(Request::StartTurn, "turn/start", params, actions);
    }

    fn turn_settings(&self) -> Value {
        let mut settings = json!({
            "summary": SUMMARY,
            "serviceTier": self.service_tier(),
            "approvalPolicy": self.approval_policy(),
            "sandboxPolicy": self.sandbox_policy(),
        });
        if let Some(model) = &self.config.model {
            settings["model"] = json!(model);
        }
        if let Some(effort) = self.config.effort.and_then(wire::effort) {
            settings["effort"] = json!(effort);
        }
        settings
    }

    // No access, or one Codex doesn't offer, is the most careful.
    fn access(&self) -> Access {
        match self.config.access {
            Some(access @ (Access::AcceptEdits | Access::Auto | Access::FullAccess)) => access,
            _ => Access::Supervised,
        }
    }

    fn full_access(&self) -> bool {
        self.access() == Access::FullAccess
    }

    // Full access asks nothing but MCP elicitations: `never` would have Codex refuse those
    // itself, and the tools behind them fail.
    fn approval_policy(&self) -> Value {
        match self.access() {
            Access::FullAccess => json!({ "granular": {
                "mcp_elicitations": true,
                "rules": false,
                "sandbox_approval": false,
                "request_permissions": false,
                "skill_approval": false,
            }}),
            Access::Auto => json!(AUTO_POLICY),
            _ => json!(SUPERVISED_POLICY),
        }
    }

    // Codex reads anywhere, so the extra folders only add where it may write.
    fn sandbox_policy(&self) -> Value {
        if self.full_access() {
            return json!({ "type": "dangerFullAccess" });
        }
        let mut sandbox = self.sandbox.clone();
        if sandbox["type"] == "workspaceWrite" && !self.add_dirs.is_empty() {
            let mut roots = sandbox["writableRoots"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for dir in &self.add_dirs {
                let dir = json!(dir.to_string_lossy());
                if !roots.contains(&dir) {
                    roots.push(dir);
                }
            }
            sandbox["writableRoots"] = json!(roots);
        }
        sandbox
    }

    // Applies to the running turn as well as the next.
    fn set_access(&mut self, access: Access) -> Actions {
        let mut actions = Actions::default();
        self.config.access = Some(access);
        if let Some(thread_id) = self.thread_id.clone() {
            let params = json!({
                "threadId": thread_id,
                "approvalPolicy": self.approval_policy(),
                "sandboxPolicy": self.sandbox_policy(),
            });
            self.request(
                Request::Other,
                "thread/settings/update",
                params,
                &mut actions,
            );
        }
        actions
    }

    // `null` clears what an earlier turn set.
    fn service_tier(&self) -> Value {
        match self.config.fast_mode {
            true => json!(FAST_TIER),
            false => Value::Null,
        }
    }

    fn send_interrupt(&mut self, actions: &mut Actions) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        if !turn.interrupted || !turn.started || turn.interrupt_sent {
            return;
        }
        if turn.codex_id.is_none() || self.thread_id.is_none() {
            return;
        }
        turn.interrupt_sent = true;
        for (method, params) in self.stops() {
            self.request(Request::Other, method, params, actions);
        }
    }

    // The requests that stop the running turn. Interrupting it leaves the commands it started
    // running.
    fn stops(&self) -> Vec<(&'static str, Value)> {
        let (Some(turn), Some(thread_id)) = (&self.turn, &self.thread_id) else {
            return Vec::new();
        };
        let Some(codex_id) = &turn.codex_id else {
            return Vec::new();
        };
        let interrupt = json!({ "threadId": thread_id, "turnId": codex_id });
        let commands = (turn.processes.values()).map(|process| terminate(thread_id, process));
        std::iter::once(("turn/interrupt", interrupt))
            .chain(commands)
            .collect()
    }

    fn stop_background(&mut self, call: ItemId) -> Actions {
        let mut actions = Actions::default();
        let command = (self.background.values_mut())
            .find(|background| background.item.id == call && !background.stopped);
        let stops = match (command, &self.thread_id) {
            (Some(command), Some(thread_id)) => {
                command.asked = true;
                vec![terminate(thread_id, &command.process)]
            }
            _ => self.stop_children(call, &mut actions),
        };
        for (method, params) in stops {
            self.request(Request::Other, method, params, &mut actions);
        }
        actions
    }

    // Takes back what a turn waits on, so it can stop.
    fn withdraw_approvals(&mut self, whose: impl Fn(&Pending) -> bool, actions: &mut Actions) {
        let (withdrawn, kept) =
            (std::mem::take(&mut self.approvals).into_iter()).partition(|pending| whose(pending));
        self.approvals = kept;
        for pending in withdrawn {
            let response = approvals::cancel(&pending.kind);
            (actions.stdin).push(wire::response(&pending.rpc_id, response));
            actions.event(resolved(pending.id, ApprovalDecision::Deny));
        }
    }

    // Approvals the access allows are answered here, the rest asked; anything else is refused,
    // since a request left unanswered holds up the turn.
    fn server_request(&mut self, id: &Value, method: &str, params: &Value, actions: &mut Actions) {
        let codex_item = params["itemId"].as_str().unwrap_or_default();
        let child = (params["threadId"].as_str()).and_then(|thread_id| self.child(thread_id));
        let asking = child.unwrap_or(self);
        let subagent = child.and_then(|child| child.thread_id.clone());
        let calls = asking.calls(codex_item);
        let item_id = (asking.turn.as_ref()).and_then(|turn| turn.items.get(codex_item).copied());
        let Some(request) = approvals::request(method, params, self.access(), &calls, &self.cwd)
        else {
            tracing::debug!(method, "refusing a codex request");
            let line = wire::error_response(id, wire::METHOD_NOT_FOUND, "unsupported by Kune");
            actions.stdin.push(line);
            return;
        };
        if request.allowed {
            let response = approvals::response(&request.kind, ApprovalDecision::Allow);
            actions.stdin.push(wire::response(id, response));
            return;
        }
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: self.session_id,
            item_id,
            title: request.title,
            detail: request.detail,
            requested_at: Timestamp::now(),
            questions: Vec::new(),
            secret: None,
            action: None,
            reason: None,
            once: false,
            computer_use: false,
        };
        self.approvals.push(Pending {
            id: approval.id,
            rpc_id: id.clone(),
            kind: request.kind,
            subagent,
        });
        actions.event(ThreadEvent::ApprovalRequested(approval));
    }

    // An item's calls still open, its parts in order.
    fn calls(&self, codex_id: &str) -> Vec<ToolCall> {
        (0..)
            .map_while(|index| self.open_item(&part_key(codex_id, index)))
            .filter_map(|item| match &item.kind {
                ItemKind::ToolCall(call) => Some(call.clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn resolve(
        &mut self,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
    ) -> Actions {
        let mut actions = Actions::default();
        if let Some(index) = self.questions.iter().position(|q| q.id == approval_id) {
            let asked = self.questions.remove(index);
            self.answer(asked, decision, answers, &mut actions);
            actions.event(resolved(approval_id, decision));
            return actions;
        }
        let Some(pending) = self.take_approval(|pending| pending.id == approval_id) else {
            return actions;
        };
        let response = approvals::response(&pending.kind, decision);
        actions
            .stdin
            .push(wire::response(&pending.rpc_id, response));
        actions.event(resolved(approval_id, decision));
        actions
    }

    // Codex's message as a question call, its questions asked on the card.
    fn ask(&mut self, codex_id: &str, asked: Vec<Question>, actions: &mut Actions) {
        let kind = ItemKind::ToolCall(questions::call(&asked));
        let item = self.complete(codex_id, ItemStatus::Completed, kind, actions);
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: self.session_id,
            item_id: Some(item.id),
            title: (asked.first())
                .map(|question| question.question.clone())
                .unwrap_or_default(),
            detail: None,
            requested_at: Timestamp::now(),
            questions: asked.clone(),
            secret: None,
            action: None,
            reason: None,
            once: false,
            computer_use: false,
        };
        self.questions.push(Asked {
            id: approval.id,
            item,
            questions: asked,
        });
        actions.event(ThreadEvent::ApprovalRequested(approval));
    }

    // The answers go on the question call, and to Codex: into the running turn, else as a
    // turn of their own. Skipped, the running turn hears so; a finished one is left be.
    fn answer(
        &mut self,
        asked: Asked,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
        actions: &mut Actions,
    ) {
        let answers = match decision {
            ApprovalDecision::Allow | ApprovalDecision::AllowForSession => {
                answer_map(&asked.questions, answers)
            }
            ApprovalDecision::Deny | ApprovalDecision::Unknown => json!({}),
        };
        let reply = questions::reply(&asked.questions, &answers);
        if reply.is_some() {
            let mut item = asked.item;
            if let ItemKind::ToolCall(call) = &mut item.kind {
                call.input["answers"] = answers;
            }
            actions.event(ThreadEvent::ItemCompleted(item));
        }
        let text = match (reply, &self.turn) {
            (Some(text), _) => text,
            (None, Some(_)) => SKIPPED.to_owned(),
            (None, None) => return,
        };
        let input = wire::user_input(&[ContentBlock::Text { text }]);
        match &mut self.turn {
            Some(turn) => {
                turn.steers.push(input);
                self.send_steers(actions);
            }
            None => {
                self.turn(actions);
                self.start_turn(input, actions);
            }
        }
    }

    fn take_approval(&mut self, matches: impl Fn(&Pending) -> bool) -> Option<Pending> {
        let index = self.approvals.iter().position(matches)?;
        Some(self.approvals.remove(index))
    }

    // Withdrawn by Codex (the turn moved on without it), or all the turn's as it ends.
    fn drop_approvals(&mut self, rpc_id: Option<&Value>, actions: &mut Actions) {
        let (dropped, kept) =
            std::mem::take(&mut self.approvals)
                .into_iter()
                .partition(|pending| match rpc_id {
                    Some(id) => pending.rpc_id == *id,
                    None => pending.subagent.is_none(),
                });
        self.approvals = kept;
        for pending in dropped {
            actions.event(resolved(pending.id, ApprovalDecision::Deny));
        }
    }

    fn notification(&mut self, method: &str, params: &Value, actions: &mut Actions) {
        // Another thread's: a subagent's, or one from before this one. What's asked of the
        // user is kept here, whoever asked.
        if let Some(thread_id) = params.get("threadId").and_then(Value::as_str)
            && Some(thread_id) != self.thread_id.as_deref()
            && method != "serverRequest/resolved"
        {
            return self.child_notification(thread_id, method, params, actions);
        }
        match method {
            "turn/started" => {
                let codex_id = params["turn"]["id"].as_str().map(str::to_owned);
                self.next_turn_started(actions);
                let turn = self.turn(actions);
                turn.started = true;
                if turn.codex_id.is_none() {
                    turn.codex_id = codex_id;
                }
                self.send_steers(actions);
                self.send_interrupt(actions);
            }
            "item/started" => self.item_started(&params["item"], actions),
            "item/completed" => self.item_completed(&params["item"], actions),
            "item/agentMessage/delta" => self.text_delta(params, actions),
            "item/commandExecution/outputDelta" => self.tool_output(params, actions),
            "item/reasoning/summaryTextDelta" => {
                self.reasoning_delta(params, ReasoningSource::Summary, actions)
            }
            "item/reasoning/textDelta" => {
                self.reasoning_delta(params, ReasoningSource::Text, actions)
            }
            "item/reasoning/summaryPartAdded" => self.summary_part(params, actions),
            // Reported again later without a duration.
            "mcpServer/startupStatus/updated" => {
                if let Some(took) = params["durationMs"].as_u64() {
                    actions.marks.push(Mark::Server {
                        name: params["name"].as_str().unwrap_or_default().to_owned(),
                        took: Duration::from_millis(took),
                        error: params["error"].as_str().map(str::to_owned),
                    });
                }
            }
            "error" => {
                let retrying = params["willRetry"].as_bool().unwrap_or(false);
                if retrying {
                    let error = error_message(&params["error"]).unwrap_or_default();
                    actions.marks.push(Mark::Retrying(error));
                }
                if let (false, Some(message), Some(turn)) =
                    (retrying, error_message(&params["error"]), &mut self.turn)
                {
                    turn.error = Some(message);
                }
            }
            "thread/tokenUsage/updated" => self.token_usage(&params["tokenUsage"], actions),
            "thread/goal/updated" => self.goal_updated(&params["goal"], actions),
            "thread/goal/cleared" => self.forget_goal(actions),
            "turn/completed" => self.turn_completed(&params["turn"], actions),
            "serverRequest/resolved" => self.drop_approvals(Some(&params["requestId"]), actions),
            // Nothing more comes of the turn.
            "thread/closed" => {
                let message = "Codex closed the session.".to_owned();
                self.finish_turn(TurnOutcome::Failed, Some(message), actions);
            }
            _ => {}
        }
    }

    fn item_started(&mut self, item: &Value, actions: &mut Actions) {
        let Some(codex_id) = item["id"].as_str() else {
            return;
        };
        if item["type"] != "userMessage" {
            actions.marks.push(Mark::Responding);
        }
        if let Some(calls) = tools::calls(item) {
            if let Some(process_id) = item["processId"].as_str().filter(|p| !p.is_empty()) {
                let turn = self.turn(actions);
                (turn.processes).insert(codex_id.to_owned(), process_id.to_owned());
            }
            for call in calls {
                let key = part_key(codex_id, call.index);
                self.open(&key, ItemKind::ToolCall(call.call), actions);
            }
            self.spawned(item, actions);
            return;
        }
        // Its text only lists the questions, which become a call once it's complete.
        if !questions::asked(item).is_empty() {
            self.turn(actions).held.insert(codex_id.to_owned());
            return;
        }
        if item["phase"] == "final_answer" {
            let turn = self.turn(actions);
            if !turn.finals.is_empty() {
                turn.held.insert(codex_id.to_owned());
                return;
            }
        }
        let kind = match item["type"].as_str() {
            // Opened with its first text: a review's own answer never gets any, and never ends.
            Some("agentMessage") => match item["text"].as_str().unwrap_or_default() {
                "" => return,
                text => ItemKind::AssistantMessage {
                    text: text.to_owned(),
                },
            },
            Some("contextCompaction") => ItemKind::Compaction(self.compaction(actions)),
            _ => return,
        };
        self.open(codex_id, kind, actions);
    }

    fn item_completed(&mut self, item: &Value, actions: &mut Actions) {
        let Some(codex_id) = item["id"].as_str() else {
            return;
        };
        if let Some(background) = self.background.remove(codex_id) {
            return self.background_ended(background, item, actions);
        }
        if let Some(calls) = tools::calls(item) {
            self.turn(actions).processes.remove(codex_id);
            self.tools_completed(codex_id, calls, actions);
            self.spawned(item, actions);
            return;
        }
        // Not a final answer, though Codex marks it one.
        let asked = questions::asked(item);
        if !asked.is_empty() {
            self.turn(actions).held.remove(codex_id);
            return self.ask(codex_id, asked, actions);
        }
        if item["phase"] == "final_answer" {
            let text = item["text"].as_str().unwrap_or_default().trim();
            let turn = self.turn(actions);
            turn.held.remove(codex_id);
            if turn.finals.iter().any(|done| done.trim() == text) {
                return;
            }
            turn.finals.push(text.to_owned());
        }
        let kind = match item["type"].as_str() {
            // Its final text, which a retried stream may have changed.
            Some("agentMessage") => {
                let text = item["text"].as_str().unwrap_or_default();
                if text.is_empty() && self.open_item(codex_id).is_none() {
                    return;
                }
                ItemKind::AssistantMessage {
                    text: text.to_owned(),
                }
            }
            Some("contextCompaction") => return self.compacted(codex_id, actions),
            Some("reasoning") => {
                let text = match joined(&item["summary"]) {
                    summary if !summary.is_empty() => summary,
                    _ => joined(&item["content"]),
                };
                let streamed = self.open_text(codex_id);
                let text = if text.is_empty() {
                    streamed.unwrap_or_default()
                } else {
                    text
                };
                if text.is_empty() {
                    return;
                }
                ItemKind::Reasoning { text }
            }
            _ => return,
        };
        self.complete(codex_id, ItemStatus::Completed, kind, actions);
    }

    // The command's turn is over, so its call is completed again where it is.
    fn background_ended(&mut self, background: Background, item: &Value, actions: &mut Actions) {
        let Background {
            item: call,
            stopped,
            asked,
            ..
        } = background;
        if stopped {
            return;
        }
        actions.event(ThreadEvent::BackgroundFinished { call: call.id });
        let ended = tools::calls(item).and_then(|calls| calls.into_iter().next());
        let Some(tools::Call {
            call: mut ended,
            status,
            ..
        }) = ended
        else {
            return;
        };
        let status = match status {
            ItemStatus::Failed if asked => ItemStatus::Interrupted,
            status => status,
        };
        if let (None, ItemKind::ToolCall(call)) = (&ended.output, &call.kind) {
            ended.output.clone_from(&call.output);
        }
        let kind = ItemKind::BackgroundEnded(BackgroundEnded {
            label: command_label(&ended),
            tool: ToolKind::Shell,
            exit_code: (item["exitCode"].as_i64())
                .filter(|_| status == ItemStatus::Failed)
                .and_then(|code| code.try_into().ok()),
            duration_ms: item["durationMs"].as_u64(),
        });
        actions.event(ThreadEvent::ItemCompleted(Item {
            status,
            kind: ItemKind::ToolCall(ended),
            ..call
        }));
        self.report_background(status, kind, actions);
    }

    fn report_background(&self, status: ItemStatus, kind: ItemKind, actions: &mut Actions) {
        let turn_id = self.turn.as_ref().map(|turn| turn.id);
        let item = Item::new(self.session_id, turn_id, status, kind);
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    // A call keeps the output it streamed when the item doesn't repeat it. Parts the
    // completed item no longer has end as they were.
    fn tools_completed(&mut self, codex_id: &str, calls: Vec<tools::Call>, actions: &mut Actions) {
        let count = calls.len();
        for tools::Call {
            index,
            mut call,
            status,
            image,
        } in calls
        {
            let key = part_key(codex_id, index);
            if call.output.is_none()
                && let Some(ItemKind::ToolCall(open)) = self.open_item(&key).map(|item| &item.kind)
            {
                call.output.clone_from(&open.output);
            }
            let kind = ItemKind::ToolCall(call);
            match image {
                Some(image) => {
                    let item = self.close(&key, status, kind, actions);
                    (actions.outputs).push(HarnessOutput::GeneratedImage { item, image });
                }
                None => {
                    self.complete(&key, status, kind, actions);
                }
            }
        }
        for index in count.. {
            let key = part_key(codex_id, index);
            let Some(item) = self.open_item(&key) else {
                break;
            };
            let kind = item.kind.clone();
            self.complete(&key, ItemStatus::Completed, kind, actions);
        }
    }

    fn compaction(&mut self, actions: &mut Actions) -> Compaction {
        let trigger = match self.turn(actions).compact {
            true => CompactionTrigger::Manual,
            false => CompactionTrigger::Auto,
        };
        let used = self.context.used_tokens;
        Compaction {
            trigger: Some(trigger),
            tokens_before: (used > 0).then_some(used),
            tokens_after: None,
        }
    }

    // Codex measures the context a compaction left in a usage update before it ends; failing
    // that, the next one does.
    fn compacted(&mut self, codex_id: &str, actions: &mut Actions) {
        let compaction = match self.open_item(codex_id).map(|item| &item.kind) {
            Some(ItemKind::Compaction(compaction)) => compaction.clone(),
            _ => self.compaction(actions),
        };
        let measured = compaction.tokens_after.is_some();
        let kind = ItemKind::Compaction(compaction);
        let item = self.complete(codex_id, ItemStatus::Completed, kind, actions);
        self.compacted = (!measured).then_some(item);
    }

    fn measure_compactions(&mut self, actions: &mut Actions) {
        let used = Some(self.context.used_tokens);
        for item in (self.turn.iter_mut()).flat_map(|turn| &mut turn.open) {
            if let ItemKind::Compaction(compaction) = &mut item.kind {
                compaction.tokens_after = used;
            }
        }
        if let Some(mut item) = self.compacted.take() {
            if let ItemKind::Compaction(compaction) = &mut item.kind {
                compaction.tokens_after = used;
            }
            actions.event(ThreadEvent::ItemCompleted(item));
        }
    }

    fn tool_output(&mut self, params: &Value, actions: &mut Actions) {
        let (Some(codex_id), Some(chunk)) = (params["itemId"].as_str(), params["delta"].as_str())
        else {
            return;
        };
        let Some(item) = self.open_item_mut(codex_id) else {
            return;
        };
        let ItemKind::ToolCall(call) = &mut item.kind else {
            return;
        };
        call.output.get_or_insert_default().push_str(chunk);
        let item_id = item.id;
        actions
            .outputs
            .push(HarnessOutput::Delta(ThreadDelta::ToolOutput {
                item_id,
                chunk: chunk.to_owned(),
            }));
    }

    fn text_delta(&mut self, params: &Value, actions: &mut Actions) {
        let (Some(codex_id), Some(text)) = (params["itemId"].as_str(), params["delta"].as_str())
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let turn = self.turn(actions);
        // Not one held back, or done.
        if !turn.items.contains_key(codex_id) && !turn.held.contains(codex_id) {
            let kind = ItemKind::AssistantMessage {
                text: String::new(),
            };
            self.open(codex_id, kind, actions);
        }
        self.append(codex_id, text, actions);
    }

    // A reasoning item gets its item with its first text, so an empty one leaves none.
    fn reasoning_delta(&mut self, params: &Value, source: ReasoningSource, actions: &mut Actions) {
        let (Some(codex_id), Some(text)) = (params["itemId"].as_str(), params["delta"].as_str())
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let shown = self.turn(actions).reasoning.get(codex_id).copied();
        match shown {
            Some(shown) if shown != source => return,
            Some(_) => {}
            None => {
                let turn = self.turn(actions);
                turn.reasoning.insert(codex_id.to_owned(), source);
                let kind = ItemKind::Reasoning {
                    text: String::new(),
                };
                self.open(codex_id, kind, actions);
            }
        }
        self.append(codex_id, text, actions);
    }

    // Summary parts are paragraphs.
    fn summary_part(&mut self, params: &Value, actions: &mut Actions) {
        let Some(codex_id) = params["itemId"].as_str() else {
            return;
        };
        let summary = (self.turn.as_ref())
            .and_then(|turn| turn.reasoning.get(codex_id))
            .is_some_and(|source| *source == ReasoningSource::Summary);
        if summary
            && self
                .open_text(codex_id)
                .is_some_and(|text| !text.is_empty())
        {
            self.append(codex_id, "\n\n", actions);
        }
    }

    fn token_usage(&mut self, usage: &Value, actions: &mut Actions) {
        self.total = Tokens::from_json(&usage["total"]).or(self.total);
        self.last = Tokens::from_json(&usage["last"]).or(self.last);
        if let Some(used) = usage["last"]["totalTokens"].as_u64() {
            self.context.used_tokens = used;
            self.measure_compactions(actions);
        }
        if let Some(window) = usage["modelContextWindow"].as_u64() {
            self.context.window_tokens = Some(window);
        }
        if self.context.used_tokens > 0 {
            self.report_context(actions);
        }
    }

    fn turn_completed(&mut self, codex_turn: &Value, actions: &mut Actions) {
        let codex_id = codex_turn["id"].as_str();
        let Some(turn) = &self.turn else {
            return;
        };
        // Another turn's, e.g. one completed twice.
        if turn.between.is_some()
            || (turn.codex_id.is_some() && turn.codex_id.as_deref() != codex_id)
        {
            return;
        }
        let outcome = match codex_turn["status"].as_str() {
            _ if turn.interrupted => TurnOutcome::Interrupted,
            Some("completed") => TurnOutcome::Completed,
            Some("interrupted") => TurnOutcome::Interrupted,
            _ => TurnOutcome::Failed,
        };
        if outcome == TurnOutcome::Completed && self.goal.as_ref().is_some_and(Pursued::is_active) {
            return self.await_next_turn(codex_id, actions);
        }
        let error = error_message(&codex_turn["error"]).or_else(|| turn.error.clone());
        self.finish_turn(outcome, error, actions);
    }

    // Ends the turn: its error (unless interrupted), what's still open cut short, then
    // `TurnCompleted` with the tokens it used.
    fn finish_turn(&mut self, outcome: TurnOutcome, error: Option<String>, actions: &mut Actions) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        self.drop_approvals(None, actions);
        let leftover = match outcome {
            TurnOutcome::Interrupted => ItemStatus::Interrupted,
            _ => ItemStatus::Failed,
        };
        let interrupted = outcome == TurnOutcome::Interrupted;
        for item in turn.open {
            let command = (turn.processes.iter())
                .find(|(codex_id, _)| turn.items.get(*codex_id) == Some(&item.id));
            let Some((codex_id, process)) = command else {
                actions.event(ThreadEvent::ItemCompleted(Item {
                    status: leftover,
                    ..item
                }));
                continue;
            };
            let item = Item {
                status: match outcome {
                    TurnOutcome::Completed => ItemStatus::Completed,
                    _ => leftover,
                },
                // Kept when it ends, or its turn would seem to have taken as long.
                completed_at: Some(Timestamp::now()),
                ..item
            };
            actions.event(ThreadEvent::ItemCompleted(item.clone()));
            if let (false, ItemKind::ToolCall(call)) = (interrupted, &item.kind) {
                actions.event(ThreadEvent::BackgroundStarted(BackgroundTask {
                    call: item.id,
                    session_id: self.session_id,
                    label: command_label(call),
                    tool: ToolKind::Shell,
                    started_at: item.created_at,
                }));
            }
            let background = Background {
                item,
                process: process.clone(),
                asked: false,
                stopped: interrupted,
            };
            self.background.insert(codex_id.clone(), background);
        }
        match interrupted {
            true => self.children_stopped(turn.id),
            false => self.children_left(turn.id, actions),
        }
        if let Some(message) = error.filter(|_| outcome == TurnOutcome::Failed) {
            let kind = ItemKind::Error { message };
            let item = self.item(turn.id, ItemStatus::Completed, kind);
            actions.event(ThreadEvent::ItemCompleted(item));
        }
        self.report_verdict(turn.id, outcome, actions);
        let used = match (self.total, turn.baseline) {
            (Some(total), Some(baseline)) => total.since(baseline).or(self.last),
            (total, None) => total,
            (None, Some(_)) => None,
        };
        actions.event(ThreadEvent::TurnCompleted {
            turn_id: turn.id,
            outcome,
            usage: used.map(Tokens::usage).unwrap_or_default(),
            at: Timestamp::now(),
        });
        self.rest_goal(actions);
        self.completed = (outcome == TurnOutcome::Completed).then_some(turn.id);
        self.last_turn.clone_from(&turn.codex_id);
        if let Some(codex_id) = turn.codex_id
            && !turn.compact
        {
            self.sample(&codex_id, actions);
        }
    }

    // Asks the model, outside the thread, for the user's likely next message. Questions still
    // open already say what's next.
    fn sample(&mut self, codex_id: &str, actions: &mut Actions) {
        let Some(turn_id) = self.completed.filter(|_| self.suggest) else {
            return;
        };
        if !self.questions.is_empty() {
            return;
        }
        let params = json!({
            "threadId": self.thread_id,
            "expectedTurnId": codex_id,
            "turnTrigger": "automation",
            "prompt": SUGGEST_PROMPT,
            "effort": "low",
        });
        self.request(Request::Sample(turn_id), "thread/sample", params, actions);
    }

    fn report_context(&mut self, actions: &mut Actions) {
        if self.reported == Some(self.context) {
            return;
        }
        self.reported = Some(self.context);
        actions.event(ThreadEvent::ContextUpdated {
            session_id: self.session_id,
            context: self.context,
        });
    }

    fn turn(&mut self, actions: &mut Actions) -> &mut Turn {
        if self.turn.is_none() {
            let id = TurnId::generate();
            actions.event(ThreadEvent::TurnStarted {
                turn_id: id,
                session_id: self.session_id,
                at: Timestamp::now(),
            });
            self.turn = Some(Turn {
                id,
                codex_id: None,
                started: false,
                interrupted: false,
                interrupt_sent: false,
                compact: false,
                baseline: self.total,
                items: HashMap::new(),
                open: Vec::new(),
                reasoning: HashMap::new(),
                error: None,
                processes: HashMap::new(),
                finals: Vec::new(),
                held: HashSet::new(),
                steers: Vec::new(),
                between: None,
            });
        }
        self.turn.as_mut().expect("set above")
    }

    fn open(&mut self, codex_id: &str, kind: ItemKind, actions: &mut Actions) {
        let turn_id = self.turn(actions).id;
        let item = self.item(turn_id, ItemStatus::InProgress, kind);
        let turn = self.turn.as_mut().expect("started above");
        turn.items.insert(codex_id.to_owned(), item.id);
        turn.open.push(item.clone());
        actions.event(ThreadEvent::ItemStarted(item));
    }

    fn append(&mut self, codex_id: &str, text: &str, actions: &mut Actions) {
        let Some(item) = self.open_item_mut(codex_id) else {
            return;
        };
        let (ItemKind::AssistantMessage { text: so_far } | ItemKind::Reasoning { text: so_far }) =
            &mut item.kind
        else {
            return;
        };
        so_far.push_str(text);
        let item_id = item.id;
        actions
            .outputs
            .push(HarnessOutput::Delta(ThreadDelta::Text {
                item_id,
                text: text.to_owned(),
            }));
    }

    fn open_item(&self, codex_id: &str) -> Option<&Item> {
        let turn = self.turn.as_ref()?;
        let item_id = turn.items.get(codex_id)?;
        turn.open.iter().find(|item| item.id == *item_id)
    }

    fn open_item_mut(&mut self, codex_id: &str) -> Option<&mut Item> {
        let turn = self.turn.as_mut()?;
        let item_id = turn.items.get(codex_id)?;
        turn.open.iter_mut().find(|item| item.id == *item_id)
    }

    fn open_text(&self, codex_id: &str) -> Option<String> {
        match &self.open_item(codex_id)?.kind {
            ItemKind::AssistantMessage { text } | ItemKind::Reasoning { text } => {
                Some(text.clone())
            }
            _ => None,
        }
    }

    fn complete(
        &mut self,
        codex_id: &str,
        status: ItemStatus,
        kind: ItemKind,
        actions: &mut Actions,
    ) -> Item {
        let item = self.close(codex_id, status, kind, actions);
        actions.event(ThreadEvent::ItemCompleted(item.clone()));
        item
    }

    // The completed item, for the caller to report.
    fn close(
        &mut self,
        codex_id: &str,
        status: ItemStatus,
        kind: ItemKind,
        actions: &mut Actions,
    ) -> Item {
        let turn_id = self.turn(actions).id;
        let turn = self.turn.as_mut().expect("started above");
        let open = (turn.items.get(codex_id))
            .and_then(|item_id| turn.open.iter().position(|item| item.id == *item_id))
            .map(|index| turn.open.remove(index));
        match open {
            Some(open) => Item {
                status,
                kind,
                ..open
            },
            None => self.item(turn_id, status, kind),
        }
    }

    fn item(&self, turn_id: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
        Item::new(self.session_id, Some(turn_id), status, kind)
    }
}

impl Protocol for Parser {
    fn start(&mut self) -> Actions {
        self.handshake()
    }

    fn input(&mut self, input: HarnessInput) -> Actions {
        match input {
            HarnessInput::UserMessage {
                id,
                content,
                history,
            } => self.send(id, content, history),
            HarnessInput::Steer { id, content } => self.steer(id, content),
            HarnessInput::Interrupt => self.interrupt(),
            HarnessInput::StopBackground { call } => self.stop_background(call),
            HarnessInput::Forget { message } => self.forget(message),
            HarnessInput::SetAccess(access) => self.set_access(access),
            HarnessInput::ResolveApproval {
                approval_id,
                decision,
                answers,
            } => self.resolve(approval_id, decision, answers),
            HarnessInput::ClearGoal => self.clear_goal(),
            // Codex has a steered message as soon as it's sent.
            HarnessInput::Withdraw { .. } | HarnessInput::Stop => Actions::default(),
        }
    }

    fn line(&mut self, line: &str) -> Actions {
        Parser::line(self, line)
    }

    fn looked_up(&mut self, found: Option<String>) -> Actions {
        let mut actions = Actions::default();
        if let Some(ended) = found {
            self.no_next_turn(&ended, &mut actions);
        }
        actions
    }
}

fn terminate(thread_id: &str, process: &str) -> (&'static str, Value) {
    let params = json!({ "threadId": thread_id, "processId": process });
    ("thread/backgroundTerminals/terminate", params)
}

fn command_label(call: &ToolCall) -> String {
    let command = call.input["command"].as_str().unwrap_or_default().trim();
    command.lines().next().unwrap_or(&call.title).to_owned()
}

fn resolved(approval_id: ApprovalId, decision: ApprovalDecision) -> ThreadEvent {
    ThreadEvent::ApprovalResolved {
        approval_id,
        decision,
        at: Timestamp::now(),
    }
}

// An error's message, with its details when they add anything.
fn error_message(error: &Value) -> Option<String> {
    let message = error["message"].as_str()?.trim();
    let details = (error["additionalDetails"].as_str())
        .map(str::trim)
        .filter(|details| !details.is_empty() && !message.contains(details));
    let full = match details {
        Some(details) => format!("{message}\n{details}"),
        None => message.to_owned(),
    };
    (!full.is_empty()).then_some(full)
}

// What a message asks of Codex: a turn with its input, or one of Kune's commands, read from
// the text Codex would get (file refs as `@path`, the attachments listed).
fn queued(content: &[ContentBlock]) -> Queued {
    let mut input = wire::user_input(content);
    let command = (input.first())
        .and_then(|first| first["text"].as_str())
        .and_then(commands::parse);
    match command {
        Some(Command::Compact) => Queued::Compact,
        Some(Command::Review(target)) => Queued::Review(target),
        Some(Command::Goal(objective)) => Queued::Goal(objective),
        Some(Command::ClearGoal) => Queued::ClearGoal,
        Some(Command::Init(prompt)) => {
            input[0]["text"] = json!(prompt);
            Queued::Turn(input)
        }
        None => Queued::Turn(input),
    }
}

fn workspace_write() -> Value {
    json!({ "type": "workspaceWrite" })
}

// Config overrides adding Kune's MCP server, whose tools run without asking. Over stdin, so the
// token stays off the command line.
fn mcp_config(endpoint: &mcp::Endpoint) -> Value {
    let key = |field: &str| format!("mcp_servers.{}.{field}", mcp::NAME);
    let mut config = serde_json::Map::new();
    config.insert(key("url"), json!(endpoint.url));
    config.insert(
        key("http_headers"),
        json!({ "Authorization": endpoint.authorization() }),
    );
    config.insert(key("default_tools_approval_mode"), json!("approve"));
    // Codex gives up on a tool after 60 s by default; Kune's wait for the user to approve.
    config.insert(key("tool_timeout_sec"), json!(mcp::TOOL_TIMEOUT.as_secs()));
    Value::Object(config)
}

// Our key for part `index` of a Codex item: its ID for the first.
fn part_key(codex_id: &str, index: usize) -> String {
    match index {
        0 => codex_id.to_owned(),
        _ => format!("{codex_id}#{index}"),
    }
}

fn changed(current: &mut Option<String>, new: Option<String>) -> Option<String> {
    if new.is_none() || *current == new {
        return None;
    }
    current.clone_from(&new);
    new
}

// Codex's lists of text parts, as paragraphs.
fn joined(parts: &Value) -> String {
    let parts: Vec<&str> = (parts.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .filter(|part| !part.trim().is_empty())
        .collect();
    parts.join("\n\n")
}

#[cfg(test)]
mod tests;
