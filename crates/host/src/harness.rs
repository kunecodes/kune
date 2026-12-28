mod claude_code;
mod cli;
mod codex;
mod fake;
mod grok;
mod process;
mod questions;
mod recent;
mod shell_path;
mod suggestion;
mod timing;

use std::{future::Future, io, path::PathBuf, pin::Pin, sync::Arc};

use protocol::{
    Access, ApprovalDecision, ApprovalId, ContentBlock, EndReason, HarnessAccount, HarnessInfo,
    Item, ItemId, RunConfig, SessionId, Skill, ThreadDelta, ThreadEvent, ThreadId, Timestamp,
    UsageLimit,
};
use tokio::sync::mpsc;

pub(crate) use self::process::ENDED_BY_WINDOWS;
pub use self::{
    claude_code::ClaudeCode,
    codex::Codex,
    fake::{FakeHarness, FakeSessions},
    grok::Grok,
};

const INPUT_BUFFER: usize = 16;
const OUTPUT_BUFFER: usize = 256;

/// Sessions talk over channels rather than async methods, so `dyn Harness` works without
/// `async-trait`. Called inside the host runtime, so an adapter can `tokio::spawn` its tasks.
pub trait Harness: Send + Sync + 'static {
    /// Of `status`, only `path` is read; the host keeps the rest.
    fn info(&self) -> HarnessInfo;

    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError>;

    fn generate(&self, options: GenerateOptions) -> Generation;

    // Once when the host starts, for what `info` needs from the CLI itself (Codex's models).
    // `true` when `info` changed.
    fn load(&self) -> HarnessFuture<bool> {
        Box::pin(std::future::ready(false))
    }

    /// Also looks for the CLI again, since it may have been installed or moved since.
    fn check(&self) -> HarnessFuture<HarnessCheck> {
        Box::pin(std::future::ready(HarnessCheck::default()))
    }

    fn latest_version(&self) -> HarnessFuture<Result<Option<String>, HarnessError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    // How much of the account's limits is used, without their forecasts, which are the host's to
    // add. Empty when it has none.
    fn usage(&self) -> HarnessFuture<Result<Vec<UsageLimit>, HarnessError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    // Where the CLI was used, by Kune or not, from what it keeps on disk: the last `limit`
    // folders, in any order.
    fn recent_folders(&self, _limit: usize) -> HarnessFuture<Vec<RecentUse>> {
        Box::pin(std::future::ready(Vec::new()))
    }

    /// Resolves once the sign-in page is up.
    fn sign_in(&self) -> HarnessFuture<Result<SignIn, HarnessError>> {
        unsupported(self.info().name, "sign in")
    }

    fn sign_out(&self) -> HarnessFuture<Result<(), HarnessError>> {
        unsupported(self.info().name, "sign out")
    }

    fn update(&self) -> HarnessFuture<Result<(), HarnessError>> {
        unsupported(self.info().name, "update")
    }

    // Whether this tool of the agent's leaves something waiting in the session (a timer, a
    // watch) that would be lost with it and isn't reported as background work.
    fn leaves_waiting(&self, _tool: &str) -> bool {
        false
    }

    /// Running sessions keep the binary they started with.
    fn set_path(&self, _path: Option<PathBuf>) {}

    // Only for a harness whose info has `skills`.
    fn skills(&self, _root: PathBuf) -> HarnessFuture<Result<Vec<Skill>, HarnessError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
}

fn unsupported<T: Send + 'static>(
    name: String,
    what: &'static str,
) -> HarnessFuture<Result<T, HarnessError>> {
    Box::pin(std::future::ready(Err(HarnessError::Unsupported {
        name,
        what,
    })))
}

pub type HarnessFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub type Generation = HarnessFuture<Result<String, HarnessError>>;

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct HarnessCheck {
    pub account: Option<HarnessAccount>,
    pub error: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RecentUse {
    pub folder: PathBuf,
    pub at: Timestamp,
}

/// Dropping it ends the sign-in.
pub struct SignIn {
    pub url: Option<String>,
    pub code: Option<CodeSubmitter>,
    pub done: HarnessFuture<Result<(), HarnessError>>,
}

pub type CodeSubmitter =
    Arc<dyn Fn(String) -> HarnessFuture<Result<(), HarnessError>> + Send + Sync>;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GenerateOptions {
    pub prompt: String,
    // Fitted to the harness; the access is ignored.
    pub config: RunConfig,
}

// When the harness summarizes a conversation by itself.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum AutoCompact {
    #[default]
    HarnessDefault,
    // Once the context holds this many tokens, or the harness's own point if that's sooner.
    At(u32),
    // Codex can't turn it off and keeps its default.
    Never,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StartOptions {
    pub session_id: SessionId,
    pub thread_id: ThreadId,
    pub cwd: PathBuf,
    // Other folders the agent may read and write without asking, like the attachments.
    pub add_dirs: Vec<PathBuf>,
    pub resume: Option<String>,
    // Go on in a copy of the conversation to `resume`, leaving that one as it is.
    pub fork: bool,
    pub config: RunConfig,
    // Kune's own MCP server, for the agent; valid while the session runs.
    pub mcp: Option<mcp::Endpoint>,
    // Report a guess at the user's next message after each turn (`PromptSuggested`).
    pub suggest: bool,
    pub auto_compact: AutoCompact,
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
    // The message's item takes `id`, which the client may have chosen (see `SendMessage`).
    UserMessage {
        id: ItemId,
        content: Vec<ContentBlock>,
        // What the agent missed of the conversation, to read before the message. Not part of the
        // message's item.
        history: Option<String>,
    },
    // A message for the running turn, which the agent reads after its next tool call; its item
    // goes in that turn. Only sent while a turn runs.
    Steer {
        id: ItemId,
        content: Vec<ContentBlock>,
    },
    ResolveApproval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
    },
    Interrupt,
    // A `Steer` the agent shouldn't read after all, if it hasn't yet.
    Withdraw {
        message: ItemId,
    },
    // Ends a `BackgroundTask` it reported, by its call.
    StopBackground {
        call: ItemId,
    },
    // Gives up the conversation's goal, and stops the turn if one runs.
    ClearGoal,
    // The last turn's message, which the user took back before the agent answered: the agent
    // should forget it. Only sent between turns.
    Forget {
        message: ItemId,
    },
    // Applies to the live session, turn or not; only ever one the harness offers.
    SetAccess(Access),
    Stop,
}

#[derive(Clone, PartialEq, Debug)]
pub enum HarnessOutput {
    /// Never `SessionStarted` or `SessionEnded`: the session's lifecycle is the host's.
    Event(ThreadEvent),
    Delta(ThreadDelta),
    /// The completed call of an image tool the agent has itself. The host keeps the image and
    /// answers the call with its copy, as `show_image` does.
    GeneratedImage {
        item: Item,
        image: GeneratedImage,
    },
    /// `None` fields are unchanged.
    SessionInfo {
        harness_session_id: Option<String>,
        model: Option<String>,
    },
    // The conversation it was to resume or copy is gone. The host drops the session and starts
    // another, so nothing after it matters.
    Lost,
    /// The last output of a session.
    Exited(EndReason),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum GeneratedImage {
    Base64(String),
    File(PathBuf),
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
    #[error("{name} can't {what} from Kune")]
    Unsupported { name: String, what: &'static str },
    /// Shown to the user as it is.
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    InvalidCode(String),
}
