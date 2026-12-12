use host::{Connection, Host, HostConfig};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, ErrorCode, HarnessId, HostMessage, ProtocolVersion, Reply,
    RequestId, Seq, Stream,
};
use tempfile::TempDir;

fn start() -> (TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let config = HostConfig {
        db_file: dir.path().join("host.db"),
        worktrees_dir: dir.path().join("worktrees"),
        claude_path: Some("/nonexistent/claude".into()),
        ..HostConfig::new(identity)
    };
    let host = Host::start(config).unwrap();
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

async fn request(
    conn: &mut Connection,
    command: Command,
) -> Result<Reply, protocol::ProtocolError> {
    let id = RequestId::generate();
    send(conn, ClientMessage::Request { id, command }).await;
    match recv(conn).await {
        HostMessage::Response { id: got, result } => {
            assert_eq!(got, id);
            result
        }
        other => panic!("expected a response, got {other:?}"),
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
async fn subscribing_to_host_sends_snapshot() {
    let (_dir, host) = start();
    let mut conn = connect(&host).await;
    send(
        &conn,
        ClientMessage::Subscribe {
            stream: Stream::Host,
            since: None,
        },
    )
    .await;
    match recv(&mut conn).await {
        HostMessage::HostSnapshot { state } => {
            assert_eq!(state.seq, Seq::ZERO);
            assert!(state.projects.is_empty());
        }
        other => panic!("expected a host snapshot, got {other:?}"),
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
