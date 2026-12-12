use serde::{Deserialize, Serialize};

use crate::{
    ids::{ApprovalId, ItemId, ProjectId, SessionId, ThreadId, Timestamp, TurnId},
    model::{
        Approval, ApprovalDecision, EndReason, Item, Project, Session, Thread, TurnOutcome, Usage,
    },
};

/// Changes to the host's projects and threads: what the sidebar shows.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostEvent {
    ProjectAdded(Project),
    ProjectUpdated(Project),
    ProjectRemoved {
        project_id: ProjectId,
    },
    ThreadCreated(Thread),
    ThreadUpdated(Thread),
    ThreadRemoved {
        thread_id: ThreadId,
    },
    #[serde(other)]
    Unknown,
}

/// What happens inside a thread. Persisted by the host with a per-thread `Seq`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadEvent {
    SessionStarted(Session),
    SessionEnded {
        session_id: SessionId,
        reason: EndReason,
        at: Timestamp,
    },
    TurnStarted {
        turn_id: TurnId,
        session_id: SessionId,
        at: Timestamp,
    },
    TurnCompleted {
        turn_id: TurnId,
        outcome: TurnOutcome,
        usage: Usage,
        at: Timestamp,
    },
    ItemStarted(Item),
    ItemCompleted(Item),
    ApprovalRequested(Approval),
    ApprovalResolved {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        at: Timestamp,
    },
    #[serde(other)]
    Unknown,
}

/// Streaming output for an in-progress item. Ephemeral: no `Seq`, never stored. The
/// `ItemCompleted` that follows carries the full content.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadDelta {
    /// Appends to an assistant message or reasoning item.
    Text { item_id: ItemId, text: String },
    /// Appends to a tool call's output.
    ToolOutput { item_id: ItemId, chunk: String },
    #[serde(other)]
    Unknown,
}
