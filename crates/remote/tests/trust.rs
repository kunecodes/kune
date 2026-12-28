mod common;

use std::{sync::Arc, time::Duration};

use common::{Device, fake_relay::FakeRelay, online, ready, recv, start, start_with, wait_for};
use protocol::{
    ClientMessage, Command, ErrorCode, HarnessId, HostMessage, RequestId, Timestamp,
    relay::{self, DenyReason, PairingCode},
};
use remote::{Connection, DialError, PairingRequest, Peer, Trust, TrustGate, TrustedController};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

// A host with a `TrustGate` that accepts incoming connections, and a controller, on one
// fake relay. The test plays the host's app: answering pairing requests, and the host end
// of each admitted connection.
struct Setup {
    relay: FakeRelay,
    account: Uuid,
    laptop: Device,
    pc: Device,
    trust: Arc<Trust>,
    requests: mpsc::UnboundedReceiver<PairingRequest>,
    connections: mpsc::UnboundedReceiver<(Peer, mpsc::Receiver<ClientMessage>)>,
    host: common::Started,
    controller: common::Started,
    _dir: tempfile::TempDir,
}

async fn setup(gate: impl FnOnce(TrustGate) -> TrustGate) -> Setup {
    let relay = FakeRelay::start().await;
    let account = Uuid::now_v7();
    let laptop = Device::new();
    let pc = Device::new();
    let laptop_token = relay.add_device(account, laptop.id, laptop.key);
    let pc_token = relay.add_device(account, pc.id, pc.key);
    let dir = tempfile::tempdir().unwrap();
    let trust = Arc::new(Trust::load(dir.path().join("remote.json")).unwrap());
    trust.set_accept_incoming(true).unwrap();
    let (connections_tx, connections) = mpsc::unbounded_channel();
    let (trust_gate, requests) = TrustGate::new(trust.clone(), move |peer: &Peer| {
        let (client_tx, client_rx) = mpsc::channel(16);
        let (_host_tx, host_rx) = mpsc::channel(16);
        let _ = connections_tx.send((peer.clone(), client_rx));
        Connection {
            tx: client_tx,
            rx: host_rx,
        }
    });
    let host = start_with(
        &relay.url,
        account,
        &pc,
        pc_token,
        Some(Arc::new(gate(trust_gate))),
    );
    ready(&host.link).await;
    let controller = start(&relay.url, account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;
    Setup {
        relay,
        account,
        laptop,
        pc,
        trust,
        requests,
        connections,
        host,
        controller,
        _dir: dir,
    }
}

impl Setup {
    fn dial(&self) -> impl Future<Output = Result<Connection, DialError>> + use<> {
        self.controller.link.dial(self.pc.id, self.pc.key, None)
    }

    // Dials asking to pair, and hands the host's request to `answer`.
    async fn pair(
        &mut self,
        answer: impl FnOnce(PairingRequest),
    ) -> (Result<Connection, DialError>, PairingCode) {
        let (code_tx, code_rx) = oneshot::channel();
        let dialing = self
            .controller
            .link
            .dial(self.pc.id, self.pc.key, Some(code_tx));
        let dialing = tokio::spawn(dialing);
        let request = tokio::time::timeout(common::WAIT, self.requests.recv())
            .await
            .expect("no pairing request")
            .unwrap();
        let code = request.code;
        assert_eq!(request.device.id, self.laptop.id);
        answer(request);
        let result = dialing.await.unwrap();
        if result.is_ok() {
            assert_eq!(code_rx.await.unwrap(), code);
        }
        (result, code)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_controller_pairs_once_then_reconnects_without_asking() {
    let mut setup = setup(|gate| gate).await;
    assert_eq!(setup.dial().await.err(), Some(DialError::PairingRequired));
    assert!(setup.requests.try_recv().is_err());

    let (paired, _) = setup.pair(PairingRequest::approve).await;
    assert!(paired.is_ok());
    let controller = setup.trust.state().controllers[0].clone();
    assert_eq!(
        (controller.device_id, controller.public_key),
        (setup.laptop.id, setup.laptop.key)
    );
    assert!(controller.last_connected_at.is_some());
    let (peer, _) = setup.connections.recv().await.unwrap();
    assert_eq!(peer.device.id, setup.laptop.id);

    drop(paired);
    assert!(setup.dial().await.is_ok());
    assert!(setup.requests.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn with_incoming_off_nobody_gets_in() {
    let setup = setup(|gate| gate).await;
    setup
        .trust
        .trust(TrustedController {
            device_id: setup.laptop.id,
            public_key: setup.laptop.key,
            name: "Laptop".into(),
            platform: "macos".into(),
            approved_at: Timestamp::now(),
            last_connected_at: None,
        })
        .unwrap();
    assert!(setup.dial().await.is_ok());

    setup.trust.set_accept_incoming(false).unwrap();
    assert_eq!(
        setup.dial().await.err(),
        Some(DialError::Denied(DenyReason::IncomingDisabled))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declined_device_waits_before_asking_again() {
    let mut setup = setup(|gate| gate).await;
    let (declined, _) = setup.pair(PairingRequest::deny).await;
    assert_eq!(
        declined.err(),
        Some(DialError::Denied(DenyReason::Declined))
    );
    assert!(setup.trust.state().controllers.is_empty());

    let (code_tx, _code_rx) = oneshot::channel();
    let again = setup
        .controller
        .link
        .dial(setup.pc.id, setup.pc.key, Some(code_tx))
        .await;
    assert_eq!(
        again.err(),
        Some(DialError::Denied(DenyReason::RateLimited))
    );
    assert!(setup.requests.try_recv().is_err());
}

// Each attempt is a guess at the code for a relay in the middle.
#[tokio::test(flavor = "multi_thread")]
async fn pairing_attempts_are_capped() {
    let mut setup = setup(|gate| gate.with_approval_timeout(Duration::from_millis(50))).await;
    for _ in 0..5 {
        // Only asking whether it has to pair isn't an attempt.
        assert_eq!(setup.dial().await.err(), Some(DialError::PairingRequired));
        let (expired, _) = setup.pair(drop).await;
        assert_eq!(expired.err(), Some(DialError::Denied(DenyReason::Expired)));
    }
    let (code_tx, code_rx) = oneshot::channel();
    let capped = setup
        .controller
        .link
        .dial(setup.pc.id, setup.pc.key, Some(code_tx))
        .await;
    assert_eq!(
        capped.err(),
        Some(DialError::Denied(DenyReason::RateLimited))
    );
    assert!(code_rx.await.is_err());
    assert!(setup.requests.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_request_expires() {
    let mut setup = setup(|gate| gate.with_approval_timeout(Duration::from_millis(200))).await;
    let mut kept = None;
    let (expired, _) = setup.pair(|request| kept = Some(request)).await;
    assert_eq!(expired.err(), Some(DialError::Denied(DenyReason::Expired)));
    let mut kept = kept.unwrap();
    tokio::time::timeout(Duration::from_secs(1), kept.expired())
        .await
        .expect("the request should know it expired");
    // Answering too late does nothing.
    kept.approve();
    assert!(setup.trust.state().controllers.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_or_leaving_withdraws_the_request() {
    let mut setup = setup(|gate| gate).await;
    for leaving in [false, true] {
        let (code_tx, code_rx) = oneshot::channel();
        let dial = setup
            .controller
            .link
            .dial(setup.pc.id, setup.pc.key, Some(code_tx));
        let dialing = tokio::spawn(dial);
        let mut request = tokio::time::timeout(common::WAIT, setup.requests.recv())
            .await
            .expect("no pairing request")
            .unwrap();
        code_rx.await.unwrap();
        if leaving {
            setup
                .relay
                .close(setup.account, setup.laptop.id, relay::close::SUPERSEDED);
        } else {
            dialing.abort();
        }
        tokio::time::timeout(Duration::from_secs(5), request.expired())
            .await
            .expect("the request should be withdrawn");
        request.approve();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(setup.trust.state().controllers.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_closes_the_channels_and_it_must_pair_again() {
    let mut setup = setup(|gate| gate).await;
    let (paired, _) = setup.pair(PairingRequest::approve).await;
    let mut connection = paired.unwrap();
    let (_, mut host_end) = setup.connections.recv().await.unwrap();

    setup.trust.revoke(setup.laptop.id).unwrap();
    setup.host.link.close_incoming(Some(setup.laptop.id));
    assert_eq!(recv(&mut host_end).await, None);
    assert!(recv(&mut connection.rx).await.is_none());

    assert_eq!(setup.dial().await.err(), Some(DialError::PairingRequired));
    // After a restart, too.
    let reloaded = Trust::load(setup._dir.path().join("remote.json")).unwrap();
    assert!(reloaded.state().controllers.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_accounts_revocation_ends_trust_but_pairing_again_works() {
    let mut setup = setup(|gate| gate).await;
    let (paired, _) = setup.pair(PairingRequest::approve).await;
    drop(paired.unwrap());

    // Removed from the account, then signed in again with the same key.
    setup
        .relay
        .revoke(setup.account, setup.laptop.id, setup.laptop.key);
    wait_for(&setup.host.link, |state| !state.revoked.is_empty()).await;
    let token = setup
        .relay
        .add_device(setup.account, setup.laptop.id, setup.laptop.key);
    wait_for(&setup.host.link, |state| {
        state.device(setup.laptop.id).is_some()
    })
    .await;
    let controller = start(&setup.relay.url, setup.account, &setup.laptop, token, None);
    online(&controller.link, setup.pc.id).await;
    setup.controller = controller;

    assert_eq!(setup.dial().await.err(), Some(DialError::PairingRequired));
    assert!(setup.trust.state().controllers.is_empty());
    let (paired, _) = setup.pair(PairingRequest::approve).await;
    drop(paired.unwrap());
    assert!(setup.dial().await.is_ok());
}

// A controller dials a real host: it gets the host's welcome, can work, but can't sign
// harnesses in on the host's machine.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_device_drives_the_real_host_remotely() {
    let relay = FakeRelay::start().await;
    let account = Uuid::now_v7();
    let dir = tempfile::tempdir().unwrap();
    let identity = identity::Identity::load_or_create_in(dir.path()).unwrap();
    let pc = Device {
        id: identity.id(),
        secret: identity.private_key().clone(),
        key: identity.public_key(),
    };
    let host_name = identity.name().to_owned();
    let host = Arc::new(
        host::Host::start(
            host::HostConfig::new(identity, dir.path().join("host.db"))
                .harness(host::FakeHarness::new()),
        )
        .unwrap(),
    );
    let laptop = Device::new();
    let laptop_token = relay.add_device(account, laptop.id, laptop.key);
    let pc_token = relay.add_device(account, pc.id, pc.key);

    let trust = Arc::new(Trust::load(dir.path().join("remote.json")).unwrap());
    trust.set_accept_incoming(true).unwrap();
    trust
        .trust(TrustedController {
            device_id: laptop.id,
            public_key: laptop.key,
            name: "Laptop".into(),
            platform: "macos".into(),
            approved_at: Timestamp::now(),
            last_connected_at: None,
        })
        .unwrap();
    let serving = host.clone();
    let (gate, _requests) = TrustGate::new(trust, move |peer: &Peer| {
        let host::Connection { tx, rx } = serving.connect_as(host::Caller::Remote {
            device_id: peer.device.id,
        });
        Connection { tx, rx }
    });
    let pc_link = start_with(&relay.url, account, &pc, pc_token, Some(Arc::new(gate)));
    ready(&pc_link.link).await;
    let controller = start(&relay.url, account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;

    let mut connection = controller.link.dial(pc.id, pc.key, None).await.unwrap();
    connection.tx.send(common::hello(laptop.id)).await.unwrap();
    match recv(&mut connection.rx).await.unwrap() {
        HostMessage::Welcome {
            host_id,
            host_name: name,
            ..
        } => {
            assert_eq!(host_id, pc.id);
            assert_eq!(name, host_name);
        }
        other => panic!("expected a welcome, got {other:?}"),
    }

    let harnesses = request(&mut connection, Command::ListHarnesses).await;
    assert!(harnesses.is_ok(), "{harnesses:?}");
    let sign_in = request(
        &mut connection,
        Command::SignIn {
            harness: HarnessId::new("fake"),
        },
    )
    .await;
    assert_eq!(sign_in.unwrap_err().code, ErrorCode::Forbidden);
    drop(connection);
    drop(pc_link);
    host.shutdown().await;
}

async fn request(
    connection: &mut Connection,
    command: Command,
) -> Result<protocol::Reply, protocol::ProtocolError> {
    let id = RequestId::from_uuid(Uuid::now_v7());
    connection
        .tx
        .send(ClientMessage::Request { id, command })
        .await
        .unwrap();
    loop {
        match recv(&mut connection.rx).await.expect("connection closed") {
            HostMessage::Response { id: reply, result } if reply == id => return result,
            _ => {}
        }
    }
}
