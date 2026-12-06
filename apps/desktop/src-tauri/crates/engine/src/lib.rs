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
    publishing: Mutex<()>,
    generations: AtomicU64,
    idle_timeout: Duration,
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
        Self::with_idle_timeout(store, harnesses, IDLE_TIMEOUT)
    }

    pub fn with_idle_timeout(
        store: Store,
        harnesses: Vec<Arc<dyn Harness>>,
        idle_timeout: Duration,
    ) -> Self {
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
                idle_timeout,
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
            last_seq: 0,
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

        let mut live = self.inner.live.lock().unwrap();
        if live.get(&thread.id).is_some_and(|session| session.busy) {
            return Err(EngineError::Busy);
        }

        self.inner.publish(
            &thread.id,
            AgentEvent::Prompt {
                text: prompt.clone(),
            },
        )?;

        if thread.title.is_none() {
            let title = title_from(&prompt);
            self.inner.store.set_title(&thread.id, &title)?;
            self.inner
                .publish(&thread.id, AgentEvent::Title { title })?;
        }

        if !live.contains_key(&thread.id) {
            match self.start(&thread) {
                Ok(session) => {
                    live.insert(thread.id.clone(), session);
                }
                Err(err) => return self.inner.fail(&thread.id, err.to_string()),
            }
        }

        let sent = live
            .get(&thread.id)
            .is_some_and(|session| session.input.send(Input::Prompt(prompt)).is_ok());
        if !sent {
            live.remove(&thread.id);
            return self.inner.fail(
                &thread.id,
                "The agent stopped. Send again to restart it.".into(),
            );
        }
        if let Some(session) = live.get_mut(&thread.id) {
            session.busy = true;
            session.turns += 1;
        }
        Ok(())
    }

    pub fn interrupt(&self, thread_id: &str) {
        let live = self.inner.live.lock().unwrap();
        if let Some(session) = live.get(thread_id).filter(|session| session.busy) {
            let _ = session.input.send(Input::Interrupt);
        }
    }

    pub fn answer(&self, thread_id: &str, request_id: String, allow: bool) {
        let live = self.inner.live.lock().unwrap();
        if let Some(session) = live.get(thread_id) {
            let _ = session.input.send(Input::Answer {
                id: request_id,
                allow,
            });
        }
    }

    pub fn answer_questions(
        &self,
        thread_id: &str,
        request_id: String,
        answers: Option<Vec<String>>,
    ) {
        let live = self.inner.live.lock().unwrap();
        if let Some(session) = live.get(thread_id) {
            let _ = session.input.send(Input::Answers {
                id: request_id,
                answers,
            });
        }
    }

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

    fn start(&self, thread: &Thread) -> Result<Live> {
        let harness = self
            .inner
            .harnesses
            .get(thread.harness.as_str())
            .cloned()
            .ok_or_else(|| EngineError::UnknownHarness(thread.harness.clone()))?;
        let resume = self.inner.store.session_id(&thread.id)?;
        let Session { events, input } = harness.start(StartRequest {
            cwd: PathBuf::from(&thread.project_path),
            resume,
        })?;
        let generation = self.inner.generations.fetch_add(1, Ordering::Relaxed);
        self.pump(thread.id.clone(), generation, events);
        Ok(Live {
            input,
            busy: false,
            generation,
            turns: 0,
        })
    }

    fn pump(&self, thread_id: String, generation: u64, mut events: Events) {
        let inner = self.inner.clone();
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
}

