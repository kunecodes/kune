mod common;

use std::time::Duration;

use common::*;
use host::{FakeHarness, Host};
use protocol::{
    Command, ContextUsage, EndReason, ErrorCode, HarnessId, HostEvent, HostMessage, ItemId,
    ItemKind, ItemStatus, ProjectId, RunConfig, Seq, ThreadEvent, ThreadId, ThreadState,
    ThreadStatus, TurnOutcome,
};
use tempfile::TempDir;

fn fake(reply: &str) -> (TempDir, Host) {
    let reply = reply.to_owned();
    start_with(move |config| config.harness(FakeHarness::with_reply(reply)))
}

fn holding(reply: &str) -> (TempDir, Host) {
    let reply = reply.to_owned();
    start_with(move |config| config.harness(FakeHarness::with_reply(reply).holding()))
}

fn turn_done(state: &ThreadState) -> bool {
    state.active_turn.is_none()
        && state.usage.input_tokens > 0
        && state
            .items
            .iter()
            .all(|i| i.status != ItemStatus::InProgress)
}

fn assistant(text: &str) -> ItemKind {
    ItemKind::AssistantMessage { text: text.into() }
}

fn compacted(state: &ThreadState) -> bool {
    (state.items.iter()).any(|item| matches!(item.kind, ItemKind::Compaction(_)))
}

#[tokio::test]
async fn a_big_idle_thread_is_compacted_before_its_cache_expires() {
    let harness = FakeHarness::new().with_context(300_000, Duration::from_secs(60));
    let (_dir, host) = start_with(|config| config.harness(harness).compact_idle(true));
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| compacted(s) && s.active_turn.is_none())
        .await;
    let messages = (state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
        .count();
    assert_eq!(messages, 1, "the /compact isn't shown");

    let rename = Command::RenameThread {
        thread_id: thread.id,
        title: "marker".into(),
    };
    client.thread_request(rename).await.unwrap();
    let mut statuses = Vec::new();
    loop {
        if let HostEvent::ThreadUpdated(thread) = watcher.event().await {
            if thread.title == "marker" {
                break;
            }
            statuses.push(thread.status);
        }
    }
    assert_eq!(
        statuses,
        [ThreadStatus::Running, ThreadStatus::Idle],
        "only the message's turn, so nothing notifies"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_message_starts_a_session_and_streams_the_turn() {
    let (_dir, host) = fake("Hello there");
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;

    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    assert_eq!(state, ThreadState::new(thread.id));

    client.send_message(thread.id, "hi").await.unwrap();
    let events = client.follow(&mut state, turn_done).await;

    let kinds: Vec<&str> = events
        .iter()
        .map(|event| match event {
            ThreadEvent::SessionStarted(_) => "session",
            ThreadEvent::TurnStarted { .. } => "turn",
            ThreadEvent::ItemStarted(_) => "item started",
            ThreadEvent::ItemCompleted(_) => "item completed",
            ThreadEvent::ContextUpdated { .. } => "context",
            ThreadEvent::TurnCompleted { .. } => "turn completed",
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "session",
            "turn",
            "item completed",
            "item started",
            "item completed",
            "context",
            "turn completed"
        ]
    );
    assert_eq!(state.seq, Seq(7));
    assert_eq!(state.sessions.len(), 1);
    assert_eq!(state.sessions[0].harness, FakeHarness::id());
    assert_eq!(state.sessions[0].ended_at, None);
    assert_eq!(
        state.items[0].kind,
        ItemKind::UserMessage {
            content: text("hi")
        }
    );
    assert_eq!(state.items[1].kind, assistant("Hello there"));
    assert_eq!(
        state.context,
        Some(ContextUsage {
            used_tokens: FakeHarness::CONTEXT_PER_TURN,
            window_tokens: Some(FakeHarness::CONTEXT_WINDOW),
            cached_until: None,
        })
    );

    assert_eq!(
        statuses_until(&mut watcher, thread.id, ThreadStatus::Idle).await,
        [ThreadStatus::Running, ThreadStatus::Idle]
    );

    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut state, |s| turn_done(s) && s.items.len() == 4)
        .await;
    assert_eq!(
        state.sessions.len(),
        1,
        "the session stays up between turns"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_new_config_restarts_the_session_at_the_next_message() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;
    assert_eq!(state.sessions[0].model, None);

    let config = RunConfig {
        model: Some("fake-large".into()),
        ..RunConfig::default()
    };
    let command = Command::SetThreadConfig {
        thread_id: thread.id,
        config: config.clone(),
    };
    let updated = client.thread_request(command).await.unwrap();
    assert_eq!(updated.config, config);
    assert_eq!(client.subscribe().await.threads[0].config, config);

    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut state, |s| turn_done(s) && s.items.len() == 4)
        .await;
    assert_eq!(state.sessions.len(), 2);
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
    assert_eq!(state.sessions[1].model.as_deref(), Some("fake-large"));
    assert_eq!(state.items[3].kind, assistant("Done"));
    host.shutdown().await;
}

#[tokio::test]
async fn turning_on_computer_use_restarts_the_session_at_the_next_message() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;

    for (look, sessions) in [
        (Some(host::CursorLook::DARK), 2),
        (Some(host::CursorLook::LIGHT), 2),
        (None, 3),
    ] {
        host.set_computer_use(look.map(host::ComputerUse::from));
        let items = state.items.len() + 2;
        client.send_message(thread.id, "again").await.unwrap();
        client
            .follow(&mut state, |s| turn_done(s) && s.items.len() == items)
            .await;
        assert_eq!(state.sessions.len(), sessions);
    }
    host.shutdown().await;
}

