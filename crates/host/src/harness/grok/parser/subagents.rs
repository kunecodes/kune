use protocol::Subagent;

use super::*;

// A subagent is a Grok session of its own on the same connection. A parser of its own reads it,
// and what that says becomes the subagent's.
pub(super) struct Child {
    subagent: Subagent,
    parser: Parser,
}

impl Parser {
    pub(super) fn child_update(
        &mut self,
        session: &str,
        kind: &str,
        params: &Value,
        actions: &mut Actions,
    ) {
        if self.child_mut(session).is_none() {
            // Its prompt comes first, and only that says which call started it.
            let update = &params["update"];
            let task = update["_meta"]["taskCallId"].as_str();
            if let ("user_message_chunk", Some(task)) = (kind, task) {
                self.adopt(session, task, &update["content"], actions);
            }
            return;
        }
        if let Some(child) = self.child_mut(session) {
            let mut own = Actions::default();
            child.parser.own_update(kind, params, &mut own);
            child.report(own, actions);
        }
    }

    // The call is one of its own, or of its subagents'.
    fn adopt(&mut self, session: &str, task: &str, prompt: &Value, actions: &mut Actions) -> bool {
        let Some(call) = self.tasks.get(task).copied() else {
            return (self.children.iter_mut())
                .any(|child| child.parser.adopt(session, task, prompt, actions));
        };
        let mut parser = Parser::new(self.session_id, self.cwd.clone(), self.config.clone(), None);
        parser.grok_id = Some(session.to_owned());
        let mut own = Actions::default();
        let turn = parser.turn(&mut own);
        // Only `subagent_finished` ends it.
        turn.prompted = true;
        let turn_id = turn.id;
        if let Some(text) = prompt["text"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
        {
            let content = vec![ContentBlock::Text {
                text: text.to_owned(),
            }];
            parser.said(ItemId::generate(), content, &mut own);
        }
        let mut child = Child {
            subagent: Subagent::new(call, self.session_id, turn_id),
            parser,
        };
        child.report(own, actions);
        self.children.push(child);
        true
    }

    fn child_mut(&mut self, session: &str) -> Option<&mut Child> {
        self.children.iter_mut().find_map(|child| {
            match child.parser.grok_id.as_deref() == Some(session) {
                true => Some(child),
                false => child.parser.child_mut(session),
            }
        })
    }

    // A call still known, by Grok's ID, and whether a subagent made it.
    pub(super) fn find_call(&self, tool_call: &str) -> Option<(ItemId, Called, bool)> {
        let own = (self.turn.as_ref()).and_then(|turn| turn.calls.get(tool_call));
        match own {
            Some((id, called)) => Some((*id, called.clone(), false)),
            None => (self.children.iter())
                .find_map(|child| child.parser.find_call(tool_call))
                .map(|(id, called, _)| (id, called, true)),
        }
    }

    // The calls of the subagents the turn waits for, which stop with it.
    pub(super) fn foreground_calls(&self) -> HashSet<String> {
        (self.children.iter())
            .filter(|child| {
                !(self.background.iter()).any(|left| left.item.id == child.subagent.call)
            })
            .flat_map(Child::calls)
            .collect()
    }

    // The call's subagents that haven't said they ended, as it did.
    pub(super) fn end_children(&mut self, call: ItemId, status: ItemStatus, actions: &mut Actions) {
        for child in &mut self.children {
            if child.is_running(call) {
                child.finish(status, actions);
            }
        }
    }

    pub(super) fn subagent_finished(&mut self, update: &Value, actions: &mut Actions) {
        let session = update["child_session_id"].as_str().unwrap_or_default();
        let status = match update["status"].as_str() {
            Some("completed") => ItemStatus::Completed,
            Some("cancelled") => ItemStatus::Interrupted,
            _ => ItemStatus::Failed,
        };
        let output = (update["output"].as_str()).or(update["error"].as_str());
        self.end_child(session, status, output, actions);
    }

    // Grok starts a turn when a background subagent is done, and only says it finished after
    // that turn.
    pub(super) fn told_of_subagent(
        &mut self,
        prompt: Option<&str>,
        update: &Value,
        actions: &mut Actions,
    ) {
        let session = prompt
            .and_then(|prompt| prompt.strip_prefix("subagent-completed-"))
            .map(|rest| rest.split('#').next().unwrap_or(rest));
        let Some(session) = session else {
            return;
        };
        let text = update["content"]["text"].as_str().unwrap_or_default();
        let field = |name: &str| text.lines().find_map(|line| line.strip_prefix(name));
        let status = match field("status: ") {
            Some("success") => ItemStatus::Completed,
            Some("aborted") => ItemStatus::Interrupted,
            _ => ItemStatus::Failed,
        };
        let detail = (text.split_once("\ndetail: "))
            .map(|(_, rest)| rest.split("\n</task>").next().unwrap_or(rest));
        self.end_child(session, status, detail, actions);
    }

    fn end_child(
        &mut self,
        session: &str,
        status: ItemStatus,
        output: Option<&str>,
        actions: &mut Actions,
    ) {
        let Some(child) = self.child_mut(session) else {
            return;
        };
        let call = child.subagent.call;
        if child.is_running(call) {
            child.finish(status, actions);
        }
        let left = self.take_background(|background| background.item.id == call);
        if let Some(background) = left {
            let output = output.map(str::to_owned);
            self.report_background(background, status, None, output, actions);
        }
    }
}

impl Child {
    pub(super) fn grok_id(&self) -> Option<&str> {
        self.parser.grok_id.as_deref()
    }

    pub(super) fn is_running(&self, call: ItemId) -> bool {
        self.subagent.call == call && self.subagent.is_running()
    }

    // Every call it and its own subagents made.
    pub(super) fn calls(&self) -> HashSet<String> {
        let own = self.parser.turn.iter().flat_map(|turn| turn.calls.keys());
        let theirs = self.parser.children.iter().flat_map(Child::calls);
        own.cloned().chain(theirs).collect()
    }

    fn finish(&mut self, status: ItemStatus, actions: &mut Actions) {
        let outcome = match status {
            ItemStatus::Completed => TurnOutcome::Completed,
            ItemStatus::Interrupted => TurnOutcome::Interrupted,
            _ => TurnOutcome::Failed,
        };
        let mut own = Actions::default();
        (self.parser).finish_turn(outcome, None, Usage::default(), &mut own);
        self.report(own, actions);
    }

    fn report(&mut self, own: Actions, actions: &mut Actions) {
        let call = self.subagent.call;
        for output in own.outputs {
            let event = match output {
                HarnessOutput::Event(event) => event,
                delta @ HarnessOutput::Delta(_) => {
                    actions.outputs.push(delta);
                    continue;
                }
                _ => continue,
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
