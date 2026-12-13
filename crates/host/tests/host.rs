use std::{
    path::{Path, PathBuf},
    process,
};

use host::{Connection, Host, HostConfig, Store};
use identity::Identity;
use protocol::{
    ClientMessage, Command, ContentBlock, DeviceId, EndReason, ErrorCode, HarnessId, HostEvent,
    HostMessage, HostState, Project, ProjectId, ProtocolError, ProtocolVersion, Reply, RequestId,
    Seq, Session, SessionId, Stream, Thread, ThreadEvent, ThreadId, ThreadStatus, Timestamp,
};
use tempfile::TempDir;

fn start_in(dir: &Path) -> Host {
    let identity = Identity::load_or_create_in(dir).unwrap();
    let config = HostConfig {
        db_file: dir.join("host.db"),
        worktrees_dir: dir.join("worktrees"),
        claude_path: Some("/nonexistent/claude".into()),
        ..HostConfig::new(identity)
    };
    Host::start(config).unwrap()
}

fn start() -> (TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    (dir, host)
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if output.status.success() {
        Ok(text(&output.stdout))
    } else {
        Err(text(&output.stderr))
    }
}

/// A fresh git repository at `<dir>/<name>` with no commits.
fn empty_repo(dir: &Path, name: &str) -> PathBuf {
    let repo = dir.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]).unwrap();
    repo
}

/// A git repository at `<dir>/repo` with one commit.
fn repo(dir: &Path) -> PathBuf {
    let repo = empty_repo(dir, "repo");
    let commit = [
        "-c",
        "user.name=Kune",
        "-c",
        "user.email=kune@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "init",
    ];
    git(&repo, &commit).unwrap();
    repo
}

fn hello(version: ProtocolVersion) -> ClientMessage {
    ClientMessage::Hello {
        version,
        device_id: DeviceId::generate(),
        client_name: "test".into(),
        client_version: "0.0.0".into(),
    }
}

async fn send(conn: &Connection, message: ClientMessage) {
    conn.tx.send(message).await.unwrap();
}

async fn recv(conn: &mut Connection) -> HostMessage {
    conn.rx.recv().await.expect("connection closed")
}

async fn connect(host: &Host) -> Connection {
    let mut conn = host.connect();
    send(&conn, hello(ProtocolVersion::CURRENT)).await;
    let welcome = recv(&mut conn).await;
    assert!(
        matches!(welcome, HostMessage::Welcome { .. }),
        "{welcome:?}"
    );
    conn
}

/// Sends a request and returns its result along with any other messages that arrived before
/// the response. Events and responses travel independently, so either may come first.
async fn request_with(
    conn: &mut Connection,
    command: Command,
) -> (Result<Reply, ProtocolError>, Vec<HostMessage>) {
    let id = RequestId::generate();
    send(conn, ClientMessage::Request { id, command }).await;
    let mut others = Vec::new();
    loop {
        match recv(conn).await {
            HostMessage::Response { id: got, result } if got == id => return (result, others),
            other => others.push(other),
        }
    }
}

async fn request(conn: &mut Connection, command: Command) -> Result<Reply, ProtocolError> {
    request_with(conn, command).await.0
}

async fn subscribe(conn: &mut Connection, stream: Stream, since: Option<Seq>) {
    send(conn, ClientMessage::Subscribe { stream, since }).await;
}

async fn host_snapshot(conn: &mut Connection, since: Option<Seq>) -> HostState {
    subscribe(conn, Stream::Host, since).await;
    match recv(conn).await {
        HostMessage::HostSnapshot { state } => state,
        other => panic!("expected a host snapshot, got {other:?}"),
    }
}

async fn create_project(conn: &mut Connection, root: &Path) -> Project {
    let command = Command::CreateProject {
        root: root.to_str().unwrap().into(),
        name: None,
    };
    match request(conn, command).await.unwrap() {
        Reply::Project { project } => project,
        other => panic!("expected a project, got {other:?}"),
    }
}

async fn create_thread(conn: &mut Connection, project: &Project, worktree: bool) -> Thread {
    let command = Command::CreateThread {
        project_id: project.id,
        harness: HarnessId::CLAUDE_CODE,
        title: None,
        worktree,
    };
    match request(conn, command).await.unwrap() {
        Reply::Thread { thread } => thread,
        other => panic!("expected a thread, got {other:?}"),
    }
}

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
    assert_eq!(harnesses.len(), 1);
    assert_eq!(harnesses[0].id, HarnessId::CLAUDE_CODE);
    assert!(!harnesses[0].available);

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

    // Answered by the thread's actor, which has no harness session yet.
    let err = request(&mut conn, send(thread.id)).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unsupported);

    let archive = Command::ArchiveThread {
        thread_id: thread.id,
        archived: true,
    };
    request(&mut conn, archive).await.unwrap();
    let err = request(&mut conn, send(thread.id)).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn threads_cut_off_by_a_restart_end_up_errored() {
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
        harness: HarnessId::CLAUDE_CODE,
        worktree: None,
        status: ThreadStatus::Running,
        archived: false,
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    };
    let session = Session {
        id: SessionId::generate(),
        thread_id: thread.id,
        harness: HarnessId::CLAUDE_CODE,
        harness_session_id: None,
        model: None,
        started_at: Timestamp(0),
        ended_at: None,
        end_reason: None,
    };
    let store = Store::open(&dir.path().join("host.db")).unwrap();
    store.put_project(&project).unwrap();
    store.put_thread(&thread).unwrap();
    store
        .append_event(
            thread.id,
            Seq(1),
            &ThreadEvent::SessionStarted(session),
            Timestamp(0),
        )
        .unwrap();
    drop(store);

    let host = start_in(dir.path());
    let mut conn = connect(&host).await;
    let state = host_snapshot(&mut conn, None).await;
    if state.threads[0].status != ThreadStatus::Errored {
        let status = loop {
            if let HostMessage::HostEvent {
                event: HostEvent::ThreadUpdated(updated),
                ..
            } = recv(&mut conn).await
            {
                break updated.status;
            }
        };
        assert_eq!(status, ThreadStatus::Errored);
    }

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
    assert_eq!(state.seq, Seq(2));
    assert!(matches!(
        state.sessions[0].end_reason,
        Some(EndReason::Crashed { .. })
    ));
    host.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_connections() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    host.shutdown().await;
    assert!(conn.rx.recv().await.is_none());
    assert!(dir.path().join("host.db").exists());
}
