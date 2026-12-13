use host::{Connection, Host, HostConfig};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, ErrorCode, HostMessage, ProtocolVersion, RequestId, Stream,
};
use tempfile::TempDir;

fn start() -> (TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let host = Host::start(HostConfig::new(identity)).unwrap();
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
async fn answers_pings_and_refuses_requests() {
    let (_dir, host) = start();
    let mut conn = connect(&host).await;

    send(&conn, ClientMessage::Ping).await;
    assert_eq!(recv(&mut conn).await, HostMessage::Pong);

    let id = RequestId::generate();
    let command = Command::ListHarnesses;
    send(&conn, ClientMessage::Request { id, command }).await;
    match recv(&mut conn).await {
        HostMessage::Response { id: got, result } => {
            assert_eq!(got, id);
            assert_eq!(result.unwrap_err().code, ErrorCode::Unsupported);
        }
        other => panic!("expected a response, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn host_stream_is_an_empty_snapshot() {
    let (_dir, host) = start();
    let mut conn = connect(&host).await;
    let stream = Stream::Host;
    send(
        &conn,
        ClientMessage::Subscribe {
            stream,
            since: None,
        },
    )
    .await;
    match recv(&mut conn).await {
        HostMessage::HostSnapshot { state } => {
            assert!(state.projects.is_empty());
            assert!(state.threads.is_empty());
        }
        other => panic!("expected a host snapshot, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_connections() {
    let (_dir, host) = start();
    let mut conn = connect(&host).await;
    host.shutdown().await;
    assert!(conn.rx.recv().await.is_none());
    assert!(host.connect().rx.recv().await.is_none());
}
