use std::{collections::VecDeque, path::Path, process, time::Duration};

use host::{Connection, Host, HostConfig};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, ErrorCode, HostEvent, HostMessage, HostState, Project,
    ProjectId, ProtocolError, ProtocolVersion, Reply, RequestId, Stream,
};
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(10);

fn start() -> (TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    (dir, host)
}

fn start_in(dir: &Path) -> Host {
    let identity = Identity::load_or_create_in(dir).unwrap();
    Host::start(HostConfig::new(identity, dir.join("host.db"))).unwrap()
}

fn hello(version: ProtocolVersion) -> ClientMessage {
    ClientMessage::Hello {
        version,
        device_id: DeviceId::generate(),
        client_name: "test".into(),
        client_version: "0.0.0".into(),
    }
}

fn git_repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let status = process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    dir
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a.canonicalize().unwrap() == b.canonicalize().unwrap()
}

struct Client {
    conn: Connection,
    inbox: VecDeque<HostMessage>,
}

impl Client {
    async fn connect(host: &Host) -> Self {
        let mut client = Self::raw(host);
        client.send(hello(ProtocolVersion::CURRENT)).await;
        let welcome = client.next().await;
        assert!(
            matches!(welcome, HostMessage::Welcome { .. }),
            "{welcome:?}"
        );
        client
    }

    fn raw(host: &Host) -> Self {
        Self {
            conn: host.connect(),
            inbox: VecDeque::new(),
        }
    }

    async fn send(&self, message: ClientMessage) {
        self.conn.tx.send(message).await.unwrap();
    }

    async fn recv(&mut self) -> Option<HostMessage> {
        tokio::time::timeout(TIMEOUT, self.conn.rx.recv())
            .await
            .expect("timed out waiting for the host")
    }

    async fn next(&mut self) -> HostMessage {
        match self.inbox.pop_front() {
            Some(message) => message,
            None => self.recv().await.expect("connection closed"),
        }
    }

    // Anything else that arrives first is kept for `next`.
    async fn request(&mut self, command: Command) -> Result<Reply, ProtocolError> {
        let id = RequestId::generate();
        self.send(ClientMessage::Request { id, command }).await;
        loop {
            match self.recv().await.expect("connection closed") {
                HostMessage::Response { id: got, result } if got == id => return result,
                other => self.inbox.push_back(other),
            }
        }
    }

    async fn subscribe(&mut self) -> HostState {
        self.send(ClientMessage::Subscribe {
            stream: Stream::Host,
            since: None,
        })
        .await;
        match self.next().await {
            HostMessage::HostSnapshot { state } => state,
            other => panic!("expected a host snapshot, got {other:?}"),
        }
    }

    async fn event(&mut self) -> HostEvent {
        match self.next().await {
            HostMessage::HostEvent { event } => event,
            other => panic!("expected a host event, got {other:?}"),
        }
    }

    async fn create_project(&mut self, root: &Path) -> Result<Project, ProtocolError> {
        let command = Command::CreateProject {
            root: root.into(),
            name: None,
        };
        self.request(command).await.map(|reply| match reply {
            Reply::Project { project } => project,
            other => panic!("expected a project, got {other:?}"),
        })
    }
}

