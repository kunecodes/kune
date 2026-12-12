//! Stream state, shared by the host and clients so both apply events the same way. The state
//! types double as the snapshots the host sends.

use serde::{Deserialize, Serialize};

use crate::{
    event::{HostEvent, ThreadDelta, ThreadEvent},
    ids::{Seq, SessionId, ThreadId, Timestamp, TurnId},
    model::{Approval, Item, ItemKind, ItemStatus, Project, Session, Thread, Usage},
};

/// An event arrived out of order. The client should resubscribe from its current `seq`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, thiserror::Error)]
#[error("expected event {expected}, got {got}")]
pub struct Gap {
    pub expected: Seq,
    pub got: Seq,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HostState {
    pub seq: Seq,
    pub projects: Vec<Project>,
    pub threads: Vec<Thread>,
}

impl HostState {
    /// Ignores duplicates (`seq` at or below the current one) and fails on a skipped `seq`.
    pub fn apply(&mut self, seq: Seq, event: &HostEvent) -> Result<(), Gap> {
        if !advance(&mut self.seq, seq)? {
            return Ok(());
        }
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
            HostEvent::Unknown => {}
        }
        Ok(())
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
    /// Summed over every completed turn.
    pub usage: Usage,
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
            usage: Usage::default(),
        }
    }

    /// Ignores duplicates (`seq` at or below the current one) and fails on a skipped `seq`.
    pub fn apply(&mut self, seq: Seq, event: &ThreadEvent) -> Result<(), Gap> {
        if !advance(&mut self.seq, seq)? {
            return Ok(());
        }
        match event {
            ThreadEvent::SessionStarted(session) => {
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
                for item in &mut self.items {
                    if item.session_id == *session_id && item.status == ItemStatus::InProgress {
                        item.status = ItemStatus::Interrupted;
                    }
                }
                self.pending_approvals
                    .retain(|a| a.session_id != *session_id);
                if self
                    .active_turn
                    .is_some_and(|turn| turn.session_id == *session_id)
                {
                    self.active_turn = None;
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
            }
            ThreadEvent::TurnCompleted { turn_id, usage, .. } => {
                self.usage += *usage;
                if self
                    .active_turn
                    .is_some_and(|turn| turn.turn_id == *turn_id)
                {
                    self.active_turn = None;
                }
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
        let Some(item) = find_mut(&mut self.items, |i| i.id == *item_id) else {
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
