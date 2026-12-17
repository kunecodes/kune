use std::{sync::Arc, time::Duration};

use identity::Identity;
use protocol::{ClientMessage, DeviceId, HostMessage, relay::RelayFrame};
use tempfile::TempDir;
use tokio::{sync::mpsc, time::timeout};

use crate::{
    Connection, DialError, DialTarget, Node, NodeConfig, NodeEvent, PairingCode,
    link::{Inbound, Outbound, Peer},
};

struct Device {
    node: Node,
    events: mpsc::UnboundedReceiver<NodeEvent>,
    identity: Arc<Identity>,
    _dir: TempDir,
}

impl Device {
    fn new(name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let identity = Arc::new(Identity::load_or_create_in(dir.path()).unwrap());
        let (node, events) = Node::new(NodeConfig {
            identity: identity.clone(),
            name: name.into(),
            version: "0.1.0".into(),
            trust_path: dir.path().join("trust.json"),
            serve: Arc::new(echo_host),
        })
        .unwrap();
        Self {
            node,
            events,
            identity,
            _dir: dir,
        }
    }

    fn target(&self) -> DialTarget {
        DialTarget {
            device_id: self.identity.id(),
            name: "Host".into(),
            public_key: self.identity.public_key(),
        }
    }

    async fn next_event(&mut self, matches: impl Fn(&NodeEvent) -> bool) -> NodeEvent {
        timeout(Duration::from_secs(5), async {
            loop {
                let event = self.events.recv().await.expect("events open");
                if matches(&event) {
                    return event;
                }
            }
        })
        .await
        .expect("event in time")
    }
}

// A host that answers pings, enough to see messages go both ways.
fn echo_host() -> Connection {
    let (client_tx, mut client_rx) = mpsc::channel::<ClientMessage>(16);
    let (host_tx, host_rx) = mpsc::channel(16);
    tokio::spawn(async move {
        while let Some(message) = client_rx.recv().await {
            if message == ClientMessage::Ping && host_tx.send(HostMessage::Pong).await.is_err() {
                break;
            }
        }
    });
    Connection {
        tx: client_tx,
        rx: host_rx,
    }
}

// Stands in for the server: forwards frames between the devices it knows and reports the rest
// as undeliverable, like `server/src/relay.ts`.
async fn connect(devices: &[&Device]) -> Vec<(DeviceId, mpsc::Sender<Inbound>)> {
    let mut inboxes = Vec::new();
    let (all_tx, mut all_rx) = mpsc::channel::<(DeviceId, Outbound)>(1024);
    for device in devices {
        let (inbound_tx, inbound_rx) = mpsc::channel(1024);
        let (outbound_tx, mut outbound_rx) = mpsc::channel(1024);
        let node = device.node.clone();
        tokio::spawn(async move { node.route(inbound_rx, outbound_tx).await });
        let id = device.identity.id();
        let all = all_tx.clone();
        tokio::spawn(async move {
            while let Some(message) = outbound_rx.recv().await {
                if all.send((id, message)).await.is_err() {
                    break;
                }
            }
        });
        inboxes.push((id, inbound_tx));
    }
    let senders = inboxes.clone();
    tokio::spawn(async move {
        while let Some((from, message)) = all_rx.recv().await {
            let Outbound::Frame(bytes) = message else {
                continue;
            };
            let frame = RelayFrame::decode(&bytes).unwrap();
            assert_eq!(frame.from, from);
            match inboxes.iter().find(|(id, _)| *id == frame.to) {
                Some((_, inbox)) => _ = inbox.send(Inbound::Frame(bytes)).await,
                None => {
                    let channel = u32::from_be_bytes(bytes[34..38].try_into().unwrap());
                    let (_, sender) = inboxes.iter().find(|(id, _)| *id == from).unwrap();
                    _ = sender
                        .send(Inbound::Undeliverable {
                            device_id: frame.to,
                            channel,
                        })
                        .await;
                }
            }
        }
    });
    for device in devices {
        while !device.node.is_connected() {
            tokio::task::yield_now().await;
        }
    }
    senders
}

fn peer(device_id: DeviceId, online: bool, accepting: bool, connection: u64) -> Peer {
    Peer {
        presence: crate::Presence {
            device_id,
            online,
            accepting,
        },
        connection,
    }
}

async fn pair(host: &mut Device, client: &Device) {
    host.node.set_accepting(true);
    let dialing = {
        let node = client.node.clone();
        let target = host.target();
        tokio::spawn(async move { node.dial(target, |_| {}).await })
    };
    let NodeEvent::PairingRequested(request) = host
        .next_event(|event| matches!(event, NodeEvent::PairingRequested(_)))
        .await
    else {
        unreachable!()
    };
    host.node.respond(request.id, true);
    dialing.await.unwrap().unwrap();
}

