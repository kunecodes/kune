mod claude;
mod mock;

use std::path::PathBuf;

use kune_proto::AgentEvent;
use tokio::sync::mpsc;

pub use claude::Claude;
pub use mock::Mock;

pub struct StartRequest {
    pub cwd: PathBuf,
    pub resume: Option<String>,
}

pub enum Input {
    Prompt(String),
    Interrupt,
    Answer {
        id: String,
        allow: bool,
    },
    Answers {
        id: String,
        answers: Option<Vec<String>>,
    },
}

pub enum RunEvent {
    Session(String),
    Agent(AgentEvent),
}

pub type Events = mpsc::UnboundedReceiver<RunEvent>;

// Dropping every `input` sender ends the session; `events` closes once the agent is gone.
pub struct Session {
    pub events: Events,
    pub input: mpsc::UnboundedSender<Input>,
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("{0} isn't installed or isn't on PATH")]
    NotInstalled(&'static str),
    #[error("failed to start {0}: {1}")]
    Spawn(&'static str, std::io::Error),
}

pub trait Harness: Send + Sync {
    fn id(&self) -> &'static str;
    fn start(&self, request: StartRequest) -> Result<Session, HarnessError>;
}
