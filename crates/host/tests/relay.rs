mod common;

use std::time::Duration;

use common::*;
use host::{Host, PairedDevices, RelayConfig, RelayListener};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, ErrorCode, HostMessage, ProtocolError, ProtocolVersion,
    RequestId, Stream,
    relay::{FrameKind, RelayFrame},
};
use relay::{HostLink, HostTarget, LinkError, LocalDevice, Socket, TestRelay, connect_to_host};
use tempfile::TempDir;

struct Setup {
    _dir: TempDir,
    host: Host,
    host_identity: Identity,
    relay: TestRelay,
    paired: PairedDevices,
    listener: Option<RelayListener>,
}

async fn setup() -> Setup {
    let (dir, host) = start();
    let host_identity = Identity::load_or_create_in(dir.path()).unwrap();
    let relay = TestRelay::start().await;
    let paired = PairedDevices::default();
    let listener = host.listen_on_relay(RelayConfig {
        url: relay.url().to_owned(),
        paired: paired.clone(),
    });
    wait_until(|| relay.is_connected(host_identity.id())).await;
    Setup {
        _dir: dir,
        host,
        host_identity,
        relay,
        paired,
        listener: Some(listener),
    }
}

struct Device {
    _dir: TempDir,
    identity: Identity,
}

impl Device {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_create_in(dir.path()).unwrap();
        Self {
            _dir: dir,
            identity,
        }
    }

    fn local(&self) -> LocalDevice {
        LocalDevice::new(self.identity.id(), self.identity.private_key().to_bytes())
    }

    fn pair(&self, setup: &Setup) {
        setup
            .paired
            .insert(self.identity.id(), self.identity.public_key());
    }

    async fn connect(&self, setup: &Setup) -> Result<HostLink, LinkError> {
        let target = HostTarget {
            relay_url: setup.relay.url().to_owned(),
            host_id: setup.host_identity.id(),
            host_key: setup.host_identity.public_key(),
        };
        connect_to_host(&self.local(), &target).await
    }

    fn hello(&self) -> ClientMessage {
        ClientMessage::Hello {
            version: ProtocolVersion::CURRENT,
            device_id: self.identity.id(),
            client_name: "test".into(),
            client_version: "0.0.0".into(),
        }
    }

    async fn rejected(&self, setup: &Setup) -> ProtocolError {
        let mut link = self.connect(setup).await.unwrap();
        link.tx.send(self.hello()).await.unwrap();
        let error = expect_rejected(&mut link, ErrorCode::Unauthorized).await;
        assert_eq!(recv(&mut link).await, None);
        error
    }

    async fn welcomed(&self, setup: &Setup) -> HostLink {
        let mut link = self.connect(setup).await.unwrap();
        link.tx.send(self.hello()).await.unwrap();
        match recv(&mut link).await {
            Some(HostMessage::Welcome { host_id, .. }) => {
                assert_eq!(host_id, setup.host_identity.id())
            }
            other => panic!("expected welcome, got {other:?}"),
        }
        link
    }
}

async fn recv(link: &mut HostLink) -> Option<HostMessage> {
    tokio::time::timeout(TIMEOUT, link.rx.recv())
        .await
        .expect("timed out waiting for the host")
}