#[tokio::test]
async fn a_later_subscriber_gets_a_snapshot_and_a_resubscriber_gets_a_replay() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;

    let mut late = Client::connect(&host).await;
    late.subscribe_thread(thread.id, None).await;
    assert_eq!(late.thread_snapshot().await, state);

    let mut back = Client::connect(&host).await;
    back.subscribe_thread(thread.id, Some(Seq(4))).await;
    for expected in 5..=state.seq.0 {
        match back.next_thread_message().await {
            HostMessage::ThreadEvent { seq, .. } => assert_eq!(seq, Seq(expected)),
            other => panic!("expected a replayed event, got {other:?}"),
        }
    }

    let mut ahead = Client::connect(&host).await;
    ahead.subscribe_thread(thread.id, Some(Seq(99))).await;
    assert_eq!(ahead.thread_snapshot().await, state);
    host.shutdown().await;
}

#[tokio::test]
async fn events_survive_a_restart_and_the_next_message_starts_a_new_session() {
    let dir = tempfile::tempdir().unwrap();
    let configure = |config: host::HostConfig| config.harness(FakeHarness::with_reply("Done"));
    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut before = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut before, turn_done).await;
    host.shutdown().await;

    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    client.subscribe_thread(thread.id, None).await;
    let mut after = client.thread_snapshot().await;
    assert_eq!(after.items, before.items);
    assert_eq!(after.usage, before.usage);
    assert_eq!(after.seq, before.seq.next(), "the open session was ended");
    assert_eq!(after.sessions[0].end_reason, Some(EndReason::Stopped));

    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut after, |s| turn_done(s) && s.items.len() == 4)
        .await;
    assert_eq!(after.sessions.len(), 2);
    host.shutdown().await;
}

#[tokio::test]
async fn a_restart_mid_turn_leaves_the_thread_idle_and_the_turn_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let configure =
        |config: host::HostConfig| config.harness(FakeHarness::with_reply("Working").holding());
    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;
    client.send_message(thread.id, "hi").await.unwrap();
    statuses_until(&mut watcher, thread.id, ThreadStatus::Running).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client
        .follow(&mut state, |s| {
            s.items.len() == 2 && s.items[1].kind == assistant("Working")
        })
        .await;
    host.shutdown().await;

    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let snapshot = client.subscribe().await;
    assert_eq!(snapshot.threads[0].status, ThreadStatus::Idle);
    client.subscribe_thread(thread.id, None).await;
    let state = client.thread_snapshot().await;
    assert_eq!(state.active_turn, None);
    assert_eq!(state.items[1].status, ItemStatus::Interrupted);
    host.shutdown().await;
}