impl Inner {
    fn publish(&self, thread_id: &str, event: AgentEvent) -> Result<()> {
        let _publishing = self.publishing.lock().unwrap();
        let event = ThreadEvent {
            thread_id: thread_id.to_owned(),
            seq: self.store.last_seq(thread_id)? + 1,
            event,
        };
        self.store.append(&event)?;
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
            tokio::time::sleep(inner.idle_timeout).await;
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

const TITLE_MAX: usize = 60;
const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

fn title_from(prompt: &str) -> String {
    let line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("New thread");
    let title = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.chars().count() <= TITLE_MAX {
        return title;
    }
    let cut: String = title.chars().take(TITLE_MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use kune_harness::Mock;

    use super::*;

    struct Silent;

    impl Harness for Silent {
        fn id(&self) -> &'static str {
            "silent"
        }

        fn start(&self, _request: StartRequest) -> std::result::Result<Session, HarnessError> {
            let (events_tx, events) = mpsc::unbounded_channel();
            let (input, mut input_rx) = mpsc::unbounded_channel::<Input>();
            tokio::spawn(async move {
                let _keep_open = events_tx;
                while input_rx.recv().await.is_some() {}
            });
            Ok(Session { events, input })
        }
    }

    async fn run_to_done(engine: &Engine, thread_id: &str, prompt: &str) {
        let mut rx = engine.subscribe();
        engine.send(thread_id, prompt.into()).unwrap();
        while !matches!(rx.recv().await.unwrap().event, AgentEvent::Done { .. }) {}
    }

    #[tokio::test]
    async fn prompts_share_one_session_and_number_in_order() {
        let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(Mock)]);
        let thread = engine.create_thread("/tmp".into(), "mock".into()).unwrap();

        run_to_done(&engine, &thread.id, "one").await;
        run_to_done(&engine, &thread.id, "two").await;

        let seqs: Vec<u64> = engine
            .history(&thread.id, 0)
            .unwrap()
            .iter()
            .map(|event| event.seq)
            .collect();
        assert_eq!(seqs, [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(engine.threads().unwrap()[0].last_seq, 7);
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

    #[tokio::test]
    async fn a_busy_thread_refuses_another_prompt() {
        let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(Silent)]);
        let thread = engine
            .create_thread("/tmp".into(), "silent".into())
            .unwrap();

        engine.send(&thread.id, "one".into()).unwrap();

        assert!(matches!(
            engine.send(&thread.id, "two".into()),
            Err(EngineError::Busy)
        ));
    }

    #[tokio::test]
    async fn recovery_closes_turns_left_open() {
        let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(Silent)]);
        let thread = engine
            .create_thread("/tmp".into(), "silent".into())
            .unwrap();
        engine.send(&thread.id, "hi".into()).unwrap();

        // A live session is never closed under it.
        assert_eq!(engine.recover().unwrap(), 0);

        engine.inner.live.lock().unwrap().clear();
        assert_eq!(engine.recover().unwrap(), 1);
        assert!(matches!(
            engine.history(&thread.id, 0).unwrap().last().unwrap().event,
            AgentEvent::Done {
                status: DoneStatus::Interrupted
            }
        ));
        assert_eq!(engine.recover().unwrap(), 0);
    }

    struct Broken;

    impl Harness for Broken {
        fn id(&self) -> &'static str {
            "broken"
        }

        fn start(&self, _request: StartRequest) -> std::result::Result<Session, HarnessError> {
            Err(HarnessError::NotInstalled("broken"))
        }
    }

    #[tokio::test]
    async fn a_harness_that_cant_start_ends_the_turn_failed() {
        let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(Broken)]);
        let thread = engine
            .create_thread("/tmp".into(), "broken".into())
            .unwrap();

        engine.send(&thread.id, "hi".into()).unwrap();

        let history = engine.history(&thread.id, 0).unwrap();
        assert!(matches!(
            history.last().unwrap().event,
            AgentEvent::Done {
                status: DoneStatus::Failed
            }
        ));
    }

    #[test]
    fn titles_take_the_first_line() {
        assert_eq!(
            title_from("\n  fix   the login bug \nmore details"),
            "fix the login bug"
        );
    }

    #[test]
    fn long_titles_are_cut() {
        let title = title_from(&"word ".repeat(30));
        assert!(title.chars().count() <= TITLE_MAX);
        assert!(title.ends_with('…'));
    }

    #[tokio::test]
    async fn the_first_prompt_titles_the_thread_once() {
        let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(Mock)]);
        let thread = engine.create_thread("/tmp".into(), "mock".into()).unwrap();

        run_to_done(&engine, &thread.id, "first").await;
        run_to_done(&engine, &thread.id, "second").await;

        assert_eq!(engine.threads().unwrap()[0].title.as_deref(), Some("first"));
        let titles = engine
            .history(&thread.id, 0)
            .unwrap()
            .into_iter()
            .filter(|event| matches!(event.event, AgentEvent::Title { .. }))
            .count();
        assert_eq!(titles, 1);
    }

    #[tokio::test]
    async fn idle_sessions_close_and_the_next_prompt_restarts_them() {
        let engine = Engine::with_idle_timeout(
            Store::in_memory().unwrap(),
            vec![Arc::new(Mock)],
            Duration::from_millis(50),
        );
        let thread = engine.create_thread("/tmp".into(), "mock".into()).unwrap();

        run_to_done(&engine, &thread.id, "one").await;
        assert!(engine.inner.live.lock().unwrap().contains_key(&thread.id));

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!engine.inner.live.lock().unwrap().contains_key(&thread.id));

        run_to_done(&engine, &thread.id, "two").await;
        assert!(engine.inner.live.lock().unwrap().contains_key(&thread.id));
    }
}
