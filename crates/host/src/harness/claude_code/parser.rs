//! Turns Claude Code's stdout into protocol events and Kune's inputs into stdin lines. No I/O,
//! so it is tested against recorded output alone.

use std::collections::HashMap;

use protocol::{
    Approval, ApprovalDecision, ApprovalId, ContentBlock, Item, ItemId, ItemKind, ItemStatus,
    SessionId, ThreadDelta, ThreadEvent, Timestamp, ToolCall, ToolKind, TurnId, TurnOutcome, Usage,
};
use serde_json::{Value, json};

use super::wire::{
    self, Block, BlockDelta, ControlRequest, Line, ResultLine, StreamEvent, UserBlock, UserContent,
};
use crate::harness::HarnessOutput;

const DENIED: &str = "The user denied this.";

/// What one step produced: outputs for the thread, and lines to write to Claude's stdin.
#[derive(Default, Debug)]
pub(super) struct Actions {
    pub outputs: Vec<HarnessOutput>,
    pub stdin: Vec<String>,
}

impl Actions {
    fn event(&mut self, event: ThreadEvent) {
        self.outputs.push(HarnessOutput::Event(event));
    }
}

pub(super) struct Parser {
    session_id: SessionId,
    harness_session_id: Option<String>,
    model: Option<String>,
    turn: Option<Turn>,
    approvals: Vec<PendingApproval>,
    /// The session's `total_cost_usd` at the last `result`.
    cost_total: Option<f64>,
    next_request: u64,
}

struct Turn {
    id: TurnId,
    interrupted: bool,
    /// The API message being streamed.
    message: Option<String>,
    /// Streamed blocks by (message ID, block index), so the final `assistant` line lands on
    /// the item its deltas went to.
    blocks: HashMap<(String, usize), ItemId>,
    /// `assistant` blocks seen per message: the index of the next one.
    seen: HashMap<String, usize>,
    /// Started items not yet completed, with the text streamed so far.
    open: Vec<Item>,
    /// Tool calls by Claude's `tool_use_id`.
    tools: HashMap<String, ItemId>,
}

struct PendingApproval {
    id: ApprovalId,
    request_id: String,
    input: Value,
    suggestions: Vec<Value>,
}

impl Parser {
    /// `harness_session_id` is the ID Claude was started with, already reported.
    pub fn new(session_id: SessionId, harness_session_id: Option<String>) -> Self {
        Self {
            session_id,
            harness_session_id,
            model: None,
            turn: None,
            approvals: Vec::new(),
            cost_total: None,
            next_request: 0,
        }
    }

    pub fn send(&mut self, content: Vec<ContentBlock>) -> Actions {
        let mut actions = Actions::default();
        actions.stdin.push(wire::user_message(&content));
        let turn_id = self.turn(&mut actions).id;
        let item = self.item(
            turn_id,
            ItemStatus::Completed,
            ItemKind::UserMessage { content },
        );
        actions.event(ThreadEvent::ItemCompleted(item));
        actions
    }

    pub fn resolve(&mut self, approval_id: ApprovalId, decision: ApprovalDecision) -> Actions {
        let mut actions = Actions::default();
        let Some(index) = self.approvals.iter().position(|a| a.id == approval_id) else {
            return actions;
        };
        let pending = self.approvals.remove(index);
        let response = match decision {
            ApprovalDecision::Allow => {
                json!({ "behavior": "allow", "updatedInput": pending.input })
            }
            ApprovalDecision::AllowForSession => json!({
                "behavior": "allow",
                "updatedInput": pending.input,
                "updatedPermissions": session_rules(pending.suggestions),
            }),
            ApprovalDecision::Deny | ApprovalDecision::Unknown => {
                json!({ "behavior": "deny", "message": DENIED })
            }
        };
        actions
            .stdin
            .push(wire::control_success(&pending.request_id, response));
        actions.event(ThreadEvent::ApprovalResolved {
            approval_id,
            decision,
            at: Timestamp::now(),
        });
        actions
    }

