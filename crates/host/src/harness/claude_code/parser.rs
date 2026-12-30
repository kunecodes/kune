use std::collections::{HashMap, HashSet};

use protocol::{
    Access, Approval, ApprovalDecision, ApprovalId, BackgroundEnded, BackgroundTask, Compaction,
    CompactionTrigger, ContentBlock, ContextUsage, Goal, GoalCheck, GoalVerdict, Item, ItemId,
    ItemKind, ItemStatus, Question, SessionId, ThreadDelta, ThreadEvent, Timestamp, ToolCall,
    ToolKind, TurnId, TurnOutcome, Usage,
};
use serde_json::{Value, json};

use super::{
    goal::{self, Said},
    subagents::{Subagents, delegates, task_status},
    wire::{self, Block, BlockDelta, ControlRequest, Line, ResultLine, StreamEvent, UserBlock},
};
use crate::harness::{
    HarnessInput, HarnessOutput,
    process::{Actions, Lookup, Protocol},
    questions::answer_map,
    suggestion,
    timing::Mark,
};

const DENIED: &str = "The user denied this.";
const SKIPPED: &str = "The user skipped these questions.";
const ASK: &str = "AskUserQuestion";

pub(super) struct Parser {
    session_id: SessionId,
    harness_session_id: Option<String>,
    model: Option<String>,
    turn: Option<Turn>,
    approvals: Vec<PendingApproval>,
    // The session's `total_cost_usd` at the last `result`.
    cost_total: Option<f64>,
    // As of the last API call; `reported` is what the host has.
    context: ContextUsage,
    reported: Option<ContextUsage>,
    // Of the last call that cached something; a call only reading the cache renews it as well.
    cache_ttl: Option<i64>,
    next_request: u64,
    // The running compaction, one of the turn's open items.
    compacting: Option<ItemId>,
    // The last compaction, until the next API call measures the context it left.
    compacted: Option<Item>,
    // Written mid-turn; each shows once Claude takes it in, which it echoes.
    steers: Vec<Steer>,
    // The last turn, if it ran to its end: what a suggestion follows.
    completed: Option<TurnId>,
    subagents: Subagents,
    // What the agent itself started in the background, by tool use ID.
    background: HashMap<String, Background>,
    goal: Option<Goal>,
    // The message that set it.
    goal_from: Option<ItemId>,
    last_message: Option<ItemId>,
    clearing: Option<Clearing>,
    // The agent hasn't done anything since the goal was found not to be met.
    just_checked: bool,
    // The end of a turn that may have met the goal, until the log says so.
    held: Option<ResultLine>,
    // The conversation this one goes on from, which can have a goal already.
    continues: Option<String>,
    // Claude puts a price on any model, also on one that isn't Anthropic's.
    priced: bool,
}

// A `/goal clear` of Kune's own: it isn't shown, and its `result` ends no turn.
#[derive(Clone, Copy, PartialEq)]
enum Clearing {
    Sent,
    Answered,
}

struct Background {
    task: BackgroundTask,
    // Claude's ID for it, to stop it by.
    task_id: Option<String>,
    running: bool,
}

struct Steer {
    id: ItemId,
    content: Vec<ContentBlock>,
    sent: Value,
    // The request that asks Claude to drop it, until it's answered.
    withdrawing: Option<String>,
}

struct Turn {
    id: TurnId,
    interrupted: bool,
    // The API message being streamed.
    message: Option<String>,
    // Streamed blocks by (message ID, block index), so the final `assistant` line lands on
    // the item its deltas went to.
    blocks: HashMap<(String, usize), ItemId>,
    // Thinking blocks get their item with their first text, so an empty one (newer models
    // can omit it) leaves no item.
    thinking: HashSet<(String, usize)>,
    // `assistant` blocks seen per message: the index of the next one.
    seen: HashMap<String, usize>,
    // Started items not yet completed, with the text streamed so far.
    open: Vec<Item>,
    tools: HashMap<String, ItemId>,
}

struct PendingApproval {
    id: ApprovalId,
    request_id: String,
    item_id: Option<ItemId>,
    input: Value,
    suggestions: Vec<Value>,
    questions: Vec<Question>,
}

impl Parser {
    // `harness_session_id` is the ID Claude was started with, already reported.
    pub fn new(session_id: SessionId, harness_session_id: Option<String>) -> Self {
        Self {
            session_id,
            harness_session_id,
            model: None,
            turn: None,
            approvals: Vec::new(),
            cost_total: None,
            context: ContextUsage::default(),
            reported: None,
            cache_ttl: None,
            next_request: 0,
            compacting: None,
            compacted: None,
            steers: Vec::new(),
            completed: None,
            subagents: Subagents::new(session_id),
            background: HashMap::new(),
            goal: None,
            goal_from: None,
            last_message: None,
            clearing: None,
            just_checked: false,
            held: None,
            continues: None,
            priced: true,
        }
    }

    // On another provider's model, with this much context.
    pub fn on_endpoint(mut self, context: Option<u64>) -> Self {
        self.priced = false;
        self.context.window_tokens = context;
        self
    }

    pub fn continuing(mut self, conversation: Option<String>) -> Self {
        self.continues = conversation;
        self
    }

