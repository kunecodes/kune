pub mod codec;
pub mod command;
pub mod event;
pub mod ids;
pub mod message;
pub mod model;
pub mod relay;
pub mod state;

pub use codec::{CodecError, MAX_FRAME, decode, encode};
pub use command::{Command, ErrorCode, ProtocolError, Reply};
pub use event::{HostEvent, ThreadDelta, ThreadEvent};
pub use ids::{
    ApprovalId, DeviceId, ItemId, ProjectId, ProtocolVersion, PublicKey, RequestId, Seq, SessionId,
    ThreadId, Timestamp, TurnId,
};
pub use message::{ClientMessage, HostMessage, Stream};
pub use model::{
    Approval, ApprovalDecision, ContentBlock, EndReason, HarnessId, HarnessInfo, HostPath, Item,
    ItemKind, ItemStatus, Project, Session, Thread, ThreadStatus, ToolCall, ToolKind, TurnOutcome,
    Usage, Worktree,
};
pub use state::{ActiveTurn, Gap, HostState, ThreadState};
