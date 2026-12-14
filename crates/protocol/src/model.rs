use std::{borrow::Cow, fmt, ops::AddAssign, path::Path};

use serde::{Deserialize, Serialize};

use crate::ids::{ApprovalId, ItemId, ProjectId, SessionId, ThreadId, Timestamp, TurnId};

/// Not a `PathBuf`: the host may run a different OS than the client.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostPath(pub String);

impl HostPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path as a native one. Only meaningful on the host itself.
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }
}

impl From<&Path> for HostPath {
    fn from(path: &Path) -> Self {
        Self(path.to_string_lossy().into_owned())
    }
}

impl fmt::Display for HostPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for HostPath {
    fn from(path: String) -> Self {
        Self(path)
    }
}

impl From<&str> for HostPath {
    fn from(path: &str) -> Self {
        Self(path.to_owned())
    }
}

pub const DEFAULT_THREAD_TITLE: &str = "New thread";

/// A string, not an enum, so a newer host can offer harnesses an older client doesn't know.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HarnessId(Cow<'static, str>);

impl HarnessId {
    pub const CLAUDE_CODE: Self = Self(Cow::Borrowed("claude_code"));
    pub const CODEX: Self = Self(Cow::Borrowed("codex"));
    pub const RAW_PTY: Self = Self(Cow::Borrowed("raw_pty"));

    pub fn new(id: impl Into<Cow<'static, str>>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HarnessId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HarnessInfo {
    pub id: HarnessId,
    pub name: String,
    pub available: bool,
    pub version: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub root: HostPath,
    pub created_at: Timestamp,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Thread {
    pub id: ThreadId,
    pub project_id: ProjectId,
    pub title: String,
    pub harness: HarnessId,
    pub worktree: Option<Worktree>,
    pub status: ThreadStatus,
    pub archived: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Worktree {
    pub path: HostPath,
    pub branch: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    Idle,
    Running,
    AwaitingApproval,
    Errored,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub thread_id: ThreadId,
    pub harness: HarnessId,
    /// The harness's own session ID, e.g. what Claude Code takes for `--resume`.
    pub harness_session_id: Option<String>,
    pub model: Option<String>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub end_reason: Option<EndReason>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EndReason {
    Completed,
    Stopped,
    Crashed {
        code: Option<i32>,
        message: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    /// `data` is base64.
    Image {
        media_type: String,
        data: String,
    },
    FileRef {
        path: HostPath,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub session_id: SessionId,
    pub turn_id: Option<TurnId>,
    pub status: ItemStatus,
    pub created_at: Timestamp,
    /// Set by the host when the item completes; `None` while in progress, and for items an
    /// ended session cut short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<Timestamp>,
    pub kind: ItemKind,
}

impl Item {
    /// A new item with a fresh ID, created now.
    pub fn new(
        session_id: SessionId,
        turn_id: Option<TurnId>,
        status: ItemStatus,
        kind: ItemKind,
    ) -> Self {
        Self {
            id: ItemId::generate(),
            session_id,
            turn_id,
            status,
            created_at: Timestamp::now(),
            completed_at: None,
            kind,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    InProgress,
    Completed,
    Failed,
    Interrupted,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemKind {
    UserMessage {
        content: Vec<ContentBlock>,
    },
    AssistantMessage {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall(ToolCall),
    Error {
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    /// The harness's tool name, e.g. `Bash`.
    pub name: String,
    /// A one-line summary for the timeline, e.g. `cargo test`.
    pub title: String,
    pub tool: ToolKind,
    pub input: serde_json::Value,
    pub output: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Shell,
    Read,
    Edit,
    Write,
    Search,
    Fetch,
    Task,
    #[serde(other)]
    Other,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Approval {
    pub id: ApprovalId,
    pub session_id: SessionId,
    pub item_id: Option<ItemId>,
    pub title: String,
    pub detail: Option<String>,
    pub requested_at: Timestamp,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Allow,
    AllowForSession,
    Deny,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: Option<f64>,
}

impl AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_read_tokens += other.cache_read_tokens;
        self.cache_write_tokens += other.cache_write_tokens;
        self.cost_usd = match (self.cost_usd, other.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_sums() {
        let mut total = Usage {
            input_tokens: 10,
            output_tokens: 5,
            ..Usage::default()
        };
        total += Usage {
            input_tokens: 1,
            cache_read_tokens: 100,
            cost_usd: Some(0.25),
            ..Usage::default()
        };
        total += Usage {
            cost_usd: Some(0.5),
            ..Usage::default()
        };
        assert_eq!(
            total,
            Usage {
                input_tokens: 11,
                output_tokens: 5,
                cache_read_tokens: 100,
                cache_write_tokens: 0,
                cost_usd: Some(0.75),
            }
        );
    }

    #[test]
    fn harness_ids_compare_by_value() {
        assert_eq!(HarnessId::new("codex".to_owned()), HarnessId::CODEX);
        let parsed: HarnessId = serde_json::from_str("\"claude_code\"").unwrap();
        assert_eq!(parsed, HarnessId::CLAUDE_CODE);
    }
}