#[tokio::test]
async fn handshake_welcomes_with_host_identity() {
    let (dir, host) = start();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let mut client = Client::raw(&host);
    client.send(hello(ProtocolVersion::CURRENT)).await;
    match client.next().await {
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
    let mut client = Client::raw(&host);
    let version = ProtocolVersion {
        major: ProtocolVersion::CURRENT.major + 1,
        minor: 0,
    };
    client.send(hello(version)).await;
    match client.next().await {
        HostMessage::Rejected { error } => assert_eq!(error.code, ErrorCode::VersionMismatch),
        other => panic!("expected rejected, got {other:?}"),
    }
    assert!(client.recv().await.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn rejects_messages_before_hello() {
    let (_dir, host) = start();
    let mut client = Client::raw(&host);
    client.send(ClientMessage::Ping).await;
    match client.next().await {
        HostMessage::Rejected { error } => assert_eq!(error.code, ErrorCode::InvalidRequest),
        other => panic!("expected rejected, got {other:?}"),
    }
    assert!(client.recv().await.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn answers_pings_and_refuses_unimplemented_requests() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;

    client.send(ClientMessage::Ping).await;
    assert_eq!(client.next().await, HostMessage::Pong);

    let error = client.request(Command::ListHarnesses).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Unsupported);
    host.shutdown().await;
}

#[tokio::test]
async fn host_stream_starts_with_an_empty_snapshot() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    assert_eq!(client.subscribe().await, HostState::default());
    host.shutdown().await;
}

#[tokio::test]
async fn create_project_uses_the_repo_root_and_reaches_every_subscriber() {
    let (_dir, host) = start();
    let repo = git_repo();
    let sub = repo.path().join("crates").join("app");
    std::fs::create_dir_all(&sub).unwrap();
    let mut a = Client::connect(&host).await;
    let mut b = Client::connect(&host).await;
    a.subscribe().await;
    b.subscribe().await;

    let project = a.create_project(&sub).await.unwrap();
    assert!(same_dir(project.root.as_path(), repo.path()));
    let dir_name = repo.path().file_name().unwrap().to_string_lossy();
    assert_eq!(project.name, dir_name);

    let added = HostEvent::ProjectAdded(project.clone());
    assert_eq!(a.event().await, added);
    assert_eq!(b.event().await, added);

    let mut late = Client::connect(&host).await;
    assert_eq!(late.subscribe().await.projects, [project]);
    host.shutdown().await;
}

#[tokio::test]
async fn create_project_takes_a_trimmed_name() {
    let (_dir, host) = start();
    let repo = git_repo();
    let mut client = Client::connect(&host).await;
    let command = Command::CreateProject {
        root: repo.path().into(),
        name: Some("  My app ".into()),
    };
    match client.request(command).await.unwrap() {
        Reply::Project { project } => assert_eq!(project.name, "My app"),
        other => panic!("expected a project, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn a_folder_outside_a_repo_is_its_own_root() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let plain = tempfile::tempdir().unwrap();
    let nested = plain.path().join("nested");
    std::fs::create_dir(&nested).unwrap();

    let outer = client.create_project(plain.path()).await.unwrap();
    assert!(same_dir(outer.root.as_path(), plain.path()));
    let inner = client.create_project(&nested).await.unwrap();
    assert!(same_dir(inner.root.as_path(), &nested));
    assert_eq!(inner.name, "nested");

    let error = client.create_project(plain.path()).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn create_project_refuses_bad_roots() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;

    let missing = tempfile::tempdir().unwrap().path().join("missing");
    let error = client.create_project(&missing).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    let error = client
        .create_project(Path::new("relative"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    let repo = git_repo();
    client.create_project(repo.path()).await.unwrap();
    let nested = repo.path().join("src");
    std::fs::create_dir(&nested).unwrap();
    let error = client.create_project(&nested).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn remove_project() {
    let (_dir, host) = start();
    let repo = git_repo();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;
    let project = client.create_project(repo.path()).await.unwrap();
    client.event().await;

    let remove = |project_id| Command::RemoveProject { project_id };
    assert_eq!(client.request(remove(project.id)).await, Ok(Reply::Ok));
    assert_eq!(
        client.event().await,
        HostEvent::ProjectRemoved {
            project_id: project.id
        }
    );

    let error = client.request(remove(project.id)).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    let error = client
        .request(remove(ProjectId::generate()))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(client.subscribe().await.projects.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn unsubscribing_stops_host_events() {
    let (_dir, host) = start();
    let repo = git_repo();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;
    client
        .send(ClientMessage::Unsubscribe {
            stream: Stream::Host,
        })
        .await;
    client.create_project(repo.path()).await.unwrap();
    client.send(ClientMessage::Ping).await;
    assert_eq!(client.next().await, HostMessage::Pong);
    host.shutdown().await;
}

#[tokio::test]
async fn projects_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let repo = git_repo();
    let host = start_in(dir.path());
    let project = Client::connect(&host)
        .await
        .create_project(repo.path())
        .await
        .unwrap();
    host.shutdown().await;
    drop(host);

    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    let state = client.subscribe().await;
    assert_eq!(state.projects, [project]);
    host.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_connections() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    host.shutdown().await;
    assert!(client.recv().await.is_none());
    assert!(Client::raw(&host).recv().await.is_none());
}
