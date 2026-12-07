use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use kune_harness::{Harness, HarnessError, Input, ModelsFuture, RunEvent, Session, StartRequest};
use kune_proto::{AgentEvent, DoneStatus, Model, ModelChoice, PermissionMode, Thread};
use kune_store::Store;
use tokio::sync::mpsc;

use crate::{Engine, EngineError, IDLE_TIMEOUT};

enum Fake {
    // Answers every prompt with its text and ends the turn.
    Echo,
    // Takes prompts and never answers.
    Silent,
    // Fails to start.
    Broken,
}

impl Harness for Fake {
    fn id(&self) -> &'static str {
        match self {
            Fake::Echo => "echo",
            Fake::Silent => "silent",
            Fake::Broken => "broken",
        }
    }

    fn start(&self, _request: StartRequest) -> Result<Session, HarnessError> {
        let echo = match self {
            Fake::Echo => true,
            Fake::Silent => false,
            Fake::Broken => return Err(HarnessError::NotInstalled("broken")),
        };
        Ok(fake_session(echo))
    }
}

// Echoes, and records what each session started on and how often models were listed.
#[derive(Default)]
struct Recorder {
    starts: Arc<Mutex<Vec<ModelChoice>>>,
    listings: Arc<Mutex<usize>>,
    modes: Arc<Mutex<Vec<PermissionMode>>>,
}

impl Harness for Recorder {
    fn id(&self) -> &'static str {
        "recorder"
    }

    fn start(&self, request: StartRequest) -> Result<Session, HarnessError> {
        self.starts.lock().unwrap().push(request.choice);
        self.modes.lock().unwrap().push(request.permission_mode);
        Ok(fake_session(true))
    }

    fn models(&self) -> ModelsFuture {
        let listings = self.listings.clone();
        Box::pin(async move {
            *listings.lock().unwrap() += 1;
            Ok(vec![Model {
                id: "opus".into(),
                name: "Opus".into(),
                description: String::new(),
                efforts: vec!["high".into()],
                default: true,
                fast: true,
            }])
        })
    }
}

fn fake_session(echo: bool) -> Session {
    let (events_tx, events) = mpsc::unbounded_channel();
    let (input, mut input_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let _ = events_tx.send(RunEvent::Session("fake-session".into()));
        while let Some(input) = input_rx.recv().await {
            if let (true, Input::Prompt { text, .. }) = (echo, input) {
                let _ = events_tx.send(AgentEvent::TextDelta { text }.into());
                let _ = events_tx.send(
                    AgentEvent::Done {
                        status: DoneStatus::Completed,
                    }
                    .into(),
                );
            }
        }
    });
    Session { events, input }
}

fn engine_with(fake: impl Harness + 'static) -> (Engine, Thread) {
    let harness = fake.id();
    let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(fake)]);
    let thread = engine
        .create_thread(
            "/tmp".into(),
            harness.into(),
            ModelChoice::default(),
            PermissionMode::default(),
        )
        .unwrap();
    (engine, thread)
}

async fn run_to_done(engine: &Engine, thread: &Thread, prompt: &str) {
    let mut rx = engine.subscribe();
    engine.send(&thread.id, prompt.into(), Vec::new()).unwrap();
    while !matches!(rx.recv().await.unwrap().event, AgentEvent::Done { .. }) {}
}

fn is_live(engine: &Engine, thread: &Thread) -> bool {
    engine.inner.live.lock().unwrap().contains_key(&thread.id)
}

fn last_event(engine: &Engine, thread: &Thread) -> AgentEvent {
    let history = engine.history(&thread.id, 0).unwrap();
    history.last().unwrap().event.clone()
}

