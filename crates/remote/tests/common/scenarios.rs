// What a relay must do for the link, run against the fake relay and, when it's available,
// the real one.

use protocol::{
    ClientMessage, Command, ContentBlock, DeviceId, ErrorCode, HostMessage, ProtocolError,
    ProtocolVersion, RequestId, ThreadId, relay::DenyReason,
};
use remote::{Admission, DialError};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Device, Gate, Relay, hello, online, ready, recv, start, wait_for, welcome};

pub async fn directory_and_presence(relay: &impl Relay) {
    let laptop = Device::new();
    let pc = Device::new();
    let (account, laptop_token) = relay.add_device("presence", &laptop).await;
    let (_, pc_token) = relay.add_device("presence", &pc).await;

    let laptop_link = start(&relay.url(), account, &laptop, laptop_token, None);
    let state = ready(&laptop_link.link).await;
    assert!(
        state
            .device(laptop.id)
            .is_some_and(|d| d.online && d.public_key == laptop.key)
    );
    assert!(
        state
            .device(pc.id)
            .is_some_and(|d| !d.online && d.public_key == pc.key)
    );
    assert!(state.revoked.is_empty());

    let pc_link = start(&relay.url(), account, &pc, pc_token, None);
    ready(&pc_link.link).await;
    online(&laptop_link.link, pc.id).await;
    drop(pc_link);
    wait_for(&laptop_link.link, |state| {
        state.device(pc.id).is_some_and(|d| !d.online)
    })
    .await;
}