    /// Asks Claude to stop the running turn; its `result` then ends the turn as interrupted.
    pub fn interrupt(&mut self) -> Actions {
        let mut actions = Actions::default();
        let Some(turn) = &mut self.turn else {
            return actions;
        };
        turn.interrupted = true;
        self.next_request += 1;
        let request_id = format!("kune_{}", self.next_request);
        actions.stdin.push(wire::interrupt(&request_id));
        actions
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
        match parsed {
            Line::System(system) => self.system(system, &mut actions),
            // Subagent traffic; the Task tool call's result carries what matters.
            Line::StreamEvent {
                parent_tool_use_id: Some(_),
                ..
            }
            | Line::Assistant {
                parent_tool_use_id: Some(_),
                ..
            }
            | Line::User {
                parent_tool_use_id: Some(_),
                ..
            } => {}
            Line::StreamEvent { event, .. } => self.stream(event, &mut actions),
            Line::Assistant { message, error, .. } => {
                self.assistant(message, error.is_some(), &mut actions)
            }
            Line::User { message, .. } => self.user(message.content, &mut actions),
            Line::Result(result) => self.result(result, &mut actions),
            Line::ControlRequest {
                request_id,
                request,
            } => self.control_request(request_id, request, &mut actions),
            Line::ControlCancelRequest { request_id } => {
                if let Some(index) = self
                    .approvals
                    .iter()
                    .position(|a| a.request_id == request_id)
                {
                    let pending = self.approvals.remove(index);
                    actions.event(resolved(pending.id, ApprovalDecision::Deny));
                }
            }
            Line::Other => tracing::debug!(line, "skipping claude output"),
        }
        actions
    }

    fn system(&mut self, system: wire::System, actions: &mut Actions) {
        if system.subtype != "init" {
            return;
        }
        let harness_session_id = changed(&mut self.harness_session_id, system.session_id);
        let model = changed(&mut self.model, system.model);
        if harness_session_id.is_some() || model.is_some() {
            actions.outputs.push(HarnessOutput::SessionInfo {
                harness_session_id,
                model,
            });
        }
    }

