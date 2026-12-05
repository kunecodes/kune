use kune_proto::{AgentEvent, DoneStatus};
use tokio::sync::mpsc;

use crate::{Harness, HarnessError, Input, RunEvent, Session, StartRequest};

pub struct Mock;

impl Harness for Mock {
    fn id(&self) -> &'static str {
        "mock"
    }

    fn start(&self, _request: StartRequest) -> Result<Session, HarnessError> {
        let (events_tx, events) = mpsc::unbounded_channel();
        let (input, mut input_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let _ = events_tx.send(RunEvent::Session("mock-session".into()));
            while let Some(input) = input_rx.recv().await {
                if let Input::Prompt(prompt) = input {
                    let _ = events_tx.send(RunEvent::Agent(AgentEvent::Text {
                        text: format!("echo: {prompt}"),
                    }));
                    let _ = events_tx.send(RunEvent::Agent(AgentEvent::Done {
                        status: DoneStatus::Completed,
                    }));
                }
            }
        });
        Ok(Session { events, input })
    }
}
