use std::time::Duration;

use protocol::{
    ClientMessage, Command, DeviceId, HarnessId, HostMessage, ProtocolVersion, PublicKey, Reply,
    RequestId, decode, encode,
    relay::{FrameKind, RelayFrame},
};
use relay::{
    Handshake, HostTarget, LinkError, LocalDevice, Session, Socket, TestRelay, connect_to_host,
    connect_to_host_within,
};
use tokio::{net::TcpListener, sync::mpsc};
use uuid::Uuid;
use x25519_dalek::StaticSecret;

#[derive(Clone)]
struct Device {
    id: DeviceId,
    key: [u8; 32],
}

impl Device {
    fn new(n: u8) -> Self {
        Self {
            id: DeviceId::from_uuid(Uuid::from_u128(n.into())),
            key: [n; 32],
        }
    }

    fn public_key(&self) -> PublicKey {
        let secret = StaticSecret::from(self.key);
        PublicKey::from_bytes(x25519_dalek::PublicKey::from(&secret).to_bytes())
    }

    fn local(&self) -> LocalDevice {
        LocalDevice::new(self.id, self.key)
    }
}

async fn start_relay() -> String {
    TestRelay::start().await.url().to_owned()
}

#[derive(Debug, PartialEq)]
enum Seen {
    Refused,
    Message(ClientMessage),
    Closed,
}

/// Accepts one session from `allowed`; answers `Hello`, `Ping` and `GenerateText` (echoing the
/// prompt), and ends the session when told to.
struct FakeHost {
    seen: mpsc::UnboundedReceiver<Seen>,
    close: mpsc::UnboundedSender<()>,
}

async fn start_host(relay_url: &str, host: Device, allowed: PublicKey) -> FakeHost {
    let mut socket = Socket::connect(relay_url, host.id, &host.key)
        .await
        .unwrap();
    let (seen_tx, seen) = mpsc::unbounded_channel();
    let (close, mut close_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut session: Option<(DeviceId, Session)> = None;
        loop {
            let frame = tokio::select! {
                frame = socket.recv() => frame.unwrap().unwrap(),
                _ = close_rx.recv() => {
                    let (peer, _) = session.take().unwrap();
                    socket.send(&self::frame(FrameKind::Close, peer, host.id, Vec::new())).await.unwrap();
                    continue;
                }
            };
            match frame.kind {
                FrameKind::Handshake => {
                    let mut handshake = Handshake::responder(&host.key).unwrap();
                    let accepted = handshake.read(&frame.payload).is_ok()
                        && handshake.remote_key() == Some(allowed);
                    if !accepted {
                        let close = self::frame(FrameKind::Close, frame.from, host.id, Vec::new());
                        socket.send(&close).await.unwrap();
                        seen_tx.send(Seen::Refused).unwrap();
                        continue;
                    }
                    let reply = handshake.write().unwrap();
                    socket
                        .send(&self::frame(
                            FrameKind::Handshake,
                            frame.from,
                            host.id,
                            reply,
                        ))
                        .await
                        .unwrap();
                    session = Some((frame.from, handshake.finish().unwrap()));
                }
                FrameKind::Close => {
                    session = None;
                    seen_tx.send(Seen::Closed).unwrap();
                }
                kind @ (FrameKind::Chunk | FrameKind::Final) => {
                    let (peer, session) = session.as_mut().unwrap();
                    let Some(bytes) = session.open(kind, &frame.payload).unwrap() else {
                        continue;
                    };
                    let message: ClientMessage = decode(&bytes).unwrap();
                    let reply = answer(&message, host.id);
                    seen_tx.send(Seen::Message(message)).unwrap();
                    let Some(reply) = reply else { continue };
                    for (kind, payload) in session.seal(&encode(&reply).unwrap()).unwrap() {
                        socket
                            .send(&self::frame(kind, *peer, host.id, payload))
                            .await
                            .unwrap();
                    }
                }
            }
        }
    });
    FakeHost { seen, close }
}

