mod common;

use std::sync::Arc;

use common::*;
use host::{FakeHarness, FakeSessions, Host};
use protocol::{
    Command, Effort, ErrorCode, ForkedFrom, Handoff, HandoffReason, HarnessId, HostEvent, Item,
    ItemKind, ItemStatus, RunConfig, Thread, ThreadEvent, ThreadId, ThreadState, ThreadStatus,
    TurnId,
};
use tempfile::TempDir;

const OTHER: &str = "other";

struct Setup {
    host: Host,
    client: Client,
    fake: Arc<FakeSessions>,
    other: Arc<FakeSessions>,
    _dir: TempDir,
}

async fn setup(fake: FakeHarness, other: FakeHarness) -> Setup {
    let other = other.with_id(OTHER);
    let (fake_sessions, other_sessions) = (fake.sessions(), other.sessions());
    let (dir, host) = start_with(move |config| config.harness(fake).harness(other));
    let client = Client::connect(&host).await;
    Setup {
        host,
        client,
        fake: fake_sessions,
        other: other_sessions,
        _dir: dir,
    }
}

async fn plain() -> Setup {
    setup(
        FakeHarness::with_reply("From fake."),
        FakeHarness::with_reply("From other."),
    )
    .await
}

fn other() -> HarnessId {
    HarnessId::new(OTHER)
}

fn turn_done(state: &ThreadState) -> bool {
    state.active_turn.is_none()
        && (state.items.last()).is_some_and(|item| {
            item.status != ItemStatus::InProgress
                && matches!(item.kind, ItemKind::AssistantMessage { .. })
        })
}

fn handoffs(state: &ThreadState) -> Vec<&Handoff> {
    (state.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::Handoff(handoff) => Some(handoff),
            _ => None,
        })
        .collect()
}

fn kinds(state: &ThreadState) -> Vec<&'static str> {
    (state.items.iter())
        .map(|item| match &item.kind {
            ItemKind::UserMessage { .. } => "user",
            ItemKind::AssistantMessage { .. } => "assistant",
            ItemKind::Handoff(_) => "handoff",
            ItemKind::Error { .. } => "error",
            _ => "other",
        })
        .collect()
}

async fn say(client: &mut Client, state: &mut ThreadState, text: &str) {
    client.send_message(state.thread_id, text).await.unwrap();
    client
        .follow(state, |s| {
            turn_done(s) && s.items.iter().any(|item| says(item, text))
        })
        .await;
}

fn says(item: &Item, wanted: &str) -> bool {
    matches!(&item.kind, ItemKind::UserMessage { content } if *content == text(wanted))
}

async fn switch(client: &mut Client, thread_id: ThreadId, harness: HarnessId) -> Thread {
    let command = Command::SetThreadHarness {
        thread_id,
        harness,
        config: RunConfig::default(),
    };
    client.thread_request(command).await.unwrap()
}

fn fork_of(from: ForkedFrom, harness: HarnessId) -> Command {
    Command::ForkThread {
        thread_id: ThreadId::generate(),
        from,
        harness,
        title: None,
        config: RunConfig::default(),
        worktree: false,
        worktree_options: None,
    }
}

async fn open(client: &mut Client, thread_id: ThreadId) -> ThreadState {
    client.subscribe_thread(thread_id, None).await;
    client.thread_snapshot().await
}

