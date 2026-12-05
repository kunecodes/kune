mod claude;
mod mock;

use std::path::PathBuf;

use kune_proto::AgentEvent;
use tokio::sync::mpsc;

pub use claude::Claude;
pub use mock::Mock;

pub struct RunRequest {
    pub cwd: PathBuf,
    pub prompt: String,
    pub resume: Option<String>,
}

pub enum RunEvent {
    Session(String),
    Agent(AgentEvent),
}

pub type Events = mpsc::UnboundedReceiver<RunEvent>;

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("{0} isn't installed or isn't on PATH")]
    NotInstalled(&'static str),
    #[error("failed to start {0}: {1}")]
    Spawn(&'static str, std::io::Error),
}

pub trait Harness: Send + Sync {
    fn id(&self) -> &'static str;
    fn run(&self, request: RunRequest) -> Result<Events, HarnessError>;
}
