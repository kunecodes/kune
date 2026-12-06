use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::PermissionMode;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AgentEvent {
    Prompt {
        text: String,
    },
    Title {
        title: String,
    },
    Text {
        text: String,
    },
    TextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        #[ts(type = "unknown")]
        input: Value,
    },
    ToolResult {
        id: String,
        output: String,
        #[serde(rename = "isError")]
        is_error: bool,
    },
    PermissionRequest {
        id: String,
        tool: String,
        #[ts(type = "unknown")]
        input: Value,
    },
    PermissionResolved {
        id: String,
        allowed: bool,
    },
    Questions {
        id: String,
        questions: Vec<UserQuestion>,
    },
    QuestionsAnswered {
        id: String,
        answers: Option<Vec<String>>,
    },
    // The agent changed its own mode, like leaving plan mode once a plan is approved.
    PermissionMode {
        mode: PermissionMode,
    },
    Error {
        message: String,
    },
    Done {
        #[serde(default)]
        status: DoneStatus,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum DoneStatus {
    #[default]
    Completed,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEvent {
    pub thread_id: String,
    pub seq: u64,
    // Unix ms when it was stored; 0 for events stored before timestamps were kept.
    pub at: i64,
    pub event: AgentEvent,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestion {
    pub question: String,
    pub header: String,
    pub options: Vec<UserOption>,
    pub multi_select: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct UserOption {
    pub label: String,
    pub description: String,
}
