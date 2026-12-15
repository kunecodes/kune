use std::time::Duration;

use protocol::DeviceId;
use relay::{Keepalive, LinkError, Socket, TestRelay};
use uuid::Uuid;

const KEEPALIVE: Keepalive = Keepalive {
    interval: Duration::from_millis(100),
    timeout: Duration::from_millis(200),
};

async fn socket(relay: &TestRelay, n: u8) -> (DeviceId, Socket) {
    let id = DeviceId::from_uuid(Uuid::from_u128(n.into()));
    let mut socket = Socket::connect(relay.url(), id, &[n; 32]).await.unwrap();
    socket.set_keepalive(KEEPALIVE);
    (id, socket)
}

#[tokio::test]
async fn a_quiet_socket_stays_up_while_the_relay_answers() {
    let relay = TestRelay::start().await;
    let (id, mut socket) = socket(&relay, 1).await;
    let quiet = tokio::time::timeout(Duration::from_secs(1), socket.recv()).await;
    assert!(quiet.is_err(), "expected nothing, got {quiet:?}");
    assert!(relay.is_connected(id));
}

#[tokio::test]
async fn a_dead_relay_times_out() {
    let relay = TestRelay::start().await;
    let (id, mut socket) = socket(&relay, 1).await;
    relay.stall(id);
    let failed = tokio::time::timeout(Duration::from_secs(5), socket.recv())
        .await
        .expect("the socket should notice");
    assert!(matches!(failed, Err(LinkError::Timeout)), "{failed:?}");
}

// Run the relay first: `KUNE_RELAY_KEYS=a4e09292b651c278b9772c569f5fa9bb13d906b46ab68c9df9dc2b4409f8a209
// PORT=18787 bun run server/src/index.ts`, then
// `KUNE_RELAY_URL=ws://127.0.0.1:18787/relay cargo test -p relay --test keepalive -- --ignored`.
#[tokio::test]
#[ignore = "needs the Bun relay running"]
async fn the_bun_relay_answers_pings() {
    let url = std::env::var("KUNE_RELAY_URL").expect("KUNE_RELAY_URL");
    let id = DeviceId::from_uuid(Uuid::from_u128(1));
    let mut socket = Socket::connect(&url, id, &[1; 32]).await.unwrap();
    socket.set_keepalive(KEEPALIVE);
    let quiet = tokio::time::timeout(Duration::from_secs(1), socket.recv()).await;
    assert!(quiet.is_err(), "expected nothing, got {quiet:?}");
}
