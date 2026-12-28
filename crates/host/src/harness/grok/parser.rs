use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use protocol::{
    Access, Approval, ApprovalDecision, ApprovalId, BackgroundEnded, BackgroundTask, Compaction,
    CompactionTrigger, ContentBlock, ContextUsage, Item, ItemId, ItemKind, ItemStatus, Question,
    RunConfig, SessionId, ThreadDelta, ThreadEvent, Timestamp, ToolCall, ToolKind, TurnId,
    TurnOutcome, Usage,
};
use serde_json::{Value, json};

mod subagents;

use self::subagents::Child;
use super::{
    approvals::{self, Grant},
    models::{self, Offer},
    questions,
    tools::{self, Called},
    wire,
};
use crate::harness::{
    HarnessInput, HarnessOutput,
    process::{Actions, Protocol},
    questions::answer_map,
    timing::Mark,
};

const SIGNED_OUT: &str = "Grok isn't signed in. Sign in from Kune's settings, or run `grok login`.";
const COMPACT: &str = "/compact";

pub(super) struct Parser {
    session_id: SessionId,
    cwd: PathBuf,
    // Folders outside `cwd` that count as the project's, like the attachments.
    add_dirs: Vec<PathBuf>,
    config: RunConfig,
    resume: Option<String>,
    mcp: Option<mcp::Endpoint>,
    next_id: i64,
    requests: HashMap<i64, Request>,
    // Grok's session, once it's open.
    grok_id: Option<String>,
    reported_id: Option<String>,
    model: Option<String>,
    // Requests a prompt has to wait for: the model's settings, or taking the last turn back.
    preparing: usize,
    // The message waiting for them, or for the session.
    queued: Option<Prompt>,
    turn: Option<Turn>,
    // Grok's ID of the last turn that ended; what still comes of it is dropped.
    ended: Option<String>,
    // The last message Grok was sent as a turn of its own.
    prompted: Option<ItemId>,
    steers: Vec<Steer>,
    context: ContextUsage,
    reported: Option<ContextUsage>,
    // Ended, and waiting for the next reply to tell what it left.
    compacted: Option<Item>,
    approvals: Vec<Pending>,
    // What the user allowed for the rest of the session.
    granted: HashSet<Grant>,
    // The calls that started subagents, by Grok's ID.
    tasks: HashMap<String, ItemId>,
    children: Vec<Child>,
    background: Vec<Background>,
}

struct Prompt {
    message: ItemId,
    blocks: Vec<Value>,
}

struct Steer {
    id: ItemId,
    content: Vec<ContentBlock>,
    // Grok has been told, so only it can say what becomes of it.
    sent: bool,
    // The turn is ending without it, and Grok starts the next one with it.
    next: bool,
}

// What a call left running.
struct Background {
    // The call, as it was completed.
    item: Item,
    tool_call: String,
    task: BackgroundTask,
}

struct Pending {
    id: ApprovalId,
    // The JSON-RPC ID to answer.
    rpc_id: Value,
    asked: Asked,
    // The call it's about, and whether a subagent made it: those outlast the turn.
    tool_call: String,
    subagent: bool,
}

enum Asked {
    Permission(Grant),
    Questions(Vec<Question>),
}

#[derive(Clone, PartialEq, Debug)]
enum Request {
    Initialize,
    Authenticate,
    NewSession,
    ResumeSession,
    SetModel,
    SetOption,
    Prompt,
    Steer(ItemId),
    // Where the conversation can go back to.
    RewindPoints,
    Rewind,
    Other,
}

struct Turn {
    id: TurnId,
    // A prompt of ours is out, and its reply ends the turn. Turns Grok starts by itself, e.g.
    // when a background command ends, only have a `turn_completed`.
    prompted: bool,
    interrupted: bool,
    // Started by `/compact`, so its compaction is the user's.
    compact: bool,
    calls: HashMap<String, (ItemId, Called)>,
    // Started items not yet completed, with the text streamed so far.
    open: Vec<Item>,
    // The message or thinking being streamed: chunks don't say which they belong to.
    streaming: Option<ItemId>,
    compacting: Option<ItemId>,
}

impl Parser {
    // `resume` is the Grok session to continue, already reported.
    pub(super) fn new(
        session_id: SessionId,
        cwd: PathBuf,
        config: RunConfig,
        resume: Option<String>,
    ) -> Self {
        Self {
            session_id,
            cwd,
            add_dirs: Vec::new(),
            config,
            reported_id: resume.clone(),
            resume,
            mcp: None,
            next_id: 0,
            requests: HashMap::new(),
            grok_id: None,
            model: None,
            preparing: 0,
            queued: None,
            turn: None,
            ended: None,
            prompted: None,
            steers: Vec::new(),
            context: ContextUsage::default(),
            reported: None,
            compacted: None,
            approvals: Vec::new(),
            granted: HashSet::new(),
            tasks: HashMap::new(),
            children: Vec::new(),
            background: Vec::new(),
        }
    }

    pub(super) fn with_add_dirs(mut self, add_dirs: Vec<PathBuf>) -> Self {
        self.add_dirs = add_dirs;
        self
    }

    pub(super) fn with_mcp(mut self, mcp: Option<mcp::Endpoint>) -> Self {
        self.mcp = mcp;
        self
    }

