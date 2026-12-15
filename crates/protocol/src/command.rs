use serde::{Deserialize, Serialize};

use crate::{
    ids::{ApprovalId, ProjectId, ThreadId},
    model::{
        ApprovalDecision, Attachment, ContentBlock, FolderListing, HarnessId, HarnessInfo,
        HostPath, Project, ProjectIcon, RunConfig, Thread,
    },
    pairing::PairedDevice,
};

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
    /// Added in 0.6.
    GetProjectIcon {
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
        /// Added in 0.4.
        #[serde(default)]
        config: RunConfig,
    },
    /// Takes effect from the next message; a running session restarts for it then.
    SetThreadConfig {
        thread_id: ThreadId,
        config: RunConfig,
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
    /// Added in 0.7. Stores the file on the host for a later `SendMessage`; `data` is base64.
    UploadAttachment {
        name: String,
        data: String,
    },
    /// Added in 0.7. Only attachments the host stored.
    GetAttachment {
        path: HostPath,
    },
    /// Added in 0.8. A one-off answer from the harness, outside any thread: short text like a
    /// thread's title. `model: None` is the harness's default.
    GenerateText {
        harness: HarnessId,
        model: Option<String>,
        prompt: String,
    },
    /// Added in 0.11. The folders in `path` (absolute, or starting with `~`), or in the home
    /// folder of the user the host runs as with `None`.
    ListFolders {
        path: Option<HostPath>,
    },
    /// Added in 0.12. Only from this device (not through the relay).
    ListPairedDevices,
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
    ProjectIcon {
        icon: Option<ProjectIcon>,
    },
    Attachment {
        attachment: Attachment,
    },
    AttachmentData {
        media_type: String,
        /// Base64.
        data: String,
    },
    Text {
        text: String,
    },
    Folders {
        listing: FolderListing,
    },
    PairedDevices {
        devices: Vec<PairedDevice>,
    },
    #[serde(other)]
    Unknown,
}
