mod claude;
mod process;
mod release;

use std::{future::Future, path::PathBuf, pin::Pin};

use kune_proto::{AgentEvent, Attachment, HarnessInfo, Model, ModelChoice, PermissionMode};
use tokio::sync::mpsc;

pub use claude::Claude;

pub type ModelsFuture = Pin<Box<dyn Future<Output = Result<Vec<Model>, HarnessError>> + Send>>;
pub type InfoFuture = Pin<Box<dyn Future<Output = HarnessInfo> + Send>>;
pub type UpdateFuture = Pin<Box<dyn Future<Output = Result<String, HarnessError>> + Send>>;

pub trait Harness: Send + Sync {
    fn id(&self) -> &'static str;
    fn start(&self, request: StartRequest) -> Result<Session, HarnessError>;

    fn models(&self) -> ModelsFuture {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn info(&self) -> InfoFuture {
        let id = self.id();
        Box::pin(async move {
            HarnessInfo {
                id: id.to_owned(),
                path: None,
                version: None,
                latest: None,
                update_available: false,
                updatable: false,
            }
        })
    }

    // Resolves to the CLI's own report of what it did.
    fn update(&self) -> UpdateFuture {
        let id = self.id();
        Box::pin(async move { Err(HarnessError::Update(id, "it can't update itself".into())) })
    }
}

pub struct StartRequest {
    pub cwd: PathBuf,
    pub resume: Option<String>,
    pub choice: ModelChoice,
    pub permission_mode: PermissionMode,
}

// Dropping every `input` sender ends the session; `events` closes once the agent is gone.
pub struct Session {
    pub events: Events,
    pub input: mpsc::UnboundedSender<Input>,
}

pub type Events = mpsc::UnboundedReceiver<RunEvent>;

pub enum Input {
    Prompt {
        text: String,
        attachments: Vec<Attachment>,
    },
    Interrupt,
    PermissionMode(PermissionMode),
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
    #[error("couldn't list {0}'s models: {1}")]
    Models(&'static str, String),
    #[error("couldn't update {0}: {1}")]
    Update(&'static str, String),
}
