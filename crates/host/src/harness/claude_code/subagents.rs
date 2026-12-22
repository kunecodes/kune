use std::collections::HashMap;

use protocol::{
    ContentBlock, Item, ItemId, ItemKind, ItemStatus, SessionId, Subagent, ThreadEvent, ToolCall,
    ToolKind, TurnId,
};
use serde_json::Value;

use super::{
    parser::tool_call,
    wire::{AssistantMessage, Block, UserBlock},
};
use crate::harness::process::Actions;

// By the tool use that started them. Kept for the whole session: one in the background works
// on after its turn.
pub(super) struct Subagents {
    session_id: SessionId,
    calls: HashMap<String, Delegated>,
}

struct Delegated {
    call: ItemId,
    prompt: Option<String>,
    // Once it has started.
    subagent: Option<Subagent>,
    background: bool,
    // Its calls still running, by tool use ID.
    open: Vec<(String, Item)>,
}

impl Subagents {
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            calls: HashMap::new(),
        }
    }

    pub fn delegated(&mut self, tool_use_id: String, call: ItemId, input: &Value) {
        let delegated = Delegated {
            call,
            prompt: input["prompt"].as_str().map(str::to_owned),
            subagent: None,
            background: false,
            open: Vec::new(),
        };
        self.calls.insert(tool_use_id, delegated);
    }

    pub fn started(&mut self, tool_use_id: &str, background: bool, actions: &mut Actions) {
        let Some(delegated) = self.calls.get_mut(tool_use_id) else {
            return;
        };
        delegated.background = background;
        if !delegated.is_running() {
            delegated.start(self.session_id, actions);
        }
    }

    pub fn finished(&mut self, tool_use_id: &str, status: ItemStatus, actions: &mut Actions) {
        if let Some(delegated) = self.calls.get_mut(tool_use_id) {
            delegated.finish(status, actions);
        }
    }

    // The call got its result: at once for one in the background, which works on.
    pub fn answered(&mut self, tool_use_id: &str, status: ItemStatus, actions: &mut Actions) {
        if let Some(delegated) = self.calls.get_mut(tool_use_id)
            && !delegated.background
        {
            delegated.finish(status, actions);
        }
    }

    pub fn turn_ended(&mut self, leftover: ItemStatus, actions: &mut Actions) {
        for delegated in self.calls.values_mut().filter(|d| !d.background) {
            delegated.finish(leftover, actions);
        }
    }

    pub fn assistant(
        &mut self,
        parent: &str,
        message: AssistantMessage,
        is_error: bool,
        actions: &mut Actions,
    ) {
        let mut nested = Vec::new();
        let Some(delegated) = self.calls.get_mut(parent) else {
            return;
        };
        for block in message.content {
            let kind = match block {
                Block::Text { text } if is_error => ItemKind::Error { message: text },
                Block::Text { text } => ItemKind::AssistantMessage { text },
                Block::Thinking { thinking } if !thinking.is_empty() => {
                    ItemKind::Reasoning { text: thinking }
                }
                Block::ToolUse { id, name, input } => {
                    let call = tool_call(name, input);
                    let kind = ItemKind::ToolCall(call.clone());
                    let item =
                        delegated.item(self.session_id, ItemStatus::InProgress, kind, actions);
                    if delegates(&call) {
                        nested.push((id.clone(), item.id, call.input));
                    }
                    delegated.open.push((id, item));
                    continue;
                }
                Block::Thinking { .. } | Block::Other => continue,
            };
            delegated.item(self.session_id, ItemStatus::Completed, kind, actions);
        }
        for (id, call, input) in nested {
            self.delegated(id, call, &input);
        }
    }

    pub fn user(&mut self, parent: &str, blocks: Vec<UserBlock>, actions: &mut Actions) {
        for block in blocks {
            let UserBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } = block
            else {
                continue;
            };
            let status = if is_error {
                ItemStatus::Failed
            } else {
                ItemStatus::Completed
            };
            if let Some(delegated) = self.calls.get_mut(parent)
                && let Some(index) = delegated.open.iter().position(|(id, _)| *id == tool_use_id)
            {
                let (_, mut item) = delegated.open.remove(index);
                item.status = status;
                if let ItemKind::ToolCall(call) = &mut item.kind {
                    call.output = Some(content.into_text());
                }
                delegated.emit(item, actions);
            }
            self.answered(&tool_use_id, status, actions);
        }
    }

    pub fn item_id(&self, tool_use_id: &str) -> Option<ItemId> {
        (self.calls.values())
            .flat_map(|delegated| &delegated.open)
            .find(|(id, _)| id == tool_use_id)
            .map(|(_, item)| item.id)
    }
}

impl Delegated {
    fn is_running(&self) -> bool {
        self.subagent.is_some_and(|subagent| subagent.is_running())
    }

    fn start(&mut self, session_id: SessionId, actions: &mut Actions) -> Subagent {
        let subagent = Subagent::new(self.call, session_id, TurnId::generate());
        self.subagent = Some(subagent);
        actions.event(ThreadEvent::SubagentUpdated(subagent));
        if let Some(text) = self.prompt.take() {
            let content = vec![ContentBlock::Text { text }];
            let kind = ItemKind::UserMessage { content };
            self.item(session_id, ItemStatus::Completed, kind, actions);
        }
        subagent
    }

    fn finish(&mut self, status: ItemStatus, actions: &mut Actions) {
        let Some(subagent) = self.subagent.filter(Subagent::is_running) else {
            return;
        };
        let leftover = match status {
            ItemStatus::Completed => ItemStatus::Interrupted,
            status => status,
        };
        for (_, item) in std::mem::take(&mut self.open) {
            self.emit(
                Item {
                    status: leftover,
                    ..item
                },
                actions,
            );
        }
        let subagent = subagent.finished(status);
        self.subagent = Some(subagent);
        actions.event(ThreadEvent::SubagentUpdated(subagent));
    }

    fn item(
        &mut self,
        session_id: SessionId,
        status: ItemStatus,
        kind: ItemKind,
        actions: &mut Actions,
    ) -> Item {
        let subagent = match self.subagent {
            Some(subagent) => subagent,
            None => self.start(session_id, actions),
        };
        let item = Item::new(session_id, Some(subagent.turn_id), status, kind);
        self.emit(item.clone(), actions);
        item
    }

    fn emit(&self, item: Item, actions: &mut Actions) {
        let call = self.call;
        actions.event(ThreadEvent::SubagentItem { call, item });
    }
}

// How a task ended, from its `task_notification`.
pub(super) fn task_status(status: &str) -> ItemStatus {
    match status {
        "completed" => ItemStatus::Completed,
        "stopped" | "killed" | "cancelled" => ItemStatus::Interrupted,
        _ => ItemStatus::Failed,
    }
}

pub(super) fn delegates(call: &ToolCall) -> bool {
    call.tool == ToolKind::Task
}
