use kune_proto::AgentEvent;
use tokio::sync::mpsc;

use crate::{Events, Harness, HarnessError, RunEvent, RunRequest};

pub struct Mock;

impl Harness for Mock {
    fn id(&self) -> &'static str {
        "mock"
    }

    fn run(&self, request: RunRequest) -> Result<Events, HarnessError> {
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(RunEvent::Session("mock-session".into()));
        let _ = tx.send(RunEvent::Agent(AgentEvent::Text {
            text: format!("echo: {}", request.prompt),
        }));
        let _ = tx.send(RunEvent::Agent(AgentEvent::Done));
        Ok(rx)
    }
}
