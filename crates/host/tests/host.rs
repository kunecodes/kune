mod common;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use common::*;
use host::{FakeHarness, Store};
use identity::Identity;
use protocol::{
    ClientMessage, Command, ContentBlock, EndReason, ErrorCode, HarnessId, HostEvent, HostMessage,
    Project, ProjectId, ProtocolVersion, Reply, Seq, Session, SessionId, Stream, Thread,
    ThreadEvent, ThreadId, ThreadStatus, Timestamp, TurnId,
};

#[tokio::test]
async fn handshake_welcomes_with_host_identity() {
    let (dir, host) = start();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let mut conn = host.connect();
    send(&conn, hello(ProtocolVersion::CURRENT)).await;
    match recv(&mut conn).await {
        HostMessage::Welcome {
            version,
            host_id,
            host_name,
            ..
        } => {
            assert_eq!(version, ProtocolVersion::CURRENT);
            assert_eq!(host_id, identity.id());
            assert_eq!(host_name, identity.name());
        }
        other => panic!("expected welcome, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn rejects_incompatible_version() {
    let (_dir, host) = start();
    let mut conn = host.connect();
    let version = ProtocolVersion {
        major: ProtocolVersion::CURRENT.major + 1,
        minor: 0,
    };
    send(&conn, hello(version)).await;
    match recv(&mut conn).await {
        HostMessage::Rejected { error } => assert_eq!(error.code, ErrorCode::VersionMismatch),
        other => panic!("expected rejected, got {other:?}"),
    }
    assert!(conn.rx.recv().await.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn rejects_messages_before_hello() {
    let (_dir, host) = start();
    let mut conn = host.connect();
    send(&conn, ClientMessage::Ping).await;
    match recv(&mut conn).await {
        HostMessage::Rejected { error } => assert_eq!(error.code, ErrorCode::InvalidRequest),
        other => panic!("expected rejected, got {other:?}"),
    }
    assert!(conn.rx.recv().await.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn answers_requests_and_pings() {
    let (_dir, host) = start();
    let mut conn = connect(&host).await;

    let Reply::Harnesses { harnesses } = request(&mut conn, Command::ListHarnesses).await.unwrap()
    else {
        panic!("expected harnesses");
    };
    let ids: Vec<_> = harnesses
        .iter()
        .map(|h| (h.id.clone(), h.available))
        .collect();
    assert_eq!(
        ids,
        [
            (HarnessId::CLAUDE_CODE, false),
            (host::FakeHarness::id(), true)
        ]
    );

    let err = request(&mut conn, Command::Unknown).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unsupported);

    send(&conn, ClientMessage::Ping).await;
    assert_eq!(recv(&mut conn).await, HostMessage::Pong);

    host.shutdown().await;
}

#[tokio::test]
async fn subscribers_get_a_snapshot_then_events() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let snapshot = host_snapshot(&mut conn, None).await;
    assert!(snapshot.projects.is_empty());

    let (result, events) = request_with(
        &mut conn,
        Command::CreateProject {
            root: repo(dir.path()).to_str().unwrap().into(),
            name: Some("Kune".into()),
        },
    )
    .await;
    let Reply::Project { project } = result.unwrap() else {
        panic!("expected a project");
    };
    assert_eq!(project.name, "Kune");

    let event = match events.into_iter().next() {
        Some(event) => event,
        None => recv(&mut conn).await,
    };
    assert_eq!(
        event,
        HostMessage::HostEvent {
            seq: snapshot.seq.next(),
            event: HostEvent::ProjectAdded(project),
        }
    );
    host.shutdown().await;
}

#[tokio::test]
async fn projects_use_the_repo_root_and_folder_name() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let repo = repo(dir.path());
    let sub = repo.join("src/deep");
    std::fs::create_dir_all(&sub).unwrap();

    let project = create_project(&mut conn, &sub).await;
    assert_eq!(
        Path::new(project.root.as_str()),
        repo.canonicalize().unwrap()
    );
    assert_eq!(project.name, "repo");

    let err = request(
        &mut conn,
        Command::CreateProject {
            root: repo.to_str().unwrap().into(),
            name: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn projects_and_threads_persist_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, &repo(dir.path())).await;
    let thread = create_thread(&mut conn, &project, true).await;
    let renamed = Command::RenameThread {
        thread_id: thread.id,
        title: "Renamed".into(),
    };
    request(&mut conn, renamed).await.unwrap();
    let before = host_snapshot(&mut conn, None).await;
    host.shutdown().await;

    let host = start_in(dir.path());
    let mut conn = connect(&host).await;
    // A `since` from the previous run never matches, so it gets a snapshot.
    let after = host_snapshot(&mut conn, Some(before.seq)).await;
    assert_eq!(after.projects, before.projects);
    assert_eq!(after.threads, before.threads);
    assert_eq!(after.threads[0].title, "Renamed");
    assert!(after.seq > before.seq);
    host.shutdown().await;
}

#[tokio::test]
async fn reconnects_replay_recent_host_events() {
    let (dir, host) = start();
    let mut first = connect(&host).await;
    let snapshot = host_snapshot(&mut first, None).await;
    drop(first);

    let mut other = connect(&host).await;
    let project = create_project(&mut other, &repo(dir.path())).await;
    let thread = create_thread(&mut other, &project, false).await;

    let mut again = connect(&host).await;
    subscribe(&mut again, Stream::Host, Some(snapshot.seq)).await;
    assert_eq!(
        recv(&mut again).await,
        HostMessage::HostEvent {
            seq: snapshot.seq.next(),
            event: HostEvent::ProjectAdded(project),
        }
    );
    assert_eq!(
        recv(&mut again).await,
        HostMessage::HostEvent {
            seq: snapshot.seq.next().next(),
            event: HostEvent::ThreadCreated(thread),
        }
    );

    let mut stale = connect(&host).await;
    let state = host_snapshot(&mut stale, Some(Seq(snapshot.seq.0 - 1))).await;
    assert_eq!(state.threads.len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn removing_a_project_removes_its_threads() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let repo = repo(dir.path());
    let project = create_project(&mut conn, &repo).await;
    create_thread(&mut conn, &project, false).await;
    let thread = create_thread(&mut conn, &project, true).await;
    let worktree = PathBuf::from(thread.worktree.unwrap().path.as_str());
    let remove = Command::RemoveProject {
        project_id: project.id,
    };
    assert_eq!(request(&mut conn, remove).await.unwrap(), Reply::Ok);
    assert!(!worktree.exists());
    assert!(!worktree.parent().unwrap().exists());
    assert_eq!(
        git(&repo, &["worktree", "list"]).unwrap().lines().count(),
        1
    );
    let state = host_snapshot(&mut conn, None).await;
    assert!(state.projects.is_empty());
    assert!(state.threads.is_empty());
    host.shutdown().await;

    let host = start_in(dir.path());
    let mut conn = connect(&host).await;
    let state = host_snapshot(&mut conn, None).await;
    assert!(state.projects.is_empty() && state.threads.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn worktree_threads_get_their_own_branch_outside_the_repo() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let repo = repo(dir.path());
    let project = create_project(&mut conn, &repo).await;

    let plain = create_thread(&mut conn, &project, false).await;
    assert_eq!(plain.worktree, None);

    let thread = create_thread(&mut conn, &project, true).await;
    let worktree = thread.worktree.clone().unwrap();
    let path = PathBuf::from(worktree.path.as_str());
    assert_eq!(
        path,
        dir.path()
            .join("worktrees")
            .join(project.id.to_string())
            .join(thread.id.to_string())
    );
    assert!(!path.starts_with(&repo));
    assert!(worktree.branch.starts_with("kune/"));
    assert_eq!(worktree.branch.len(), "kune/".len() + 8);
    assert_eq!(
        git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(),
        worktree.branch
    );

    let other = create_thread(&mut conn, &project, true).await;
    assert_ne!(other.worktree.unwrap().branch, worktree.branch);
    host.shutdown().await;
}

#[tokio::test]
async fn archiving_removes_the_worktree_but_keeps_the_branch() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let repo = repo(dir.path());
    let project = create_project(&mut conn, &repo).await;
    let thread = create_thread(&mut conn, &project, true).await;
    let worktree = thread.worktree.unwrap();
    let path = PathBuf::from(worktree.path.as_str());
    let archive = |archived| Command::ArchiveThread {
        thread_id: thread.id,
        archived,
    };

    let Reply::Thread { thread: archived } = request(&mut conn, archive(true)).await.unwrap()
    else {
        panic!("expected a thread");
    };
    assert!(archived.archived);
    assert!(!path.exists());
    let branch_ref = format!("refs/heads/{}", worktree.branch);
    git(&repo, &["rev-parse", "--verify", &branch_ref]).unwrap();

    request(&mut conn, archive(false)).await.unwrap();
    assert_eq!(
        git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(),
        worktree.branch
    );
    host.shutdown().await;
}

#[tokio::test]
async fn archiving_keeps_a_worktree_with_uncommitted_work() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, &repo(dir.path())).await;
    let thread = create_thread(&mut conn, &project, true).await;
    let notes = PathBuf::from(thread.worktree.unwrap().path.as_str()).join("notes.txt");
    std::fs::write(&notes, "keep me").unwrap();

    let archive = Command::ArchiveThread {
        thread_id: thread.id,
        archived: true,
    };
    let err = request(&mut conn, archive).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);
    assert!(notes.exists());
    let state = host_snapshot(&mut conn, None).await;
    assert!(!state.threads[0].archived);
    host.shutdown().await;
}

#[tokio::test]
async fn worktrees_need_a_commit() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, &empty_repo(dir.path(), "empty")).await;
    let command = Command::CreateThread {
        project_id: project.id,
        harness: HarnessId::CLAUDE_CODE,
        title: None,
        worktree: true,
    };
    let err = request(&mut conn, command).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);
    let state = host_snapshot(&mut conn, None).await;
    assert!(state.threads.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn invalid_commands_are_rejected() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;

    let missing = Command::CreateProject {
        root: dir.path().join("missing").to_str().unwrap().into(),
        name: None,
    };
    let err = request(&mut conn, missing).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidRequest);

    let not_a_repo = dir.path().join("plain");
    std::fs::create_dir(&not_a_repo).unwrap();
    let command = Command::CreateProject {
        root: not_a_repo.to_str().unwrap().into(),
        name: None,
    };
    let err = request(&mut conn, command).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidRequest);
    assert!(
        err.message.ends_with("is not a git repository"),
        "{}",
        err.message
    );

    let project = create_project(&mut conn, &repo(dir.path())).await;
    let duplicate = Command::CreateProject {
        root: project.root.clone(),
        name: None,
    };
    let err = request(&mut conn, duplicate).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);

    let unknown_harness = Command::CreateThread {
        project_id: project.id,
        harness: HarnessId::new("nope"),
        title: None,
        worktree: false,
    };
    let err = request(&mut conn, unknown_harness).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidRequest);

    let unknown_project = Command::RemoveProject {
        project_id: ProjectId::generate(),
    };
    let err = request(&mut conn, unknown_project).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    host.shutdown().await;
}