#[tokio::test]
async fn switching_tells_each_agent_what_it_missed() {
    let Setup {
        host,
        mut client,
        fake,
        other: others,
        _dir,
    } = plain().await;
    let (_root, thread) = fake_thread(&mut client).await;
    let mut state = open(&mut client, thread.id).await;
    say(&mut client, &mut state, "one").await;

    let switched = switch(&mut client, thread.id, other()).await;
    assert_eq!(switched.harness, other());
    say(&mut client, &mut state, "two").await;
    assert_eq!(
        kinds(&state),
        ["user", "assistant", "handoff", "user", "assistant"]
    );
    let shown = handoffs(&state)[0];
    assert_eq!(shown.reason, HandoffReason::Switched);
    assert_eq!((&shown.from, &shown.to), (&FakeHarness::id(), &other()));
    assert_eq!(state.sessions[1].harness, other());
    let told = others.histories()[0].clone().unwrap();
    assert!(told.contains("was with Fake until now"), "{told}");
    assert!(told.contains("User: one\n\nAssistant: From fake."));
    assert!(!told.contains("two"), "only the new message has it");

    say(&mut client, &mut state, "three").await;
    assert_eq!(others.histories()[1], None, "it was there");

    switch(&mut client, thread.id, FakeHarness::id()).await;
    say(&mut client, &mut state, "four").await;
    let conversation = state.sessions[0].harness_session_id.clone();
    assert_eq!(
        fake.opened(),
        [(None, false), (conversation, false)],
        "it goes on with its own conversation"
    );
    let told = fake.histories()[1].clone().unwrap();
    assert!(told.contains("since your last reply"), "{told}");
    assert!(!told.contains("User: one"));
    assert!(told.contains("User: two\n\nAssistant: From other.\n\nUser: three"));
    assert_eq!(handoffs(&state).len(), 2);
    host.shutdown().await;
}

fn running(model: &str) -> RunConfig {
    RunConfig {
        model: Some(model.into()),
        ..RunConfig::default()
    }
}

async fn pick(client: &mut Client, thread_id: ThreadId, model: &str) {
    let config = running(model);
    let command = Command::SetThreadConfig { thread_id, config };
    client.thread_request(command).await.unwrap();
}