async fn wait_until(condition: impl Fn() -> bool) {
    tokio::time::timeout(TIMEOUT, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting");
}

async fn expect_rejected(link: &mut HostLink, code: ErrorCode) -> ProtocolError {
    match recv(link).await {
        Some(HostMessage::Rejected { error }) if error.code == code => error,
        other => panic!("expected {code:?}, got {other:?}"),
    }
}

async fn ping(link: &mut HostLink) {
    link.tx.send(ClientMessage::Ping).await.unwrap();
    assert_eq!(recv(link).await, Some(HostMessage::Pong));
}

#[tokio::test]
async fn paired_device_is_served_through_the_relay() {
    let setup = setup().await;
    let device = Device::new();
    device.pair(&setup);
    let mut link = device.welcomed(&setup).await;

    link.tx
        .send(ClientMessage::Subscribe {
            stream: Stream::Host,
            since: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        recv(&mut link).await,
        Some(HostMessage::HostSnapshot { .. })
    ));
    let id = RequestId::generate();
    link.tx
        .send(ClientMessage::Request {
            id,
            command: Command::ListHarnesses,
        })
        .await
        .unwrap();
    match recv(&mut link).await {
        Some(HostMessage::Response {
            id: reply_id,
            result: Ok(_),
        }) => assert_eq!(reply_id, id),
        other => panic!("expected a response, got {other:?}"),
    }
    setup.host.shutdown().await;
}

#[tokio::test]
async fn unpaired_device_is_refused() {
    let setup = setup().await;
    let device = Device::new();
    device.rejected(&setup).await;

    device.pair(&setup);
    let mut link = device.welcomed(&setup).await;
    ping(&mut link).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn paired_id_with_another_key_is_refused() {
    let setup = setup().await;
    let (device, other) = (Device::new(), Device::new());
    setup
        .paired
        .insert(device.identity.id(), other.identity.public_key());
    device.rejected(&setup).await;
    other.rejected(&setup).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn devices_get_sessions_of_their_own() {
    let setup = setup().await;
    let (first, second) = (Device::new(), Device::new());
    first.pair(&setup);
    second.pair(&setup);
    let mut first_link = first.welcomed(&setup).await;
    let mut second_link = second.welcomed(&setup).await;
    ping(&mut first_link).await;
    ping(&mut second_link).await;

    drop(first_link);
    ping(&mut second_link).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn reconnecting_device_gets_a_new_session() {
    let setup = setup().await;
    let device = Device::new();
    device.pair(&setup);
    let first = device.welcomed(&setup).await;
    let mut second = device.welcomed(&setup).await;
    ping(&mut second).await;

    drop(first);
    drop(second);
    let mut third = device.welcomed(&setup).await;
    ping(&mut third).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn rejected_hello_ends_the_session() {
    let setup = setup().await;
    let device = Device::new();
    device.pair(&setup);
    let mut link = device.connect(&setup).await.unwrap();
    let version = ProtocolVersion {
        major: ProtocolVersion::CURRENT.major + 1,
        minor: 0,
    };
    link.tx.send(hello(version)).await.unwrap();
    expect_rejected(&mut link, ErrorCode::VersionMismatch).await;
    assert_eq!(recv(&mut link).await, None);
    setup.host.shutdown().await;
}

#[tokio::test]
async fn frames_without_a_session_get_a_close() {
    let setup = setup().await;
    let device = Device::new();
    device.pair(&setup);
    let mut socket = Socket::connect(
        setup.relay.url(),
        device.identity.id(),
        device.identity.private_key().as_bytes(),
    )
    .await
    .unwrap();
    let frame = RelayFrame {
        kind: FrameKind::Final,
        to: setup.host_identity.id(),
        from: device.identity.id(),
        payload: vec![0; 32],
    };
    socket.send(&frame).await.unwrap();
    let reply = tokio::time::timeout(TIMEOUT, socket.recv())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reply.kind, FrameKind::Close);
    assert_eq!(reply.from, setup.host_identity.id());
    setup.host.shutdown().await;
}

#[tokio::test]
async fn dropping_the_listener_closes_its_sessions() {
    let mut setup = setup().await;
    let device = Device::new();
    device.pair(&setup);
    let mut link = device.welcomed(&setup).await;

    setup.listener = None;
    assert_eq!(recv(&mut link).await, None);
    let host_id = setup.host_identity.id();
    wait_until(|| !setup.relay.is_connected(host_id)).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn listener_reconnects_to_the_relay() {
    let setup = setup().await;
    let device = Device::new();
    device.pair(&setup);
    let host_id: DeviceId = setup.host_identity.id();

    setup.relay.disconnect(host_id);
    wait_until(|| setup.relay.is_connected(host_id)).await;
    let mut link = device.welcomed(&setup).await;
    ping(&mut link).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn hello_must_name_the_authenticated_device() {
    let setup = setup().await;
    let (device, other) = (Device::new(), Device::new());
    device.pair(&setup);
    other.pair(&setup);
    let mut link = device.connect(&setup).await.unwrap();
    link.tx.send(other.hello()).await.unwrap();
    expect_rejected(&mut link, ErrorCode::Unauthorized).await;
    assert_eq!(recv(&mut link).await, None);
    setup.host.shutdown().await;
}

#[tokio::test]
async fn local_connections_keep_trusting_hello() {
    let setup = setup().await;
    let mut client = Client::raw(&setup.host);
    client.send(hello(ProtocolVersion::CURRENT)).await;
    assert!(matches!(client.next().await, HostMessage::Welcome { .. }));
    setup.host.shutdown().await;
}

#[tokio::test]
async fn unpairing_ends_a_live_session() {
    let setup = setup().await;
    let (device, other) = (Device::new(), Device::new());
    device.pair(&setup);
    other.pair(&setup);
    let mut link = device.welcomed(&setup).await;
    let mut other_link = other.welcomed(&setup).await;

    setup.paired.remove(device.identity.id());
    expect_rejected(&mut link, ErrorCode::Unauthorized).await;
    assert_eq!(recv(&mut link).await, None);
    ping(&mut other_link).await;
    device.rejected(&setup).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn pairing_another_key_ends_a_live_session() {
    let setup = setup().await;
    let (device, other) = (Device::new(), Device::new());
    device.pair(&setup);
    let mut link = device.welcomed(&setup).await;

    setup
        .paired
        .insert(device.identity.id(), device.identity.public_key());
    ping(&mut link).await;
    setup
        .paired
        .insert(device.identity.id(), other.identity.public_key());
    expect_rejected(&mut link, ErrorCode::Unauthorized).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn wrong_host_key_gets_a_close() {
    let setup = setup().await;
    let (device, other) = (Device::new(), Device::new());
    device.pair(&setup);
    let target = HostTarget {
        relay_url: setup.relay.url().to_owned(),
        host_id: setup.host_identity.id(),
        host_key: other.identity.public_key(),
    };
    assert!(matches!(
        connect_to_host(&device.local(), &target).await,
        Err(LinkError::PeerClosed)
    ));
    setup.host.shutdown().await;
}
