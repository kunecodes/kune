mod claude;
mod process;

use std::path::PathBuf;

use kune_proto::AgentEvent;
use tokio::sync::mpsc;

pub use claude::Claude;

pub trait Harness: Send + Sync {
    fn id(&self) -> &'static str;
    fn start(&self, request: StartRequest) -> Result<Session, HarnessError>;
}

pub struct StartRequest {
    pub cwd: PathBuf,
    pub resume: Option<String>,
}

// Dropping every `input` sender ends the session; `events` closes once the agent is gone.
pub struct Session {
    pub events: Events,
    pub input: mpsc::UnboundedSender<Input>,
}

pub type Events = mpsc::UnboundedReceiver<RunEvent>;

pub enum Input {
    Prompt(String),
    Interrupt,
    Permission {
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

impl From<AgentEvent> for RunEvent {
    fn from(event: AgentEvent) -> Self {
        Self::Agent(event)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("{0} isn't installed or isn't on PATH")]
    NotInstalled(&'static str),
    #[error("failed to start {0}: {1}")]
    Spawn(&'static str, std::io::Error),
}
