mod mock;

use std::path::PathBuf;

use kune_proto::AgentEvent;
use tokio::sync::mpsc;

pub use mock::Mock;

pub struct RunRequest {
    pub cwd: PathBuf,
    pub prompt: String,
}

pub type Events = mpsc::UnboundedReceiver<AgentEvent>;

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("failed to start {0}: {1}")]
    Spawn(&'static str, std::io::Error),
}

pub trait Harness: Send + Sync {
    fn id(&self) -> &'static str;
    fn run(&self, request: RunRequest) -> Result<Events, HarnessError>;
}