    fn handshake(&mut self) -> Actions {
        let mut actions = Actions::default();
        let params = wire::initialize_params();
        self.request(Request::Initialize, "initialize", params, &mut actions);
        actions
    }

    fn send(&mut self, id: ItemId, content: Vec<ContentBlock>, history: Option<String>) -> Actions {
        let mut actions = Actions::default();
        let mut blocks = wire::prompt(&content);
        let compact = history.is_none() && is_compact(&content);
        if let Some(history) = history {
            blocks.insert(0, wire::text_block(&history));
        }
        let turn = self.turn(&mut actions);
        turn.compact = compact;
        turn.prompted = true;
        self.said(id, content, &mut actions);
        self.queued = Some(Prompt {
            message: id,
            blocks,
        });
        self.send_prompt(&mut actions);
        actions
    }

    fn said(&mut self, id: ItemId, content: Vec<ContentBlock>, actions: &mut Actions) {
        let turn_id = self.turn(actions).id;
        let kind = ItemKind::UserMessage { content };
        let item = Item {
            id,
            ..self.item(turn_id, ItemStatus::Completed, kind)
        };
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    fn send_prompt(&mut self, actions: &mut Actions) {
        let Some(grok_id) = self.grok_id.clone().filter(|_| self.preparing == 0) else {
            return;
        };
        if let Some(prompt) = self.queued.take() {
            self.prompted = Some(prompt.message);
            let params = json!({ "sessionId": grok_id, "prompt": prompt.blocks });
            self.request(Request::Prompt, "session/prompt", params, actions);
        }
        self.send_steers(actions);
    }

    // Grok reads it after the running turn's next call, or its answer. It takes text only; an
    // attached image is listed by its path.
    fn steer(&mut self, id: ItemId, content: Vec<ContentBlock>) -> Actions {
        if self.turn.is_none() {
            return self.send(id, content, None);
        }
        let mut actions = Actions::default();
        self.steers.push(Steer {
            id,
            content,
            sent: false,
            next: false,
        });
        self.send_steers(&mut actions);
        actions
    }

    fn send_steers(&mut self, actions: &mut Actions) {
        let Some(grok_id) = self.grok_id.clone().filter(|_| self.queued.is_none()) else {
            return;
        };
        let unsent: Vec<(ItemId, String)> = (self.steers.iter_mut())
            .filter(|steer| !steer.sent)
            .map(|steer| {
                steer.sent = true;
                (steer.id, wire::message_text(&steer.content))
            })
            .collect();
        for (id, text) in unsent {
            let params = json!({
                "sessionId": grok_id,
                "interjectionId": id.to_string(),
                "text": text,
            });
            self.request(Request::Steer(id), "_x.ai/interject", params, actions);
        }
    }

    // Grok says what became of it in `steer_settled`: it may be reading it already.
    fn withdraw(&mut self, message: ItemId) -> Actions {
        let mut actions = Actions::default();
        let Some(index) = self.steers.iter().position(|steer| steer.id == message) else {
            return actions;
        };
        if !self.steers[index].sent {
            self.steers.remove(index);
            return actions;
        }
        let params = json!({
            "sessionId": self.grok_id,
            "interjectionId": message.to_string(),
        });
        let method = "_x.ai/interject/withdraw";
        self.request(Request::Other, method, params, &mut actions);
        actions
    }

    fn steer_settled(&mut self, params: &Value, actions: &mut Actions) {
        let id = params["interjectionId"].as_str().unwrap_or_default();
        let Some(index) = (self.steers.iter()).position(|steer| steer.id.to_string() == id) else {
            return;
        };
        match params["state"].as_str() {
            Some("cancelled") => {
                self.steers.remove(index);
            }
            Some("queued_for_next_turn") if self.turn.is_some() => self.steers[index].next = true,
            _ => {
                let steer = self.steers.remove(index);
                self.end_stream(actions);
                self.said(steer.id, steer.content, actions);
            }
        }
    }

    // It couldn't be steered in, so it goes as a message.
    fn steer_refused(&mut self, id: ItemId, actions: &mut Actions) {
        let Some(index) = self.steers.iter().position(|steer| steer.id == id) else {
            return;
        };
        let steer = self.steers.remove(index);
        let sent = self.send(steer.id, steer.content, None);
        actions.outputs.extend(sent.outputs);
        actions.stdin.extend(sent.stdin);
    }

    // A turn that hasn't reached Grok yet ends here.
    fn interrupt(&mut self) -> Actions {
        let mut actions = Actions::default();
        let Some(turn) = &mut self.turn else {
            return actions;
        };
        turn.interrupted = true;
        if self.queued.take().is_some() {
            self.finish_turn(
                TurnOutcome::Interrupted,
                None,
                Usage::default(),
                &mut actions,
            );
            return actions;
        }
        let params = json!({
            "sessionId": self.grok_id,
            "_meta": { "cancelTrigger": "ctrl_c" },
        });
        (actions.stdin).push(wire::notification("session/cancel", params));
        self.withdraw_approvals(&self.foreground_calls(), &mut actions);
        actions
    }

    // Takes the last message, and what came of it, out of the conversation. One that never
    // reached Grok isn't in it.
    fn forget(&mut self, message: ItemId) -> Actions {
        let mut actions = Actions::default();
        if self.turn.is_none() && self.prompted == Some(message) {
            self.prompted = None;
            self.preparing += 1;
            let params = json!({ "sessionId": self.grok_id });
            let method = "_x.ai/rewind/points";
            self.request(Request::RewindPoints, method, params, &mut actions);
        }
        actions
    }

    fn stop_background(&mut self, call: ItemId) -> Actions {
        let mut actions = Actions::default();
        let stop = match self.children.iter().find(|child| child.is_running(call)) {
            Some(child) => {
                let calls = child.calls();
                let params = json!({ "sessionId": self.grok_id, "subagentId": child.grok_id() });
                self.withdraw_approvals(&calls, &mut actions);
                Some(("_x.ai/subagent/cancel", params))
            }
            None => (self.background.iter())
                .find(|background| background.item.id == call)
                .map(|background| {
                    let params =
                        json!({ "sessionId": self.grok_id, "taskId": background.tool_call });
                    ("_x.ai/task/kill", params)
                }),
        };
        if let Some((method, params)) = stop {
            self.request(Request::Other, method, params, &mut actions);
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
        let error = message.get("error").map(wire::error_text);
        let result = message.get("result").unwrap_or(&Value::Null);
        match (kind, error) {
            (Request::Initialize, None) => match wire::sign_in_method(result) {
                Some(method) => {
                    let params = wire::authenticate_params(&method);
                    self.request(Request::Authenticate, "authenticate", params, actions);
                }
                None => actions.crash = Some(SIGNED_OUT.into()),
            },
            (Request::Initialize, Some(error)) => {
                actions.crash = Some(format!("Grok didn't start: {error}"));
            }
            (Request::Authenticate, None) => self.open_session(actions),
            (Request::Authenticate, Some(error)) => {
                actions.crash = Some(format!("Grok couldn't sign in: {error}"));
            }
            (Request::NewSession, Some(error)) => {
                actions.crash = Some(format!("Grok couldn't start a session: {error}"));
            }
            (Request::ResumeSession, Some(error)) => {
                tracing::warn!(%error, "couldn't resume the grok session");
                actions.outputs.push(HarnessOutput::Lost);
            }
            (Request::NewSession, None) => match result["sessionId"].as_str() {
                Some(grok_id) => self.session_open(grok_id.to_owned(), result, actions),
                None => {
                    actions.crash = Some("Grok didn't say which session it started.".into());
                }
            },
            (Request::ResumeSession, None) => {
                if let Some(grok_id) = self.resume.clone() {
                    self.session_open(grok_id, result, actions);
                }
            }
            // It would go on with another model.
            (Request::SetModel, Some(error)) => {
                let model = self.config.model.as_deref().unwrap_or_default();
                tracing::warn!(%error, model, "grok refused the model");
                actions.crash = Some(format!("Grok can't use the model {model}."));
            }
            (Request::SetModel | Request::SetOption | Request::Rewind, error) => {
                if let Some(error) = error {
                    tracing::warn!(%error, "grok refused a request");
                }
                self.prepared(actions);
            }
            (Request::RewindPoints, error) => {
                let last = (result["rewind_points"].as_array())
                    .and_then(|points| points.last()?["prompt_index"].as_u64());
                let Some(last) = last.filter(|_| error.is_none()) else {
                    tracing::warn!(?error, "grok couldn't take the last message back");
                    return self.prepared(actions);
                };
                // Its files are the host's to restore. Without `force` it only says what it
                // would do.
                let params = json!({
                    "sessionId": self.grok_id,
                    "targetPromptIndex": last,
                    "force": true,
                    "mode": "conversation_only",
                });
                self.request(Request::Rewind, "_x.ai/rewind/execute", params, actions);
            }
            (Request::Prompt, Some(error)) => {
                self.finish_turn(TurnOutcome::Failed, Some(error), Usage::default(), actions);
            }
            (Request::Prompt, None) => self.prompt_answered(result, actions),
            (Request::Steer(id), Some(error)) => {
                tracing::debug!(%error, "grok refused a steer");
                self.steer_refused(id, actions);
            }
            (Request::Other, Some(error)) => {
                tracing::debug!(%error, "grok refused a request");
            }
            (Request::Steer(_) | Request::Other, None) => {}
        }
    }

    fn open_session(&mut self, actions: &mut Actions) {
        let mut params = json!({
            "cwd": self.cwd.to_string_lossy(),
            "mcpServers": self.mcp.iter().map(mcp_server).collect::<Vec<_>>(),
        });
        match &self.resume {
            Some(grok_id) => {
                params["sessionId"] = json!(grok_id);
                self.request(Request::ResumeSession, "session/resume", params, actions);
            }
            None => self.request(Request::NewSession, "session/new", params, actions),
        }
    }

    fn session_open(&mut self, grok_id: String, opened: &Value, actions: &mut Actions) {
        actions.marks.push(Mark::Ready);
        let listed = &opened["models"];
        let model = (self.config.model.clone())
            .or_else(|| listed["currentModelId"].as_str().map(str::to_owned));
        let offer = (model.as_deref())
            .map(|model| models::offer(listed, model))
            .unwrap_or_default();
        self.context.window_tokens = offer.window;
        let harness_session_id = changed(&mut self.reported_id, Some(grok_id.clone()));
        let model = changed(&mut self.model, model);
        if harness_session_id.is_some() || model.is_some() {
            actions.outputs.push(HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            });
        }
        self.configure(&grok_id, &offer, actions);
        self.grok_id = Some(grok_id);
        self.send_prompt(actions);
    }

    // Grok remembers these for the session, but a resumed one may have had others.
    fn configure(&mut self, grok_id: &str, offer: &Offer, actions: &mut Actions) {
        let effort = (self.config.effort.and_then(wire::effort))
            .filter(|effort| offer.efforts.iter().any(|offered| offered == effort));
        let options = [
            ("model", self.config.model.clone()),
            ("reasoning_effort", effort.map(str::to_owned)),
            (
                "fast",
                offer.fast.then(|| self.config.fast_mode.to_string()),
            ),
        ];
        for (option, value) in options {
            let Some(value) = value else {
                continue;
            };
            let kind = match option {
                "model" => Request::SetModel,
                _ => Request::SetOption,
            };
            self.preparing += 1;
            let params = json!({ "sessionId": grok_id, "configId": option, "value": value });
            self.request(kind, "session/set_config_option", params, actions);
        }
    }

    fn prepared(&mut self, actions: &mut Actions) {
        self.preparing = self.preparing.saturating_sub(1);
        self.send_prompt(actions);
    }

    fn prompt_answered(&mut self, result: &Value, actions: &mut Actions) {
        let meta = &result["_meta"];
        self.ended = meta["promptId"].as_str().map(str::to_owned);
        self.context_used(&meta["totalTokens"], actions);
        self.stopped(&result["stopReason"], usage(&meta["usage"]), actions);
    }

    fn turn_completed(&mut self, update: &Value, actions: &mut Actions) {
        // Ours end with the prompt's reply, which comes after this.
        if self.turn.as_ref().is_none_or(|turn| turn.prompted) {
            return;
        }
        self.ended = update["prompt_id"].as_str().map(str::to_owned);
        self.stopped(&update["stop_reason"], usage(&update["usage"]), actions);
    }

    fn stopped(&mut self, reason: &Value, usage: Usage, actions: &mut Actions) {
        let interrupted = self.turn.as_ref().is_some_and(|turn| turn.interrupted);
        let (outcome, error) = match reason.as_str() {
            _ if interrupted => (TurnOutcome::Interrupted, None),
            Some("cancelled") => (TurnOutcome::Interrupted, None),
            Some("refusal") => (TurnOutcome::Failed, Some("Grok refused to answer.")),
            Some("error") => (TurnOutcome::Failed, Some("Grok ran into an error.")),
            _ => (TurnOutcome::Completed, None),
        };
        self.finish_turn(outcome, error.map(str::to_owned), usage, actions);
    }

    // Ends the turn: its error, what's still open cut short, then `TurnCompleted`. What was
    // steered in too late starts the next one.
    fn finish_turn(
        &mut self,
        outcome: TurnOutcome,
        error: Option<String>,
        usage: Usage,
        actions: &mut Actions,
    ) {
        self.end_stream(actions);
        let foreground = self.foreground_calls();
        let Some(turn) = self.turn.take() else {
            return;
        };
        self.withdraw_approvals(&foreground, actions);
        let leftover = match outcome {
            TurnOutcome::Interrupted => ItemStatus::Interrupted,
            _ => ItemStatus::Failed,
        };
        for item in turn.open {
            self.end_children(item.id, leftover, actions);
            actions.event(ThreadEvent::ItemCompleted(Item {
                status: leftover,
                ..item
            }));
        }
        if let Some(message) = error {
            let kind = ItemKind::Error { message };
            let item = self.item(turn.id, ItemStatus::Completed, kind);
            actions.event(ThreadEvent::ItemCompleted(item));
        }
        actions.event(ThreadEvent::TurnCompleted {
            turn_id: turn.id,
            outcome,
            usage,
            at: Timestamp::now(),
        });
        // Those Grok was never told of have no turn to wait for either.
        let (next, waiting): (Vec<_>, Vec<_>) = (std::mem::take(&mut self.steers).into_iter())
            .partition(|steer| steer.next || !steer.sent);
        self.steers = waiting;
        for steer in next {
            match steer.next {
                true => self.said(steer.id, steer.content, actions),
                false => {
                    self.steers.push(steer);
                    let id = self.steers[self.steers.len() - 1].id;
                    self.steer_refused(id, actions);
                }
            }
        }
    }

    fn line(&mut self, line: &str) -> Actions {
        let mut actions = Actions::default();
        let message = match serde_json::from_str::<Value>(line) {
            Ok(message) => message,
            Err(error) => {
                tracing::debug!(%error, line, "skipping unreadable grok output");
                return actions;
            }
        };
        // Extensions may come with or without the underscore ACP asks for.
        let method = (message.get("method").and_then(Value::as_str))
            .map(|method| method.strip_prefix('_').unwrap_or(method));
        let params = message.get("params").unwrap_or(&Value::Null);
        match (message.get("id"), method) {
            (Some(id), Some(method)) => self.server_request(id, method, params, &mut actions),
            (Some(id), None) => self.reply(id, &message, &mut actions),
            (None, Some(method)) => self.notification(method, params, &mut actions),
            (None, None) => {}
        }
        actions
    }

    fn notification(&mut self, method: &str, params: &Value, actions: &mut Actions) {
        match method {
            "session/update"
            | "x.ai/session_notification"
            | "x.ai/task_backgrounded"
            | "x.ai/task_completed" => self.update(params, actions),
            "x.ai/session/steer_settled" => self.steer_settled(params, actions),
            _ => {}
        }
    }

    fn update(&mut self, params: &Value, actions: &mut Actions) {
        let update = &params["update"];
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        let session = params["sessionId"].as_str();
        if session.is_some() && session != self.grok_id.as_deref() {
            return self.child_update(session.unwrap_or_default(), kind, params, actions);
        }
        self.context_used(&params["_meta"]["totalTokens"], actions);
        self.own_update(kind, params, actions);
    }

    // What the session itself did, or the subagent this reads.
    fn own_update(&mut self, kind: &str, params: &Value, actions: &mut Actions) {
        let update = &params["update"];
        let prompt = params["_meta"]["promptId"].as_str();
        let stale = prompt.is_some() && prompt == self.ended.as_deref();
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" if !stale => {
                self.chunk(kind == "agent_thought_chunk", update, actions);
            }
            "tool_call" if !stale => self.called(update, actions),
            "tool_call_update" => self.call_updated(update, actions),
            "user_message_chunk" => self.told_of_subagent(prompt, update, actions),
            "turn_completed" => self.turn_completed(update, actions),
            "auto_compact_started" => self.compacting(update, actions),
            "auto_compact_completed" => {
                self.compacted(ItemStatus::Completed, update, actions);
            }
            "auto_compact_failed" | "auto_compact_cancelled" => {
                self.compacted(ItemStatus::Failed, update, actions);
            }
            "task_backgrounded" => self.backgrounded(update, actions),
            "task_completed" => self.background_ended(&update["task_snapshot"], actions),
            "subagent_finished" => self.subagent_finished(update, actions),
            _ => {}
        }
    }

    fn chunk(&mut self, thinking: bool, update: &Value, actions: &mut Actions) {
        let text = update["content"]["text"].as_str().unwrap_or_default();
        if text.is_empty() {
            return;
        }
        actions.marks.push(Mark::Responding);
        let same = self
            .streaming()
            .is_some_and(|item| matches!(item.kind, ItemKind::Reasoning { .. }) == thinking);
        if !same {
            // Blank lines ahead of an answer aren't one.
            if text.trim().is_empty() {
                return;
            }
            self.end_stream(actions);
            let text = String::new();
            let kind = match thinking {
                true => ItemKind::Reasoning { text },
                false => ItemKind::AssistantMessage { text },
            };
            let id = self.open(kind, actions);
            self.turn(actions).streaming = Some(id);
        }
        let Some(item) = self.streaming() else {
            return;
        };
        if let ItemKind::AssistantMessage { text: so_far } | ItemKind::Reasoning { text: so_far } =
            &mut item.kind
        {
            so_far.push_str(text);
        }
        let delta = ThreadDelta::Text {
            item_id: item.id,
            text: text.to_owned(),
        };
        actions.outputs.push(HarnessOutput::Delta(delta));
    }

    fn streaming(&mut self) -> Option<&mut Item> {
        let turn = self.turn.as_mut()?;
        let id = turn.streaming?;
        turn.open.iter_mut().find(|item| item.id == id)
    }

    fn end_stream(&mut self, actions: &mut Actions) {
        let id = self.turn.as_mut().and_then(|turn| turn.streaming.take());
        if let Some(id) = id {
            self.complete(id, ItemStatus::Completed, |_| {}, actions);
        }
    }

    fn called(&mut self, update: &Value, actions: &mut Actions) {
        let Some(tool_call) = update["toolCallId"].as_str() else {
            return;
        };
        actions.marks.push(Mark::Responding);
        self.end_stream(actions);
        let mut called = Called::default();
        called.update(update);
        let task = called.name == "spawn_subagent";
        let id = self.open(ItemKind::ToolCall(called.call()), actions);
        let turn = self.turn(actions);
        turn.calls.insert(tool_call.to_owned(), (id, called));
        if task {
            self.tasks.insert(tool_call.to_owned(), id);
        }
    }

    // Also comes for a background command that has ended, after its call: `task_completed` says
    // that.
    fn call_updated(&mut self, update: &Value, actions: &mut Actions) {
        let tool_call = update["toolCallId"].as_str().unwrap_or_default();
        let Some(turn) = &mut self.turn else {
            return;
        };
        let Some((id, called)) = turn.calls.get_mut(tool_call) else {
            return;
        };
        let id = *id;
        let Some(item) = turn.open.iter_mut().find(|item| item.id == id) else {
            return;
        };
        let ItemKind::ToolCall(shown) = &mut item.kind else {
            return;
        };
        let Some(status) = tools::status(update) else {
            if let Some(printed) = tools::printed(update) {
                let so_far = shown.output.get_or_insert_default();
                if let Some(chunk) = (printed.strip_prefix(so_far.as_str())).map(str::to_owned)
                    && !chunk.is_empty()
                {
                    so_far.push_str(&chunk);
                    let delta = ThreadDelta::ToolOutput { item_id: id, chunk };
                    actions.outputs.push(HarnessOutput::Delta(delta));
                }
                return;
            }
            called.update(update);
            let output = shown.output.take();
            let call = ToolCall {
                output,
                ..called.call()
            };
            if call != *shown {
                *shown = call;
                actions.event(ThreadEvent::ItemStarted(item.clone()));
            }
            return;
        };
        let answers = shown.input.get("answers").cloned();
        let mut call = called.call();
        // The last update's input is as the model wrote it, with fields Grok fills in left out.
        if call.input.as_object().is_none_or(|input| input.is_empty()) {
            call.input = shown.input.clone();
        }
        if let Some(answers) = answers {
            call.input["answers"] = answers;
        }
        call.output = tools::output(&call, status, update).or_else(|| shown.output.take());
        let left_running = call.tool == ToolKind::Task
            && status == ItemStatus::Completed
            && update["rawOutput"]["type"] != "SubagentCompleted";
        if left_running {
            call.output = None;
        }
        let finish = |item: &mut Item| item.kind = ItemKind::ToolCall(call);
        let item = self.complete(id, status, finish, actions);
        match item {
            Some(item) if left_running => self.left_running(item, tool_call, actions),
            _ => self.end_children(id, status, actions),
        }
    }

    // Told just before the call is completed.
    fn backgrounded(&mut self, update: &Value, actions: &mut Actions) {
        let tool_call = update["tool_call_id"].as_str().unwrap_or_default();
        let open = self.turn.as_ref().and_then(|turn| {
            let (id, _) = turn.calls.get(tool_call)?;
            turn.open.iter().find(|item| item.id == *id).cloned()
        });
        if let Some(item) = open {
            self.left_running(item, tool_call, actions);
        }
    }

    fn left_running(&mut self, mut item: Item, tool_call: &str, actions: &mut Actions) {
        let ItemKind::ToolCall(call) = &item.kind else {
            return;
        };
        let task = BackgroundTask {
            call: item.id,
            session_id: self.session_id,
            label: call.title.clone(),
            tool: call.tool,
            started_at: item.created_at,
        };
        // Kept when it ends, or its turn would seem to have taken as long.
        item.completed_at = Some(Timestamp::now());
        actions.event(ThreadEvent::BackgroundStarted(task.clone()));
        self.background.push(Background {
            item,
            tool_call: tool_call.to_owned(),
            task,
        });
    }

    fn background_ended(&mut self, task: &Value, actions: &mut Actions) {
        let id = task["task_id"].as_str().unwrap_or_default();
        let exit_code = task["exit_code"].as_i64();
        let status = match exit_code {
            _ if task["explicitly_killed"] == true => ItemStatus::Interrupted,
            Some(0) => ItemStatus::Completed,
            _ => ItemStatus::Failed,
        };
        let printed = task["output"].as_str().unwrap_or_default();
        let output = match exit_code.filter(|code| *code != 0) {
            Some(code) => format!("Exit code {code}\n{printed}"),
            None => printed.to_owned(),
        };
        if let Some(background) = self.take_background(|left| left.tool_call == id) {
            self.report_background(background, status, exit_code, Some(output), actions);
        }
    }

    fn take_background(&mut self, matches: impl Fn(&Background) -> bool) -> Option<Background> {
        let index = self.background.iter().position(matches)?;
        Some(self.background.remove(index))
    }

    // Its call is completed again where it is, with what came of it.
    fn report_background(
        &mut self,
        background: Background,
        status: ItemStatus,
        exit_code: Option<i64>,
        output: Option<String>,
        actions: &mut Actions,
    ) {
        let Background { mut item, task, .. } = background;
        actions.event(ThreadEvent::BackgroundFinished { call: task.call });
        if let ItemKind::ToolCall(call) = &mut item.kind {
            call.output = output;
        }
        item.status = status;
        actions.event(ThreadEvent::ItemCompleted(item));
        self.end_stream(actions);
        let kind = ItemKind::BackgroundEnded(BackgroundEnded {
            label: task.label,
            tool: task.tool,
            exit_code: exit_code
                .filter(|_| status == ItemStatus::Failed)
                .and_then(|code| code.try_into().ok()),
            duration_ms: (Timestamp::now().0 - task.started_at.0).try_into().ok(),
        });
        let turn_id = self.turn.as_ref().map(|turn| turn.id);
        let ended = Item::new(self.session_id, turn_id, status, kind);
        actions.event(ThreadEvent::ItemCompleted(ended));
    }

    fn compacting(&mut self, update: &Value, actions: &mut Actions) {
        // Nothing would end a turn it started.
        if self.turn.is_none() {
            return;
        }
        self.end_stream(actions);
        let trigger = match self.turn(actions).compact {
            true => CompactionTrigger::Manual,
            false => CompactionTrigger::Auto,
        };
        let kind = ItemKind::Compaction(Compaction {
            trigger: Some(trigger),
            tokens_before: tokens(&update["tokens_used"]),
            tokens_after: None,
        });
        let id = self.open(kind, actions);
        self.turn(actions).compacting = Some(id);
    }

    fn compacted(&mut self, status: ItemStatus, update: &Value, actions: &mut Actions) {
        let id = self.turn.as_mut().and_then(|turn| turn.compacting.take());
        let Some(id) = id else {
            return;
        };
        let measure = |item: &mut Item| {
            if let ItemKind::Compaction(compaction) = &mut item.kind {
                compaction.tokens_before =
                    tokens(&update["tokens_before"]).or(compaction.tokens_before);
                // The same as before when Grok didn't count.
                compaction.tokens_after = tokens(&update["tokens_after"])
                    .filter(|_| update["tokens_after"] != update["tokens_before"]);
            }
        };
        let item = self.complete(id, status, measure, actions);
        if status == ItemStatus::Completed {
            self.context_used(&update["tokens_after"], actions);
            self.compacted = item.filter(|item| {
                matches!(&item.kind, ItemKind::Compaction(left) if left.tokens_after.is_none())
            });
        }
    }

    fn measure_compaction(&mut self, used: u64, actions: &mut Actions) {
        let Some(mut item) = self.compacted.take() else {
            return;
        };
        if let ItemKind::Compaction(compaction) = &mut item.kind {
            if compaction.tokens_before == Some(used) {
                self.compacted = Some(item);
                return;
            }
            compaction.tokens_after = Some(used);
        }
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    // Zero is what Grok says when it hasn't counted.
    fn context_used(&mut self, used: &Value, actions: &mut Actions) {
        let Some(used) = tokens(used) else {
            return;
        };
        self.context.used_tokens = used;
        self.measure_compaction(used, actions);
        if self.reported != Some(self.context) {
            self.reported = Some(self.context);
            actions.event(ThreadEvent::ContextUpdated {
                session_id: self.session_id,
                context: self.context,
            });
        }
    }

    // Permissions the access or the user allows are answered here, the rest asked; anything else
    // is refused, since a request left unanswered holds up the turn.
    fn server_request(&mut self, id: &Value, method: &str, params: &Value, actions: &mut Actions) {
        match method {
            "session/request_permission" => self.permission(id, &params["toolCall"], actions),
            "x.ai/ask_user_question" => self.ask(id, params, actions),
            _ => {
                tracing::debug!(method, "refusing a grok request");
                let line = wire::error_response(id, wire::METHOD_NOT_FOUND, "unsupported by Kune");
                actions.stdin.push(line);
            }
        }
    }

    fn permission(&mut self, rpc_id: &Value, asked: &Value, actions: &mut Actions) {
        let tool_call = asked["toolCallId"].as_str().unwrap_or_default();
        let known = self.find_call(tool_call);
        let stopping = self.turn.as_ref().is_some_and(|turn| turn.interrupted);
        if stopping && !known.as_ref().is_some_and(|(_, _, subagent)| *subagent) {
            let response = approvals::cancelled();
            actions.stdin.push(wire::response(rpc_id, response));
            return;
        }
        let (item_id, subagent) = match &known {
            Some((id, _, subagent)) => (Some(*id), *subagent),
            None => (None, false),
        };
        let mut called = known.map(|(_, called, _)| called).unwrap_or_default();
        let described = called.input["description"].clone();
        // Its title says which hook asked.
        let mut asked = asked.clone();
        if let Some(title) = asked["title"].as_str() {
            let title = title.split(" — hook '").next().unwrap_or(title);
            asked["title"] = json!(title);
        }
        called.update(&asked);
        if called.input["description"] == "" {
            called.input["description"] = described;
        }
        let call = called.call();
        let request = approvals::request(&call, &self.cwd, &self.add_dirs);
        let access = self.config.access.unwrap_or(Access::Supervised);
        if approvals::allowed(&call, access, &request.grant)
            || self.granted.contains(&request.grant)
        {
            let response = approvals::response(ApprovalDecision::Allow);
            actions.stdin.push(wire::response(rpc_id, response));
            return;
        }
        self.end_stream(actions);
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
            rpc_id: rpc_id.clone(),
            asked: Asked::Permission(request.grant),
            tool_call: tool_call.to_owned(),
            subagent,
        });
        actions.event(ThreadEvent::ApprovalRequested(approval));
    }

    fn ask(&mut self, rpc_id: &Value, params: &Value, actions: &mut Actions) {
        let questions = questions::asked(params);
        let Some(first) = questions.first() else {
            let response = questions::response(&questions, None);
            actions.stdin.push(wire::response(rpc_id, response));
            return;
        };
        let tool_call = params["toolCallId"].as_str().unwrap_or_default();
        let known = self.find_call(tool_call);
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: self.session_id,
            item_id: known.as_ref().map(|(id, ..)| *id),
            title: first.question.clone(),
            detail: None,
            requested_at: Timestamp::now(),
            questions: questions.clone(),
            secret: None,
            action: None,
            reason: None,
            once: false,
            computer_use: false,
        };
        self.approvals.push(Pending {
            id: approval.id,
            rpc_id: rpc_id.clone(),
            asked: Asked::Questions(questions),
            tool_call: tool_call.to_owned(),
            subagent: known.is_some_and(|(_, _, subagent)| subagent),
        });
        actions.event(ThreadEvent::ApprovalRequested(approval));
    }

    fn resolve(
        &mut self,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
    ) -> Actions {
        let mut actions = Actions::default();
        let Some(index) = (self.approvals.iter()).position(|pending| pending.id == approval_id)
        else {
            return actions;
        };
        let pending = self.approvals.remove(index);
        let allowed = matches!(
            decision,
            ApprovalDecision::Allow | ApprovalDecision::AllowForSession
        );
        let response = match pending.asked {
            Asked::Permission(grant) => {
                if decision == ApprovalDecision::AllowForSession {
                    self.granted.insert(grant);
                }
                approvals::response(decision)
            }
            Asked::Questions(questions) => {
                if allowed {
                    let shown = answer_map(&questions, answers.clone());
                    self.note_answers(&pending.tool_call, shown);
                }
                questions::response(&questions, allowed.then_some(answers))
            }
        };
        (actions.stdin).push(wire::response(&pending.rpc_id, response));
        actions.event(resolved(approval_id, decision));
        actions
    }

    // For the timeline, once the call completes.
    fn note_answers(&mut self, tool_call: &str, answers: Value) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        let Some((id, _)) = turn.calls.get(tool_call) else {
            return;
        };
        if let Some(item) = turn.open.iter_mut().find(|item| item.id == *id)
            && let ItemKind::ToolCall(call) = &mut item.kind
        {
            call.input["answers"] = answers;
        }
    }

    // Takes back what's asked about these calls, whose turn is stopping.
    fn withdraw_approvals(&mut self, calls: &HashSet<String>, actions: &mut Actions) {
        let (withdrawn, kept): (Vec<_>, Vec<_>) = (std::mem::take(&mut self.approvals).into_iter())
            .partition(|pending| !pending.subagent || calls.contains(&pending.tool_call));
        // A background subagent's stay.
        self.approvals = kept;
        for pending in withdrawn {
            let response = match pending.asked {
                Asked::Permission(_) => approvals::cancelled(),
                Asked::Questions(questions) => questions::response(&questions, None),
            };
            (actions.stdin).push(wire::response(&pending.rpc_id, response));
            actions.event(resolved(pending.id, ApprovalDecision::Deny));
        }
    }

    fn turn(&mut self, actions: &mut Actions) -> &mut Turn {
        let session_id = self.session_id;
        self.turn.get_or_insert_with(|| {
            let id = TurnId::generate();
            actions.event(ThreadEvent::TurnStarted {
                turn_id: id,
                session_id,
                at: Timestamp::now(),
            });
            Turn {
                id,
                prompted: false,
                interrupted: false,
                compact: false,
                calls: HashMap::new(),
                open: Vec::new(),
                streaming: None,
                compacting: None,
            }
        })
    }

    fn open(&mut self, kind: ItemKind, actions: &mut Actions) -> ItemId {
        let turn_id = self.turn(actions).id;
        let item = self.item(turn_id, ItemStatus::InProgress, kind);
        let id = item.id;
        self.turn(actions).open.push(item.clone());
        actions.event(ThreadEvent::ItemStarted(item));
        id
    }

    fn complete(
        &mut self,
        id: ItemId,
        status: ItemStatus,
        finish: impl FnOnce(&mut Item),
        actions: &mut Actions,
    ) -> Option<Item> {
        let turn = self.turn.as_mut()?;
        let index = turn.open.iter().position(|item| item.id == id)?;
        let mut item = turn.open.remove(index);
        item.status = status;
        finish(&mut item);
        actions.event(ThreadEvent::ItemCompleted(item.clone()));
        Some(item)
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
            HarnessInput::Withdraw { message } => self.withdraw(message),
            HarnessInput::Interrupt => self.interrupt(),
            HarnessInput::StopBackground { call } => self.stop_background(call),
            HarnessInput::Forget { message } => self.forget(message),
            HarnessInput::SetAccess(access) => {
                self.config.access = Some(access);
                Actions::default()
            }
            HarnessInput::ResolveApproval {
                approval_id,
                decision,
                answers,
            } => self.resolve(approval_id, decision, answers),
            HarnessInput::ClearGoal | HarnessInput::Stop => Actions::default(),
        }
    }

    fn line(&mut self, line: &str) -> Actions {
        Parser::line(self, line)
    }
}

