mod common;

use std::{collections::HashMap, sync::Arc, time::Duration};

use common::*;
use host::{AutoCompact, FakeHarness, FakeSessions, Host};
use protocol::{
    Access, Command, EndReason, ErrorCode, ItemStatus, NewSession, ProjectId, RunConfig, ThreadId,
    ThreadState,
};
use tempfile::TempDir;

fn fake(harness: FakeHarness) -> (TempDir, Host, Arc<FakeSessions>) {
    let sessions = harness.sessions();
    let (dir, host) = start_with(move |config| config.harness(harness));
    (dir, host, sessions)
}

fn turn_done(state: &ThreadState) -> bool {
    state.active_turn.is_none()
        && state.usage.input_tokens > 0
        && (state.items.iter()).all(|i| i.status != ItemStatus::InProgress)
}

fn model(model: &str) -> RunConfig {
    RunConfig {
        model: Some(model.into()),
        ..RunConfig::default()
    }
}

async fn running(sessions: &FakeSessions, count: usize) {
    tokio::time::timeout(TIMEOUT, async {
        while sessions.running() != count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} are running, not {count}", sessions.running()));
}

async fn prepare(client: &mut Client, thread_id: ThreadId) {
    let command = Command::PrepareSession {
        thread_id,
        new: None,
        suggest: false,
    };
    client.ok(command).await.unwrap();
}

async fn prepare_new(
    client: &mut Client,
    thread_id: ThreadId,
    project_id: ProjectId,
    config: RunConfig,
) {
    let new = Some(NewSession {
        project_id,
        harness: FakeHarness::id(),
        config,
    });
    let command = Command::PrepareSession {
        thread_id,
        new,
        suggest: false,
    };
    client.ok(command).await.unwrap();
}

async fn set_config(client: &mut Client, thread_id: ThreadId, config: RunConfig) {
    let command = Command::SetThreadConfig { thread_id, config };
    client.thread_request(command).await.unwrap();
}

#[tokio::test]
async fn the_message_goes_to_the_session_started_for_it() {
    let (_dir, host, sessions) = fake(FakeHarness::new());
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    set_config(&mut client, thread.id, model("fake-large")).await;

    prepare(&mut client, thread.id).await;
    prepare(&mut client, thread.id).await;
    assert_eq!(sessions.started(), 1);
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    assert_eq!(state, ThreadState::new(thread.id), "it leaves no trace");

    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;
    assert_eq!(sessions.started(), 1);
    assert_eq!(state.sessions.len(), 1);
    assert_eq!(state.sessions[0].model.as_deref(), Some("fake-large"));

    prepare(&mut client, thread.id).await;
    assert_eq!(sessions.started(), 1, "its session is still up");
    host.shutdown().await;
}

#[tokio::test]
async fn a_drafts_session_is_taken_by_the_thread_it_becomes() {
    let (_dir, host, sessions) = fake(FakeHarness::new());
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let thread_id = ThreadId::generate();
    prepare_new(&mut client, thread_id, project.id, RunConfig::default()).await;
    assert_eq!(sessions.started(), 1);
    assert!(client.subscribe().await.threads.is_empty());

    let create = Command::CreateThread {
        project_id: project.id,
        harness: FakeHarness::id(),
        title: None,
        worktree: false,
        config: RunConfig::default(),
        thread_id: Some(thread_id),
        worktree_options: None,
    };
    client.thread_request(create).await.unwrap();
    client.subscribe_thread(thread_id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread_id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;
    assert_eq!(sessions.started(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn another_model_needs_another_session() {
    let (_dir, host, sessions) = fake(FakeHarness::new());
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    prepare(&mut client, thread.id).await;
    set_config(&mut client, thread.id, model("fake-large")).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;
    assert_eq!(sessions.started(), 2);
    assert_eq!(state.sessions.len(), 1);
    assert_eq!(state.sessions[0].model.as_deref(), Some("fake-large"));
    running(&sessions, 1).await;

    // One that's up on the old model goes while the next message is written.
    set_config(&mut client, thread.id, model("fake-small")).await;
    prepare(&mut client, thread.id).await;
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
    assert_eq!(sessions.started(), 3);
    running(&sessions, 1).await;
    host.shutdown().await;
}

#[tokio::test]
async fn access_changed_since_applies_to_the_waiting_session() {
    let (_dir, host, sessions) = fake(FakeHarness::new().asking());
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    let access = |access| RunConfig {
        access: Some(access),
        ..RunConfig::default()
    };
    set_config(&mut client, thread.id, access(Access::FullAccess)).await;
    prepare(&mut client, thread.id).await;
    set_config(&mut client, thread.id, access(Access::Supervised)).await;

    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| !s.pending_approvals.is_empty())
        .await;
    assert_eq!(sessions.started(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn a_waiting_session_ends_with_its_thread_or_project() {
    let (_dir, host, sessions) = fake(FakeHarness::new());
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;

    prepare(&mut client, thread.id).await;
    running(&sessions, 1).await;
    let stop = Command::StopThread {
        thread_id: thread.id,
    };
    client.ok(stop).await.unwrap();
    running(&sessions, 0).await;

    prepare(&mut client, thread.id).await;
    running(&sessions, 1).await;
    client.archive_thread(thread.id, true).await.unwrap();
    running(&sessions, 0).await;

    let draft = ThreadId::generate();
    prepare_new(&mut client, draft, thread.project_id, RunConfig::default()).await;
    running(&sessions, 1).await;
    let remove = Command::RemoveProject {
        project_id: thread.project_id,
    };
    client.ok(remove).await.unwrap();
    running(&sessions, 0).await;

    let gone = Command::PrepareSession {
        thread_id: draft,
        new: Some(NewSession {
            project_id: thread.project_id,
            harness: FakeHarness::id(),
            config: RunConfig::default(),
        }),
        suggest: false,
    };
    let error = client.ok(gone).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
}

#[tokio::test]
async fn only_the_latest_few_wait() {
    let (_dir, host, sessions) = fake(FakeHarness::new());
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    for _ in 0..5 {
        let draft = ThreadId::generate();
        prepare_new(&mut client, draft, project.id, RunConfig::default()).await;
    }
    assert_eq!(sessions.started(), 5);
    running(&sessions, 3).await;
    host.shutdown().await;
    running(&sessions, 0).await;
}

#[tokio::test]
async fn a_running_turn_needs_nothing_prepared() {
    let (_dir, host, sessions) = fake(FakeHarness::new().holding());
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.send_message(thread.id, "hi").await.unwrap();
    set_config(&mut client, thread.id, model("fake-large")).await;
    prepare(&mut client, thread.id).await;
    assert_eq!(sessions.started(), 1);
    assert_eq!(sessions.running(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn a_new_compaction_point_reaches_open_threads() {
    let (_dir, host, sessions) = fake(FakeHarness::new());
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "hi").await.unwrap();
    client.follow(&mut state, turn_done).await;
    prepare(&mut client, thread.id).await;
    assert_eq!(sessions.started(), 1, "nothing changed");

    host.set_auto_compact(HashMap::from([(
        FakeHarness::id(),
        AutoCompact::At(200_000),
    )]));
    for _ in 0..100 {
        prepare(&mut client, thread.id).await;
        if sessions.started() == 2 {
            prepare(&mut client, thread.id).await;
            assert_eq!(sessions.started(), 2, "the new one fits");
            return host.shutdown().await;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never changed");
}

#[tokio::test]
async fn a_session_that_doesnt_suggest_makes_way_for_one_that_does() {
    let (_dir, host, sessions) = fake(FakeHarness::new().suggesting("Run the tests"));
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    let prepare = |suggest| Command::PrepareSession {
        thread_id: thread.id,
        new: None,
        suggest,
    };
    let send = |suggest| Command::SendMessage {
        thread_id: thread.id,
        content: text("hi"),
        message_id: None,
        steer: false,
        suggest,
    };
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.ok(prepare(false)).await.unwrap();
    client.ok(prepare(true)).await.unwrap();
    assert_eq!(sessions.started(), 2);
    running(&sessions, 1).await;
    client.ok(send(true)).await.unwrap();
    client.follow(&mut state, |s| s.suggestion.is_some()).await;
    assert_eq!(sessions.started(), 2);
    client.ok(prepare(true)).await.unwrap();
    assert_eq!(sessions.started(), 2, "its session is still up");

    client.ok(send(false)).await.unwrap();
    client
        .follow(&mut state, |s| turn_done(s) && s.items.len() == 4)
        .await;
    assert_eq!(sessions.started(), 3);
    assert_eq!(state.sessions.len(), 2);
    assert_eq!(state.suggestion, None);
    host.shutdown().await;
}
