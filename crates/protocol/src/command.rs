use serde::{Deserialize, Serialize};

use crate::{
    ids::{ApprovalId, ProjectId, ThreadId},
    model::{ApprovalDecision, ContentBlock, HarnessId, HarnessInfo, HostPath, Project, Thread},
};

/// A request from a client. The host answers each with a `Response`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    CreateProject {
        root: HostPath,
        name: Option<String>,
    },
    RemoveProject {
        project_id: ProjectId,
    },
    CreateThread {
        project_id: ProjectId,
        harness: HarnessId,
        title: Option<String>,
        /// Run in a new git worktree instead of the project folder. Added in 0.2; older
        /// clients omit it and get `false`.
        #[serde(default)]
        worktree: bool,
    },
    RenameThread {
        thread_id: ThreadId,
        title: String,
    },
    ArchiveThread {
        thread_id: ThreadId,
        archived: bool,
    },
    SendMessage {
        thread_id: ThreadId,
        content: Vec<ContentBlock>,
    },
    Interrupt {
        thread_id: ThreadId,
    },
    StopThread {
        thread_id: ThreadId,
    },
    ResolveApproval {
        thread_id: ThreadId,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
    },
    ListHarnesses,
    /// A command from a newer client. The host answers `ErrorCode::Unsupported`.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Project {
        project: Project,
    },
    Thread {
        thread: Thread,
    },
    Harnesses {
        harnesses: Vec<HarnessInfo>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, thiserror::Error)]
#[error("{message} ({code:?})")]
pub struct ProtocolError {
    pub code: ErrorCode,
    pub message: String,
}

impl ProtocolError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotFound,
    InvalidRequest,
    InvalidState,
    Unsupported,
    VersionMismatch,
    Internal,
    #[serde(other)]
    Unknown,
}
