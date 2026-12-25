#![allow(dead_code)]

pub mod fake_relay;
pub mod scenarios;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures::{FutureExt, future::BoxFuture};
use protocol::{
    ClientMessage, DeviceId, HostMessage, ProtocolVersion, PublicKey,
    relay::{DenyReason, PairingCode},
};
use remote::{
    Admission, Connection, Gatekeeper, Link, LinkConfig, LinkState, LinkStatus, Peer, TokenError,
    TokenSource,
};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use x25519_dalek::StaticSecret;

pub const WAIT: Duration = Duration::from_secs(10);

// What the scenarios need from a relay: where it is, and signing a device in. `account` is
// a label; the same label is the same account.
pub trait Relay {
    fn url(&self) -> String;
    fn add_device(&self, account: &str, device: &Device) -> impl Future<Output = (Uuid, String)>;
}

pub struct Device {
    pub id: DeviceId,
    pub secret: StaticSecret,
    pub key: PublicKey,
}

impl Device {
    pub fn new() -> Self {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).unwrap();
        let secret = StaticSecret::from(bytes);
        let key = PublicKey::from_bytes(x25519_dalek::PublicKey::from(&secret).to_bytes());
        Self {
            id: DeviceId::from_uuid(Uuid::now_v7()),
            secret,
            key,
        }
    }
}

pub struct Tokens {
    pub current: Mutex<Result<String, TokenError>>,
    // Handed out once the relay refuses the current one.
    pub next: Mutex<Option<String>>,
}

impl TokenSource for Tokens {
    fn token(&self, rejected: Option<String>) -> BoxFuture<'static, Result<String, TokenError>> {
        let mut current = self.current.lock().unwrap();
        if rejected.is_some()
            && current.as_ref().ok() == rejected.as_ref()
            && let Some(next) = self.next.lock().unwrap().take()
        {
            *current = Ok(next);
        }
        let token = current.clone();
        async move { token }.boxed()
    }
}

// The host's end of an admitted channel, for the test to play the host.
pub struct HostEnd {
    pub peer: Peer,
    pub rx: mpsc::Receiver<ClientMessage>,
    pub tx: mpsc::Sender<HostMessage>,
}

pub struct Gate {
    pub admission: Mutex<Admission>,
    pub pairing: Mutex<Result<(), DenyReason>>,
    pub peers: Mutex<Vec<Peer>>,
    pub codes: Mutex<Vec<PairingCode>>,
    connections: mpsc::UnboundedSender<HostEnd>,
}

impl Gate {
    pub fn new(admission: Admission) -> (Arc<Self>, mpsc::UnboundedReceiver<HostEnd>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let gate = Arc::new(Self {
            admission: Mutex::new(admission),
            pairing: Mutex::new(Ok(())),
            peers: Mutex::default(),
            codes: Mutex::default(),
            connections: tx,
        });
        (gate, rx)
    }
}

impl Gatekeeper for Gate {
    fn open(&self, peer: &Peer) -> BoxFuture<'static, Admission> {
        self.peers.lock().unwrap().push(peer.clone());
        let admission = *self.admission.lock().unwrap();
        async move { admission }.boxed()
    }

    fn start_pairing(&self, _peer: &Peer) -> Result<(), DenyReason> {
        Ok(())
    }

    fn pair(&self, _peer: &Peer, code: PairingCode) -> BoxFuture<'static, Result<(), DenyReason>> {
        self.codes.lock().unwrap().push(code);
        let pairing = *self.pairing.lock().unwrap();
        async move { pairing }.boxed()
    }

    fn connect(&self, peer: &Peer) -> Connection {
        let (client_tx, client_rx) = mpsc::channel(256);
        let (host_tx, host_rx) = mpsc::channel(256);
        let _ = self.connections.send(HostEnd {
            peer: peer.clone(),
            rx: client_rx,
            tx: host_tx,
        });
        Connection {
            tx: client_tx,
            rx: host_rx,
        }
    }
}

pub struct Started {
    pub link: Link,
    pub tokens: Arc<Tokens>,
}

pub fn start(
    url: &str,
    account: Uuid,
    device: &Device,
    token: String,
    gate: Option<Arc<Gate>>,
) -> Started {
    start_with(
        url,
        account,
        device,
        token,
        gate.map(|gate| gate as Arc<dyn Gatekeeper>),
    )
}

pub fn start_with(
    url: &str,
    account: Uuid,
    device: &Device,
    token: String,
    gatekeeper: Option<Arc<dyn Gatekeeper>>,
) -> Started {
    let tokens = Arc::new(Tokens {
        current: Mutex::new(Ok(token)),
        next: Mutex::default(),
    });
    let link = Link::start(LinkConfig {
        url: url.into(),
        account,
        device_id: device.id,
        private_key: device.secret.clone(),
        name: "Test device".into(),
        platform: "windows".into(),
        app_version: "0.1.0".into(),
        tokens: tokens.clone(),
        gatekeeper,
    })
    .unwrap();
    Started { link, tokens }
}

pub async fn wait_for(link: &Link, what: impl Fn(&LinkState) -> bool) -> LinkState {
    wait_for_state(link.state(), what).await
}

pub async fn wait_for_state(
    mut state: watch::Receiver<LinkState>,
    what: impl Fn(&LinkState) -> bool,
) -> LinkState {
    let last = state.clone();
    match tokio::time::timeout(WAIT, state.wait_for(|state| what(state))).await {
        Ok(found) => found.unwrap().clone(),
        Err(_) => panic!("timed out; state: {:?}", *last.borrow()),
    }
}

pub async fn ready(link: &Link) -> LinkState {
    wait_for(link, |state| state.status == LinkStatus::Ready).await
}

pub async fn online(link: &Link, device: DeviceId) {
    wait_for(link, |state| state.device(device).is_some_and(|d| d.online)).await;
}

pub async fn recv<T>(rx: &mut mpsc::Receiver<T>) -> Option<T> {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("timed out")
}

pub fn welcome(host: DeviceId) -> HostMessage {
    HostMessage::Welcome {
        version: ProtocolVersion::CURRENT,
        host_id: host,
        host_name: "Gaming PC".into(),
        host_version: "0.1.0".into(),
    }
}

pub fn hello(device: DeviceId) -> ClientMessage {
    ClientMessage::Hello {
        version: ProtocolVersion::CURRENT,
        device_id: device,
        client_name: "Laptop".into(),
        client_version: "0.1.0".into(),
    }
}
