use protocol::Subagent;

use super::*;

// A subagent is a Codex thread of its own on the same connection. A parser of its own reads
// it, and what that says becomes the subagent's.
pub(super) struct Child {
    subagent: Subagent,
    parser: Parser,
}

impl Parser {
    // Reports the subagents the item started, whose call is open by now.
    pub(super) fn spawned(&mut self, item: &Value, actions: &mut Actions) {
        let call = (self.turn.as_ref())
            .and_then(|turn| turn.items.get(item["id"].as_str()?))
            .copied();
        let Some(call) = call else {
            return;
        };
        for thread_id in spawned_threads(item) {
            if self.child(thread_id).is_none() {
                self.adopt(thread_id, call, item["prompt"].as_str(), actions);
            }
        }
    }

    fn adopt(
        &mut self,
        thread_id: &str,
        call: ItemId,
        prompt: Option<&str>,
        actions: &mut Actions,
    ) {
        let mut parser = Parser::new(self.session_id, self.cwd.clone(), self.config.clone(), None);
        parser.thread_id = Some(thread_id.to_owned());
        let mut own = Actions::default();
        let turn_id = parser.turn(&mut own).id;
        if let Some(text) = prompt.filter(|prompt| !prompt.trim().is_empty()) {
            let content = vec![ContentBlock::Text {
                text: text.to_owned(),
            }];
            let kind = ItemKind::UserMessage { content };
            let item = parser.item(turn_id, ItemStatus::Completed, kind);
            own.event(ThreadEvent::ItemCompleted(item));
        }
        let mut child = Child {
            subagent: Subagent::new(call, self.session_id, turn_id),
            parser,
        };
        child.report(own, actions);
        self.children.push(child);
    }

    // One of its own subagents, or of theirs.
    pub(super) fn child(&self, thread_id: &str) -> Option<&Parser> {
        self.children.iter().find_map(|child| {
            let parser = &child.parser;
            match parser.thread_id.as_deref() == Some(thread_id) {
                true => Some(parser),
                false => parser.child(thread_id),
            }
        })
    }

    fn child_mut(&mut self, thread_id: &str) -> Option<&mut Child> {
        self.children.iter_mut().find_map(|child| {
            match child.parser.thread_id.as_deref() == Some(thread_id) {
                true => Some(child),
                false => child.parser.child_mut(thread_id),
            }
        })
    }

    pub(super) fn child_notification(
        &mut self,
        thread_id: &str,
        method: &str,
        params: &Value,
        actions: &mut Actions,
    ) {
        let Some(child) = self.child_mut(thread_id) else {
            return;
        };
        let mut own = Actions::default();
        match method {
            "thread/closed" => child
                .parser
                .finish_turn(TurnOutcome::Interrupted, None, &mut own),
            _ => child.parser.notification(method, params, &mut own),
        }
        child.report(own, actions);
    }
}

impl Child {
    fn report(&mut self, own: Actions, actions: &mut Actions) {
        let call = self.subagent.call;
        for output in own.outputs {
            let event = match output {
                HarnessOutput::Event(event) => event,
                // Only the thread's own timeline shows generated images.
                HarnessOutput::GeneratedImage { item, .. } => ThreadEvent::ItemCompleted(item),
                delta @ HarnessOutput::Delta(_) => {
                    actions.outputs.push(delta);
                    continue;
                }
                HarnessOutput::SessionInfo { .. }
                | HarnessOutput::Lost
                | HarnessOutput::Exited(_) => continue,
            };
            actions.event(match event {
                ThreadEvent::TurnStarted {
                    turn_id,
                    session_id,
                    ..
                } => {
                    self.subagent = Subagent::new(call, session_id, turn_id);
                    ThreadEvent::SubagentUpdated(self.subagent)
                }
                ThreadEvent::TurnCompleted { outcome, .. } => {
                    self.subagent = self.subagent.finished(match outcome {
                        TurnOutcome::Completed => ItemStatus::Completed,
                        TurnOutcome::Interrupted => ItemStatus::Interrupted,
                        _ => ItemStatus::Failed,
                    });
                    ThreadEvent::SubagentUpdated(self.subagent)
                }
                ThreadEvent::ItemStarted(item) | ThreadEvent::ItemCompleted(item) => {
                    ThreadEvent::SubagentItem { call, item }
                }
                // Its own subagents'.
                event @ (ThreadEvent::SubagentUpdated(_) | ThreadEvent::SubagentItem { .. }) => {
                    event
                }
                _ => continue,
            });
        }
    }
}

fn spawned_threads(item: &Value) -> Vec<&str> {
    match (item["type"].as_str(), item["kind"].as_str()) {
        (Some("subAgentActivity"), Some("started")) => {
            item["agentThreadId"].as_str().into_iter().collect()
        }
        (Some("collabAgentToolCall"), _) if item["tool"] == "spawnAgent" => {
            let receivers = item["receiverThreadIds"].as_array().into_iter().flatten();
            receivers.filter_map(Value::as_str).collect()
        }
        _ => Vec::new(),
    }
}
