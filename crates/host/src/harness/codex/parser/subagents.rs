use protocol::Subagent;

use super::*;

// A subagent is a Codex thread of its own on the same connection. A parser of its own reads
// it, and what that says becomes the subagent's.
pub(super) struct Child {
    subagent: Subagent,
    parser: Parser,
    label: String,
    // The turn that set it to work: it's in the background once that's over.
    turn: Option<TurnId>,
    // That turn was interrupted, and it with it.
    stopped: bool,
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
        let label = (tools::calls(item).into_iter().flatten().next())
            .map(|call| call.call.title)
            .unwrap_or_default();
        for thread_id in spawned_threads(item) {
            if self.child(thread_id).is_none() {
                self.adopt(thread_id, call, &label, item["prompt"].as_str(), actions);
            }
        }
    }

    fn adopt(
        &mut self,
        thread_id: &str,
        call: ItemId,
        label: &str,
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
            label: label.to_owned(),
            turn: self.turn.as_ref().map(|turn| turn.id),
            stopped: false,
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
        let turn = self.turn.as_ref().map(|turn| turn.id);
        let own_child = (self.children.iter())
            .any(|child| child.parser.thread_id.as_deref() == Some(thread_id));
        let Some(child) = self.child_mut(thread_id) else {
            return;
        };
        let worked = child.subagent.is_running();
        let mut own = Actions::default();
        match method {
            // The user can neither see nor clear a goal of its own.
            "thread/goal/updated" | "thread/goal/cleared" => return,
            "thread/closed" => child
                .parser
                .finish_turn(TurnOutcome::Interrupted, None, &mut own),
            _ => child.parser.notification(method, params, &mut own),
        }
        child.report(own, actions);
        match (worked, child.subagent.is_running()) {
            (false, true) => {
                (child.turn, child.stopped) = (turn, false);
                if own_child && turn.is_none() {
                    actions.event(child.left());
                }
            }
            (true, false)
                if own_child && !child.stopped && (turn.is_none() || turn != child.turn) =>
            {
                let call = child.subagent.call;
                actions.event(ThreadEvent::BackgroundFinished { call });
                let (status, kind) = child.ended();
                self.report_background(status, kind, actions);
            }
            _ => {}
        }
    }

    pub(super) fn children_stopped(&mut self, turn: TurnId) {
        for child in &mut self.children {
            child.stopped |= child.turn == Some(turn);
        }
    }

    pub(super) fn children_left(&self, turn: TurnId, actions: &mut Actions) {
        for child in &self.children {
            if child.turn == Some(turn) && child.subagent.is_running() {
                actions.event(child.left());
            }
        }
    }

    // Gives back the requests that stop the call's subagents.
    pub(super) fn stop_children(
        &mut self,
        call: ItemId,
        actions: &mut Actions,
    ) -> Vec<(&'static str, Value)> {
        let running = (self.children.iter())
            .filter(|child| child.subagent.call == call && child.subagent.is_running());
        let (threads, stops): (Vec<_>, Vec<_>) = running
            .map(|child| (child.parser.thread_id.clone(), child.parser.stops()))
            .unzip();
        let theirs =
            |pending: &Pending| pending.subagent.is_some() && threads.contains(&pending.subagent);
        self.withdraw_approvals(theirs, actions);
        stops.into_iter().flatten().collect()
    }
}

impl Child {
    fn left(&self) -> ThreadEvent {
        ThreadEvent::BackgroundStarted(BackgroundTask {
            call: self.subagent.call,
            session_id: self.subagent.session_id,
            label: self.label.clone(),
            tool: ToolKind::Task,
            started_at: self.subagent.started_at,
        })
    }

    fn ended(&self) -> (ItemStatus, ItemKind) {
        let Subagent {
            status,
            started_at,
            completed_at,
            ..
        } = self.subagent;
        let kind = ItemKind::BackgroundEnded(BackgroundEnded {
            label: self.label.clone(),
            tool: ToolKind::Task,
            exit_code: None,
            duration_ms: completed_at.and_then(|at| (at.0 - started_at.0).try_into().ok()),
        });
        (status, kind)
    }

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
