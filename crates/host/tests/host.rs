use std::path::Path;

use host::{Connection, Host, HostConfig};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, ErrorCode, HarnessId, HostEvent, HostMessage, HostState,
    Project, ProtocolError, ProtocolVersion, Reply, RequestId, Seq, Stream, Thread,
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

async fn create_thread(conn: &mut Connection, project: &Project) -> Thread {
    let command = Command::CreateThread {
        project_id: project.id,
        harness: HarnessId::CLAUDE_CODE,
        title: None,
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
            root: dir.path().to_str().unwrap().into(),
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
async fn projects_and_threads_persist_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, dir.path()).await;
    let thread = create_thread(&mut conn, &project).await;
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
    let project = create_project(&mut other, dir.path()).await;
    let thread = create_thread(&mut other, &project).await;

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
    let project = create_project(&mut conn, dir.path()).await;
    create_thread(&mut conn, &project).await;
    let remove = Command::RemoveProject {
        project_id: project.id,
    };
    assert_eq!(request(&mut conn, remove).await.unwrap(), Reply::Ok);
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
async fn invalid_commands_are_rejected() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;

    let missing = Command::CreateProject {
        root: dir.path().join("missing").to_str().unwrap().into(),
        name: None,
    };
    let err = request(&mut conn, missing).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidRequest);

    let project = create_project(&mut conn, dir.path()).await;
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
    };
    let err = request(&mut conn, unknown_harness).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidRequest);

    let unknown_project = Command::RemoveProject {
        project_id: protocol::ProjectId::generate(),
    };
    let err = request(&mut conn, unknown_project).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    host.shutdown().await;
}

#[tokio::test]
async fn subscribing_to_a_thread_sends_its_snapshot() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    let project = create_project(&mut conn, dir.path()).await;
    let thread = create_thread(&mut conn, &project).await;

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
async fn shutdown_closes_connections() {
    let (dir, host) = start();
    let mut conn = connect(&host).await;
    host.shutdown().await;
    assert!(conn.rx.recv().await.is_none());
    assert!(dir.path().join("host.db").exists());
}