fn frame(kind: FrameKind, to: DeviceId, from: DeviceId, payload: Vec<u8>) -> RelayFrame {
    RelayFrame {
        kind,
        to,
        from,
        payload,
    }
}

fn answer(message: &ClientMessage, host_id: DeviceId) -> Option<HostMessage> {
    Some(match message {
        ClientMessage::Hello { .. } => HostMessage::Welcome {
            version: ProtocolVersion::CURRENT,
            host_id,
            host_name: "fake".into(),
            host_version: "0".into(),
        },
        ClientMessage::Ping => HostMessage::Pong,
        ClientMessage::Request {
            id,
            command: Command::GenerateText { prompt, .. },
        } => HostMessage::Response {
            id: *id,
            result: Ok(Reply::Text {
                text: prompt.clone(),
            }),
        },
        _ => return None,
    })
}

fn hello(device: &Device) -> ClientMessage {
    ClientMessage::Hello {
        version: ProtocolVersion::CURRENT,
        device_id: device.id,
        client_name: "test".into(),
        client_version: "0".into(),
    }
}

fn target(relay_url: &str, host: &Device) -> HostTarget {
    HostTarget {
        relay_url: relay_url.into(),
        host_id: host.id,
        host_key: host.public_key(),
    }
}

async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out")
        .expect("channel closed")
}

#[tokio::test]
async fn messages_reach_the_host_and_back() {
    let relay_url = start_relay().await;
    let (client, host) = (Device::new(1), Device::new(2));
    let mut fake = start_host(&relay_url, host.clone(), client.public_key()).await;

    let mut link = connect_to_host(&client.local(), &target(&relay_url, &host))
        .await
        .unwrap();
    link.tx.send(hello(&client)).await.unwrap();
    assert!(matches!(
        link.rx.recv().await,
        Some(HostMessage::Welcome { host_id, .. }) if host_id == host.id
    ));
    assert_eq!(next(&mut fake.seen).await, Seen::Message(hello(&client)));

    let prompt = "x".repeat(200_000);
    let id = RequestId::from_uuid(Uuid::from_u128(3));
    let request = ClientMessage::Request {
        id,
        command: Command::GenerateText {
            harness: HarnessId::CLAUDE_CODE,
            model: None,
            prompt: prompt.clone(),
        },
    };
    link.tx.send(request.clone()).await.unwrap();
    link.tx.send(ClientMessage::Ping).await.unwrap();
    let Some(HostMessage::Response {
        id: reply_id,
        result,
    }) = link.rx.recv().await
    else {
        panic!("expected a response");
    };
    assert_eq!(reply_id, id);
    assert_eq!(result, Ok(Reply::Text { text: prompt }));
    assert_eq!(link.rx.recv().await, Some(HostMessage::Pong));
    assert_eq!(next(&mut fake.seen).await, Seen::Message(request));
}

#[tokio::test]
async fn dropping_the_link_closes_the_session() {
    let relay_url = start_relay().await;
    let (client, host) = (Device::new(1), Device::new(2));
    let mut fake = start_host(&relay_url, host.clone(), client.public_key()).await;

    let link = connect_to_host(&client.local(), &target(&relay_url, &host))
        .await
        .unwrap();
    drop(link);
    assert_eq!(next(&mut fake.seen).await, Seen::Closed);
}

#[tokio::test]
async fn host_closing_ends_the_link() {
    let relay_url = start_relay().await;
    let (client, host) = (Device::new(1), Device::new(2));
    let fake = start_host(&relay_url, host.clone(), client.public_key()).await;

    let mut link = connect_to_host(&client.local(), &target(&relay_url, &host))
        .await
        .unwrap();
    fake.close.send(()).unwrap();
    assert_eq!(link.rx.recv().await, None);
}

#[tokio::test]
async fn unpaired_device_is_refused() {
    let relay_url = start_relay().await;
    let (client, host, other) = (Device::new(1), Device::new(2), Device::new(3));
    let mut fake = start_host(&relay_url, host.clone(), other.public_key()).await;

    let result = connect_to_host(&client.local(), &target(&relay_url, &host)).await;
    assert!(matches!(result, Err(LinkError::PeerClosed)));
    assert_eq!(next(&mut fake.seen).await, Seen::Refused);
}

