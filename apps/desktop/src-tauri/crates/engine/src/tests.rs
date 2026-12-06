use std::{sync::Arc, time::Duration};

use kune_harness::{Harness, HarnessError, Input, RunEvent, Session, StartRequest};
use kune_proto::{AgentEvent, DoneStatus, Thread};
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
        let (events_tx, events) = mpsc::unbounded_channel();
        let (input, mut input_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let _ = events_tx.send(RunEvent::Session("fake-session".into()));
            while let Some(input) = input_rx.recv().await {
                if let (true, Input::Prompt(text)) = (echo, input) {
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
        Ok(Session { events, input })
    }
}

fn engine_with(fake: Fake) -> (Engine, Thread) {
    let harness = fake.id();
    let engine = Engine::new(Store::in_memory().unwrap(), vec![Arc::new(fake)]);
    let thread = engine.create_thread("/tmp".into(), harness.into()).unwrap();
    (engine, thread)
}

async fn run_to_done(engine: &Engine, thread: &Thread, prompt: &str) {
    let mut rx = engine.subscribe();
    engine.send(&thread.id, prompt.into()).unwrap();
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

    engine.send(&thread.id, "one".into()).unwrap();

    assert!(matches!(
        engine.send(&thread.id, "two".into()),
        Err(EngineError::Busy)
    ));
}

#[tokio::test]
async fn a_harness_that_cant_start_fails_the_turn() {
    let (engine, thread) = engine_with(Fake::Broken);

    engine.send(&thread.id, "hi".into()).unwrap();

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
    engine.send(&thread.id, "hi".into()).unwrap();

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