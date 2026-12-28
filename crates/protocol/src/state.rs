use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{
    event::{HostEvent, ThreadDelta, ThreadEvent},
    ids::{ItemId, Seq, SessionId, ThreadId, Timestamp, TurnId},
    model::{
        Approval, BackgroundTask, ContextUsage, EndReason, Goal, HarnessInfo, Item, ItemKind,
        ItemStatus, Project, Session, Subagent, Thread, TurnChanges, TurnOutcome, Usage,
    },
};

/// The client should resubscribe from its current `seq`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, thiserror::Error)]
#[error("expected event {expected}, got {got}")]
pub struct Gap {
    pub expected: Seq,
    pub got: Seq,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HostState {
    pub projects: Vec<Project>,
    pub threads: Vec<Thread>,
    /// Added in 0.4; kept current by `HarnessUpdated` since 0.11.
    #[serde(default)]
    pub harnesses: Vec<HarnessInfo>,
}

impl HostState {
    pub fn apply(&mut self, event: &HostEvent) {
        match event {
            HostEvent::ProjectAdded(project) | HostEvent::ProjectUpdated(project) => {
                upsert(&mut self.projects, project.clone(), |p| p.id);
            }
            HostEvent::ProjectRemoved { project_id } => {
                self.projects.retain(|p| p.id != *project_id);
                self.threads.retain(|t| t.project_id != *project_id);
            }
            HostEvent::ThreadCreated(thread) | HostEvent::ThreadUpdated(thread) => {
                upsert(&mut self.threads, thread.clone(), |t| t.id);
            }
            HostEvent::ThreadRemoved { thread_id } => {
                self.threads.retain(|t| t.id != *thread_id);
            }
            HostEvent::HarnessUpdated(harness) => {
                upsert(&mut self.harnesses, harness.clone(), |h| h.id.clone());
            }
            HostEvent::Unknown => {}
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ThreadState {
    pub thread_id: ThreadId,
    pub seq: Seq,
    pub sessions: Vec<Session>,
    pub items: Vec<Item>,
    pub pending_approvals: Vec<Approval>,
    pub active_turn: Option<ActiveTurn>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub interrupted_turns: HashSet<TurnId>,
    // Of the turns that changed files. Added in 0.52.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub changes: HashMap<TurnId, TurnChanges>,
    /// Summed over every completed turn.
    pub usage: Usage,
    // The latest `ContextUpdated`. Added in 0.10.
    #[serde(default)]
    pub context: Option<ContextUsage>,
    // The latest `PromptSuggested`, until the next turn starts. Added in 0.23.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Suggestion>,
    // Kept apart from `items`, which hold only the calls that started them. Added in 0.27.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<SubagentState>,
    // What runs in the background now, the oldest first. Added in 0.42.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<BackgroundTask>,
    // Outlives its session, as it's part of the conversation. Added in 0.43.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Goal>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SubagentState {
    pub subagent: Subagent,
    pub items: Vec<Item>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Suggestion {
    pub turn_id: TurnId,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ActiveTurn {
    pub turn_id: TurnId,
    pub session_id: SessionId,
    pub started_at: Timestamp,
}

impl ThreadState {
    pub fn new(thread_id: ThreadId) -> Self {
        Self {
            thread_id,
            seq: Seq::ZERO,
            sessions: Vec::new(),
            items: Vec::new(),
            pending_approvals: Vec::new(),
            active_turn: None,
            interrupted_turns: HashSet::new(),
            changes: HashMap::new(),
            usage: Usage::default(),
            context: None,
            suggestion: None,
            subagents: Vec::new(),
            background: Vec::new(),
            goal: None,
        }
    }

    pub fn subagent(&self, call: ItemId) -> Option<&SubagentState> {
        (self.subagents.iter()).find(|state| state.subagent.call == call)
    }

    // Every item, the subagents' too.
    pub fn all_items(&self) -> impl Iterator<Item = &Item> {
        let subagents = self.subagents.iter().flat_map(|state| &state.items);
        self.items.iter().chain(subagents)
    }

    // The message of the last turn, if the agent has shown nothing for it yet.
    pub fn unanswered(&self, turn_id: TurnId) -> Option<&Item> {
        let mut message = None;
        let turn = (self.items.iter().rev()).take_while(|item| item.turn_id == Some(turn_id));
        for item in turn {
            match &item.kind {
                ItemKind::UserMessage { .. } if message.is_none() => message = Some(item),
                ItemKind::AssistantMessage { text } | ItemKind::Reasoning { text }
                    if text.trim().is_empty() => {}
                _ => return None,
            }
        }
        message
    }

    /// Ignores duplicates (`seq` at or below the current one) and fails on a skipped `seq`.
    pub fn apply(&mut self, seq: Seq, event: &ThreadEvent) -> Result<(), Gap> {
        if !advance(&mut self.seq, seq)? {
            return Ok(());
        }
        match event {
            ThreadEvent::SessionStarted(session) => {
                // Another model's conversation is another context.
                let last = self.sessions.last();
                if last.is_some_and(|last| !last.is_with(&session.harness, session.model_id())) {
                    self.context = None;
                }
                // The new session says if its conversation still has one.
                if last.is_none_or(|last| last.id != session.id) {
                    self.goal = None;
                }
                upsert(&mut self.sessions, session.clone(), |s| s.id);
            }
            ThreadEvent::SessionEnded {
                session_id,
                reason,
                at,
            } => {
                if let Some(session) = find_mut(&mut self.sessions, |s| s.id == *session_id) {
                    session.ended_at = Some(*at);
                    session.end_reason = Some(reason.clone());
                }
                let subagents = self.subagents.iter_mut();
                let items = subagents.flat_map(|state| &mut state.items);
                for item in self.items.iter_mut().chain(items) {
                    if item.session_id == *session_id && item.status == ItemStatus::InProgress {
                        item.status = ItemStatus::Interrupted;
                    }
                }
                for SubagentState { subagent, .. } in &mut self.subagents {
                    if subagent.session_id == *session_id && subagent.is_running() {
                        subagent.status = ItemStatus::Interrupted;
                        subagent.completed_at = Some(*at);
                    }
                }
                self.pending_approvals
                    .retain(|a| a.session_id != *session_id);
                self.background.retain(|t| t.session_id != *session_id);
                let turn = (self.active_turn).take_if(|turn| turn.session_id == *session_id);
                if matches!(reason, EndReason::Stopped | EndReason::Updated) {
                    self.interrupted_turns.extend(turn.map(|turn| turn.turn_id));
                }
            }
            ThreadEvent::TurnStarted {
                turn_id,
                session_id,
                at,
            } => {
                self.active_turn = Some(ActiveTurn {
                    turn_id: *turn_id,
                    session_id: *session_id,
                    started_at: *at,
                });
                self.suggestion = None;
            }
            ThreadEvent::TurnCompleted {
                turn_id,
                outcome,
                usage,
                ..
            } => {
                if *outcome == TurnOutcome::Interrupted {
                    self.interrupted_turns.insert(*turn_id);
                }
                self.usage += *usage;
                if self
                    .active_turn
                    .is_some_and(|turn| turn.turn_id == *turn_id)
                {
                    self.active_turn = None;
                }
            }
            ThreadEvent::TurnChanged { turn_id, changes } => {
                self.changes.insert(*turn_id, *changes);
            }
            ThreadEvent::TurnWithdrawn { turn_id } => {
                self.items.retain(|item| item.turn_id != Some(*turn_id));
            }
            ThreadEvent::ItemStarted(item) | ThreadEvent::ItemCompleted(item) => {
                upsert(&mut self.items, item.clone(), |i| i.id);
            }
            ThreadEvent::ApprovalRequested(approval) => {
                upsert(&mut self.pending_approvals, approval.clone(), |a| a.id);
            }
            ThreadEvent::ApprovalResolved { approval_id, .. } => {
                self.pending_approvals.retain(|a| a.id != *approval_id);
            }
            // A harness that doesn't know the window yet (a new process) keeps the last one.
            ThreadEvent::ContextUpdated { context, .. } => {
                let previous = self.context.and_then(|c| c.window_tokens);
                self.context = Some(ContextUsage {
                    window_tokens: context.window_tokens.or(previous),
                    ..*context
                });
            }
            // One that comes after the next turn started is too late.
            ThreadEvent::PromptSuggested { turn_id, text } => {
                if self.active_turn.is_none() {
                    self.suggestion = Some(Suggestion {
                        turn_id: *turn_id,
                        text: text.clone(),
                    });
                }
            }
            ThreadEvent::SubagentUpdated(subagent) => {
                let call = subagent.call;
                match find_mut(&mut self.subagents, |s| s.subagent.call == call) {
                    Some(state) => state.subagent = *subagent,
                    None => self.subagents.push(SubagentState {
                        subagent: *subagent,
                        items: Vec::new(),
                    }),
                }
            }
            ThreadEvent::SubagentItem { call, item } => {
                if let Some(state) = find_mut(&mut self.subagents, |s| s.subagent.call == *call) {
                    upsert(&mut state.items, item.clone(), |i| i.id);
                }
            }
            ThreadEvent::BackgroundStarted(task) => {
                upsert(&mut self.background, task.clone(), |t| t.call);
            }
            ThreadEvent::BackgroundFinished { call } => {
                self.background.retain(|t| t.call != *call);
            }
            ThreadEvent::GoalUpdated { goal, .. } => self.goal.clone_from(goal),
            ThreadEvent::Unknown => {}
        }
        Ok(())
    }

    /// Appends streamed output to an in-progress item. Returns whether anything changed; deltas
    /// for unknown or finished items are dropped, since the completed item is authoritative.
    pub fn apply_delta(&mut self, delta: &ThreadDelta) -> bool {
        let (item_id, text) = match delta {
            ThreadDelta::Text { item_id, text } => (item_id, text),
            ThreadDelta::ToolOutput { item_id, chunk } => (item_id, chunk),
            ThreadDelta::Unknown => return false,
        };
        let is_it = |item: &Item| item.id == *item_id;
        let found = find_mut(&mut self.items, is_it).or_else(|| {
            (self.subagents.iter_mut().rev()).find_map(|state| find_mut(&mut state.items, is_it))
        });
        let Some(item) = found else {
            return false;
        };
        if item.status != ItemStatus::InProgress {
            return false;
        }
        let target = match (delta, &mut item.kind) {
            (
                ThreadDelta::Text { .. },
                ItemKind::AssistantMessage { text } | ItemKind::Reasoning { text },
            ) => text,
            (ThreadDelta::ToolOutput { .. }, ItemKind::ToolCall(call)) => {
                call.output.get_or_insert_default()
            }
            _ => return false,
        };
        target.push_str(text);
        true
    }
}

/// Returns `Ok(true)` if `seq` is the next event, `Ok(false)` if it's a duplicate.
fn advance(current: &mut Seq, seq: Seq) -> Result<bool, Gap> {
    let expected = current.next();
    if seq < expected {
        Ok(false)
    } else if seq == expected {
        *current = seq;
        Ok(true)
    } else {
        Err(Gap { expected, got: seq })
    }
}

fn find_mut<T>(items: &mut [T], matches: impl Fn(&T) -> bool) -> Option<&mut T> {
    items.iter_mut().rev().find(|item| matches(item))
}

fn upsert<T, K: PartialEq>(items: &mut Vec<T>, value: T, key: impl Fn(&T) -> K) {
    let id = key(&value);
    match find_mut(items, |item| key(item) == id) {
        Some(existing) => *existing = value,
        None => items.push(value),
    }
}
