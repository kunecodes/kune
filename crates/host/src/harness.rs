pub mod claude_code;
pub mod fake;

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use protocol::{
    ApprovalDecision, ApprovalId, ContentBlock, EndReason, HarnessInfo, SessionId, ThreadDelta,
    ThreadEvent, ThreadId,
};
use tokio::sync::mpsc;

pub use claude_code::ClaudeCode;
pub use fake::{FakeHarness, FakeStep};

/// An agent CLI the host can run threads with. Sessions talk over channels rather than async
/// methods, so `dyn Harness` works without `async-trait`.
pub trait Harness: Send + Sync + 'static {
    fn info(&self) -> HarnessInfo;

    /// Starts a session. Called inside the host runtime, so an adapter can spawn its tasks with
    /// `tokio::spawn`.
    fn start(&self, opts: StartOptions) -> Result<HarnessSession, HarnessError>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StartOptions {
    pub session_id: SessionId,
    pub thread_id: ThreadId,
    pub cwd: PathBuf,
    /// The harness's own ID of an earlier session to continue, from `SessionInfo`.
    pub resume: Option<String>,
    pub model: Option<String>,
}

/// A running session. Dropping `input` asks the adapter to shut the session down.
pub struct HarnessSession {
    pub input: mpsc::Sender<HarnessInput>,
    pub output: mpsc::Receiver<HarnessOutput>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum HarnessInput {
    UserMessage(Vec<ContentBlock>),
    ResolveApproval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
    },
    Interrupt,
    Stop,
}

/// What a session reports. The adapter makes the `TurnId`s and `ItemId`s and sends finished
/// protocol events; the thread actor only numbers, stores and broadcasts them. Session
/// lifecycle events are the actor's: it emits `SessionStarted` itself, and turns `Exited` into
/// `SessionEnded`.
#[derive(Clone, PartialEq, Debug)]
pub enum HarnessOutput {
    Event(ThreadEvent),
    Delta(ThreadDelta),
    /// What the harness reports about its session. `None` fields are unchanged; the
    /// `harness_session_id` is what a later session can `resume`.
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
    #[error("{0}")]
    Unsupported(String),
}

/// The built-in harnesses plus `extra`; an extra harness with a built-in's ID replaces it.
pub(crate) fn registry(
    claude_path: Option<&Path>,
    extra: Vec<Arc<dyn Harness>>,
) -> Vec<Arc<dyn Harness>> {
    let mut all: Vec<Arc<dyn Harness>> = vec![Arc::new(ClaudeCode::new(claude_path))];
    for harness in extra {
        let id = harness.info().id;
        all.retain(|h| h.info().id != id);
        all.push(harness);
    }
    all
}