#[tokio::test]
async fn threads_at_work_are_marked_as_stopped_for_an_update() {
    let dir = tempfile::tempdir().unwrap();
    let configure =
        |config: host::HostConfig| config.harness(FakeHarness::with_reply("Working").holding());
    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    assert_eq!(host.stop_threads_for_update().await, 0);
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;
    client.send_message(thread.id, "hi").await.unwrap();
    statuses_until(&mut watcher, thread.id, ThreadStatus::Running).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let written = |s: &ThreadState| s.items.iter().any(|i| i.kind == assistant("Working"));
    client.follow(&mut state, written).await;
    let turn = state.active_turn.unwrap().turn_id;
    assert_eq!(host.stop_threads_for_update().await, 1);
    host.shutdown().await;

    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let snapshot = client.subscribe().await;
    assert_eq!(snapshot.threads[0].status, ThreadStatus::Idle);
    client.subscribe_thread(thread.id, None).await;
    let state = client.thread_snapshot().await;
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Updated));
    assert!(state.interrupted_turns.contains(&turn));
    assert!(written(&state));
    assert_eq!(state.items[1].status, ItemStatus::Interrupted);
    host.shutdown().await;
}

#[tokio::test]
async fn a_running_turn_refuses_a_second_message_and_can_be_interrupted() {
    let (_dir, host) = holding("Working on it");
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    let error = client
        .ok(Command::Interrupt {
            thread_id: thread.id,
            take_back: false,
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);

    client.send_message(thread.id, "hi").await.unwrap();
    let error = client
        .send_message(thread.id, "too soon")
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    client
        .follow(&mut state, |s| {
            s.items.len() == 2 && s.items[1].kind == assistant("Working on it")
        })
        .await;
    assert!(state.active_turn.is_some());

    client
        .ok(Command::Interrupt {
            thread_id: thread.id,
            take_back: false,
        })
        .await
        .unwrap();
    let events = client.follow(&mut state, |s| s.active_turn.is_none()).await;
    assert!(events.iter().any(|event| matches!(
        event,
        ThreadEvent::TurnCompleted {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    )));
    assert_eq!(state.items[1].status, ItemStatus::Interrupted);
    assert_eq!(
        statuses_until(&mut watcher, thread.id, ThreadStatus::Idle).await,
        [ThreadStatus::Running, ThreadStatus::Idle]
    );
    host.shutdown().await;
}

fn interrupt(thread_id: ThreadId, take_back: bool) -> Command {
    Command::Interrupt {
        thread_id,
        take_back,
    }
}

#[tokio::test]
async fn clearing_a_goal_stops_its_turn_or_starts_a_session_for_it() {
    let (_dir, host) = start_with(|config| config.harness(FakeHarness::new().holding()));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let clear = || Command::ClearGoal {
        thread_id: thread.id,
    };
    let working = |s: &ThreadState| s.goal.is_some() && s.active_turn.is_some();

    client
        .send_message(thread.id, "/goal It works")
        .await
        .unwrap();
    client.follow(&mut state, working).await;
    client.ok(clear()).await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_none()).await;
    assert_eq!(state.goal, None);

    // An interrupt keeps it, and so does the session's end.
    client.send_message(thread.id, "/goal Again").await.unwrap();
    client.follow(&mut state, working).await;
    client.ok(interrupt(thread.id, false)).await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_none()).await;
    let stop = Command::StopThread {
        thread_id: thread.id,
    };
    client.ok(stop).await.unwrap();
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert_eq!(state.goal.as_ref().unwrap().condition, "Again");
    client.ok(clear()).await.unwrap();
    client.follow(&mut state, |s| s.goal.is_none()).await;
    assert_eq!(state.sessions.len(), 2);
}

const IDLE: Duration = Duration::from_millis(100);

#[tokio::test]
async fn an_unused_session_ends_and_the_next_message_resumes_it() {
    let harness = FakeHarness::new();
    let sessions = harness.sessions();
    let (_dir, host) = start_with(move |config| config.harness(harness).idle_timeout(IDLE));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;
    let conversation = state.sessions[0].harness_session_id.clone();
    assert!(conversation.is_some());
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
    assert!(state.interrupted_turns.is_empty());
    assert_eq!(sessions.started(), 1);

    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut state, |s| turn_done(s) && s.items.len() == 4)
        .await;
    assert_eq!(
        sessions.opened(),
        [(None, false), (conversation.clone(), false)]
    );
    assert_eq!(sessions.histories(), [None, None], "it knows it all");
    assert_eq!(state.sessions[1].harness_session_id, conversation);
    host.shutdown().await;
}