    pub fn send(
        &mut self,
        id: ItemId,
        content: Vec<ContentBlock>,
        history: Option<String>,
    ) -> Actions {
        let mut actions = Actions::default();
        self.last_message = Some(id);
        (actions.stdin).push(wire::user_message(id, &content, history));
        let turn_id = self.turn(&mut actions).id;
        let item = Item {
            id,
            ..self.item(
                turn_id,
                ItemStatus::Completed,
                ItemKind::UserMessage { content },
            )
        };
        actions.event(ThreadEvent::ItemCompleted(item));
        actions
    }

    // Claude reads it after the running turn's next tool call, or, with none left, as the
    // next turn.
    pub fn steer(&mut self, id: ItemId, content: Vec<ContentBlock>) -> Actions {
        if self.turn.is_none() {
            return self.send(id, content, None);
        }
        let mut actions = Actions::default();
        let sent = wire::user_content(&content);
        actions.stdin.push(wire::user_line(id, sent.clone()));
        self.steers.push(Steer {
            id,
            content,
            sent,
            withdrawing: None,
        });
        actions
    }

    // It stays in `steers` until Claude says it's dropped: Claude may be reading it already.
    fn withdraw(&mut self, message: ItemId) -> Actions {
        let mut actions = Actions::default();
        let request_id = self.request_id();
        // Asked twice, Claude says it dropped nothing the second time.
        let steer = (self.steers.iter_mut())
            .find(|steer| steer.id == message && steer.withdrawing.is_none());
        if let Some(steer) = steer {
            (actions.stdin).push(wire::cancel_message(&request_id, message));
            steer.withdrawing = Some(request_id);
        }
        actions
    }

    fn control_response(&mut self, answer: wire::ControlResponse, actions: &mut Actions) {
        let Some(index) = (self.steers.iter())
            .position(|steer| steer.withdrawing.as_ref() == Some(&answer.request_id))
        else {
            return;
        };
        if answer.response["cancelled"] == true {
            self.steers.remove(index);
            return;
        }
        self.steers[index].withdrawing = None;
        // The turn ended meanwhile, so it's in the next one.
        if self.turn.is_none() {
            let steer = self.steers.remove(index);
            self.steered(steer, actions);
        }
    }

    fn replayed(&mut self, content: Value, actions: &mut Actions) {
        let Some(index) = self.steers.iter().position(|steer| steer.sent == content) else {
            return;
        };
        let steer = self.steers.remove(index);
        self.steered(steer, actions);
    }