#[tokio::test]
async fn turns_share_one_session_in_seq_order_and_title_the_thread_once() {
    let (engine, thread) = engine_with(Fake::Echo);

    run_to_done(&engine, &thread, "first").await;
    run_to_done(&engine, &thread, "second").await;

    let kinds: Vec<_> = engine
        .history(&thread.id, 0)
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, event)| {
            assert_eq!(event.seq, i as u64 + 1);
            match &event.event {
                AgentEvent::Prompt { .. } => "prompt",
                AgentEvent::Title { .. } => "title",
                AgentEvent::TextDelta { .. } => "text",
                AgentEvent::Done { .. } => "done",
                other => panic!("unexpected {other:?}"),
            }
        })
        .collect();
    assert_eq!(
        kinds,
        ["prompt", "title", "text", "done", "prompt", "text", "done"]
    );

    let stored = &engine.threads().unwrap()[0];
    assert_eq!(stored.title.as_deref(), Some("first"));
    assert_eq!(stored.last_seq, 7);
    assert_eq!(
        engine
            .inner
            .store
            .session_id(&thread.id)
            .unwrap()
            .as_deref(),
        Some("fake-session")
    );
}

#[tokio::test]
async fn a_busy_thread_refuses_another_prompt() {
    let (engine, thread) = engine_with(Fake::Silent);

    engine.send(&thread.id, "one".into(), Vec::new()).unwrap();

    assert!(matches!(
        engine.send(&thread.id, "two".into(), Vec::new()),
        Err(EngineError::Busy)
    ));
}

#[tokio::test]
async fn a_harness_that_cant_start_fails_the_turn() {
    let (engine, thread) = engine_with(Fake::Broken);

    engine.send(&thread.id, "hi".into(), Vec::new()).unwrap();

    assert!(matches!(
        last_event(&engine, &thread),
        AgentEvent::Done {
            status: DoneStatus::Failed
        }
    ));
    assert!(!is_live(&engine, &thread));
}