#[tokio::test]
async fn a_session_with_something_left_to_do_stays_up() {
    let call = |name: &str| protocol::ToolCall {
        name: name.into(),
        title: name.into(),
        tool: protocol::ToolKind::Other,
        input: serde_json::json!({}),
        output: None,
    };
    for harness in [
        FakeHarness::new().calling(vec![call(FakeHarness::TIMER)]),
        FakeHarness::new().backgrounding("Run the server", call("Bash")),
        FakeHarness::new().asking(),
        FakeHarness::new().holding(),
    ] {
        let sessions = harness.sessions();
        let (_dir, host) = start_with(move |config| config.harness(harness).idle_timeout(IDLE));
        let mut client = Client::connect(&host).await;
        let (_root, thread) = fake_thread(&mut client).await;
        client.send_message(thread.id, "hi").await.unwrap();
        tokio::time::sleep(IDLE * 5).await;
        assert_eq!(sessions.running(), 1);
        host.shutdown().await;
    }
}

#[tokio::test]
async fn a_failed_thread_still_shows_it_once_its_session_ended() {
    let harness = FakeHarness::new().failing_turns();
    let (_dir, host) = start_with(move |config| config.harness(harness).idle_timeout(IDLE));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| {
            s.sessions
                .first()
                .is_some_and(|session| session.ended_at.is_some())
        })
        .await;
    let threads = client.subscribe().await.threads;
    assert_eq!(threads[0].status, ThreadStatus::Errored);
    host.shutdown().await;
}

#[tokio::test]
async fn a_background_task_outlives_its_turn_until_stopped() {
    let call = protocol::ToolCall {
        name: "Bash".into(),
        title: "bun dev".into(),
        tool: protocol::ToolKind::Shell,
        input: serde_json::json!({ "command": "bun dev" }),
        output: None,
    };
    let harness = FakeHarness::new().backgrounding("Run the server", call);
    let (_dir, host) = start_with(move |config| config.harness(harness));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let stop = |call| Command::StopBackground {
        thread_id: thread.id,
        call,
    };

    client.send_message(thread.id, "hi").await.unwrap();
    let answered = |s: &ThreadState| s.items.len() == 3 && s.active_turn.is_none();
    client.follow(&mut state, answered).await;
    let [task] = &state.background[..] else {
        panic!("{:?}", state.background);
    };
    assert_eq!(task.label, "Run the server");
    let task = task.call;
    assert_eq!(task, state.items[1].id);

    client.ok(stop(protocol::ItemId::generate())).await.unwrap();
    client.ok(stop(task)).await.unwrap();
    client.follow(&mut state, |s| s.items.len() == 4).await;
    assert!(state.background.is_empty());
    assert_eq!(state.items[3].status, ItemStatus::Interrupted);
    client.ok(stop(task)).await.unwrap();

    // What still runs goes with the session.
    client.send_message(thread.id, "again").await.unwrap();
    client.follow(&mut state, |s| s.items.len() == 7).await;
    assert_eq!(state.background.len(), 1);
    client
        .ok(Command::StopThread {
            thread_id: thread.id,
        })
        .await
        .unwrap();
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert!(state.background.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn a_message_taken_back_before_an_answer_leaves_no_trace() {
    let harness = FakeHarness::new().silent();
    let sessions = harness.sessions();
    let (_dir, host) = start_with(move |config| config.harness(harness));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let asked = |s: &ThreadState| s.items.len() == 1 && s.active_turn.is_some();

    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, asked).await;
    let message = state.items[0].id;
    client.ok(interrupt(thread.id, true)).await.unwrap();
    let events = client.follow(&mut state, |s| s.active_turn.is_none()).await;
    assert!(state.items.is_empty());
    let ends: Vec<_> = (events.iter())
        .filter(|event| {
            matches!(
                event,
                ThreadEvent::TurnWithdrawn { .. } | ThreadEvent::TurnCompleted { .. }
            )
        })
        .collect();
    assert!(
        matches!(
            ends[..],
            [
                ThreadEvent::TurnWithdrawn { .. },
                ThreadEvent::TurnCompleted { .. }
            ]
        ),
        "{ends:?}"
    );

    // The session goes on, and by its next turn the agent was told.
    client.send_message(thread.id, "again").await.unwrap();
    client.follow(&mut state, asked).await;
    assert_eq!(sessions.started(), 1);
    assert_eq!(sessions.forgotten(), [message]);

    // Only for who asks.
    client.ok(interrupt(thread.id, false)).await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_none()).await;
    assert_eq!(state.items.len(), 1);

    let mut other = Client::connect(&host).await;
    other.subscribe_thread(thread.id, None).await;
    assert_eq!(other.thread_snapshot().await, state);
    host.shutdown().await;
}