#[tokio::test]
async fn wrong_host_key_is_refused() {
    let relay_url = start_relay().await;
    let (client, host, other) = (Device::new(1), Device::new(2), Device::new(3));
    let _fake = start_host(&relay_url, host.clone(), client.public_key()).await;

    let mut target = target(&relay_url, &host);
    target.host_key = other.public_key();
    let result = connect_to_host(&client.local(), &target).await;
    assert!(matches!(result, Err(LinkError::PeerClosed)));
}

#[tokio::test]
async fn offline_host_times_out() {
    let relay_url = start_relay().await;
    let (client, host) = (Device::new(1), Device::new(2));

    let result = connect_to_host_within(
        &client.local(),
        &target(&relay_url, &host),
        Duration::from_millis(300),
    )
    .await;
    assert!(matches!(result, Err(LinkError::Timeout)));
}

#[tokio::test]
async fn unreachable_relay_fails() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_url = format!("ws://{}/relay", listener.local_addr().unwrap());
    drop(listener);
    let (client, host) = (Device::new(1), Device::new(2));

    let result = connect_to_host(&client.local(), &target(&relay_url, &host)).await;
    assert!(matches!(result, Err(LinkError::Socket(_))));
}

#[tokio::test]
async fn relay_refuses_keys_it_doesnt_know() {
    let (client, host, stranger) = (Device::new(1), Device::new(2), Device::new(3));
    let relay = TestRelay::start_allowing([client.public_key(), host.public_key()]).await;
    let _fake = start_host(relay.url(), host.clone(), client.public_key()).await;

    let result = connect_to_host(&stranger.local(), &target(relay.url(), &host)).await;
    assert!(
        matches!(&result, Err(LinkError::LoginRefused(reason)) if reason == "unknown key"),
        "{:?}",
        result.err()
    );
    let link = connect_to_host(&client.local(), &target(relay.url(), &host)).await;
    assert!(link.is_ok());
}

#[tokio::test]
async fn relay_refuses_a_device_id_held_by_another_key() {
    let relay = start_relay().await;
    let (client, host) = (Device::new(1), Device::new(2));
    let _fake = start_host(&relay, host.clone(), client.public_key()).await;

    let impostor = LocalDevice::new(host.id, [9; 32]);
    let result = Socket::connect(&relay, impostor.id, &impostor.private_key).await;
    assert!(matches!(result, Err(LinkError::LoginRefused(_))));
}

// Against the real relay (`server/`); see docs/crates/relay.md#tests.
#[tokio::test]
#[ignore]
async fn through_the_bun_relay() {
    let (client, host) = (Device::new(1), Device::new(2));
    let Ok(relay_url) = std::env::var("KUNE_RELAY_URL") else {
        panic!(
            "set KUNE_RELAY_URL to a relay started with KUNE_RELAY_KEYS=\"{} {}\"",
            client.public_key(),
            host.public_key()
        );
    };
    let mut fake = start_host(&relay_url, host.clone(), client.public_key()).await;
    let mut link = connect_to_host(&client.local(), &target(&relay_url, &host))
        .await
        .unwrap();
    link.tx.send(hello(&client)).await.unwrap();
    assert!(matches!(
        link.rx.recv().await,
        Some(HostMessage::Welcome { .. })
    ));
    assert_eq!(next(&mut fake.seen).await, Seen::Message(hello(&client)));

    let prompt = "x".repeat(200_000);
    let id = RequestId::from_uuid(Uuid::from_u128(3));
    let request = ClientMessage::Request {
        id,
        command: Command::GenerateText {
            harness: HarnessId::CLAUDE_CODE,
            model: None,
            prompt: prompt.clone(),
        },
    };
    link.tx.send(request).await.unwrap();
    let Some(HostMessage::Response { result, .. }) = link.rx.recv().await else {
        panic!("expected a response");
    };
    assert_eq!(result, Ok(Reply::Text { text: prompt }));
}
