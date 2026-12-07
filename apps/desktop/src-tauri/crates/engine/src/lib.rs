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
use kune_proto::{
    AgentEvent, Attachment, DoneStatus, HarnessInfo, Model, ModelChoice, PermissionMode, Thread, ThreadEvent,
};
use kune_store::{Store, StoreError};
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc};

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
    #[error("a thread title can't be empty")]
    EmptyTitle,
}

pub type Result<T> = std::result::Result<T, EngineError>;

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    harnesses: HashMap<&'static str, Arc<dyn Harness>>,
    // Held while listing, so concurrent asks share one probe.
    models: AsyncMutex<HashMap<&'static str, Vec<Model>>>,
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
    choice: ModelChoice,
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
                models: AsyncMutex::default(),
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

    fn harness(&self, harness: &str) -> Result<(&'static str, &Arc<dyn Harness>)> {
        self.inner
            .harnesses
            .get_key_value(harness)
            .map(|(&id, agent)| (id, agent))
            .ok_or_else(|| EngineError::UnknownHarness(harness.to_owned()))
    }

    // Every registered harness, probed at once, sorted by id.
    pub async fn harnesses(&self) -> Vec<HarnessInfo> {
        let probes: Vec<_> = self
            .inner
            .harnesses
            .values()
            .map(|agent| tokio::spawn(agent.info()))
            .collect();
        let mut infos = Vec::with_capacity(probes.len());
        for probe in probes {
            if let Ok(info) = probe.await {
                infos.push(info);
            }
        }
        infos.sort_by(|a, b| a.id.cmp(&b.id));
        infos
    }

    // Asks the harness once; later calls get the same list.
    pub async fn models(&self, harness: &str) -> Result<Vec<Model>> {
        let (id, agent) = self.harness(harness)?;
        let mut cache = self.inner.models.lock().await;
        if let Some(models) = cache.get(id) {
            return Ok(models.clone());
        }
        let models = agent.models().await?;
        cache.insert(id, models.clone());
        Ok(models)
    }

    pub async fn refresh_models(&self, harness: &str) -> Result<Vec<Model>> {
        let (id, _) = self.harness(harness)?;
        self.inner.models.lock().await.remove(id);
        self.models(harness).await
    }

    // A new version may bring new models, so the cached list is dropped.
    pub async fn update(&self, harness: &str) -> Result<String> {
        let (id, agent) = self.harness(harness)?;
        let output = agent.update().await?;
        self.inner.models.lock().await.remove(id);
        Ok(output)
    }

    pub fn create_thread(
        &self,
        project_path: String,
        harness: String,
        choice: ModelChoice,
        permission_mode: PermissionMode,
    ) -> Result<Thread> {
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
            archived: false,
            choice,
            permission_mode,
        };
        self.inner.store.insert_thread(&thread)?;
        Ok(thread)
    }

    pub fn set_pinned(&self, thread_id: &str, pinned: bool) -> Result<()> {
        Ok(self.inner.store.set_pinned(thread_id, pinned)?)
    }

    pub fn rename(&self, thread_id: &str, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(EngineError::EmptyTitle);
        }
        Ok(self.inner.store.set_title(thread_id, title)?)
    }

    pub fn set_archived(&self, thread_id: &str, archived: bool) -> Result<()> {
        Ok(self.inner.store.set_archived(thread_id, archived)?)
    }

    // Stops its agent first; dropping the session's input ends it.
    pub fn delete_thread(&self, thread_id: &str) -> Result<()> {
        let mut live = self.inner.live.lock().unwrap();
        if let Some(session) = live.remove(thread_id) {
            let _ = session.input.send(Input::Interrupt);
        }
        Ok(self.inner.store.delete_thread(thread_id)?)
    }

    // A live session keeps its model until the next prompt, which restarts it on the new one.
    pub fn set_choice(&self, thread_id: &str, choice: &ModelChoice) -> Result<()> {
        Ok(self.inner.store.set_choice(thread_id, choice)?)
    }

    // Applies to a live session right away, even mid-turn.
    pub fn set_permission_mode(&self, thread_id: &str, mode: PermissionMode) -> Result<()> {
        let live = self.inner.live.lock().unwrap();
        self.inner.store.set_permission_mode(thread_id, mode)?;
        if let Some(session) = live.get(thread_id) {
            let _ = session.input.send(Input::PermissionMode(mode));
        }
        Ok(())
    }

    pub fn send(&self, thread_id: &str, prompt: String, attachments: Vec<Attachment>) -> Result<()> {
        let inner = &self.inner;
        // Read under the lock, so a mode set meanwhile either starts the session or reaches it.
        let mut live = inner.live.lock().unwrap();
        let thread = inner
            .store
            .thread(thread_id)?
            .ok_or_else(|| EngineError::UnknownThread(thread_id.to_owned()))?;

        if live.get(&thread.id).is_some_and(|session| session.busy) {
            return Err(EngineError::Busy);
        }

        inner.publish(
            &thread.id,
            AgentEvent::Prompt {
                text: prompt.clone(),
                attachments: attachments.clone(),
            },
        )?;
        if thread.title.is_none() {
            let title = match attachments.first() {
                Some(attachment) if prompt.trim().is_empty() => attachment.name.clone(),
                _ => title_from(&prompt),
            };
            inner.store.set_title(&thread.id, &title)?;
            inner.publish(&thread.id, AgentEvent::Title { title })?;
        }

        // Not busy, so dropping a session on another model ends it between turns.
        if live
            .get(&thread.id)
            .is_some_and(|session| session.choice != thread.choice)
        {
            live.remove(&thread.id);
        }
        if !live.contains_key(&thread.id) {
            match inner.start(&thread) {
                Ok(session) => live.insert(thread.id.clone(), session),
                Err(err) => return inner.fail(&thread.id, err.to_string()),
            };
        }

        let session = live.get_mut(&thread.id).expect("started above");
        let input = Input::Prompt {
            text: prompt,
            attachments,
        };
        if session.input.send(input).is_err() {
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
            choice: thread.choice.clone(),
            permission_mode: thread.permission_mode,
        })?;
        let generation = self.generations.fetch_add(1, Ordering::Relaxed);
        self.pump(thread.id.clone(), generation, events);
        Ok(Live {
            input,
            busy: false,
            generation,
            turns: 0,
            choice: thread.choice.clone(),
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
                        let result = match &event {
                            AgentEvent::PermissionMode { mode } => inner
                                .store
                                .set_permission_mode(&thread_id, *mode)
                                .map_err(EngineError::from),
                            _ => Ok(()),
                        }
                        .and_then(|()| inner.publish(&thread_id, event));
                        if done && let Some(turns) = inner.idle(&thread_id, generation) {
                            inner.close_when_idle(thread_id.clone(), generation, turns);
                        }
                        result
                    }
                };
                if let Err(err) = result {
                    // A deleted thread's agent may still be winding down; its events have nowhere to go.
                    if matches!(inner.store.thread(&thread_id), Ok(None)) {
                        break;
                    }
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