    fn steered(&mut self, steer: Steer, actions: &mut Actions) {
        let turn_id = self.turn(actions).id;
        let kind = ItemKind::UserMessage {
            content: steer.content,
        };
        let item = Item {
            id: steer.id,
            ..self.item(turn_id, ItemStatus::Completed, kind)
        };
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    pub fn resolve(
        &mut self,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
    ) -> Actions {
        let mut actions = Actions::default();
        let Some(pending) = self.take_approval(|a| a.id == approval_id) else {
            return actions;
        };
        let answering = !pending.questions.is_empty();
        let response = match decision {
            ApprovalDecision::Allow | ApprovalDecision::AllowForSession if answering => {
                let answers = answer_map(&pending.questions, answers);
                self.note_answers(pending.item_id, &answers);
                let mut input = pending.input;
                input["answers"] = answers;
                json!({ "behavior": "allow", "updatedInput": input })
            }
            ApprovalDecision::Deny | ApprovalDecision::Unknown if answering => {
                json!({ "behavior": "deny", "message": SKIPPED })
            }
            ApprovalDecision::Allow => {
                json!({ "behavior": "allow", "updatedInput": pending.input })
            }
            ApprovalDecision::AllowForSession => json!({
                "behavior": "allow",
                "updatedInput": pending.input,
                "updatedPermissions": session_permissions(pending.suggestions),
            }),
            ApprovalDecision::Deny | ApprovalDecision::Unknown => {
                json!({ "behavior": "deny", "message": DENIED })
            }
        };
        actions
            .stdin
            .push(wire::control_success(&pending.request_id, response));
        actions.event(resolved(approval_id, decision));
        actions
    }

    // Kept on the question call's input, as Claude gets them, so the timeline can show them.
    fn note_answers(&mut self, item_id: Option<ItemId>, answers: &Value) {
        let open = self.turn.as_mut().map(|turn| &mut turn.open);
        let item = open.and_then(|open| open.iter_mut().find(|i| Some(i.id) == item_id));
        if let Some(Item {
            kind: ItemKind::ToolCall(call),
            ..
        }) = item
        {
            call.input["answers"] = answers.clone();
        }
    }

    // Asks Claude to stop the running turn; its `result` then ends the turn as interrupted.
    pub fn interrupt(&mut self) -> Actions {
        let mut actions = Actions::default();
        let Some(turn) = &mut self.turn else {
            return actions;
        };
        turn.interrupted = true;
        let request_id = self.request_id();
        actions.stdin.push(wire::interrupt(&request_id));
        actions
    }

    // Its `task_notification` then says it was stopped.
    pub fn stop_background(&mut self, call: ItemId) -> Actions {
        let mut actions = Actions::default();
        let task_id = (self.background.values())
            .find(|background| background.running && background.task.call == call)
            .and_then(|background| background.task_id.clone());
        if let Some(task_id) = task_id {
            let request_id = self.request_id();
            (actions.stdin).push(wire::stop_task(&request_id, &task_id));
        }
        actions
    }

    pub fn forget(&mut self, message: ItemId) -> Actions {
        let mut actions = Actions::default();
        let request_id = self.request_id();
        actions.stdin.push(wire::rewind(&request_id, message));
        // Rewinding keeps the goal.
        if self.goal.is_some() && self.goal_from == Some(message) {
            self.drop_goal(&mut actions);
        }
        actions
    }

    pub fn clear_goal(&mut self) -> Actions {
        let mut actions = Actions::default();
        self.drop_goal(&mut actions);
        actions
    }

    // Claude takes no command during a turn, which with a goal could go on for hours, so a running
    // one is stopped. The command waits for that.
    fn drop_goal(&mut self, actions: &mut Actions) {
        if self.clearing.is_some() {
            return;
        }
        self.clearing = Some(Clearing::Sent);
        let clear = ContentBlock::Text {
            text: "/goal clear".into(),
        };
        (actions.stdin).push(wire::user_message(ItemId::generate(), &[clear], None));
        if self.turn.as_ref().is_some_and(|turn| !turn.interrupted) {
            actions.stdin.extend(self.interrupt().stdin);
        }
        self.set_goal(None, actions);
    }

    fn set_goal(&mut self, goal: Option<Goal>, actions: &mut Actions) {
        self.goal = goal;
        actions.event(ThreadEvent::GoalUpdated {
            session_id: self.session_id,
            goal: self.goal.clone(),
        });
    }

    // Claude Code's own answer to a command. Whether it's not for the timeline: the goal shows
    // by itself.
    fn command_answered(
        &mut self,
        message: &wire::AssistantMessage,
        actions: &mut Actions,
    ) -> bool {
        if self.clearing == Some(Clearing::Sent) {
            self.clearing = Some(Clearing::Answered);
            return true;
        }
        let Some(Block::Text { text }) = message.content.first() else {
            return false;
        };
        match goal::said(text) {
            Some(Said::Set(condition)) => {
                self.goal_from = self.last_message;
                self.set_goal(Some(new_goal(condition, None)), actions);
                true
            }
            Some(Said::Cleared) => {
                self.set_goal(None, actions);
                false
            }
            None => false,
        }
    }

    fn goal_not_met(&mut self, told: &str, actions: &mut Actions) {
        if self.clearing.is_some() {
            return;
        }
        let Some((condition, reason)) = goal::not_met(told, self.goal.as_ref()) else {
            return;
        };
        let reason = Some(reason.to_owned()).filter(|reason| !reason.is_empty());
        let same = (self.goal.take()).filter(|goal| goal.condition == condition);
        let mut goal = same.unwrap_or_else(|| new_goal(condition, None));
        goal.checks += 1;
        self.just_checked = true;
        goal.reason.clone_from(&reason);
        self.set_goal(Some(goal), actions);
        let turn_id = self.turn(actions).id;
        let kind = ItemKind::GoalChecked(GoalCheck {
            verdict: GoalVerdict::NotMet,
            reason,
            duration_ms: None,
            checks: None,
        });
        let item = self.item(turn_id, ItemStatus::Completed, kind);
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    fn goal_status(&mut self, status: goal::Status, actions: &mut Actions) {
        if self.clearing.is_some() {
            return;
        }
        if !status.is_over() {
            if self.goal.is_none() {
                self.set_goal(Some(new_goal(&status.condition, status.reason)), actions);
            }
            return;
        }
        if self.goal.is_none() {
            return;
        }
        self.set_goal(None, actions);
        let Some(verdict) = status.verdict() else {
            return;
        };
        let kind = ItemKind::GoalChecked(GoalCheck {
            verdict,
            reason: status.reason,
            duration_ms: status.duration_ms,
            checks: status.iterations,
        });
        let turn_id = self.turn.as_ref().map(|turn| turn.id);
        let item = Item::new(self.session_id, turn_id, ItemStatus::Completed, kind);
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    // Claude skips the check while something runs in the background, and ends the turn right after
    // one if they keep failing without any work in between.
    fn may_have_met_goal(&self, result: &ResultLine) -> bool {
        self.goal.is_some()
            && !self.just_checked
            && !result.is_error
            && self.turn.as_ref().is_some_and(|turn| !turn.interrupted)
            && !self
                .background
                .values()
                .any(|background| background.running)
    }

    fn look_up_verdict(&self) -> Option<Lookup> {
        let conversation = self.harness_session_id.clone()?;
        Some(Lookup::new(goal::verdict(conversation)))
    }

    fn release(&mut self, actions: &mut Actions) {
        if let Some(result) = self.held.take() {
            self.finish_turn(result, actions);
        }
    }

    pub fn set_access(&mut self, access: Access) -> Actions {
        let mut actions = Actions::default();
        let request_id = self.request_id();
        let mode = super::models::permission_mode(Some(access));
        (actions.stdin).push(wire::set_permission_mode(&request_id, mode));
        actions
    }

    fn request_id(&mut self) -> String {
        self.next_request += 1;
        format!("kune_{}", self.next_request)
    }

    pub fn line(&mut self, line: &str) -> Actions {
        let mut actions = Actions::default();
        let parsed = match serde_json::from_str::<Line>(line) {
            Ok(parsed) => parsed,
            Err(error) => {
                tracing::debug!(%error, line, "skipping unreadable claude output");
                return actions;
            }
        };
        let idle = match &parsed {
            Line::System(system) => system.subtype != "init",
            Line::Attachment { .. } | Line::ControlResponse { .. } | Line::Other => true,
            _ => false,
        };
        if !idle {
            self.release(&mut actions);
        }
        match parsed {
            Line::System(system) => self.system(*system, &mut actions),
            // Subagents' messages come whole (`--forward-subagent-text`).
            Line::StreamEvent {
                parent_tool_use_id: Some(_),
                ..
            } => {}
            Line::Assistant {
                message,
                parent_tool_use_id: Some(parent),
                error,
                ..
            } => (self.subagents).assistant(&parent, message, error.is_some(), &mut actions),
            Line::User {
                message,
                parent_tool_use_id: Some(parent),
                ..
            } => (self.subagents).user(&parent, message.blocks(), &mut actions),
            Line::StreamEvent { event, .. } => self.stream(event, &mut actions),
            Line::Assistant {
                message,
                error,
                local_command_source,
                ..
            } => {
                let own = local_command_source.is_some();
                if !own || !self.command_answered(&message, &mut actions) {
                    self.assistant(message, error.is_some(), &mut actions)
                }
            }
            Line::User {
                message,
                is_replay: true,
                ..
            } => self.replayed(message.content, &mut actions),
            Line::User {
                message,
                goal_not_met: true,
                ..
            } => self.goal_not_met(message.text().unwrap_or_default(), &mut actions),
            Line::User { message, .. } => self.user(message.blocks(), &mut actions),
            Line::Result(result) => self.result(result, &mut actions),
            Line::ControlRequest {
                request_id,
                request,
            } => self.control_request(request_id, request, &mut actions),
            Line::ControlResponse { response } => self.control_response(response, &mut actions),
            Line::ControlCancelRequest { request_id } => {
                if let Some(pending) = self.take_approval(|a| a.request_id == request_id) {
                    actions.event(resolved(pending.id, ApprovalDecision::Deny));
                }
            }
            Line::PromptSuggestion { suggestion } => self.suggested(&suggestion, &mut actions),
            Line::Attachment { attachment } => {
                if let Some(status) = attachment.goal() {
                    self.goal_status(status, &mut actions);
                }
            }
            Line::Other => tracing::debug!(line, "skipping claude output"),
        }
        actions
    }

    // One that comes once the next turn runs is too late.
    fn suggested(&self, text: &str, actions: &mut Actions) {
        if let (None, Some(turn_id)) = (&self.turn, self.completed)
            && let Some(text) = suggestion::clean(text)
        {
            actions.event(ThreadEvent::PromptSuggested { turn_id, text });
        }
    }

    fn system(&mut self, system: wire::System, actions: &mut Actions) {
        match system.subtype.as_str() {
            "init" => {
                actions.marks.push(Mark::Ready);
                self.init(system, actions)
            }
            "api_retry" => actions.marks.push(Mark::Retrying(format!(
                "attempt {}, status {}: {}",
                system.attempt.unwrap_or_default(),
                (system.error_status).map_or_else(|| "none".to_owned(), |s| s.to_string()),
                system.error.unwrap_or_default(),
            ))),
            "status" if system.status.as_deref() == Some("compacting") => {
                self.start_compaction(actions)
            }
            "compact_boundary" => self.finish_compaction(system.compact_metadata, actions),
            "task_started" => {
                if let Some(id) = &system.tool_use_id {
                    (self.subagents).started(id, system.is_backgrounded, actions);
                    self.background_started(id, &system, actions);
                }
            }
            "task_notification" => {
                if let (Some(id), Some(status)) = (&system.tool_use_id, &system.status) {
                    let status = task_status(status);
                    self.subagents.finished(id, status, actions);
                    self.background_ended(id, status, &system, actions);
                }
            }
            _ => {}
        }
    }

    // Subagents' own tasks come the same way, so only calls of the running turn count.
    fn background_started(
        &mut self,
        tool_use_id: &str,
        system: &wire::System,
        actions: &mut Actions,
    ) {
        if let Some(background) = self.background.get_mut(tool_use_id) {
            let ran = std::mem::replace(&mut background.running, system.is_backgrounded);
            background.task_id.clone_from(&system.task_id);
            match (ran, background.running) {
                (false, true) => {
                    background.task.started_at = Timestamp::now();
                    actions.event(ThreadEvent::BackgroundStarted(background.task.clone()));
                }
                (true, false) => actions.event(ThreadEvent::BackgroundFinished {
                    call: background.task.call,
                }),
                _ => {}
            }
            return;
        }
        let tool = match system.task_type.as_deref() {
            Some("local_bash") => ToolKind::Shell,
            Some("local_agent") => ToolKind::Task,
            _ => return,
        };
        let Some(turn) = self.turn.as_ref().filter(|_| system.is_backgrounded) else {
            return;
        };
        let Some(item_id) = turn.tools.get(tool_use_id) else {
            return;
        };
        let open = turn.open.iter().find(|item| item.id == *item_id);
        let title = open.and_then(|item| match &item.kind {
            ItemKind::ToolCall(call) => Some(call.title.as_str()),
            _ => None,
        });
        let said = system.description.as_deref().and_then(first_line);
        let task = BackgroundTask {
            call: *item_id,
            session_id: self.session_id,
            label: said.or(title).unwrap_or_default().to_owned(),
            tool,
            started_at: open.map_or_else(Timestamp::now, |item| item.created_at),
        };
        actions.event(ThreadEvent::BackgroundStarted(task.clone()));
        let background = Background {
            task,
            task_id: system.task_id.clone(),
            running: true,
        };
        (self.background).insert(tool_use_id.to_owned(), background);
    }

    fn background_ended(
        &mut self,
        tool_use_id: &str,
        status: ItemStatus,
        system: &wire::System,
        actions: &mut Actions,
    ) {
        let Some(background) = (self.background.get_mut(tool_use_id)).filter(|b| b.running) else {
            return;
        };
        background.running = false;
        let task = background.task.clone();
        actions.event(ThreadEvent::BackgroundFinished { call: task.call });
        let kind = ItemKind::BackgroundEnded(BackgroundEnded {
            label: task.label,
            tool: task.tool,
            exit_code: (system.summary.as_deref())
                .filter(|_| status == ItemStatus::Failed && task.tool == ToolKind::Shell)
                .and_then(|summary| summary.rsplit_once("exit code ")?.1.parse().ok()),
            duration_ms: (system.duration_ms).or_else(|| system.usage["duration_ms"].as_u64()),
        });
        let turn_id = self.turn.as_ref().map(|turn| turn.id);
        let item = Item::new(self.session_id, turn_id, status, kind);
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    fn start_compaction(&mut self, actions: &mut Actions) {
        if self.compacting.is_some() {
            return;
        }
        let turn_id = self.turn(actions).id;
        let kind = ItemKind::Compaction(Compaction::default());
        let item = self.item(turn_id, ItemStatus::InProgress, kind);
        self.compacting = Some(item.id);
        let turn = self.turn.as_mut().expect("started above");
        turn.open.push(item.clone());
        actions.event(ThreadEvent::ItemStarted(item));
    }

    fn finish_compaction(
        &mut self,
        metadata: Option<wire::CompactMetadata>,
        actions: &mut Actions,
    ) {
        let turn_id = self.turn(actions).id;
        let open = self.compacting.take().and_then(|id| self.take_open(id));
        let mut item = open.unwrap_or_else(|| {
            let kind = ItemKind::Compaction(Compaction::default());
            self.item(turn_id, ItemStatus::Completed, kind)
        });
        let metadata = metadata.unwrap_or_default();
        item.status = ItemStatus::Completed;
        item.completed_at = Some(Timestamp::now());
        item.kind = ItemKind::Compaction(Compaction {
            trigger: metadata.trigger.as_deref().map(|trigger| match trigger {
                "auto" => CompactionTrigger::Auto,
                "manual" => CompactionTrigger::Manual,
                _ => CompactionTrigger::Unknown,
            }),
            tokens_before: metadata.pre_tokens,
            tokens_after: metadata.post_tokens,
        });
        actions.event(ThreadEvent::ItemCompleted(item.clone()));
        self.compacted = Some(item);
        // A `/compact` makes no call after it, so this is all the context there is until
        // the next message.
        if let Some(post) = metadata.post_tokens {
            self.context.used_tokens = post;
            self.report_context(actions);
        }
    }

    // Completes the last compaction again, with the context it left.
    fn measure_compaction(&mut self, tokens: u64, actions: &mut Actions) {
        let Some(mut item) = self.compacted.take() else {
            return;
        };
        if let ItemKind::Compaction(compaction) = &mut item.kind {
            compaction.tokens_after = Some(tokens);
        }
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    fn init(&mut self, system: wire::System, actions: &mut Actions) {
        let harness_session_id = changed(&mut self.harness_session_id, system.session_id);
        let model = changed(&mut self.model, system.model);
        if let Some(window) = model.as_deref().and_then(super::models::context_window) {
            self.context.window_tokens = Some(window);
        }
        if harness_session_id.is_some() || model.is_some() {
            actions.outputs.push(HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            });
        }
    }

    fn stream(&mut self, event: StreamEvent, actions: &mut Actions) {
        match event {
            StreamEvent::MessageStart { message } => {
                actions.marks.push(Mark::Responding);
                self.just_checked = false;
                self.turn(actions).message = Some(message.id);
                let prompt = message.usage.prompt();
                if prompt > 0 {
                    self.cache_ttl = message.usage.cache_ttl().or(self.cache_ttl);
                    self.context.cached_until =
                        (self.cache_ttl).map(|ttl| Timestamp(Timestamp::now().0 + ttl));
                    self.context.used_tokens = prompt;
                    self.report_context(actions);
                    self.measure_compaction(prompt, actions);
                }
            }
            // Kept for the turn's end: the answer is in the next call's context.
            StreamEvent::MessageDelta { usage } => {
                let prompt = usage.prompt();
                if prompt > 0 {
                    self.context.used_tokens = prompt;
                }
                self.context.used_tokens += usage.output_tokens;
            }
            StreamEvent::ContentBlockStart {
                index,
                content_block,
            } => {
                let thinking = match content_block {
                    Block::Text { .. } => false,
                    Block::Thinking { .. } => true,
                    Block::ToolUse { .. } | Block::Other => return,
                };
                let turn = self.turn(actions);
                let Some(message) = turn.message.clone() else {
                    return;
                };
                if thinking {
                    turn.thinking.insert((message, index));
                    return;
                }
                let kind = ItemKind::AssistantMessage {
                    text: String::new(),
                };
                self.start_block((message, index), kind, actions);
            }
            StreamEvent::ContentBlockDelta { index, delta } => {
                let text = match delta {
                    BlockDelta::TextDelta { text } => text,
                    BlockDelta::ThinkingDelta { thinking } => thinking,
                    BlockDelta::Other => return,
                };
                if text.is_empty() {
                    return;
                }
                let Some(turn) = &mut self.turn else {
                    return;
                };
                let Some(message) = &turn.message else {
                    return;
                };
                let key = (message.clone(), index);
                let item_id = match turn.blocks.get(&key) {
                    Some(&item_id) => item_id,
                    None if turn.thinking.remove(&key) => {
                        let kind = ItemKind::Reasoning {
                            text: String::new(),
                        };
                        self.start_block(key, kind, actions)
                    }
                    None => return,
                };
                let turn = self.turn.as_mut().expect("checked above");
                if let Some(item) = turn.open.iter_mut().find(|i| i.id == item_id)
                    && let ItemKind::AssistantMessage { text: so_far }
                    | ItemKind::Reasoning { text: so_far } = &mut item.kind
                {
                    so_far.push_str(&text);
                }
                actions
                    .outputs
                    .push(HarnessOutput::Delta(ThreadDelta::Text { item_id, text }));
            }
            StreamEvent::Other => {}
        }
    }

    fn assistant(
        &mut self,
        message: wire::AssistantMessage,
        is_error: bool,
        actions: &mut Actions,
    ) {
        let turn_id = self.turn(actions).id;
        for block in message.content {
            let turn = self.turn.as_mut().expect("started above");
            let seen = turn.seen.entry(message.id.clone()).or_default();
            let index = *seen;
            *seen += 1;
            let streamed = turn.blocks.get(&(message.id.clone(), index)).copied();
            let kind = match block {
                Block::Text { text } if is_error => ItemKind::Error { message: text },
                Block::Text { text } => ItemKind::AssistantMessage { text },
                Block::Thinking { thinking } if thinking.is_empty() => {
                    if let Some(open) = streamed.and_then(|id| self.take_open(id)) {
                        let item = Item {
                            status: ItemStatus::Completed,
                            ..open
                        };
                        actions.event(ThreadEvent::ItemCompleted(item));
                    }
                    continue;
                }
                Block::Thinking { thinking } => ItemKind::Reasoning { text: thinking },
                Block::ToolUse { id, name, input } => {
                    let call = tool_call(name, input);
                    let kind = ItemKind::ToolCall(call.clone());
                    let item = self.item(turn_id, ItemStatus::InProgress, kind);
                    if delegates(&call) {
                        (self.subagents).delegated(id.clone(), item.id, &call.input);
                    }
                    let turn = self.turn.as_mut().expect("started above");
                    turn.tools.insert(id, item.id);
                    turn.open.push(item.clone());
                    actions.event(ThreadEvent::ItemStarted(item));
                    continue;
                }
                Block::Other => continue,
            };
            let item = match streamed.and_then(|id| self.take_open(id)) {
                Some(open) => Item {
                    status: ItemStatus::Completed,
                    kind,
                    ..open
                },
                None => self.item(turn_id, ItemStatus::Completed, kind),
            };
            actions.event(ThreadEvent::ItemCompleted(item));
        }
    }

    fn user(&mut self, blocks: Vec<UserBlock>, actions: &mut Actions) {
        for block in blocks {
            let UserBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } = block
            else {
                continue;
            };
            let Some(item_id) = self
                .turn
                .as_mut()
                .and_then(|turn| turn.tools.remove(&tool_use_id))
            else {
                continue;
            };
            let Some(mut item) = self.take_open(item_id) else {
                continue;
            };
            item.status = if is_error {
                ItemStatus::Failed
            } else {
                ItemStatus::Completed
            };
            if let ItemKind::ToolCall(call) = &mut item.kind {
                call.output = Some(content.into_text());
            }
            let status = item.status;
            actions.event(ThreadEvent::ItemCompleted(item));
            self.subagents.answered(&tool_use_id, status, actions);
        }
    }

    fn result(&mut self, result: ResultLine, actions: &mut Actions) {
        if result.conversation_missing() {
            actions.outputs.push(HarnessOutput::Lost);
            return;
        }
        if (self
            .clearing
            .take_if(|clearing| *clearing == Clearing::Answered))
        .is_some()
        {
            return;
        }
        if self.may_have_met_goal(&result) {
            self.held = Some(result);
            actions.lookup = self.look_up_verdict();
            if actions.lookup.is_none() {
                self.release(actions);
            }
            return;
        }
        // Some errors end the goal too.
        if self.goal.is_some() && result.is_error {
            actions.lookup = self.look_up_verdict();
        }
        self.finish_turn(result, actions);
    }

    fn finish_turn(&mut self, result: ResultLine, actions: &mut Actions) {
        let cost_usd = self.turn_cost(&result);
        let Some(turn) = self.turn.take() else {
            return;
        };
        self.compacting = None;
        let outcome = if turn.interrupted {
            TurnOutcome::Interrupted
        } else if result.subtype == "success" && !result.is_error {
            TurnOutcome::Completed
        } else {
            TurnOutcome::Failed
        };
        self.completed = (outcome == TurnOutcome::Completed).then_some(turn.id);
        let leftover = if outcome == TurnOutcome::Interrupted {
            ItemStatus::Interrupted
        } else {
            ItemStatus::Failed
        };
        for item in turn.open {
            actions.event(ThreadEvent::ItemCompleted(Item {
                status: leftover,
                ..item
            }));
        }
        self.subagents.turn_ended(leftover, actions);
        for pending in self.approvals.drain(..) {
            actions.event(resolved(pending.id, ApprovalDecision::Deny));
        }
        if let Some(window) = self.context_window(&result) {
            self.context.window_tokens = Some(window);
        }
        if self.context.used_tokens > 0 {
            self.report_context(actions);
        }
        let usage = &result.usage;
        actions.event(ThreadEvent::TurnCompleted {
            turn_id: turn.id,
            outcome,
            usage: Usage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_read_tokens: usage.cache_read_input_tokens,
                cache_write_tokens: usage.cache_creation_input_tokens,
                cost_usd,
            },
            at: Timestamp::now(),
        });
        let (withdrawing, next): (Vec<_>, Vec<_>) = std::mem::take(&mut self.steers)
            .into_iter()
            .partition(|steer| steer.withdrawing.is_some());
        self.steers = withdrawing;
        for steer in next {
            self.steered(steer, actions);
        }
    }

    // Ends the turn, if there is one, with this error: Claude couldn't be started for it.
    pub fn fail(&mut self, message: String) -> Actions {
        let mut actions = Actions::default();
        let Some(turn) = self.turn.take() else {
            return actions;
        };
        let error = self.item(turn.id, ItemStatus::Failed, ItemKind::Error { message });
        actions.event(ThreadEvent::ItemCompleted(error));
        actions.event(ThreadEvent::TurnCompleted {
            turn_id: turn.id,
            outcome: TurnOutcome::Failed,
            usage: Usage::default(),
            at: Timestamp::now(),
        });
        actions
    }

    // This turn's share of the cumulative `total_cost_usd`. A resumed process starts from the
    // earlier total, so the first baseline comes from the cost since the last result.
    fn turn_cost(&mut self, result: &ResultLine) -> Option<f64> {
        let total = result.total_cost_usd.filter(|_| self.priced)?;
        let previous = self.cost_total.unwrap_or_else(|| {
            let since: Option<f64> = result
                .model_usage_since_last_result
                .as_ref()
                .map(|models| models.values().map(|m| m.cost_usd).sum());
            since.map_or(0.0, |since| total - since)
        });
        self.cost_total = Some(total);
        Some((total - previous).max(0.0))
    }

    // The session model's, else the largest; Claude can call others (e.g. Haiku) for itself.
    fn context_window(&self, result: &ResultLine) -> Option<u64> {
        let models = result.model_usage_since_last_result.as_ref()?;
        let own = (self.model.as_ref())
            .and_then(|model| models.get(model))
            .and_then(|usage| usage.context_window);
        own.or_else(|| {
            models
                .values()
                .filter_map(|usage| usage.context_window)
                .max()
        })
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

    fn control_request(
        &mut self,
        request_id: String,
        request: ControlRequest,
        actions: &mut Actions,
    ) {
        let ControlRequest::CanUseTool {
            tool_name,
            display_name,
            input,
            description,
            permission_suggestions,
            decision_reason,
            tool_use_id,
        } = request
        else {
            tracing::debug!(request_id, "refusing unsupported claude control request");
            actions
                .stdin
                .push(wire::control_error(&request_id, "unsupported by Kune"));
            return;
        };
        let item_id = tool_use_id.and_then(|id| {
            let own = self.turn.as_ref().and_then(|turn| turn.tools.get(&id));
            own.copied().or_else(|| self.subagents.item_id(&id))
        });
        // Claude asks for every question call, whatever the mode: the answers come back in
        // the reply, as the call's `answers`.
        let questions = match tool_name.as_str() {
            ASK => wire::questions(&input),
            _ => Vec::new(),
        };
        if tool_name == ASK && questions.is_empty() {
            let response = json!({ "behavior": "deny", "message": "No questions to ask." });
            actions
                .stdin
                .push(wire::control_success(&request_id, response));
            return;
        }
        let summary = tool_title(&tool_name, &input);
        let name = display_name.unwrap_or(tool_name);
        let title = if summary == name {
            name
        } else {
            format!("{name}: {summary}")
        };
        let detail = description.filter(|d| !title.contains(d.as_str()));
        let (title, detail) = match questions.first() {
            Some(first) => (first.question.clone(), None),
            None => (title, detail),
        };
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: self.session_id,
            item_id,
            title,
            detail,
            requested_at: Timestamp::now(),
            questions: questions.clone(),
            secret: None,
            action: None,
            reason: decision_reason.filter(|reason| !reason.trim().is_empty()),
            // Without suggestions there's nothing for `session_permissions` to keep.
            once: questions.is_empty() && permission_suggestions.is_empty(),
            computer_use: false,
        };
        self.approvals.push(PendingApproval {
            id: approval.id,
            request_id,
            item_id,
            input: *input,
            suggestions: permission_suggestions,
            questions,
        });
        actions.event(ThreadEvent::ApprovalRequested(approval));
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
                interrupted: false,
                message: None,
                blocks: HashMap::new(),
                thinking: HashSet::new(),
                seen: HashMap::new(),
                open: Vec::new(),
                tools: HashMap::new(),
            });
        }
        self.turn.as_mut().expect("set above")
    }

    fn start_block(
        &mut self,
        key: (String, usize),
        kind: ItemKind,
        actions: &mut Actions,
    ) -> ItemId {
        let turn_id = self.turn(actions).id;
        let item = self.item(turn_id, ItemStatus::InProgress, kind);
        let turn = self.turn.as_mut().expect("started above");
        let item_id = item.id;
        turn.blocks.insert(key, item_id);
        turn.open.push(item.clone());
        actions.event(ThreadEvent::ItemStarted(item));
        item_id
    }

    fn take_approval(
        &mut self,
        matches: impl Fn(&PendingApproval) -> bool,
    ) -> Option<PendingApproval> {
        let index = self.approvals.iter().position(matches)?;
        Some(self.approvals.remove(index))
    }

    fn take_open(&mut self, item_id: ItemId) -> Option<Item> {
        let open = &mut self.turn.as_mut()?.open;
        let index = open.iter().position(|i| i.id == item_id)?;
        Some(open.remove(index))
    }

    fn item(&self, turn_id: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
        Item::new(self.session_id, Some(turn_id), status, kind)
    }
}

