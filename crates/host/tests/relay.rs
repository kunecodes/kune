mod common;

use std::time::Duration;

use common::*;
use host::{Host, PairingError, RelayConfig, RelayListener};
use identity::Identity;
use protocol::{
    ClientMessage, Command, DeviceId, ErrorCode, HostMessage, PairedDevice, PairingSecret,
    ProtocolError, ProtocolVersion, PublicKey, RequestId, Stream, Timestamp,
    relay::{FrameKind, RelayFrame},
};
use relay::{
    HostLink, HostTarget, Keepalive, LinkError, LocalDevice, Socket, TestRelay, connect_to_host,
};
use tempfile::TempDir;

struct Setup {
    _dir: TempDir,
    host: Host,
    host_identity: Identity,
    relay: TestRelay,
    listener: Option<RelayListener>,
}

async fn setup() -> Setup {
    setup_with(|config| config).await
}

async fn setup_with(configure: impl FnOnce(RelayConfig) -> RelayConfig) -> Setup {
    let (dir, host) = start();
    let host_identity = Identity::load_or_create_in(dir.path()).unwrap();
    let relay = TestRelay::start().await;
    let listener = host.listen_on_relay(configure(RelayConfig::new(relay.url())));
    wait_until(|| relay.is_connected(host_identity.id())).await;
    Setup {
        _dir: dir,
        host,
        host_identity,
        relay,
        listener: Some(listener),
    }
}

struct Device {
    _dir: Option<TempDir>,
    identity: Identity,
}