#[tokio::test]
async fn each_model_of_an_agent_has_its_own_conversation() {
    let mut s = plain().await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    pick(&mut s.client, thread.id, "large").await;
    let mut state = open(&mut s.client, thread.id).await;
    say(&mut s.client, &mut state, "one").await;

    pick(&mut s.client, thread.id, "small").await;
    say(&mut s.client, &mut state, "two").await;
    let shown = handoffs(&state)[0];
    assert_eq!(shown.reason, HandoffReason::Switched);
    assert_eq!((&shown.from, &shown.to), (&thread.harness, &thread.harness));
    assert_eq!(shown.from_model.as_deref(), Some("large"));
    assert_eq!(shown.to_model.as_deref(), Some("small"));
    let told = s.fake.histories()[1].clone().unwrap();
    assert!(told.contains("was with large (Fake) until now"), "{told}");
    assert!(told.contains("User: one"));

    pick(&mut s.client, thread.id, "large").await;
    say(&mut s.client, &mut state, "three").await;
    let conversation = state.sessions[0].harness_session_id.clone();
    let opened = [(None, false), (None, false), (conversation.clone(), false)];
    assert_eq!(s.fake.opened(), opened, "back to its own, cached one");
    let told = s.fake.histories()[2].clone().unwrap();
    assert!(told.contains("User: two") && !told.contains("User: one"));

    // A new thread copies the conversation only for the model that had it.
    let from = ForkedFrom {
        thread_id: thread.id,
        turn_id: state.items.last().unwrap().turn_id.unwrap(),
    };
    for (model, copied) in [("large", true), ("small", false)] {
        let mut command = fork_of(from, FakeHarness::id());
        if let Command::ForkThread { config, .. } = &mut command {
            *config = running(model);
        }
        let fork = s.client.thread_request(command).await.unwrap();
        let mut forked = open(&mut s.client, fork.id).await;
        say(&mut s.client, &mut forked, "four").await;
        let opened = s.fake.opened().last().cloned().unwrap();
        assert_eq!(opened, (conversation.clone().filter(|_| copied), copied));
        let shown = handoffs(&forked)[0];
        assert_eq!(shown.native, copied);
        assert_eq!(shown.from_model.as_deref(), Some("large"));
        assert_eq!(shown.to_model.as_deref(), Some(model));
    }
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_switch_during_a_turn_waits_for_the_next_message() {
    let mut s = setup(FakeHarness::new().holding(), FakeHarness::new()).await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    let mut state = open(&mut s.client, thread.id).await;
    s.client.send_message(thread.id, "one").await.unwrap();
    s.client
        .follow(&mut state, |state| state.items.len() == 2)
        .await;
    switch(&mut s.client, thread.id, other()).await;
    let interrupt = Command::Interrupt {
        thread_id: thread.id,
        take_back: false,
    };
    s.client.ok(interrupt).await.unwrap();
    s.client
        .follow(&mut state, |state| state.active_turn.is_none())
        .await;
    assert_eq!(s.other.started(), 0);
    say(&mut s.client, &mut state, "two").await;
    assert_eq!(s.other.started(), 1);
    let told = s.other.histories()[0].clone().unwrap();
    assert!(told.contains("[cut short]"), "{told}");
    s.host.shutdown().await;
}

#[tokio::test]
async fn an_unknown_harness_cant_take_over() {
    let mut s = plain().await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    let command = Command::SetThreadHarness {
        thread_id: thread.id,
        harness: HarnessId::new("nope"),
        config: RunConfig::default(),
    };
    let error = s.client.thread_request(command).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_message_taken_back_takes_its_handoff_along() {
    let mut s = setup(FakeHarness::new(), FakeHarness::new().silent()).await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    let mut state = open(&mut s.client, thread.id).await;
    say(&mut s.client, &mut state, "one").await;
    switch(&mut s.client, thread.id, other()).await;
    s.client.send_message(thread.id, "two").await.unwrap();
    s.client
        .follow(&mut state, |state| state.items.len() == 4)
        .await;
    let interrupt = Command::Interrupt {
        thread_id: thread.id,
        take_back: true,
    };
    s.client.ok(interrupt).await.unwrap();
    s.client
        .follow(&mut state, |state| state.active_turn.is_none())
        .await;
    assert_eq!(kinds(&state), ["user", "assistant"]);

    s.client.send_message(thread.id, "three").await.unwrap();
    s.client
        .follow(&mut state, |state| state.items.len() == 4)
        .await;
    assert!(s.other.histories()[1].is_some(), "told again");
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_fork_with_the_same_agent_copies_its_conversation() {
    let mut s = plain().await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    let mut state = open(&mut s.client, thread.id).await;
    say(&mut s.client, &mut state, "one").await;
    let from = ForkedFrom {
        thread_id: thread.id,
        turn_id: state.items[0].turn_id.unwrap(),
    };
    let conversation = state.sessions[0].harness_session_id.clone();

    let command = fork_of(from, FakeHarness::id());
    let fork = s.client.thread_request(command.clone()).await.unwrap();
    assert_eq!(fork.forked_from, Some(from));
    assert_eq!(fork.project_id, thread.project_id);
    assert_eq!(fork.title, thread.title);
    let again = s.client.thread_request(command).await.unwrap();
    assert_eq!(again.id, fork.id, "a retry finds it");

    let mut forked = open(&mut s.client, fork.id).await;
    assert!(forked.items.is_empty());
    say(&mut s.client, &mut forked, "two").await;
    assert_eq!(s.fake.opened()[1], (conversation.clone(), true));
    assert_eq!(s.fake.histories()[1], None, "its copy has it all");
    let shown = handoffs(&forked)[0];
    assert!(shown.native);
    assert_eq!(shown.reason, HandoffReason::Forked);
    assert_ne!(forked.sessions[0].harness_session_id, conversation);

    // The copy is the thread's own from here on.
    let set = Command::SetThreadConfig {
        thread_id: fork.id,
        config: RunConfig {
            effort: Some(Effort::Low),
            ..RunConfig::default()
        },
    };
    s.client.thread_request(set).await.unwrap();
    say(&mut s.client, &mut forked, "three").await;
    let copy = forked.sessions[0].harness_session_id.clone();
    assert_eq!(s.fake.opened()[2], (copy, false));
    assert_eq!(s.fake.histories()[2], None);
    assert_eq!(handoffs(&forked).len(), 1);
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_fork_with_another_agent_is_told_the_conversation() {
    let mut s = plain().await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    let mut state = open(&mut s.client, thread.id).await;
    say(&mut s.client, &mut state, "one").await;
    say(&mut s.client, &mut state, "two").await;
    let turn = |state: &ThreadState, item: usize| state.items[item].turn_id.unwrap();

    let from = ForkedFrom {
        thread_id: thread.id,
        turn_id: turn(&state, 2),
    };
    let command = fork_of(from, other());
    let fork = s.client.thread_request(command).await.unwrap();
    let mut forked = open(&mut s.client, fork.id).await;
    say(&mut s.client, &mut forked, "three").await;
    let told = s.other.histories()[0].clone().unwrap();
    assert!(told.contains("continues another one"), "{told}");
    assert!(told.contains("User: one") && told.contains("User: two"));
    let shown = handoffs(&forked)[0];
    assert_eq!(shown.reason, HandoffReason::Forked);
    assert!(!shown.native);

    // A fork of the fork, back with the first agent.
    let from = ForkedFrom {
        thread_id: fork.id,
        turn_id: turn(&forked, 2),
    };
    let command = fork_of(from, FakeHarness::id());
    let second = s.client.thread_request(command).await.unwrap();
    let mut forked = open(&mut s.client, second.id).await;
    say(&mut s.client, &mut forked, "four").await;
    let told = s.fake.histories().last().cloned().flatten().unwrap();
    assert!(told.contains("User: one") && told.contains("User: three"));

    // From an earlier turn the agent's own conversation knows too much to copy.
    let from = ForkedFrom {
        thread_id: thread.id,
        turn_id: turn(&state, 0),
    };
    let command = fork_of(from, FakeHarness::id());
    let third = s.client.thread_request(command).await.unwrap();
    let mut forked = open(&mut s.client, third.id).await;
    say(&mut s.client, &mut forked, "five").await;
    assert_eq!(s.fake.opened().last(), Some(&(None, false)));
    let told = s.fake.histories().last().cloned().flatten().unwrap();
    assert!(told.contains("User: one") && !told.contains("User: two"));
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_fork_needs_a_turn_that_is_over() {
    let mut s = setup(FakeHarness::new().holding(), FakeHarness::new()).await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    let mut state = open(&mut s.client, thread.id).await;
    s.client.send_message(thread.id, "one").await.unwrap();
    s.client
        .follow(&mut state, |state| state.items.len() == 2)
        .await;
    let from = |turn_id| ForkedFrom {
        thread_id: thread.id,
        turn_id,
    };
    let running = fork_of(from(state.items[0].turn_id.unwrap()), FakeHarness::id());
    let error = s.client.thread_request(running).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    let unknown = fork_of(from(TurnId::generate()), FakeHarness::id());
    let error = s.client.thread_request(unknown).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_lost_conversation_is_restored_from_the_thread() {
    let mut s = setup(
        FakeHarness::with_reply("From fake.").forgetful(),
        FakeHarness::new(),
    )
    .await;
    let (_root, thread) = fake_thread(&mut s.client).await;
    let mut state = open(&mut s.client, thread.id).await;
    say(&mut s.client, &mut state, "one").await;
    let stop = Command::StopThread {
        thread_id: thread.id,
    };
    s.client.ok(stop).await.unwrap();
    s.client
        .follow(&mut state, |state| state.sessions[0].ended_at.is_some())
        .await;

    let mut watcher = Client::connect(&s.host).await;
    watcher.subscribe().await;
    s.client.send_message(thread.id, "two").await.unwrap();
    let events = s
        .client
        .follow(&mut state, |state| {
            turn_done(state) && state.items.len() == 5
        })
        .await;
    assert_eq!(
        kinds(&state),
        ["user", "assistant", "handoff", "user", "assistant"]
    );
    assert!(
        (events.iter()).any(|event| matches!(event, ThreadEvent::TurnWithdrawn { .. })),
        "the first try is gone"
    );
    let shown = handoffs(&state)[0];
    assert_eq!(shown.reason, HandoffReason::Lost);
    let told = s.fake.histories()[1].clone().unwrap();
    assert!(told.contains("an earlier session of yours"), "{told}");
    assert!(told.contains("User: one\n\nAssistant: From fake."));
    let opened: Vec<bool> = (s.fake.opened().iter())
        .map(|(resume, _)| resume.is_some())
        .collect();
    assert_eq!(opened, [false, true, false]);

    // It never looked done in between.
    let mut statuses = Vec::new();
    while statuses.last() != Some(&ThreadStatus::Idle) {
        if let HostEvent::ThreadUpdated(thread) = watcher.event().await {
            statuses.push(thread.status);
        }
    }
    assert_eq!(statuses, [ThreadStatus::Running, ThreadStatus::Idle]);
    s.host.shutdown().await;
}
