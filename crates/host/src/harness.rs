mod claude_code;
mod fake;

use std::{future::Future, io, path::PathBuf, pin::Pin};

use protocol::{
    Access, ApprovalDecision, ApprovalId, ContentBlock, EndReason, HarnessInfo, RunConfig,
    SessionId, ThreadDelta, ThreadEvent, ThreadId,
};
use tokio::sync::mpsc;

pub use self::{claude_code::ClaudeCode, fake::FakeHarness};

const INPUT_BUFFER: usize = 16;
const OUTPUT_BUFFER: usize = 256;

/// Sessions talk over channels rather than async methods, so `dyn Harness` works without
/// `async-trait`.
pub trait Harness: Send + Sync + 'static {
    fn info(&self) -> HarnessInfo;

    /// Called inside the host runtime, so an adapter can `tokio::spawn` its tasks.
    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError>;

    /// A one-off answer with no tools and no session left behind. Called inside the host
    /// runtime.
    fn generate(&self, options: GenerateOptions) -> Generation;
}

pub type Generation = Pin<Box<dyn Future<Output = Result<String, HarnessError>> + Send>>;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GenerateOptions {
    pub prompt: String,
    // Fitted to the harness; the access is ignored.
    pub config: RunConfig,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StartOptions {
    pub session_id: SessionId,
    pub thread_id: ThreadId,
    pub cwd: PathBuf,
    // Other folders the agent may read and write without asking, like the attachments.
    pub add_dirs: Vec<PathBuf>,
    pub resume: Option<String>,
    pub config: RunConfig,
}

pub struct HarnessSession {
    pub input: mpsc::Sender<HarnessInput>,
    pub output: mpsc::Receiver<HarnessOutput>,
}

pub struct SessionIo {
    pub input: mpsc::Receiver<HarnessInput>,
    pub output: mpsc::Sender<HarnessOutput>,
}

impl HarnessSession {
    pub fn pair() -> (Self, SessionIo) {
        let (input_tx, input_rx) = mpsc::channel(INPUT_BUFFER);
        let (output_tx, output_rx) = mpsc::channel(OUTPUT_BUFFER);
        let session = Self {
            input: input_tx,
            output: output_rx,
        };
        let io = SessionIo {
            input: input_rx,
            output: output_tx,
        };
        (session, io)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum HarnessInput {
    UserMessage(Vec<ContentBlock>),
    ResolveApproval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
    },
    Interrupt,
    // Applies to the live session, turn or not; only ever one the harness offers.
    SetAccess(Access),
    Stop,
}

#[derive(Clone, PartialEq, Debug)]
pub enum HarnessOutput {
    /// Never `SessionStarted` or `SessionEnded`: the session's lifecycle is the host's.
    Event(ThreadEvent),
    Delta(ThreadDelta),
    /// `None` fields are unchanged.
    SessionInfo {
        harness_session_id: Option<String>,
        model: Option<String>,
    },
    /// The last output of a session.
    Exited(EndReason),
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("{0} is not installed")]
    NotInstalled(String),
    #[error("failed to start {name}")]
    Spawn {
        name: String,
        #[source]
        source: io::Error,
    },
    #[error("{name} couldn't generate text: {message}")]
    Generate { name: String, message: String },
}