impl Device {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_create_in(dir.path()).unwrap();
        Self {
            _dir: Some(dir),
            identity,
        }
    }

    fn local(&self) -> LocalDevice {
        LocalDevice::new(self.identity.id(), self.identity.private_key().to_bytes())
    }

    fn pair(&self, setup: &Setup) {
        pair_key(setup, self.identity.id(), self.identity.public_key());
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

fn pair_key(setup: &Setup, device: DeviceId, key: PublicKey) {
    let device = PairedDevice {
        id: device,
        name: "Device".into(),
        public_key: key,
        paired_at: Timestamp::now(),
    };
    setup.host.paired_devices().insert(device).unwrap();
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
    pair_key(&setup, device.identity.id(), other.identity.public_key());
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

    let paired = setup.host.paired_devices();
    assert!(paired.remove(device.identity.id()).unwrap());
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

    pair_key(&setup, device.identity.id(), device.identity.public_key());
    ping(&mut link).await;
    pair_key(&setup, device.identity.id(), other.identity.public_key());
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

#[tokio::test]
async fn a_pairing_code_pairs_both_devices() {
    let setup = setup().await;
    let (joiner_dir, joiner) = start();
    let joiner_identity = Identity::load_or_create_in(joiner_dir.path()).unwrap();

    let code = setup.host.pairing_code();
    let host = joiner
        .pair_with(setup.relay.url(), code.clone())
        .await
        .unwrap();
    assert_eq!(host.id, setup.host_identity.id());
    assert_eq!(host.public_key, setup.host_identity.public_key());
    assert_eq!(host.name, setup.host_identity.name());
    assert_eq!(joiner.paired_devices().list(), [host]);

    let joined = setup
        .host
        .paired_devices()
        .get(joiner_identity.id())
        .unwrap();
    assert_eq!(joined.public_key, joiner_identity.public_key());
    assert_eq!(joined.name, joiner_identity.name());

    let device = Device {
        _dir: None,
        identity: joiner_identity,
    };
    let mut link = device.welcomed(&setup).await;
    ping(&mut link).await;

    let again = joiner.pair_with(setup.relay.url(), code).await.unwrap_err();
    assert!(
        matches!(&again, PairingError::Refused(error) if error.code == ErrorCode::Unauthorized),
        "{again:?}"
    );
    joiner.shutdown().await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn a_wrong_code_doesnt_pair() {
    let setup = setup().await;
    let (_dir, joiner) = start();
    let mut code = setup.host.pairing_code();
    code.secret = PairingSecret::from_bytes([0; 16]);

    let error = joiner.pair_with(setup.relay.url(), code).await.unwrap_err();
    assert!(
        matches!(&error, PairingError::Refused(error) if error.code == ErrorCode::Unauthorized),
        "{error:?}"
    );
    assert!(setup.host.paired_devices().list().is_empty());
    assert!(joiner.paired_devices().list().is_empty());
    joiner.shutdown().await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn a_cancelled_code_doesnt_pair() {
    let setup = setup().await;
    let (_dir, joiner) = start();
    let code = setup.host.pairing_code();
    setup.host.cancel_pairing_code();

    let error = joiner.pair_with(setup.relay.url(), code).await.unwrap_err();
    assert!(matches!(error, PairingError::Refused(_)), "{error:?}");
    joiner.shutdown().await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn a_device_cant_pair_with_itself() {
    let setup = setup().await;
    let code = setup.host.pairing_code();
    let error = setup
        .host
        .pair_with(setup.relay.url(), code)
        .await
        .unwrap_err();
    assert!(matches!(error, PairingError::OwnCode), "{error:?}");
    setup.host.shutdown().await;
}

#[tokio::test]
async fn pairing_replaces_a_devices_old_key() {
    let setup = setup().await;
    let (joiner_dir, joiner) = start();
    let joiner_identity = Identity::load_or_create_in(joiner_dir.path()).unwrap();
    pair_key(&setup, joiner_identity.id(), PublicKey::from_bytes([9; 32]));

    joiner
        .pair_with(setup.relay.url(), setup.host.pairing_code())
        .await
        .unwrap();
    let paired = setup.host.paired_devices().get(joiner_identity.id());
    assert_eq!(
        paired.map(|device| device.public_key),
        Some(joiner_identity.public_key())
    );
    joiner.shutdown().await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn paired_devices_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    let device = PairedDevice {
        id: DeviceId::generate(),
        name: "Laptop".into(),
        public_key: PublicKey::from_bytes([3; 32]),
        paired_at: Timestamp(1),
    };
    host.paired_devices().insert(device.clone()).unwrap();
    host.shutdown().await;
    drop(host);

    let host = start_in(dir.path());
    assert_eq!(host.paired_devices().list(), [device]);
    host.shutdown().await;
}

#[tokio::test]
async fn a_quiet_device_loses_its_session() {
    let setup = setup_with(|config| RelayConfig {
        device_timeout: Duration::from_millis(300),
        ..config
    })
    .await;
    let device = Device::new();
    device.pair(&setup);
    let mut link = device.welcomed(&setup).await;
    for _ in 0..5 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        ping(&mut link).await;
    }
    assert_eq!(recv(&mut link).await, None);
    setup.host.shutdown().await;
}

#[tokio::test]
async fn the_listener_notices_a_dead_relay() {
    let keepalive = Keepalive {
        interval: Duration::from_millis(100),
        timeout: Duration::from_millis(200),
    };
    let setup = setup_with(|config| RelayConfig {
        keepalive,
        ..config
    })
    .await;
    let device = Device::new();
    device.pair(&setup);

    setup.relay.stall(setup.host_identity.id());
    tokio::time::sleep(keepalive.interval + keepalive.timeout + Duration::from_secs(1)).await;
    let mut link = device.welcomed(&setup).await;
    ping(&mut link).await;
    setup.host.shutdown().await;
}

#[tokio::test]
async fn paired_devices_are_listed_only_to_this_device() {
    let setup = setup().await;
    let device = Device::new();
    device.pair(&setup);
    let mut link = device.welcomed(&setup).await;
    let id = RequestId::generate();
    link.tx
        .send(ClientMessage::Request {
            id,
            command: Command::ListPairedDevices,
        })
        .await
        .unwrap();
    match recv(&mut link).await {
        Some(HostMessage::Response {
            result: Err(error), ..
        }) => assert_eq!(error.code, ErrorCode::Unauthorized),
        other => panic!("expected a refusal, got {other:?}"),
    }
    setup.host.shutdown().await;
}