impl Protocol for Parser {
    fn start(&mut self) -> Actions {
        let continues = self.continues.take();
        Actions {
            lookup: continues.map(|conversation| Lookup::new(goal::active(conversation))),
            ..Actions::default()
        }
    }

    fn looked_up(&mut self, found: Option<String>) -> Actions {
        let mut actions = found.map_or_else(Actions::default, |line| Parser::line(self, &line));
        self.release(&mut actions);
        actions
    }

    fn input(&mut self, input: HarnessInput) -> Actions {
        match input {
            HarnessInput::UserMessage {
                id,
                content,
                history,
            } => self.send(id, content, history),
            HarnessInput::Steer { id, content } => self.steer(id, content),
            HarnessInput::ResolveApproval {
                approval_id,
                decision,
                answers,
            } => self.resolve(approval_id, decision, answers),
            HarnessInput::Interrupt => self.interrupt(),
            HarnessInput::Withdraw { message } => self.withdraw(message),
            HarnessInput::StopBackground { call } => self.stop_background(call),
            HarnessInput::ClearGoal => self.clear_goal(),
            HarnessInput::Forget { message } => self.forget(message),
            HarnessInput::SetAccess(access) => self.set_access(access),
            HarnessInput::Stop => Actions::default(),
        }
    }

    fn line(&mut self, line: &str) -> Actions {
        Parser::line(self, line)
    }
}

