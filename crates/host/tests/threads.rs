mod common;

use std::time::Duration;

use common::*;
use host::{FakeHarness, Harness, Host};
use protocol::{
    Command, ContextUsage, EndReason, ErrorCode, GoalVerdict, HarnessId, Hidden, HostEvent,
    HostMessage, ItemKind, ItemStatus, ProjectId, Reply, RunConfig, Seq, Skill, SkillScope,
    ThreadEvent, ThreadId, ThreadState, ThreadStatus, TurnOutcome,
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
async fn other_idle_threads_keep_their_context() {
    let minute = Duration::from_secs(60);
    for (tokens, cached_for, compact_idle) in [
        (300_000, minute, false),
        (199_999, minute, true),
        (300_000, Duration::ZERO, true),
        (300_000, minute * 60, true),
    ] {
        let harness = FakeHarness::new().with_context(tokens, cached_for);
        let (_dir, host) = start_with(|config| config.harness(harness).compact_idle(compact_idle));
        let mut client = Client::connect(&host).await;
        let (_root, thread) = fake_thread(&mut client).await;
        client.subscribe_thread(thread.id, None).await;
        let mut state = client.thread_snapshot().await;
        for message in 1..=3 {
            client.send_message(thread.id, "hi").await.unwrap();
            client
                .follow(&mut state, |s| turn_done(s) && s.items.len() >= message * 2)
                .await;
        }
        assert!(!compacted(&state), "{tokens} {cached_for:?} {compact_idle}");
        host.shutdown().await;
    }
}

#[tokio::test]
async fn a_finished_turn_is_unread_and_shows_a_thread_hidden_until_it() {
    let (_dir, host) = fake("Hello there");
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    let thread_id = thread.id;
    let hide = Command::HideThread {
        thread_id,
        hidden: Some(Hidden::UntilReply),
    };
    client.thread_request(hide).await.unwrap();
    watcher.subscribe().await;

    client.send_message(thread_id, "hi").await.unwrap();
    let mut seen: Vec<(ThreadStatus, bool, Option<Hidden>)> = Vec::new();
    while seen
        .last()
        .is_none_or(|(status, ..)| *status != ThreadStatus::Idle)
    {
        if let HostEvent::ThreadUpdated(thread) = watcher.event().await {
            seen.push((thread.status, thread.unread, thread.hidden));
        }
    }
    assert_eq!(
        seen,
        [
            (ThreadStatus::Running, false, Some(Hidden::UntilReply)),
            (ThreadStatus::Idle, true, None),
        ]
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
async fn a_suggestion_survives_a_restart_until_the_next_message() {
    let dir = tempfile::tempdir().unwrap();
    let configure = |config: host::HostConfig| {
        config.harness(FakeHarness::with_reply("Done").suggesting("Run the tests"))
    };
    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut before = client.thread_snapshot().await;
    let send = Command::SendMessage {
        thread_id: thread.id,
        content: text("hi"),
        message_id: None,
        steer: false,
        suggest: true,
    };
    client.ok(send).await.unwrap();
    client.follow(&mut before, |s| s.suggestion.is_some()).await;
    let suggestion = before.suggestion.clone().unwrap();
    assert_eq!(suggestion.text, "Run the tests");
    assert_eq!(Some(suggestion.turn_id), before.items[0].turn_id);
    host.shutdown().await;

    let host = start_in_with(dir.path(), configure);
    let mut client = Client::connect(&host).await;
    client.subscribe_thread(thread.id, None).await;
    let mut after = client.thread_snapshot().await;
    assert_eq!(after.suggestion, before.suggestion);
    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut after, |s| turn_done(s) && s.items.len() == 4)
        .await;
    assert_eq!(after.suggestion, None);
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
async fn the_branch_stays_while_an_agent_works_in_the_folder() {
    let (_dir, host) = holding("Working on it");
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;
    client.send_message(thread.id, "hi").await.unwrap();
    statuses_until(&mut watcher, thread.id, ThreadStatus::Running).await;
    let root = protocol::FileRoot {
        project_id: thread.project_id,
        thread_id: None,
    };
    let create = Command::CreateBranch {
        root,
        name: "topic".into(),
    };
    let error = client.ok(create.clone()).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    assert!(error.message.contains("working"), "{}", error.message);

    let interrupt = Command::Interrupt {
        thread_id: thread.id,
        take_back: false,
    };
    client.ok(interrupt).await.unwrap();
    statuses_until(&mut watcher, thread.id, ThreadStatus::Idle).await;
    // Whether the folder is a repository or not, it's past the agent now.
    if let Err(error) = client.ok(create).await {
        assert!(!error.message.contains("working"), "{}", error.message);
    }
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
async fn a_goal_lasts_until_it_is_met_or_cleared() {
    let (_dir, host) = start_with(|config| config.harness(FakeHarness::new()));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let clear = || Command::ClearGoal {
        thread_id: thread.id,
    };
    client.ok(clear()).await.unwrap();
    assert!(state.sessions.is_empty(), "nothing to clear");

    client
        .send_message(thread.id, "/goal It works")
        .await
        .unwrap();
    client.follow(&mut state, |s| s.goal.is_some()).await;
    let done = |s: &ThreadState| !s.items.is_empty() && s.active_turn.is_none();
    client.follow(&mut state, done).await;
    assert_eq!(state.goal, None);
    let verdicts: Vec<_> = (state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::GoalChecked(check) => Some(check.verdict),
            _ => None,
        })
        .collect();
    assert_eq!(verdicts, [GoalVerdict::NotMet, GoalVerdict::Met]);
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
async fn a_message_the_agent_answered_cant_be_taken_back() {
    let (_dir, host) = holding("Working on it");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| {
            s.items.len() == 2 && s.items[1].kind == assistant("Working on it")
        })
        .await;
    client.ok(interrupt(thread.id, true)).await.unwrap();
    client.follow(&mut state, turn_done).await;
    assert_eq!(state.items.len(), 2);
    assert_eq!(state.items[1].status, ItemStatus::Interrupted);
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
async fn stop_thread_ends_the_session() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    let stop = Command::StopThread {
        thread_id: thread.id,
    };
    client.ok(stop.clone()).await.unwrap();

    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;

    client.ok(stop.clone()).await.unwrap();
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
    client.ok(stop).await.unwrap();

    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut state, |s| turn_done(s) && s.items.len() == 4)
        .await;
    assert_eq!(state.sessions.len(), 2);
    host.shutdown().await;
}

#[tokio::test]
async fn stopping_mid_turn_answers_once_the_session_has_ended() {
    let (_dir, host) = holding("Working");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_some()).await;

    client
        .ok(Command::StopThread {
            thread_id: thread.id,
        })
        .await
        .unwrap();
    let mut late = Client::connect(&host).await;
    let snapshot = late.subscribe().await;
    assert_eq!(snapshot.threads[0].status, ThreadStatus::Idle);
    late.subscribe_thread(thread.id, None).await;
    let stopped = late.thread_snapshot().await;
    assert_eq!(stopped.active_turn, None);
    assert_eq!(stopped.items[1].status, ItemStatus::Interrupted);
    assert_eq!(stopped.sessions[0].end_reason, Some(EndReason::Stopped));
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
async fn a_message_brings_an_archived_thread_back() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    let archived = client.archive_thread(thread.id, true).await.unwrap();
    assert!(archived.archived);

    client.send_message(thread.id, "hi").await.unwrap();
    let state = client.subscribe().await;
    assert!(!state.threads[0].archived);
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
async fn lists_the_harnesses() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    match client.request(Command::ListHarnesses).await.unwrap() {
        protocol::Reply::Harnesses { harnesses } => {
            assert_eq!(harnesses, [FakeHarness::new().info()]);
        }
        other => panic!("expected harnesses, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn generates_text() {
    let (_dir, host) = fake("Done");
    let mut client = Client::connect(&host).await;
    let generate = |harness: HarnessId, prompt: &str| Command::GenerateText {
        harness,
        model: None,
        prompt: prompt.into(),
    };
    match client.request(generate(FakeHarness::id(), "a title")).await {
        Ok(protocol::Reply::Text { text }) => assert_eq!(text, FakeHarness::DEFAULT_GENERATED),
        other => panic!("expected text, got {other:?}"),
    }
    let error = (client.request(generate(FakeHarness::id(), "  ")).await).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    let error = (client.request(generate(HarnessId::CODEX, "a title")).await).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn lists_a_harness_s_skills_for_a_project() {
    let skill = Skill {
        name: "deploy".into(),
        description: Some("Ships it".into()),
        scope: SkillScope::Project,
    };
    let skills = vec![skill.clone()];
    let (_dir, host) =
        start_with(move |config| config.harness(FakeHarness::new().with_skills(skills)));
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let list = |harness: HarnessId, project_id| Command::ListSkills {
        harness,
        project_id,
    };
    match client.request(list(FakeHarness::id(), project.id)).await {
        Ok(Reply::Skills { skills }) => assert_eq!(skills, [skill]),
        other => panic!("expected skills, got {other:?}"),
    }
    let error = (client
        .request(list(FakeHarness::id(), ProjectId::generate()))
        .await)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    let error = (client.request(list(HarnessId::CODEX, project.id)).await).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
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
async fn hiding_the_project_stops_its_threads_and_keeps_them() {
    let (_dir, host) = holding("Working");
    let mut client = Client::connect(&host).await;
    let (root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_some()).await;

    let project_id = thread.project_id;
    client
        .ok(Command::HideProject { project_id })
        .await
        .unwrap();
    // Without the thread events the first one is subscribed to.
    let mut client = Client::connect(&host).await;
    client.create_project(root.path()).await.unwrap();
    let back = client.subscribe().await.threads;
    assert_eq!(back[0].id, thread.id);
    assert_eq!(back[0].status, ThreadStatus::Idle);

    client.subscribe_thread(thread.id, None).await;
    let state = client.thread_snapshot().await;
    assert!(state.active_turn.is_none());
    assert!(!state.items.is_empty());
    assert!(state.sessions.iter().all(|s| s.ended_at.is_some()));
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
