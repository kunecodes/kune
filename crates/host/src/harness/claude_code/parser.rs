use std::collections::{HashMap, HashSet};

use protocol::{
    Access, Approval, ApprovalDecision, ApprovalId, ContentBlock, Item, ItemId, ItemKind,
    ItemStatus, SessionId, ThreadDelta, ThreadEvent, Timestamp, ToolCall, ToolKind, TurnId,
    TurnOutcome, Usage,
};
use serde_json::{Value, json};

use super::wire::{
    self, Block, BlockDelta, ControlRequest, Line, ResultLine, StreamEvent, UserBlock, UserContent,
};
use crate::harness::HarnessOutput;

const DENIED: &str = "The user denied this.";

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
    // The session's `total_cost_usd` at the last `result`.
    cost_total: Option<f64>,
    next_request: u64,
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
    input: Value,
    suggestions: Vec<Value>,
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
        let Some(pending) = self.take_approval(|a| a.id == approval_id) else {
            return actions;
        };
        let response = match decision {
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
                if let Some(pending) = self.take_approval(|a| a.request_id == request_id) {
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

    // This turn's share of the cumulative `total_cost_usd`. A resumed process starts from the
    // earlier total, so the first baseline comes from the cost since the last result.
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
        let detail = description.filter(|d| !title.contains(d.as_str()));
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: self.session_id,
            item_id,
            title,
            detail,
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

// A one-line summary of a call: the command, path, pattern or URL it acts on.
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
mod tests;