fn resolved(approval_id: ApprovalId, decision: ApprovalDecision) -> ThreadEvent {
    ThreadEvent::ApprovalResolved {
        approval_id,
        decision,
        at: Timestamp::now(),
    }
}

fn new_goal(condition: &str, reason: Option<String>) -> Goal {
    Goal {
        condition: condition.to_owned(),
        started_at: Timestamp::now(),
        checks: 0,
        reason,
    }
}

fn changed(current: &mut Option<String>, new: Option<String>) -> Option<String> {
    if new.is_none() || *current == new {
        return None;
    }
    current.clone_from(&new);
    new
}

// Claude's suggestions, kept for this session instead of written to settings. Its
// `addRules` when it has them, the narrowest grant; a shell command also comes with
// `setMode` to `acceptEdits`, which would allow every edit. Edits and paths outside the
// project get no rules, only `setMode` or `addDirectories`, so those are used then.
fn session_permissions(suggestions: Vec<Value>) -> Vec<Value> {
    let has_rules = suggestions.iter().any(|s| s["type"] == "addRules");
    suggestions
        .into_iter()
        .filter(|s| !has_rules || s["type"] == "addRules")
        .map(|mut s| {
            s["destination"] = json!("session");
            s
        })
        .collect()
}

pub(super) fn tool_call(name: String, input: Value) -> ToolCall {
    ToolCall {
        title: tool_title(&name, &input),
        tool: tool_kind(&name),
        name,
        input,
        output: None,
    }
}