#[tokio::test]
async fn a_steered_message_goes_into_the_running_turn() {
    let (_dir, host) = holding("Working on it");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.steer(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| {
            s.items.len() == 2 && s.items[1].kind == assistant("Working on it")
        })
        .await;
    let turn = state.active_turn.expect("the steer started a turn");

    client.steer(thread.id, "also this").await.unwrap();
    client.follow(&mut state, |s| s.items.len() == 3).await;
    assert_eq!(
        state.items[2].kind,
        ItemKind::UserMessage {
            content: text("also this")
        }
    );
    assert_eq!(state.items[2].turn_id, Some(turn.turn_id));
    assert_eq!(state.active_turn, Some(turn));

    client
        .ok(Command::Interrupt {
            thread_id: thread.id,
            take_back: false,
        })
        .await
        .unwrap();
    client.follow(&mut state, turn_done).await;
    host.shutdown().await;
}

#[tokio::test]
async fn an_unread_steered_message_can_be_withdrawn() {
    let harness = FakeHarness::with_reply("Working").holding().reading_late();
    let (_dir, host) = start_with(|config| config.harness(harness));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, |s| s.items.len() == 2).await;

    let message_id = ItemId::generate();
    let steer = |id, message| Command::SendMessage {
        thread_id: thread.id,
        content: text(message),
        message_id: Some(id),
        steer: true,
        suggest: false,
    };
    let withdraw = Command::WithdrawMessage {
        thread_id: thread.id,
        message_id,
    };
    client.ok(steer(message_id, "not this")).await.unwrap();
    client.ok(steer(ItemId::generate(), "this")).await.unwrap();
    client.ok(withdraw.clone()).await.unwrap();
    client.ok(withdraw).await.unwrap();
    client
        .ok(Command::Interrupt {
            thread_id: thread.id,
            take_back: false,
        })
        .await
        .unwrap();
    client.follow(&mut state, |s| s.items.len() == 4).await;
    assert_eq!(
        state.items[2].kind,
        ItemKind::UserMessage {
            content: text("this")
        }
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_session_that_ignores_stop_is_dropped_after_the_grace() {
    let (_dir, host) = start_with(|config| {
        config
            .harness(FakeHarness::with_reply("Working").holding().ignoring_stop())
            .stop_grace(Duration::from_millis(100))
    });
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_some()).await;

    let stop = Command::StopThread {
        thread_id: thread.id,
    };
    let (first, second) = tokio::join!(client.ok(stop.clone()), async {
        let mut other = Client::connect(&host).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        other.ok(stop.clone()).await
    });
    first.unwrap();
    second.unwrap();
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
    assert_eq!(state.active_turn, None);

    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut state, |s| {
            s.sessions.len() == 2 && s.active_turn.is_some()
        })
        .await;
    host.shutdown().await;
}

#[tokio::test]
async fn archiving_a_thread_stops_its_session() {
    let (_dir, host) = holding("Working");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_some()).await;

    client
        .request(Command::ArchiveThread {
            thread_id: thread.id,
            archived: true,
            remove_worktree: false,
        })
        .await
        .unwrap();
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert_eq!(state.active_turn, None);
    host.shutdown().await;
}

#[tokio::test]
async fn refuses_bad_thread_commands() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;

    let error = client
        .send_message(ThreadId::generate(), "hi")
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);

    let empty = Command::SendMessage {
        thread_id: thread.id,
        content: Vec::new(),
        message_id: None,
        steer: false,
        suggest: false,
    };
    assert_eq!(
        client.ok(empty).await.unwrap_err().code,
        ErrorCode::InvalidRequest
    );

    let resolve = Command::ResolveApproval {
        thread_id: thread.id,
        approval_id: protocol::ApprovalId::generate(),
        decision: protocol::ApprovalDecision::Allow,
        answers: Vec::new(),
    };
    assert_eq!(
        client.ok(resolve).await.unwrap_err().code,
        ErrorCode::NotFound
    );

    let project_id = thread.project_id;
    let claude = client
        .create_thread_with(project_id, HarnessId::CLAUDE_CODE, None)
        .await
        .unwrap();
    let error = client.send_message(claude.id, "hi").await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    assert_eq!(error.message, "harness claude_code is not available");
    host.shutdown().await;
}

