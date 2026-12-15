pub mod codec;
pub mod command;
pub mod error;
pub mod event;
pub mod ids;
pub mod message;
pub mod model;
pub mod pairing;
pub mod relay;
pub mod state;
pub mod version;

pub use codec::{CodecError, MAX_FRAME, decode, encode};
pub use command::{Command, Reply};
pub use error::{ErrorCode, ProtocolError};
pub use event::{HostEvent, ThreadDelta, ThreadEvent};
pub use ids::{
    ApprovalId, DeviceId, ItemId, ProjectId, PublicKey, RequestId, Seq, SessionId, ThreadId,
    Timestamp, TurnId,
};
pub use message::{ClientMessage, HostMessage, Stream};
pub use model::{
    Access, Approval, ApprovalDecision, Attachment, AttachmentKind, ContentBlock,
    DEFAULT_THREAD_TITLE, Effort, EndReason, FolderListing, HarnessId, HarnessInfo, HostPath, Item,
    ItemKind, ItemStatus, MAX_ATTACHMENT, ModelInfo, Project, ProjectIcon, RunConfig, Session,
    Thread, ThreadStatus, ToolCall, ToolKind, TurnOutcome, Usage, Worktree,
};
pub use pairing::{PAIRING_SECRET_LEN, PairedDevice, PairingCode, PairingCodeError, PairingSecret};
pub use state::{ActiveTurn, Gap, HostState, ThreadState};
pub use version::ProtocolVersion;
