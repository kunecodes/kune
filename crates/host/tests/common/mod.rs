#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    process,
    sync::Arc,
};

use host::{Connection, FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, HarnessId, HostMessage, HostState, Project, ProtocolError,
    ProtocolVersion, Reply, RequestId, Seq, Stream, Thread,
};
use tempfile::TempDir;

/// A host in `dir` with `fake` registered. `claude` is never found.
pub fn start_with(dir: &Path, fake: Arc<FakeHarness>) -> Host {
    let identity = Identity::load_or_create_in(dir).unwrap();
    let config = HostConfig {
        db_file: dir.join("host.db"),
        worktrees_dir: dir.join("worktrees"),
        claude_path: Some("/nonexistent/claude".into()),
        harnesses: vec![fake],
        ..HostConfig::new(identity)
    };
    Host::start(config).unwrap()
}

pub fn start_in(dir: &Path) -> Host {
    start_with(dir, Arc::new(FakeHarness::new()))
}

pub fn start() -> (TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    (dir, host)
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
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
pub fn empty_repo(dir: &Path, name: &str) -> PathBuf {
    let repo = dir.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]).unwrap();
    repo
}

/// A git repository at `<dir>/repo` with one commit.
pub fn repo(dir: &Path) -> PathBuf {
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

pub fn hello(version: ProtocolVersion) -> ClientMessage {
    ClientMessage::Hello {
        version,
        device_id: DeviceId::generate(),
        client_name: "test".into(),
        client_version: "0.0.0".into(),
    }
}

pub async fn send(conn: &Connection, message: ClientMessage) {
    conn.tx.send(message).await.unwrap();
}

pub async fn recv(conn: &mut Connection) -> HostMessage {
    conn.rx.recv().await.expect("connection closed")
}

pub async fn connect(host: &Host) -> Connection {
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
pub async fn request_with(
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

pub async fn request(conn: &mut Connection, command: Command) -> Result<Reply, ProtocolError> {
    request_with(conn, command).await.0
}

pub async fn subscribe(conn: &mut Connection, stream: Stream, since: Option<Seq>) {
    send(conn, ClientMessage::Subscribe { stream, since }).await;
}

pub async fn host_snapshot(conn: &mut Connection, since: Option<Seq>) -> HostState {
    subscribe(conn, Stream::Host, since).await;
    match recv(conn).await {
        HostMessage::HostSnapshot { state } => state,
        other => panic!("expected a host snapshot, got {other:?}"),
    }
}

pub async fn create_project(conn: &mut Connection, root: &Path) -> Project {
    let command = Command::CreateProject {
        root: root.to_str().unwrap().into(),
        name: None,
    };
    match request(conn, command).await.unwrap() {
        Reply::Project { project } => project,
        other => panic!("expected a project, got {other:?}"),
    }
}

/// A Claude Code thread, which can't start sessions here.
pub async fn create_thread(conn: &mut Connection, project: &Project, worktree: bool) -> Thread {
    create_thread_with(conn, project, HarnessId::CLAUDE_CODE, worktree).await
}

pub async fn create_thread_with(
    conn: &mut Connection,
    project: &Project,
    harness: HarnessId,
    worktree: bool,
) -> Thread {
    let command = Command::CreateThread {
        project_id: project.id,
        harness,
        title: None,
        worktree,
    };
    match request(conn, command).await.unwrap() {
        Reply::Thread { thread } => thread,
        other => panic!("expected a thread, got {other:?}"),
    }
}
