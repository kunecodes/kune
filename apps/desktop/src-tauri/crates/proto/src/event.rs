use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::PermissionMode;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AgentEvent {
    Prompt {
        text: String,
        #[serde(default)]
        attachments: Vec<Attachment>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Attachment {
    pub name: String,
    pub path: String,
    // Set when the agent can be shown it as an image; other files it reads from `path` itself.
    pub mime: Option<String>,
}

impl Attachment {
    pub fn from_path(path: impl Into<String>) -> Self {
        let path = path.into();
        let file = std::path::Path::new(&path);
        let name = file
            .file_name()
            .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
        let extension = file
            .extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase());
        let mime = match extension.as_deref() {
            Some("png") => Some("image/png"),
            Some("jpg" | "jpeg") => Some("image/jpeg"),
            Some("gif") => Some("image/gif"),
            Some("webp") => Some("image/webp"),
            _ => None,
        };
        Self {
            name,
            path,
            mime: mime.map(str::to_owned),
        }
    }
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