    fn stream(&mut self, event: StreamEvent, actions: &mut Actions) {
        match event {
            StreamEvent::MessageStart { message } => self.turn(actions).message = Some(message.id),
            StreamEvent::ContentBlockStart {
                index,
                content_block,
            } => {
                let kind = match content_block {
                    Block::Text { .. } => ItemKind::AssistantMessage {
                        text: String::new(),
                    },
                    Block::Thinking { .. } => ItemKind::Reasoning {
                        text: String::new(),
                    },
                    Block::ToolUse { .. } | Block::Other => return,
                };
                let turn_id = self.turn(actions).id;
                let item = self.item(turn_id, ItemStatus::InProgress, kind);
                let turn = self.turn.as_mut().expect("started above");
                let Some(message) = turn.message.clone() else {
                    return;
                };
                turn.blocks.insert((message, index), item.id);
                turn.open.push(item.clone());
                actions.event(ThreadEvent::ItemStarted(item));
            }
            StreamEvent::ContentBlockDelta { index, delta } => {
                let text = match delta {
                    BlockDelta::TextDelta { text } => text,
                    BlockDelta::ThinkingDelta { thinking } => thinking,
                    BlockDelta::Other => return,
                };
                let Some(turn) = &mut self.turn else {
                    return;
                };
                let Some(message) = &turn.message else {
                    return;
                };
                let Some(&item_id) = turn.blocks.get(&(message.clone(), index)) else {
                    return;
                };
                if text.is_empty() {
                    return;
                }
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
                Block::Thinking { thinking } => ItemKind::Reasoning { text: thinking },
                Block::ToolUse { id, name, input } => {
                    let call = ToolCall {
                        title: tool_title(&name, &input),
                        tool: tool_kind(&name),
                        name,
                        input,
                        output: None,
                    };
                    let item = self.item(turn_id, ItemStatus::InProgress, ItemKind::ToolCall(call));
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

    fn user(&mut self, content: UserContent, actions: &mut Actions) {
        let UserContent::Blocks(blocks) = content else {
            return;
        };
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
            actions.event(ThreadEvent::ItemCompleted(item));
        }
    }

    fn result(&mut self, result: ResultLine, actions: &mut Actions) {
        let cost_usd = self.turn_cost(&result);
        let Some(turn) = self.turn.take() else {
            return;
        };
        let outcome = if result.subtype == "success" && !result.is_error {
            TurnOutcome::Completed
        } else if turn.interrupted {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::Failed
        };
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
        for pending in self.approvals.drain(..) {
            actions.event(resolved(pending.id, ApprovalDecision::Deny));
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
    }

    /// This turn's share of the cumulative `total_cost_usd`. A resumed process starts from the
    /// earlier total, so the first baseline comes from the cost since the last result.
    fn turn_cost(&mut self, result: &ResultLine) -> Option<f64> {
        let total = result.total_cost_usd?;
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
            tool_use_id,
        } = request
        else {
            tracing::debug!(request_id, "refusing unsupported claude control request");
            actions
                .stdin
                .push(wire::control_error(&request_id, "unsupported by Kune"));
            return;
        };
        let item_id = tool_use_id.and_then(|id| self.turn.as_ref()?.tools.get(&id).copied());
        let summary = tool_title(&tool_name, &input);
        let name = display_name.unwrap_or(tool_name);
        let title = if summary == name {
            name
        } else {
            format!("{name}: {summary}")
        };
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: self.session_id,
            item_id,
            title,
            detail: description.filter(|d| *d != summary),
            requested_at: Timestamp::now(),
        };
        self.approvals.push(PendingApproval {
            id: approval.id,
            request_id,
            input,
            suggestions: permission_suggestions,
        });
        actions.event(ThreadEvent::ApprovalRequested(approval));
    }

    /// The running turn, started if Claude speaks without one.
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
                seen: HashMap::new(),
                open: Vec::new(),
                tools: HashMap::new(),
            });
        }
        self.turn.as_mut().expect("set above")
    }

    fn take_open(&mut self, item_id: ItemId) -> Option<Item> {
        let open = &mut self.turn.as_mut()?.open;
        let index = open.iter().position(|i| i.id == item_id)?;
        Some(open.remove(index))
    }

    fn item(&self, turn_id: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
        Item {
            id: ItemId::generate(),
            session_id: self.session_id,
            turn_id: Some(turn_id),
            status,
            created_at: Timestamp::now(),
            kind,
        }
    }
}

fn resolved(approval_id: ApprovalId, decision: ApprovalDecision) -> ThreadEvent {
    ThreadEvent::ApprovalResolved {
        approval_id,
        decision,
        at: Timestamp::now(),
    }
}

/// Stores `new` and returns it if it differs from `current`.
fn changed(current: &mut Option<String>, new: Option<String>) -> Option<String> {
    if new.is_none() || *current == new {
        return None;
    }
    current.clone_from(&new);
    new
}

/// Claude's suggested `addRules`, kept for this session instead of written to settings.
fn session_rules(suggestions: Vec<Value>) -> Vec<Value> {
    suggestions
        .into_iter()
        .filter(|s| s["type"] == "addRules")
        .map(|mut s| {
            s["destination"] = json!("session");
            s
        })
        .collect()
}

pub(super) fn tool_kind(name: &str) -> ToolKind {
    match name {
        "Bash" => ToolKind::Shell,
        "Read" => ToolKind::Read,
        "Edit" | "MultiEdit" => ToolKind::Edit,
        "Write" => ToolKind::Write,
        "Grep" | "Glob" => ToolKind::Search,
        "WebFetch" => ToolKind::Fetch,
        "Task" | "Agent" => ToolKind::Task,
        _ => ToolKind::Other,
    }
}