#[tokio::test]
async fn subscribing_to_a_thread_sends_its_snapshot() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, &repo(dir.path())).await;
    let thread = create_thread(&mut conn, &project, false).await;

    subscribe(
        &mut conn,
        Stream::Thread {
            thread_id: thread.id,
        },
        None,
    )
    .await;
    match recv(&mut conn).await {
        HostMessage::ThreadSnapshot { thread_id, state } => {
            assert_eq!(thread_id, thread.id);
            assert_eq!(state.seq, Seq::ZERO);
        }
        other => panic!("expected a thread snapshot, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn thread_commands_go_to_the_thread() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, &repo(dir.path())).await;
    let thread = create_thread(&mut conn, &project, false).await;
    let send = |thread_id| Command::SendMessage {
        thread_id,
        content: vec![ContentBlock::Text { text: "hi".into() }],
    };

    let err = request(&mut conn, send(ThreadId::generate()))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    // Answered by the thread's actor, which can't start Claude Code here.
    let err = request(&mut conn, send(thread.id)).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);
    assert!(err.message.contains("not installed"), "{}", err.message);

    let archive = Command::ArchiveThread {
        thread_id: thread.id,
        archived: true,
    };
    request(&mut conn, archive).await.unwrap();
    let err = request(&mut conn, send(thread.id)).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

/// A host that crashed mid-turn: the thread's row says `Running` and its session is still open.
#[tokio::test]
async fn sessions_cut_off_by_a_crash_end_as_stopped_and_resume_on_the_next_message() {
    let dir = tempfile::tempdir().unwrap();
    let project = Project {
        id: ProjectId::generate(),
        name: "p".into(),
        root: repo(dir.path()).to_str().unwrap().into(),
        created_at: Timestamp(0),
    };
    let thread = Thread {
        id: ThreadId::generate(),
        project_id: project.id,
        title: "t".into(),
        harness: FakeHarness::id(),
        worktree: None,
        status: ThreadStatus::Running,
        archived: false,
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    };
    let session = Session {
        id: SessionId::generate(),
        thread_id: thread.id,
        harness: FakeHarness::id(),
        harness_session_id: Some("abc".into()),
        model: None,
        started_at: Timestamp(0),
        ended_at: None,
        end_reason: None,
    };
    let store = Store::open(&dir.path().join("host.db")).unwrap();
    store.put_project(&project).unwrap();
    store.put_thread(&thread).unwrap();
    store.put_session(&session).unwrap();
    let events = [
        ThreadEvent::SessionStarted(session.clone()),
        ThreadEvent::TurnStarted {
            turn_id: TurnId::generate(),
            session_id: session.id,
            at: Timestamp(0),
        },
    ];
    for (seq, event) in (1..).zip(&events) {
        store
            .append_event(thread.id, Seq(seq), event, Timestamp(0))
            .unwrap();
    }
    drop(store);

    let fake = Arc::new(FakeHarness::new());
    let host = start_with(dir.path(), fake.clone());
    let mut conn = connect(&host).await;
    let state = host_snapshot(&mut conn, None).await;
    assert_eq!(state.threads[0].status, ThreadStatus::Idle);
    subscribe(
        &mut conn,
        Stream::Thread {
            thread_id: thread.id,
        },
        None,
    )
    .await;
    let state = loop {
        if let HostMessage::ThreadSnapshot { state, .. } = recv(&mut conn).await {
            break state;
        }
    };
    assert_eq!(state.seq, Seq(3));
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
    assert!(state.active_turn.is_none());
    assert!(fake.starts().is_empty(), "nothing restarts on its own");

    let send = Command::SendMessage {
        thread_id: thread.id,
        content: vec![ContentBlock::Text { text: "hi".into() }],
    };
    request(&mut conn, send).await.unwrap();
    assert_eq!(fake.starts()[0].resume.as_deref(), Some("abc"));
    host.shutdown().await;

    let store = Store::open(&dir.path().join("host.db")).unwrap();
    assert_eq!(store.threads().unwrap()[0].status, ThreadStatus::Idle);
}

#[tokio::test]
async fn shutdown_closes_connections() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    host.shutdown().await;
    assert!(conn.rx.recv().await.is_none());
    assert!(dir.path().join("host.db").exists());
}
