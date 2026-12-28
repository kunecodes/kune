pub mod codec;
pub mod command;
pub mod error;
pub mod event;
pub mod ids;
pub mod message;
pub mod model;
pub mod relay;
pub mod state;
pub mod terminal;
pub mod version;

pub use codec::{CodecError, MAX_FRAME, decode, encode};
pub use command::{Command, Reply};
pub use error::{ErrorCode, ProtocolError};
pub use event::{HostEvent, ThreadDelta, ThreadEvent};
pub use ids::{
    ApprovalId, DeviceId, ItemId, ProjectId, PublicKey, RequestId, Seq, SessionId, TerminalId,
    ThreadId, Timestamp, TurnId,
};
pub use message::{ClientMessage, HostMessage, Stream};
pub use model::{
    Access, ActionDetail, ActionRequest, Approval, ApprovalDecision, Attachment, AttachmentKind,
    BackgroundEnded, BackgroundTask, ChangesScope, Compaction, CompactionTrigger, ContentBlock,
    ContextUsage, DEFAULT_THREAD_TITLE, DirEntry, Effort, EndReason, FileMatch, FileRoot,
    ForkedFrom, GitBranch, GitChange, GitCommit, GitCommitFile, GitHead, GitLines, GitRef,
    GitRefKind, GitRepository, GitStatus, GitTips, GitUpstream, Goal, GoalCheck, GoalVerdict,
    Handoff, HandoffReason, HarnessAccount, HarnessActivity, HarnessId, HarnessInfo, HarnessStatus,
    HarnessUsage, Hidden, HostPath, Item, ItemKind, ItemStatus, LineRange, MAX_ATTACHMENT,
    MAX_FILE_TEXT, ModelInfo, NewSession, Project, ProjectIcon, Question, QuestionOption,
    RecentFolder, RunConfig, Secret, SecretRequest, Session, Skill, SkillScope, Subagent, Thread,
    ThreadStatus, ToolCall, ToolKind, TurnChanges, TurnOutcome, Usage, UsageForecast, UsageLimit,
    Worktree, WorktreeBase, WorktreeOptions, file_mention, same_model, secret_name,
};
pub use state::{ActiveTurn, Gap, HostState, SubagentState, Suggestion, ThreadState};
pub use terminal::{TerminalData, TerminalSize};
pub use version::ProtocolVersion;
