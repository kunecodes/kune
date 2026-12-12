//! Stream state, shared by the host and clients so both apply events the same way. The state
//! types double as the snapshots the host sends.

use serde::{Deserialize, Serialize};

use crate::{
    ids::{Seq, SessionId, ThreadId, Timestamp, TurnId},
    model::{Approval, Item, Project, Session, Thread, Usage},
};

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HostState {
    pub seq: Seq,
    pub projects: Vec<Project>,
    pub threads: Vec<Thread>,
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
}