fn is_compact(content: &[ContentBlock]) -> bool {
    let text = wire::message_text(content);
    text.split_whitespace().next() == Some(COMPACT)
}

fn mcp_server(endpoint: &mcp::Endpoint) -> Value {
    json!({
        "type": "http",
        "name": mcp::NAME,
        "url": endpoint.url,
        "headers": [{ "name": "Authorization", "value": endpoint.authorization() }],
    })
}

fn tokens(count: &Value) -> Option<u64> {
    count.as_u64().filter(|count| *count > 0)
}

// Grok counts cached input as input too.
fn usage(counted: &Value) -> Usage {
    let count = |key: &str| counted[key].as_u64().unwrap_or_default();
    let cached = count("cachedReadTokens");
    Usage {
        input_tokens: count("inputTokens").saturating_sub(cached),
        output_tokens: count("outputTokens"),
        cache_read_tokens: cached,
        cache_write_tokens: count("cacheCreationTokens"),
        cost_usd: None,
    }
}

fn resolved(approval_id: ApprovalId, decision: ApprovalDecision) -> ThreadEvent {
    ThreadEvent::ApprovalResolved {
        approval_id,
        decision,
        at: Timestamp::now(),
    }
}

fn changed(current: &mut Option<String>, new: Option<String>) -> Option<String> {
    if new.is_none() || *current == new {
        return None;
    }
    current.clone_from(&new);
    new
}

#[cfg(test)]
mod tests;
