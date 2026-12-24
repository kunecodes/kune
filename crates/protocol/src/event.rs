use serde::{Deserialize, Serialize};

use crate::{
    ids::{ApprovalId, ItemId, ProjectId, SessionId, ThreadId, Timestamp, TurnId},
    model::{
        Approval, ApprovalDecision, BackgroundTask, ContextUsage, EndReason, Goal, HarnessInfo,
        Item, Project, Session, Subagent, Thread, TurnChanges, TurnOutcome, Usage,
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
    // Added in 0.52. Just before the turn ends, and only if files changed; which ones is
    // `Command::GetTurnChanges`.
    TurnChanged {
        turn_id: TurnId,
        changes: TurnChanges,
    },
    // Added in 0.28. The user took its message back before the agent answered (see
    // `Command::Interrupt`): the turn's items go.
    TurnWithdrawn {
        turn_id: TurnId,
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
    // Added in 0.23. The agent's guess at the user's next message, after the turn it follows.
    PromptSuggested {
        turn_id: TurnId,
        text: String,
    },
    // Added in 0.27. A subagent started, finished or started again.
    SubagentUpdated(Subagent),
    // Added in 0.27. An item of the subagent `call` started, whenever it changes.
    SubagentItem {
        call: ItemId,
        item: Item,
    },
    // Added in 0.42. What a call started runs on in the background.
    BackgroundStarted(BackgroundTask),
    // Added in 0.42. It ended, or the agent waits for it again.
    BackgroundFinished {
        call: ItemId,
    },
    // Added in 0.43. The conversation's goal as it is now; without one it's over or was cleared.
    GoalUpdated {
        session_id: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<Goal>,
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

impl ThreadDelta {
    pub fn merge(&mut self, other: ThreadDelta) -> Result<(), ThreadDelta> {
        match (self, &other) {
            (
                ThreadDelta::Text { item_id, text },
                ThreadDelta::Text {
                    item_id: other_id,
                    text: more,
                },
            ) if item_id == other_id => text.push_str(more),
            (
                ThreadDelta::ToolOutput { item_id, chunk },
                ThreadDelta::ToolOutput {
                    item_id: other_id,
                    chunk: more,
                },
            ) if item_id == other_id => chunk.push_str(more),
            _ => return Err(other),
        }
        Ok(())
    }

    pub fn text(&self) -> &str {
        match self {
            ThreadDelta::Text { text, .. } => text,
            ThreadDelta::ToolOutput { chunk, .. } => chunk,
            ThreadDelta::Unknown => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(item: u128, text: &str) -> ThreadDelta {
        ThreadDelta::Text {
            item_id: ItemId::from_uuid(uuid::Uuid::from_u128(item)),
            text: text.into(),
        }
    }

    #[test]
    fn merges_text_of_the_same_item() {
        let mut delta = text(1, "Hel");
        delta.merge(text(1, "lo")).unwrap();
        assert_eq!(delta, text(1, "Hello"));
    }

    #[test]
    fn gives_back_a_delta_for_another_item_or_kind() {
        let mut delta = text(1, "a");
        assert_eq!(delta.merge(text(2, "b")), Err(text(2, "b")));
        let chunk = ThreadDelta::ToolOutput {
            item_id: ItemId::from_uuid(uuid::Uuid::from_u128(1)),
            chunk: "c".into(),
        };
        assert_eq!(delta.merge(chunk.clone()), Err(chunk));
        assert_eq!(delta, text(1, "a"));
    }
}