async fn ping(connection: &mut Connection) {
    connection.tx.send(ClientMessage::Ping).await.unwrap();
    let reply = timeout(Duration::from_secs(5), connection.rx.recv())
        .await
        .unwrap();
    assert_eq!(reply, Some(HostMessage::Pong));
}

async fn dial(
    client: &Device,
    target: DialTarget,
) -> (Result<Connection, DialError>, Option<PairingCode>) {
    let (code_tx, mut code_rx) = mpsc::unbounded_channel();
    let result = client
        .node
        .dial(target, move |code| _ = code_tx.send(code))
        .await;
    (result, code_rx.try_recv().ok())
}

#[tokio::test(flavor = "multi_thread")]
async fn pairs_once_then_reconnects_without_asking() {
    let mut host = Device::new("Host");
    let client = Device::new("Laptop");
    connect(&[&host, &client]).await;
    host.node.set_accepting(true);

    let dialing = {
        let node = client.node.clone();
        let target = host.target();
        tokio::spawn(async move {
            let (code_tx, mut code_rx) = mpsc::unbounded_channel();
            let result = node.dial(target, move |code| _ = code_tx.send(code)).await;
            (result, code_rx.recv().await)
        })
    };
    let NodeEvent::PairingRequested(request) = host
        .next_event(|event| matches!(event, NodeEvent::PairingRequested(_)))
        .await
    else {
        unreachable!()
    };
    assert_eq!(request.device_id, client.identity.id());
    assert_eq!(request.name, "Laptop");
    host.node.respond(request.id, true);

    let (result, code) = dialing.await.unwrap();
    assert_eq!(code, Some(request.code), "both sides show the same code");
    let mut connection = result.unwrap();
    ping(&mut connection).await;
    host.next_event(
        |event| matches!(event, NodeEvent::ClientConnected { name, .. } if name == "Laptop"),
    )
    .await;

    assert!(
        host.node
            .trust()
            .client(&client.identity.public_key())
            .is_some()
    );
    assert!(client.node.trust().host(host.identity.id()).is_some());

    let (again, code) = dial(&client, host.target()).await;
    assert_eq!(code, None, "a paired device isn't asked again");
    ping(&mut again.unwrap()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_isnt_accepting_refuses() {
    let host = Device::new("Host");
    let client = Device::new("Laptop");
    connect(&[&host, &client]).await;
    let (result, _) = dial(&client, host.target()).await;
    assert_eq!(result.err(), Some(DialError::Refused));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_pairing_trusts_nothing() {
    let mut host = Device::new("Host");
    let client = Device::new("Laptop");
    connect(&[&host, &client]).await;
    host.node.set_accepting(true);
    let dialing = {
        let node = client.node.clone();
        let target = host.target();
        tokio::spawn(async move { node.dial(target, |_| {}).await })
    };
    let NodeEvent::PairingRequested(request) = host
        .next_event(|event| matches!(event, NodeEvent::PairingRequested(_)))
        .await
    else {
        unreachable!()
    };
    host.node.respond(request.id, false);
    assert_eq!(dialing.await.unwrap().err(), Some(DialError::Denied));
    assert!(host.node.trust().clients.is_empty());
    assert!(client.node.trust().hosts.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_access_cuts_a_connected_client() {
    let mut host = Device::new("Host");
    let client = Device::new("Laptop");
    connect(&[&host, &client]).await;
    host.node.set_accepting(true);
    let dialing = {
        let node = client.node.clone();
        let target = host.target();
        tokio::spawn(async move { node.dial(target, |_| {}).await })
    };
    let NodeEvent::PairingRequested(request) = host
        .next_event(|event| matches!(event, NodeEvent::PairingRequested(_)))
        .await
    else {
        unreachable!()
    };
    host.node.respond(request.id, true);
    let mut connection = dialing.await.unwrap().unwrap();
    ping(&mut connection).await;

    host.node.remove_client(client.identity.id()).unwrap();
    let closed = timeout(Duration::from_secs(5), connection.rx.recv())
        .await
        .unwrap();
    assert_eq!(closed, None);

    let dialing = {
        let node = client.node.clone();
        let target = host.target();
        tokio::spawn(async move { node.dial(target, |_| {}).await })
    };
    let NodeEvent::PairingRequested(request) = host
        .next_event(|event| matches!(event, NodeEvent::PairingRequested(_)))
        .await
    else {
        unreachable!()
    };
    host.node.respond(request.id, false);
    assert_eq!(
        dialing.await.unwrap().err(),
        Some(DialError::Denied),
        "pairing again needs approval"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_host_key_is_refused_before_connecting() {
    let mut host = Device::new("Host");
    let client = Device::new("Laptop");
    connect(&[&host, &client]).await;
    host.node.set_accepting(true);
    let dialing = {
        let node = client.node.clone();
        let target = host.target();
        tokio::spawn(async move { node.dial(target, |_| {}).await })
    };
    let NodeEvent::PairingRequested(request) = host
        .next_event(|event| matches!(event, NodeEvent::PairingRequested(_)))
        .await
    else {
        unreachable!()
    };
    host.node.respond(request.id, true);
    dialing.await.unwrap().unwrap();

    let impostor = Device::new("Impostor");
    let target = DialTarget {
        public_key: impostor.identity.public_key(),
        ..host.target()
    };
    let (result, _) = dial(&client, target).await;
    assert_eq!(result.err(), Some(DialError::KeyChanged));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offline_host_fails_fast() {
    let client = Device::new("Laptop");
    let offline = Device::new("Offline");
    connect(&[&client]).await;
    let (result, _) = dial(&client, offline.target()).await;
    assert_eq!(result.err(), Some(DialError::Offline));
}

#[tokio::test(flavor = "multi_thread")]
async fn dialing_without_the_relay_fails() {
    let client = Device::new("Laptop");
    let host = Device::new("Host");
    let (result, _) = dial(&client, host.target()).await;
    assert_eq!(result.err(), Some(DialError::NotConnected));
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnecting_never_asks_and_forgets_a_host_that_said_no() {
    let mut host = Device::new("Host");
    let client = Device::new("Laptop");
    connect(&[&host, &client]).await;
    host.node.set_accepting(true);
    assert_eq!(
        client.node.reconnect(host.identity.id()).await.err(),
        Some(DialError::NotPaired)
    );

    let dialing = {
        let node = client.node.clone();
        let target = host.target();
        tokio::spawn(async move { node.dial(target, |_| {}).await })
    };
    let NodeEvent::PairingRequested(request) = host
        .next_event(|event| matches!(event, NodeEvent::PairingRequested(_)))
        .await
    else {
        unreachable!()
    };
    host.node.respond(request.id, true);
    dialing.await.unwrap().unwrap();

    let mut connection = client.node.reconnect(host.identity.id()).await.unwrap();
    ping(&mut connection).await;

    host.node.remove_client(client.identity.id()).unwrap();
    assert_eq!(
        client.node.reconnect(host.identity.id()).await.err(),
        Some(DialError::Denied)
    );
    assert!(client.node.trust().hosts.is_empty());
    while let Ok(event) = host.events.try_recv() {
        assert!(!matches!(event, NodeEvent::PairingRequested(_)));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn waits_until_a_host_is_reachable() {
    let host = Device::new("Host");
    let client = Device::new("Laptop");
    let waiting = {
        let node = client.node.clone();
        let id = host.identity.id();
        tokio::spawn(async move { node.wait_until_reachable(id).await })
    };
    let (inbound_tx, inbound_rx) = mpsc::channel(16);
    let (outbound_tx, _outbound_rx) = mpsc::channel(16);
    let node = client.node.clone();
    tokio::spawn(async move { node.route(inbound_rx, outbound_tx).await });
    let ready = Inbound::Ready {
        peers: vec![peer(host.identity.id(), true, false, 1)],
    };
    inbound_tx.send(ready).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!waiting.is_finished(), "online but not letting anyone in");
    let accepting = Inbound::Presence(peer(host.identity.id(), true, true, 1));
    inbound_tx.send(accepting).await.unwrap();
    timeout(Duration::from_secs(5), waiting)
        .await
        .expect("reachable once linked")
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_back_on_the_relay_ends_its_old_channels() {
    let mut host = Device::new("Host");
    let client = Device::new("Laptop");
    let inboxes = connect(&[&host, &client]).await;
    pair(&mut host, &client).await;
    let (_, client_inbox) = inboxes
        .iter()
        .find(|(id, _)| *id == client.identity.id())
        .unwrap();
    let host_id = host.identity.id();
    let presence = |connection| Inbound::Presence(peer(host_id, true, true, connection));
    client_inbox.send(presence(1)).await.unwrap();

    let mut connection = client.node.reconnect(host_id).await.unwrap();
    ping(&mut connection).await;
    client_inbox.send(presence(1)).await.unwrap();
    ping(&mut connection).await;

    client_inbox.send(presence(2)).await.unwrap();
    let ended = timeout(Duration::from_secs(5), connection.rx.recv())
        .await
        .expect("ended in time");
    assert_eq!(ended, None);
    let mut connection = client.node.reconnect(host_id).await.unwrap();
    ping(&mut connection).await;

    client_inbox
        .send(Inbound::Presence(peer(host_id, false, false, 0)))
        .await
        .unwrap();
    let ended = timeout(Duration::from_secs(5), connection.rx.recv())
        .await
        .expect("ended in time");
    assert_eq!(ended, None);
}