/// A one-line summary of a call: the command, path, pattern or URL it acts on.
pub(super) fn tool_title(name: &str, input: &Value) -> String {
    let field = match name {
        "Bash" => "command",
        "Read" | "Edit" | "MultiEdit" | "Write" => "file_path",
        "NotebookEdit" => "notebook_path",
        "Grep" | "Glob" => "pattern",
        "WebFetch" => "url",
        "WebSearch" => "query",
        "Task" | "Agent" => "description",
        _ => return name.to_owned(),
    };
    input[field]
        .as_str()
        .and_then(|value| value.lines().next())
        .filter(|line| !line.trim().is_empty())
        .map_or_else(|| name.to_owned(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use protocol::{Seq, ThreadId, ThreadState};

    use super::*;

    const PLAIN: &str = include_str!("../../../tests/fixtures/claude_code/plain.jsonl");
    const PLAIN_IN: &str = include_str!("../../../tests/fixtures/claude_code/plain.stdin.jsonl");
    const TOOL: &str = include_str!("../../../tests/fixtures/claude_code/tool_call.jsonl");
    const TOOL_IN: &str = include_str!("../../../tests/fixtures/claude_code/tool_call.stdin.jsonl");
    const APPROVAL: &str = include_str!("../../../tests/fixtures/claude_code/approval.jsonl");
    const APPROVAL_IN: &str =
        include_str!("../../../tests/fixtures/claude_code/approval.stdin.jsonl");
    const INTERRUPT: &str = include_str!("../../../tests/fixtures/claude_code/interrupt.jsonl");
    const INTERRUPT_IN: &str =
        include_str!("../../../tests/fixtures/claude_code/interrupt.stdin.jsonl");
    const INTERRUPT_APPROVAL: &str =
        include_str!("../../../tests/fixtures/claude_code/interrupt_approval.jsonl");
    const INTERRUPT_APPROVAL_IN: &str =
        include_str!("../../../tests/fixtures/claude_code/interrupt_approval.stdin.jsonl");
    const ERROR: &str = include_str!("../../../tests/fixtures/claude_code/error.jsonl");
    const ERROR_IN: &str = include_str!("../../../tests/fixtures/claude_code/error.stdin.jsonl");
    const RESUME: &str = include_str!("../../../tests/fixtures/claude_code/resume.jsonl");
    const RESUME_IN: &str = include_str!("../../../tests/fixtures/claude_code/resume.stdin.jsonl");

    /// A recording replayed through the parser, playing Kune's side from the recorded stdin.
    struct Replay {
        outputs: Vec<HarnessOutput>,
        state: ThreadState,
        /// Every delta landed on an in-progress item.
        deltas_applied: bool,
    }

    impl Replay {
        fn events(&self) -> impl Iterator<Item = &ThreadEvent> {
            self.outputs.iter().filter_map(|o| match o {
                HarnessOutput::Event(event) => Some(event),
                _ => None,
            })
        }

        fn outcomes(&self) -> Vec<TurnOutcome> {
            self.events()
                .filter_map(|e| match e {
                    ThreadEvent::TurnCompleted { outcome, .. } => Some(*outcome),
                    _ => None,
                })
                .collect()
        }

        fn costs(&self) -> Vec<f64> {
            self.events()
                .filter_map(|e| match e {
                    ThreadEvent::TurnCompleted { usage, .. } => usage.cost_usd,
                    _ => None,
                })
                .collect()
        }

        fn kinds(&self) -> Vec<&ItemKind> {
            self.state.items.iter().map(|i| &i.kind).collect()
        }

        fn assistant_texts(&self) -> Vec<&str> {
            self.state
                .items
                .iter()
                .filter_map(|i| match &i.kind {
                    ItemKind::AssistantMessage { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect()
        }

        fn tool_calls(&self) -> Vec<(&Item, &ToolCall)> {
            self.state
                .items
                .iter()
                .filter_map(|i| match &i.kind {
                    ItemKind::ToolCall(call) => Some((i, call)),
                    _ => None,
                })
                .collect()
        }

        fn approvals(&self) -> Vec<(&Approval, ApprovalDecision)> {
            self.events()
                .filter_map(|e| match e {
                    ThreadEvent::ApprovalRequested(approval) => Some(approval),
                    _ => None,
                })
                .map(|approval| {
                    let decision = self
                        .events()
                        .find_map(|e| match e {
                            ThreadEvent::ApprovalResolved {
                                approval_id,
                                decision,
                                ..
                            } if *approval_id == approval.id => Some(*decision),
                            _ => None,
                        })
                        .expect("every approval is resolved");
                    (approval, decision)
                })
                .collect()
        }

        fn session_infos(&self) -> Vec<(Option<&str>, Option<&str>)> {
            self.outputs
                .iter()
                .filter_map(|o| match o {
                    HarnessOutput::SessionInfo {
                        harness_session_id,
                        model,
                    } => Some((harness_session_id.as_deref(), model.as_deref())),
                    _ => None,
                })
                .collect()
        }
    }

    fn json(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    fn decision(response: &Value) -> ApprovalDecision {
        match response["behavior"].as_str() {
            Some("allow") if response.get("updatedPermissions").is_some() => {
                ApprovalDecision::AllowForSession
            }
            Some("allow") => ApprovalDecision::Allow,
            _ => ApprovalDecision::Deny,
        }
    }

    /// Feeds `stdout` through a parser, sending each recorded user message before the `init`
    /// that opens its turn, answering approvals as recorded, and interrupting where the
    /// recording did. Every line Kune writes must match the recorded stdin.
    fn replay(stdout: &str, stdin: &str, resume: Option<&str>) -> Replay {
        let session_id = SessionId::generate();
        let mut parser = Parser::new(session_id, resume.map(str::to_owned));
        let mut recorded: Vec<Option<Value>> = stdin.lines().map(|l| Some(json(l))).collect();
        let mut outputs = Vec::new();
        let mut written = Vec::new();
        let mut take = |kind: &str, request_id: Option<&str>| -> Option<Value> {
            let slot = recorded.iter_mut().find(|slot| {
                slot.as_ref().is_some_and(|v| match kind {
                    "user" => v["type"] == "user",
                    "interrupt" => v["request"]["subtype"] == "interrupt",
                    _ => v["response"]["request_id"].as_str() == request_id,
                })
            })?;
            slot.take()
        };

        for line in stdout.lines() {
            let value = json(line);
            if value["subtype"] == "init" && parser.turn.is_none() {
                let message = take("user", None).expect("a recorded user message");
                let content =
                    serde_json::from_value(message["message"]["content"].clone()).unwrap();
                let sent = parser.send(content);
                outputs.extend(sent.outputs);
                written.push((sent.stdin, message));
            }
            if (value["type"] == "control_cancel_request" || value["type"] == "control_response")
                && let Some(request) = take("interrupt", None)
            {
                written.push((parser.interrupt().stdin, request));
            }
            let actions = parser.line(line);
            assert!(actions.stdin.is_empty(), "unexpected stdin for {line}");
            let requested = actions.outputs.iter().find_map(|o| match o {
                HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval)) => Some(approval.id),
                _ => None,
            });
            outputs.extend(actions.outputs);
            if let Some(approval_id) = requested
                && let Some(response) = take("response", value["request_id"].as_str())
            {
                let resolved =
                    parser.resolve(approval_id, decision(&response["response"]["response"]));
                outputs.extend(resolved.outputs);
                written.push((resolved.stdin, response));
            }
        }

        assert!(
            recorded.iter().all(Option::is_none),
            "unused stdin: {recorded:?}"
        );
        for (lines, expected) in &written {
            assert_eq!(lines.len(), 1);
            assert_eq!(json(&lines[0]), *expected);
        }
        apply(outputs)
    }

    fn apply(outputs: Vec<HarnessOutput>) -> Replay {
        let mut state = ThreadState::new(ThreadId::generate());
        let mut seq = Seq::ZERO;
        let mut deltas_applied = true;
        for output in &outputs {
            match output {
                HarnessOutput::Event(event) => {
                    seq = seq.next();
                    state.apply(seq, event).unwrap();
                }
                HarnessOutput::Delta(delta) => deltas_applied &= state.apply_delta(delta),
                _ => {}
            }
        }
        Replay {
            outputs,
            state,
            deltas_applied,
        }
    }

    /// The outputs as short labels, with each run of deltas folded into one `delta`.
    fn labels(outputs: &[HarnessOutput]) -> Vec<String> {
        fn kind(item: &Item) -> String {
            match &item.kind {
                ItemKind::UserMessage { .. } => "user".into(),
                ItemKind::AssistantMessage { .. } => "assistant".into(),
                ItemKind::Reasoning { .. } => "reasoning".into(),
                ItemKind::ToolCall(call) => format!("tool {}", call.name),
                ItemKind::Error { .. } => "error".into(),
                ItemKind::Unknown => "unknown".into(),
            }
        }
        let mut labels: Vec<String> = Vec::new();
        for output in outputs {
            let label = match output {
                HarnessOutput::Delta(_) if labels.last().is_some_and(|l| l == "delta") => continue,
                HarnessOutput::Delta(_) => "delta".into(),
                HarnessOutput::SessionInfo {
                    harness_session_id,
                    model,
                } => format!(
                    "session_info{}{}",
                    if harness_session_id.is_some() {
                        " id"
                    } else {
                        ""
                    },
                    if model.is_some() { " model" } else { "" }
                ),
                HarnessOutput::Exited(reason) => format!("exited {reason:?}"),
                HarnessOutput::Event(event) => match event {
                    ThreadEvent::TurnStarted { .. } => "turn_started".into(),
                    ThreadEvent::TurnCompleted { outcome, .. } => {
                        format!("turn_completed {outcome:?}")
                    }
                    ThreadEvent::ItemStarted(item) => format!("started {}", kind(item)),
                    ThreadEvent::ItemCompleted(item) if item.status == ItemStatus::Completed => {
                        format!("completed {}", kind(item))
                    }
                    ThreadEvent::ItemCompleted(item) => {
                        format!("completed {} {:?}", kind(item), item.status)
                    }
                    ThreadEvent::ApprovalRequested(_) => "approval_requested".into(),
                    ThreadEvent::ApprovalResolved { decision, .. } => {
                        format!("approval_resolved {decision:?}")
                    }
                    other => format!("{other:?}"),
                },
            };
            labels.push(label);
        }
        labels
    }

    fn assert_events(stdout: &str, stdin: &str, resume: Option<&str>, expected: &[&str]) {
        assert_eq!(labels(&replay(stdout, stdin, resume).outputs), expected);
    }

    const USER_TURN: [&str; 2] = ["turn_started", "completed user"];
    const REPLY: [&str; 3] = ["started assistant", "delta", "completed assistant"];

    #[test]
    fn each_fixture_produces_the_expected_events() {
        let first = "session_info id model";
        let done = "turn_completed Completed";
        assert_events(
            PLAIN,
            PLAIN_IN,
            None,
            &[
                &USER_TURN[..],
                &[first],
                &REPLY,
                &[done],
                &USER_TURN,
                &REPLY,
                &[done],
            ]
            .concat(),
        );
        assert_events(
            TOOL,
            TOOL_IN,
            None,
            &[
                &USER_TURN[..],
                &[first, "started tool Read", "completed tool Read"],
                &REPLY,
                &[done],
                &USER_TURN,
                &["started tool Read", "completed tool Read Failed"],
                &REPLY,
                &[done],
            ]
            .concat(),
        );
        assert_events(
            APPROVAL,
            APPROVAL_IN,
            None,
            &[
                &USER_TURN[..],
                &[first, "started tool Bash", "approval_requested"],
                &["approval_resolved Allow", "completed tool Bash"],
                &REPLY,
                &[done],
                &USER_TURN,
                &[
                    "started tool Bash",
                    "approval_requested",
                    "approval_resolved Deny",
                ],
                &["completed tool Bash Failed"],
                &REPLY,
                &[done],
                &USER_TURN,
                &["started tool Bash", "approval_requested"],
                &["approval_resolved AllowForSession", "completed tool Bash"],
                &["started tool Bash", "completed tool Bash"],
                &REPLY,
                &[done],
            ]
            .concat(),
        );
        assert_events(
            INTERRUPT,
            INTERRUPT_IN,
            None,
            &[
                &USER_TURN[..],
                &[
                    first,
                    "started reasoning",
                    "completed reasoning Interrupted",
                ],
                &["turn_completed Interrupted"],
                &USER_TURN,
                &["started reasoning", "completed reasoning"],
                &REPLY,
                &[done],
            ]
            .concat(),
        );
        assert_events(
            INTERRUPT_APPROVAL,
            INTERRUPT_APPROVAL_IN,
            None,
            &[
                &USER_TURN[..],
                &[first, "started tool Bash", "approval_requested"],
                &["approval_resolved Deny", "completed tool Bash Failed"],
                &["turn_completed Interrupted"],
                &USER_TURN,
                &["started reasoning", "completed reasoning"],
                &REPLY,
                &[done],
            ]
            .concat(),
        );
        assert_events(
            ERROR,
            ERROR_IN,
            None,
            &[
                &USER_TURN[..],
                &[first, "completed error", "turn_completed Failed"],
            ]
            .concat(),
        );
        assert_events(
            RESUME,
            RESUME_IN,
            Some("d9b5850d-dcfa-471e-aca6-32d45f1051ab"),
            &[&USER_TURN[..], &["session_info model"], &REPLY, &[done]].concat(),
        );
    }

    fn assert_settled(replay: &Replay) {
        assert!(replay.deltas_applied, "a delta missed its item");
        assert!(replay.state.active_turn.is_none());
        assert!(replay.state.pending_approvals.is_empty());
        assert!(
            replay
                .state
                .items
                .iter()
                .all(|i| i.status != ItemStatus::InProgress),
            "{:#?}",
            replay.state.items
        );
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn plain_answers_stream_into_one_item_per_block() {
        let replay = replay(PLAIN, PLAIN_IN, None);
        assert_settled(&replay);
        assert_eq!(replay.assistant_texts(), ["hello", "bye"]);
        assert_eq!(replay.outcomes(), [TurnOutcome::Completed; 2]);
        assert!(matches!(replay.kinds()[0], ItemKind::UserMessage { .. }));
        assert_eq!(
            replay.session_infos(),
            [(
                Some("d9b5850d-dcfa-471e-aca6-32d45f1051ab"),
                Some("claude-haiku-5-5")
            )]
        );
        let costs = replay.costs();
        assert!(approx(costs[0], 0.0024051800000000003));
        assert!(approx(costs[0] + costs[1], 0.0046686));
        assert_eq!(replay.state.usage.output_tokens, 8);
    }

    #[test]
    fn tool_calls_complete_with_their_results() {
        let replay = replay(TOOL, TOOL_IN, None);
        assert_settled(&replay);
        let calls = replay.tool_calls();
        assert_eq!(calls.len(), 2);
        let (item, call) = calls[0];
        assert_eq!(item.status, ItemStatus::Completed);
        assert_eq!(call.tool, ToolKind::Read);
        assert_eq!(call.title, "/tmp/repo/README.md");
        assert!(call.output.as_deref().unwrap().contains("# Demo"));
        let (item, call) = calls[1];
        assert_eq!(item.status, ItemStatus::Failed);
        assert!(
            call.output
                .as_deref()
                .unwrap()
                .contains("File does not exist")
        );
        assert_eq!(replay.outcomes(), [TurnOutcome::Completed; 2]);
    }

    #[test]
    fn approvals_answer_with_control_responses() {
        let replay = replay(APPROVAL, APPROVAL_IN, None);
        assert_settled(&replay);
        let approvals = replay.approvals();
        let decisions: Vec<_> = approvals.iter().map(|(_, d)| *d).collect();
        assert_eq!(
            decisions,
            [
                ApprovalDecision::Allow,
                ApprovalDecision::Deny,
                ApprovalDecision::AllowForSession
            ]
        );
        let (approval, _) = approvals[0];
        assert_eq!(approval.title, "Bash: touch approved.txt");
        assert_eq!(
            approval.detail.as_deref(),
            Some("Create empty file approved.txt")
        );

        let calls = replay.tool_calls();
        let statuses: Vec<_> = calls.iter().map(|(i, _)| i.status).collect();
        assert_eq!(
            statuses,
            [
                ItemStatus::Completed,
                ItemStatus::Failed,
                ItemStatus::Completed,
                ItemStatus::Completed
            ]
        );
        assert_eq!(approval.item_id, Some(calls[0].0.id));
        assert_eq!(calls[0].1.tool, ToolKind::Shell);
        assert_eq!(calls[0].1.title, "touch approved.txt");
    }

    #[test]
    fn interrupts_end_the_turn_as_interrupted() {
        let replay = replay(INTERRUPT, INTERRUPT_IN, None);
        assert_settled(&replay);
        assert_eq!(
            replay.outcomes(),
            [TurnOutcome::Interrupted, TurnOutcome::Completed]
        );
        let cut_off = &replay.state.items[1];
        assert!(matches!(cut_off.kind, ItemKind::Reasoning { .. }));
        assert_eq!(cut_off.status, ItemStatus::Interrupted);
        assert_eq!(replay.assistant_texts(), ["ok"]);
    }

    #[test]
    fn interrupting_a_pending_approval_denies_it() {
        let replay = replay(INTERRUPT_APPROVAL, INTERRUPT_APPROVAL_IN, None);
        assert_settled(&replay);
        let approvals = replay.approvals();
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].1, ApprovalDecision::Deny);
        assert_eq!(replay.tool_calls()[0].0.status, ItemStatus::Failed);
        assert_eq!(
            replay.outcomes(),
            [TurnOutcome::Interrupted, TurnOutcome::Completed]
        );
    }

    #[test]
    fn api_errors_become_error_items_and_fail_the_turn() {
        let replay = replay(ERROR, ERROR_IN, None);
        assert_settled(&replay);
        assert!(replay.kinds().iter().any(|k| matches!(
            k,
            ItemKind::Error { message } if message.contains("no-such-model-kune")
        )));
        assert_eq!(replay.outcomes(), [TurnOutcome::Failed]);
        assert_eq!(replay.costs(), [0.0]);
    }

    #[test]
    fn resumed_sessions_count_only_their_own_cost() {
        let id = "d9b5850d-dcfa-471e-aca6-32d45f1051ab";
        let replay = replay(RESUME, RESUME_IN, Some(id));
        assert_settled(&replay);
        assert_eq!(replay.session_infos(), [(None, Some("claude-haiku-5-5"))]);
        assert_eq!(replay.assistant_texts(), ["hello bye"]);
        assert!(approx(replay.costs()[0], 0.0009342900000000001));
    }

    #[test]
    fn unrecognized_lines_are_skipped() {
        let mut parser = Parser::new(SessionId::generate(), None);
        for line in [
            "not json",
            r#"{"type":"something_new","x":1}"#,
            r#"{"type":"system","subtype":"status","status":"requesting"}"#,
            r#"{"type":"stream_event","event":{"type":"brand_new"}}"#,
        ] {
            let actions = parser.line(line);
            assert!(
                actions.outputs.is_empty() && actions.stdin.is_empty(),
                "{line}"
            );
        }
    }

    #[test]
    fn unsupported_control_requests_get_an_error_reply() {
        let mut parser = Parser::new(SessionId::generate(), None);
        let actions = parser.line(
            r#"{"type":"control_request","request_id":"r1","request":{"subtype":"mcp_message"}}"#,
        );
        assert!(actions.outputs.is_empty());
        let reply = json(&actions.stdin[0]);
        assert_eq!(reply["response"]["subtype"], "error");
        assert_eq!(reply["response"]["request_id"], "r1");
    }

    #[test]
    fn tools_map_to_kinds_and_titles() {
        assert_eq!(tool_kind("MultiEdit"), ToolKind::Edit);
        assert_eq!(tool_kind("Glob"), ToolKind::Search);
        assert_eq!(tool_kind("Agent"), ToolKind::Task);
        assert_eq!(tool_kind("WebFetch"), ToolKind::Fetch);
        assert_eq!(tool_kind("TodoWrite"), ToolKind::Other);
        let input = json!({ "command": "cargo test\ncargo clippy" });
        assert_eq!(tool_title("Bash", &input), "cargo test");
        assert_eq!(tool_title("Bash", &json!({})), "Bash");
        assert_eq!(tool_title("TodoWrite", &input), "TodoWrite");
    }
}
