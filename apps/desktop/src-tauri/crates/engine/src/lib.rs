use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use kune_harness::{Harness, HarnessError, RunEvent, RunRequest};
use kune_proto::{AgentEvent, Thread, ThreadEvent};
use kune_store::{Store, StoreError};
use tokio::sync::broadcast;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Harness(#[from] HarnessError),
    #[error("unknown thread {0}")]
    UnknownThread(String),
    #[error("unknown harness {0}")]
    UnknownHarness(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    harnesses: HashMap<&'static str, Arc<dyn Harness>>,
    events: broadcast::Sender<ThreadEvent>,
}

impl Engine {
    pub fn new(store: Store, harnesses: Vec<Arc<dyn Harness>>) -> Self {
        let harnesses = harnesses
            .into_iter()
            .map(|harness| (harness.id(), harness))
            .collect();
        let (events, _) = broadcast::channel(1024);
        Self {
            inner: Arc::new(Inner {
                store,
                harnesses,
                events,
            }),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ThreadEvent> {
        self.inner.events.subscribe()
    }

    pub fn threads(&self) -> Result<Vec<Thread>> {
        Ok(self.inner.store.threads()?)
    }

    pub fn history(&self, thread_id: &str, after_seq: u64) -> Result<Vec<ThreadEvent>> {
        Ok(self.inner.store.events_after(thread_id, after_seq)?)
    }

    pub fn create_thread(&self, project_path: String, harness: String) -> Result<Thread> {
        if !self.inner.harnesses.contains_key(harness.as_str()) {
            return Err(EngineError::UnknownHarness(harness));
        }
        let thread = Thread {
            id: uuid::Uuid::new_v4().to_string(),
            project_path,
            harness,
            title: None,
            created_at: now_ms(),
        };
        self.inner.store.insert_thread(&thread)?;
        Ok(thread)
    }

    pub fn send(&self, thread_id: &str, prompt: String) -> Result<()> {
        let thread = self
            .inner
            .store
            .thread(thread_id)?
            .ok_or_else(|| EngineError::UnknownThread(thread_id.to_owned()))?;
        let harness = self
            .inner
            .harnesses
            .get(thread.harness.as_str())
            .cloned()
            .ok_or_else(|| EngineError::UnknownHarness(thread.harness.clone()))?;
        let resume = self.inner.store.session_id(&thread.id)?;

        self.inner.publish(
            &thread.id,
            AgentEvent::Prompt {
                text: prompt.clone(),
            },
        )?;
        let request = RunRequest {
            cwd: PathBuf::from(&thread.project_path),
            prompt,
            resume,
        };
        let mut events = match harness.run(request) {
            Ok(events) => events,
            Err(err) => {
                self.inner.publish(
                    &thread.id,
                    AgentEvent::Error {
                        message: err.to_string(),
                    },
                )?;
                self.inner.publish(&thread.id, AgentEvent::Done)?;
                return Ok(());
            }
        };

        let inner = self.inner.clone();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let result = match event {
                    RunEvent::Session(id) => inner
                        .store
                        .set_session_id(&thread.id, &id)
                        .map_err(EngineError::from),
                    RunEvent::Agent(event) => inner.publish(&thread.id, event),
                };
                if let Err(err) = result {
                    eprintln!("engine: {err}");
                    break;
                }
            }
        });
        Ok(())
    }
}

impl Inner {
    fn publish(&self, thread_id: &str, event: AgentEvent) -> Result<()> {
        let event = ThreadEvent {
            thread_id: thread_id.to_owned(),
            seq: self.store.last_seq(thread_id)? + 1,
            event,
        };
        self.store.append(&event)?;
        let _ = self.events.send(event);
        Ok(())
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use kune_harness::Mock;

    use super::*;

    async fn run_to_done(engine: &Engine, thread_id: &str, prompt: &str) {
        let mut rx = engine.subscribe();
        engine.send(thread_id, prompt.into()).unwrap();
        while !matches!(rx.recv().await.unwrap().event, AgentEvent::Done) {}
    }

    #[tokio::test]
    async fn mock_run_is_stored_in_order() {
        let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(Mock)]);
        let thread = engine.create_thread("/tmp".into(), "mock".into()).unwrap();

        run_to_done(&engine, &thread.id, "hi").await;

        let seqs: Vec<u64> = engine
            .history(&thread.id, 0)
            .unwrap()
            .iter()
            .map(|event| event.seq)
            .collect();
        assert_eq!(seqs, [1, 2, 3]);
    }

    #[tokio::test]
    async fn session_is_kept_for_the_next_run() {
        let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(Mock)]);
        let thread = engine.create_thread("/tmp".into(), "mock".into()).unwrap();

        run_to_done(&engine, &thread.id, "hi").await;

        assert_eq!(
            engine
                .inner
                .store
                .session_id(&thread.id)
                .unwrap()
                .as_deref(),
            Some("mock-session")
        );
    }
}
