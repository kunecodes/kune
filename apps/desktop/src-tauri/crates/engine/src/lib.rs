mod title;

#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use kune_harness::{Events, Harness, HarnessError, Input, RunEvent, Session, StartRequest};
use kune_proto::{AgentEvent, DoneStatus, Thread, ThreadEvent};
use kune_store::{Store, StoreError};
use tokio::sync::{broadcast, mpsc};

use crate::title::title_from;

// How long a session may sit between turns before its agent is shut down.
const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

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
    #[error("the thread is still working")]
    Busy,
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
    live: Mutex<HashMap<String, Live>>,
    // Held from numbering an event to broadcasting it, so events go out in seq order.
    publishing: Mutex<()>,
    generations: AtomicU64,
}

// A thread's running agent. `generation` tells a restarted session's pump from the old one's;
// `turns` tells an idle timer whether a prompt came since it started.
struct Live {
    input: mpsc::UnboundedSender<Input>,
    busy: bool,
    generation: u64,
    turns: u64,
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
                live: Mutex::default(),
                publishing: Mutex::default(),
                generations: AtomicU64::new(0),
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
        let now = now_ms();
        let thread = Thread {
            id: uuid::Uuid::new_v4().to_string(),
            project_path,
            harness,
            title: None,
            created_at: now,
            last_seq: 0,
            last_at: now,
            pinned: false,
        };
        self.inner.store.insert_thread(&thread)?;
        Ok(thread)
    }

    pub fn set_pinned(&self, thread_id: &str, pinned: bool) -> Result<()> {
        Ok(self.inner.store.set_pinned(thread_id, pinned)?)
    }

    pub fn send(&self, thread_id: &str, prompt: String) -> Result<()> {
        let inner = &self.inner;
        let thread = inner
            .store
            .thread(thread_id)?
            .ok_or_else(|| EngineError::UnknownThread(thread_id.to_owned()))?;

        let mut live = inner.live.lock().unwrap();
        if live.get(&thread.id).is_some_and(|session| session.busy) {
            return Err(EngineError::Busy);
        }

        inner.publish(
            &thread.id,
            AgentEvent::Prompt {
                text: prompt.clone(),
            },
        )?;
        if thread.title.is_none() {
            let title = title_from(&prompt);
            inner.store.set_title(&thread.id, &title)?;
            inner.publish(&thread.id, AgentEvent::Title { title })?;
        }

        if !live.contains_key(&thread.id) {
            match inner.start(&thread) {
                Ok(session) => live.insert(thread.id.clone(), session),
                Err(err) => return inner.fail(&thread.id, err.to_string()),
            };
        }

        let session = live.get_mut(&thread.id).expect("started above");
        if session.input.send(Input::Prompt(prompt)).is_err() {
            live.remove(&thread.id);
            return inner.fail(
                &thread.id,
                "The agent stopped. Send again to restart it.".into(),
            );
        }
        session.busy = true;
        session.turns += 1;
        Ok(())
    }

    pub fn interrupt(&self, thread_id: &str) {
        self.deliver(thread_id, Input::Interrupt);
    }

    pub fn answer_permission(&self, thread_id: &str, request_id: String, allow: bool) {
        self.deliver(
            thread_id,
            Input::Permission {
                id: request_id,
                allow,
            },
        );
    }

    pub fn answer_questions(
        &self,
        thread_id: &str,
        request_id: String,
        answers: Option<Vec<String>>,
    ) {
        self.deliver(
            thread_id,
            Input::Answers {
                id: request_id,
                answers,
            },
        );
    }

    // Ends turns a previous run left open, so their threads don't look stuck working.
    pub fn recover(&self) -> Result<usize> {
        let open = self.inner.store.open_turns()?;
        let live = self.inner.live.lock().unwrap();
        let mut closed = 0;
        for thread_id in open.iter().filter(|id| !live.contains_key(*id)) {
            self.inner.publish(
                thread_id,
                AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                },
            )?;
            closed += 1;
        }
        Ok(closed)
    }

    fn deliver(&self, thread_id: &str, input: Input) {
        if let Some(session) = self.inner.live.lock().unwrap().get(thread_id) {
            let _ = session.input.send(input);
        }
    }
}

impl Inner {
    fn start(self: &Arc<Self>, thread: &Thread) -> Result<Live> {
        let harness = self
            .harnesses
            .get(thread.harness.as_str())
            .ok_or_else(|| EngineError::UnknownHarness(thread.harness.clone()))?;
        let Session { events, input } = harness.start(StartRequest {
            cwd: PathBuf::from(&thread.project_path),
            resume: self.store.session_id(&thread.id)?,
        })?;
        let generation = self.generations.fetch_add(1, Ordering::Relaxed);
        self.pump(thread.id.clone(), generation, events);
        Ok(Live {
            input,
            busy: false,
            generation,
            turns: 0,
        })
    }

    fn pump(self: &Arc<Self>, thread_id: String, generation: u64, mut events: Events) {
        let inner = self.clone();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let result = match event {
                    RunEvent::Session(id) => inner
                        .store
                        .set_session_id(&thread_id, &id)
                        .map_err(EngineError::from),
                    RunEvent::Agent(event) => {
                        let done = matches!(event, AgentEvent::Done { .. });
                        let result = inner.publish(&thread_id, event);
                        if done && let Some(turns) = inner.idle(&thread_id, generation) {
                            inner.close_when_idle(thread_id.clone(), generation, turns);
                        }
                        result
                    }
                };
                if let Err(err) = result {
                    eprintln!("engine: {err}");
                }
            }
            inner.forget(&thread_id, generation);
        });
    }

    fn publish(&self, thread_id: &str, event: AgentEvent) -> Result<()> {
        let _publishing = self.publishing.lock().unwrap();
        let event = self.store.append(thread_id, event)?;
        let _ = self.events.send(event);
        Ok(())
    }

    fn fail(&self, thread_id: &str, message: String) -> Result<()> {
        self.publish(thread_id, AgentEvent::Error { message })?;
        self.publish(
            thread_id,
            AgentEvent::Done {
                status: DoneStatus::Failed,
            },
        )
    }

    // Marks the session idle and returns its turn count, if it's still this generation's.
    fn idle(&self, thread_id: &str, generation: u64) -> Option<u64> {
        let mut live = self.live.lock().unwrap();
        let session = live
            .get_mut(thread_id)
            .filter(|session| session.generation == generation)?;
        session.busy = false;
        Some(session.turns)
    }

    // Dropping the session's input ends the agent; the next prompt resumes it in a new one.
    fn close_when_idle(self: &Arc<Self>, thread_id: String, generation: u64, turns: u64) {
        let inner = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(IDLE_TIMEOUT).await;
            let mut live = inner.live.lock().unwrap();
            let still_idle = live.get(&thread_id).is_some_and(|session| {
                session.generation == generation && !session.busy && session.turns == turns
            });
            if still_idle {
                live.remove(&thread_id);
            }
        });
    }

    fn forget(&self, thread_id: &str, generation: u64) {
        let mut live = self.live.lock().unwrap();
        if live
            .get(thread_id)
            .is_some_and(|session| session.generation == generation)
        {
            live.remove(thread_id);
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}