#[tokio::test]
async fn recovery_closes_only_turns_without_a_live_session() {
    let (engine, thread) = engine_with(Fake::Silent);
    engine.send(&thread.id, "hi".into(), Vec::new()).unwrap();

    assert_eq!(engine.recover().unwrap(), 0);

    engine.inner.live.lock().unwrap().clear();
    assert_eq!(engine.recover().unwrap(), 1);
    assert!(matches!(
        last_event(&engine, &thread),
        AgentEvent::Done {
            status: DoneStatus::Interrupted
        }
    ));
    assert_eq!(engine.recover().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn idle_sessions_close_and_the_next_prompt_restarts_them() {
    let (engine, thread) = engine_with(Fake::Echo);

    run_to_done(&engine, &thread, "one").await;
    tokio::time::sleep(IDLE_TIMEOUT / 2).await;
    run_to_done(&engine, &thread, "two").await;

    // The first turn's timer saw a newer turn and left the session alone.
    tokio::time::sleep(IDLE_TIMEOUT / 2 + Duration::from_secs(1)).await;
    assert!(is_live(&engine, &thread));

    tokio::time::sleep(IDLE_TIMEOUT).await;
    assert!(!is_live(&engine, &thread));

    run_to_done(&engine, &thread, "three").await;
    assert!(is_live(&engine, &thread));
}

#[test]
fn pinning_persists_on_the_thread() {
    let (engine, thread) = engine_with(Fake::Silent);
    assert!(!engine.threads().unwrap()[0].pinned);

    engine.set_pinned(&thread.id, true).unwrap();
    assert!(engine.threads().unwrap()[0].pinned);

    engine.set_pinned(&thread.id, false).unwrap();
    assert!(!engine.threads().unwrap()[0].pinned);
}

#[test]
fn archiving_persists_on_the_thread() {
    let (engine, thread) = engine_with(Fake::Silent);
    assert!(!engine.threads().unwrap()[0].archived);

    engine.set_archived(&thread.id, true).unwrap();
    assert!(engine.threads().unwrap()[0].archived);

    engine.set_archived(&thread.id, false).unwrap();
    assert!(!engine.threads().unwrap()[0].archived);
}

#[test]
fn renaming_trims_and_refuses_an_empty_title() {
    let (engine, thread) = engine_with(Fake::Silent);

    engine.rename(&thread.id, "  Fix the build  ").unwrap();
    assert_eq!(
        engine.threads().unwrap()[0].title.as_deref(),
        Some("Fix the build")
    );

    assert!(matches!(
        engine.rename(&thread.id, "   "),
        Err(EngineError::EmptyTitle)
    ));
    assert_eq!(
        engine.threads().unwrap()[0].title.as_deref(),
        Some("Fix the build")
    );
}

#[tokio::test]
async fn deleting_stops_the_agent_and_drops_the_thread_and_its_events() {
    let (engine, thread) = engine_with(Fake::Silent);
    engine.send(&thread.id, "hello".into(), Vec::new()).unwrap();
    assert!(is_live(&engine, &thread));

    engine.delete_thread(&thread.id).unwrap();

    assert!(!is_live(&engine, &thread));
    assert!(engine.threads().unwrap().is_empty());
    assert!(engine.history(&thread.id, 0).unwrap().is_empty());
}

#[tokio::test]
async fn a_new_model_restarts_the_session_on_the_next_prompt() {
    let recorder = Recorder::default();
    let starts = recorder.starts.clone();
    let (engine, thread) = engine_with(recorder);

    run_to_done(&engine, &thread, "one").await;
    run_to_done(&engine, &thread, "two").await;
    let sonnet = ModelChoice {
        model: Some("sonnet".into()),
        effort: Some("low".into()),
        fast: true,
    };
    engine.set_choice(&thread.id, &sonnet).unwrap();
    run_to_done(&engine, &thread, "three").await;

    assert_eq!(engine.threads().unwrap()[0].choice, sonnet);
    assert_eq!(*starts.lock().unwrap(), [ModelChoice::default(), sonnet]);
}

#[tokio::test]
async fn models_are_listed_once() {
    let recorder = Recorder::default();
    let listings = recorder.listings.clone();
    let (engine, _) = engine_with(recorder);

    let first = engine.models("recorder").await.unwrap();
    let second = engine.models("recorder").await.unwrap();

    assert_eq!(first, second);
    assert_eq!(*listings.lock().unwrap(), 1);
    assert!(matches!(
        engine.models("nope").await,
        Err(EngineError::UnknownHarness(_))
    ));
}

#[tokio::test]
async fn refreshing_lists_models_again() {
    let recorder = Recorder::default();
    let listings = recorder.listings.clone();
    let (engine, _) = engine_with(recorder);

    engine.models("recorder").await.unwrap();
    engine.refresh_models("recorder").await.unwrap();
    engine.models("recorder").await.unwrap();

    assert_eq!(*listings.lock().unwrap(), 2);
}

#[tokio::test]
async fn harnesses_without_a_probe_report_nothing_installed() {
    let (engine, _) = engine_with(Recorder::default());

    let infos = engine.harnesses().await;

    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].id, "recorder");
    assert_eq!(infos[0].path, None);
    assert!(matches!(
        engine.update("recorder").await,
        Err(EngineError::Harness(HarnessError::Update("recorder", _)))
    ));
}

#[tokio::test]
async fn a_new_session_starts_in_the_threads_permission_mode() {
    let recorder = Recorder::default();
    let modes = recorder.modes.clone();
    let (engine, thread) = engine_with(recorder);

    engine
        .set_permission_mode(&thread.id, PermissionMode::Plan)
        .unwrap();
    run_to_done(&engine, &thread, "one").await;
    engine
        .set_permission_mode(&thread.id, PermissionMode::AcceptEdits)
        .unwrap();
    run_to_done(&engine, &thread, "two").await;

    assert_eq!(
        engine.threads().unwrap()[0].permission_mode,
        PermissionMode::AcceptEdits
    );
    // The live session switched in place rather than restarting.
    assert_eq!(*modes.lock().unwrap(), [PermissionMode::Plan]);
}
