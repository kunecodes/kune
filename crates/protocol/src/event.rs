use serde::{Deserialize, Serialize};

use crate::{
    ids::{ApprovalId, ItemId, ProjectId, SessionId, ThreadId, Timestamp, TurnId},
    model::{
        Approval, ApprovalDecision, ContextUsage, EndReason, HarnessInfo, Item, Project, Session,
        Thread, TurnOutcome, Usage,
    },
};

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
    /// Added in 0.11.
    HarnessUpdated(HarnessInfo),
    #[serde(other)]
    Unknown,
}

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
    // Added in 0.10.
    ContextUpdated {
        session_id: SessionId,
        context: ContextUsage,
    },
    #[serde(other)]
    Unknown,
}

/// Ephemeral: no `Seq`, never stored. The `ItemCompleted` that follows has the full content.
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