#[tokio::test]
async fn removing_the_project_stops_its_threads() {
    let (_dir, host) = holding("Working");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_some()).await;

    client
        .ok(Command::RemoveProject {
            project_id: thread.project_id,
        })
        .await
        .unwrap();
    let error = client.send_message(thread.id, "hi").await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    let error = client
        .ok(Command::StopThread {
            thread_id: thread.id,
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
}

#[tokio::test]
async fn creating_a_thread_twice_with_its_id_gives_back_the_first() {
    let (_dir, host) = fake("Hi");
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let (_other_root, other) = project_in_plain_dir(&mut client).await;
    let thread_id = ThreadId::generate();
    let create = |project_id: ProjectId, title: &str| Command::CreateThread {
        project_id,
        harness: FakeHarness::id(),
        title: Some(title.into()),
        worktree: false,
        config: RunConfig::default(),
        thread_id: Some(thread_id),
        worktree_options: None,
    };

    let first = client
        .thread_request(create(project.id, "First"))
        .await
        .unwrap();
    assert_eq!(first.id, thread_id);
    let again = client
        .thread_request(create(project.id, "Again"))
        .await
        .unwrap();
    assert_eq!(again, first, "the retry changes nothing");
    let state = client.subscribe().await;
    assert_eq!(state.threads.len(), 1);

    let error = client
        .thread_request(create(other.id, "Elsewhere"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn sending_a_message_twice_with_its_id_sends_it_once() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let message_id = protocol::ItemId::generate();
    let send = || Command::SendMessage {
        thread_id: thread.id,
        content: text("hi"),
        message_id: Some(message_id),
        steer: false,
        suggest: false,
    };

    client.ok(send()).await.unwrap();
    // Before its turn has even started: the first try is still on its way to the harness.
    client.ok(send()).await.unwrap();
    client.follow(&mut state, turn_done).await;
    assert_eq!(state.items[0].id, message_id);

    // After the turn, from the event log.
    client.ok(send()).await.unwrap();
    let messages = (state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
        .count();
    assert_eq!(messages, 1);
    client.send_message(thread.id, "next").await.unwrap();
    client
        .follow(&mut state, |s| s.items.len() == 4 && turn_done(s))
        .await;
    let messages = (state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
        .count();
    assert_eq!(messages, 2, "only the new message started a turn");
    host.shutdown().await;
}

fn assistant_text(state: &ThreadState) -> String {
    (state.items.iter().rev())
        .find_map(|item| match &item.kind {
            ItemKind::AssistantMessage { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn streamed_text_goes_out_merged_before_the_item_completes() {
    let reply: String = (0..120).map(|i| format!("word{i} ")).collect();
    let (_dir, host) = fake(&reply);
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.send_message(thread.id, "hi").await.unwrap();
    let mut deltas = 0;
    let mut completed = false;
    while !turn_done(&state) {
        match client.next_thread_message().await {
            HostMessage::ThreadEvent { seq, event, .. } => {
                if let ThreadEvent::ItemCompleted(item) = &event
                    && matches!(item.kind, ItemKind::AssistantMessage { .. })
                {
                    completed = true;
                }
                state.apply(seq, &event).expect("no gaps");
            }
            HostMessage::ThreadDelta { delta, .. } => {
                assert!(!completed, "a delta arrived after its item completed");
                deltas += 1;
                assert!(state.apply_delta(&delta));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(assistant_text(&state), reply);
    assert!(deltas < 120, "{deltas} deltas for 120 words: none merged");
}

#[tokio::test]
async fn a_subscriber_joining_mid_stream_gets_its_text_once() {
    let reply: String = (0..300).map(|i| format!("word{i} ")).collect();
    let (_dir, host) = holding(&reply);
    let mut client = Client::connect(&host).await;
    let mut joiner = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| {
            s.items
                .iter()
                .any(|i| matches!(i.kind, ItemKind::AssistantMessage { .. }))
        })
        .await;

    joiner.subscribe_thread(thread.id, None).await;
    let mut joined = joiner.thread_snapshot().await;
    joiner
        .follow(&mut joined, |s| assistant_text(s).len() >= reply.len())
        .await;
    assert_eq!(assistant_text(&joined), reply);
}