pub(super) fn tool_kind(name: &str) -> ToolKind {
    match name {
        ASK => ToolKind::Question,
        "Bash" | "PowerShell" => ToolKind::Shell,
        "Read" => ToolKind::Read,
        "Edit" | "MultiEdit" => ToolKind::Edit,
        "Write" => ToolKind::Write,
        "Grep" | "Glob" | "WebSearch" => ToolKind::Search,
        "WebFetch" => ToolKind::Fetch,
        "Task" | "Agent" => ToolKind::Task,
        _ => ToolKind::Other,
    }
}

// A one-line summary of a call: the command, path, pattern or URL it acts on.
pub(super) fn tool_title(name: &str, input: &Value) -> String {
    let field = match name {
        "Bash" | "PowerShell" => "command",
        "Read" | "Edit" | "MultiEdit" | "Write" => "file_path",
        "NotebookEdit" => "notebook_path",
        "Grep" | "Glob" => "pattern",
        "WebFetch" => "url",
        "WebSearch" => "query",
        "Task" | "Agent" => "description",
        ASK => {
            return (input["questions"][0]["question"].as_str())
                .filter(|question| !question.trim().is_empty())
                .map_or_else(|| name.to_owned(), str::to_owned);
        }
        _ => return name.to_owned(),
    };
    input[field]
        .as_str()
        .and_then(first_line)
        .map_or_else(|| name.to_owned(), str::to_owned)
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().next().filter(|line| !line.trim().is_empty())
}

#[cfg(test)]
mod tests;