pub async fn messages_cross_both_ways(relay: &impl Relay) {
    let laptop = Device::new();
    let pc = Device::new();
    let (account, laptop_token) = relay.add_device("messages", &laptop).await;
    let (_, pc_token) = relay.add_device("messages", &pc).await;
    let (gate, mut connections) = Gate::new(Admission::Admitted);
    let host = start(&relay.url(), account, &pc, pc_token, Some(gate));
    ready(&host.link).await;
    let controller = start(&relay.url(), account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;

    let mut connection = controller.link.dial(pc.id, pc.key, None).await.unwrap();
    connection.tx.send(hello(laptop.id)).await.unwrap();
    let mut host_end = recv_end(&mut connections).await;
    assert_eq!(host_end.peer.device.id, laptop.id);
    assert_eq!(host_end.peer.device.public_key, laptop.key);
    assert_eq!(host_end.peer.revoked_at, None);
    assert_eq!(host_end.peer.protocol, ProtocolVersion::CURRENT);
    assert_eq!(recv(&mut host_end.rx).await, Some(hello(laptop.id)));
    host_end.tx.send(welcome(pc.id)).await.unwrap();
    assert_eq!(recv(&mut connection.rx).await, Some(welcome(pc.id)));

    // Both bigger than one relay frame.
    let request = ClientMessage::Request {
        id: RequestId::from_uuid(Uuid::now_v7()),
        command: Command::SendMessage {
            thread_id: ThreadId::from_uuid(Uuid::now_v7()),
            content: vec![ContentBlock::Text {
                text: "x".repeat(300_000),
            }],
            message_id: None,
            steer: false,
            suggest: false,
        },
    };
    connection.tx.send(request.clone()).await.unwrap();
    assert_eq!(recv(&mut host_end.rx).await, Some(request));
    let rejected = HostMessage::Rejected {
        error: ProtocolError::new(ErrorCode::Internal, "y".repeat(200_000)),
    };
    host_end.tx.send(rejected.clone()).await.unwrap();
    assert_eq!(recv(&mut connection.rx).await, Some(rejected));

    // Closing one end closes the other.
    drop(connection);
    assert_eq!(recv(&mut host_end.rx).await, None);
}

pub async fn pairing_shows_one_code_on_both_screens(relay: &impl Relay) {
    let laptop = Device::new();
    let pc = Device::new();
    let (account, laptop_token) = relay.add_device("pairing", &laptop).await;
    let (_, pc_token) = relay.add_device("pairing", &pc).await;
    let (gate, mut connections) = Gate::new(Admission::PairingRequired);
    let host = start(&relay.url(), account, &pc, pc_token, Some(gate.clone()));
    ready(&host.link).await;
    let controller = start(&relay.url(), account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;

    let without = controller.link.dial(pc.id, pc.key, None).await;
    assert_eq!(without.err(), Some(DialError::PairingRequired));

    let (code_tx, code_rx) = oneshot::channel();
    let connection = controller.link.dial(pc.id, pc.key, Some(code_tx)).await;
    assert!(connection.is_ok());
    let code = code_rx.await.unwrap();
    let host_saw = gate.peers.lock().unwrap().last().unwrap().code;
    assert_eq!(code, host_saw);
    assert_eq!(recv_end(&mut connections).await.peer.code, code);
}

pub async fn refusals_say_why(relay: &impl Relay) {
    let laptop = Device::new();
    let pc = Device::new();
    let closed = Device::new();
    let (account, laptop_token) = relay.add_device("refusals", &laptop).await;
    let (_, pc_token) = relay.add_device("refusals", &pc).await;
    let (_, closed_token) = relay.add_device("refusals", &closed).await;
    let (gate, _connections) = Gate::new(Admission::Denied(DenyReason::Revoked));
    let host = start(&relay.url(), account, &pc, pc_token, Some(gate.clone()));
    let not_accepting = start(&relay.url(), account, &closed, closed_token, None);
    ready(&host.link).await;
    ready(&not_accepting.link).await;
    let controller = start(&relay.url(), account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;
    online(&controller.link, closed.id).await;

    let denied = controller.link.dial(pc.id, pc.key, None).await;
    assert_eq!(denied.err(), Some(DialError::Denied(DenyReason::Revoked)));

    *gate.admission.lock().unwrap() = Admission::PairingRequired;
    *gate.pairing.lock().unwrap() = Err(DenyReason::Declined);
    let (code_tx, _code_rx) = oneshot::channel();
    let declined = controller.link.dial(pc.id, pc.key, Some(code_tx)).await;
    assert_eq!(
        declined.err(),
        Some(DialError::Denied(DenyReason::Declined))
    );

    let refused = controller.link.dial(closed.id, closed.key, None).await;
    assert_eq!(refused.err(), Some(DialError::Closed));
}

pub async fn unreachable_devices(relay: &impl Relay) {
    let laptop = Device::new();
    let pc = Device::new();
    let elsewhere = Device::new();
    let (account, laptop_token) = relay.add_device("unreachable", &laptop).await;
    relay.add_device("unreachable", &pc).await;
    let (other_account, elsewhere_token) = relay.add_device("unreachable-other", &elsewhere).await;
    let (gate, _connections) = Gate::new(Admission::Admitted);
    let other = start(
        &relay.url(),
        other_account,
        &elsewhere,
        elsewhere_token,
        Some(gate),
    );
    ready(&other.link).await;
    let controller = start(&relay.url(), account, &laptop, laptop_token, None);
    ready(&controller.link).await;

    let dial = |id: DeviceId, key| controller.link.dial(id, key, None);
    assert_eq!(dial(pc.id, pc.key).await.err(), Some(DialError::Offline));
    assert_eq!(
        dial(elsewhere.id, elsewhere.key).await.err(),
        Some(DialError::UnknownDevice)
    );
    assert_eq!(
        dial(laptop.id, Device::new().key).await.err(),
        Some(DialError::IdentityChanged)
    );
}

// The directory says one key, the device holds another: the host must not admit it.
pub async fn a_controller_must_hold_its_directory_key(relay: &impl Relay) {
    let laptop = Device::new();
    let pc = Device::new();
    let (account, laptop_token) = relay.add_device("impostor", &laptop).await;
    let (_, pc_token) = relay.add_device("impostor", &pc).await;
    let (gate, _connections) = Gate::new(Admission::Admitted);
    let host = start(&relay.url(), account, &pc, pc_token, Some(gate.clone()));
    ready(&host.link).await;
    let other = Device::new();
    let impostor = Device {
        id: laptop.id,
        secret: other.secret,
        key: other.key,
    };
    let controller = start(&relay.url(), account, &impostor, laptop_token, None);
    online(&controller.link, pc.id).await;

    let refused = controller.link.dial(pc.id, pc.key, None).await;
    assert_eq!(
        refused.err(),
        Some(DialError::Denied(DenyReason::IdentityChanged))
    );
    assert!(gate.peers.lock().unwrap().is_empty());
}

pub async fn a_welcome_from_another_device_ends_the_connection(relay: &impl Relay) {
    let laptop = Device::new();
    let pc = Device::new();
    let (account, laptop_token) = relay.add_device("welcome", &laptop).await;
    let (_, pc_token) = relay.add_device("welcome", &pc).await;
    let (gate, mut connections) = Gate::new(Admission::Admitted);
    let host = start(&relay.url(), account, &pc, pc_token, Some(gate));
    ready(&host.link).await;
    let controller = start(&relay.url(), account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;

    let mut connection = controller.link.dial(pc.id, pc.key, None).await.unwrap();
    let host_end = recv_end(&mut connections).await;
    host_end.tx.send(welcome(laptop.id)).await.unwrap();
    assert_eq!(recv(&mut connection.rx).await, None);
}

pub async fn recv_end(
    connections: &mut tokio::sync::mpsc::UnboundedReceiver<super::HostEnd>,
) -> super::HostEnd {
    tokio::time::timeout(super::WAIT, connections.recv())
        .await
        .expect("timed out")
        .unwrap()
}
