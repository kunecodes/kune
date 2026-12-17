use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use identity::Identity;
use protocol::{
    ClientMessage, DeviceId, HostMessage, PublicKey, Timestamp,
    relay::{FrameKind, MAX_CHANNEL, RelayFrame, Sender},
};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::timeout,
};

use crate::{
    Connection, DialError, PairingCode, RelayError,
    link::{self, Inbound, Outbound, Peer},
    secure::{self, Cipher, ClientHello, ClientReveal, Handshake, HostHello, HostStatus, Status},
    trust::{Trust, TrustFile, TrustedDevice},
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const PAIRING_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_HOST_CHANNELS: usize = 16;
const INBOX: usize = 1024;
const CONNECTION_CAPACITY: usize = 256;

pub type Serve = Arc<dyn Fn() -> Connection + Send + Sync>;

pub struct NodeConfig {
    pub identity: Arc<Identity>,
    // What hosts show in their pairing prompt, until `set_name`.
    pub name: String,
    pub version: String,
    pub trust_path: PathBuf,
    // A fresh connection to this device's own host, for each client let in.
    pub serve: Serve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presence {
    pub device_id: DeviceId,
    pub online: bool,
    pub accepting: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PairingId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingRequest {
    pub id: PairingId,
    pub device_id: DeviceId,
    pub name: String,
    pub code: PairingCode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeEvent {
    Connected { peers: Vec<Presence> },
    Presence(Presence),
    Disconnected,
    // Another device wants in and its code needs comparing; answer with `Node::respond`.
    PairingRequested(PairingRequest),
    // Answered, timed out, or the other device gave up.
    PairingEnded { id: PairingId },
    ClientConnected { device_id: DeviceId, name: String },
    ClientDisconnected { device_id: DeviceId },
    TrustChanged,
}

#[derive(Clone, Debug)]
pub struct DialTarget {
    pub device_id: DeviceId,
    pub name: String,
    // The key the server lists; checked against the pinned one if this host was paired before.
    pub public_key: PublicKey,
}

// The device on the relay: one link to the server, carrying any number of encrypted channels,
// as a host (other devices using this one) and as a client (this one using others). Its async
// methods need a tokio runtime.
#[derive(Clone)]
pub struct Node {
    inner: Arc<Inner>,
}

struct Inner {
    config: NodeConfig,
    trust_file: TrustFile,
    state: Mutex<State>,
    events: mpsc::UnboundedSender<NodeEvent>,
    // Bumped when trust or `accepting` changes, so live clients check they're still allowed.
    access: watch::Sender<u64>,
    // Bumped when the link or a peer's presence changes.
    presence: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    link: Option<mpsc::Sender<Outbound>>,
    accepting: bool,
    trust: Trust,
    channels: HashMap<ChannelKey, mpsc::Sender<Input>>,
    pairings: HashMap<PairingId, oneshot::Sender<bool>>,
    name: String,
    next_pairing: u64,
    peers: HashMap<DeviceId, Presence>,
    connections: HashMap<DeviceId, u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Side {
    Host,
    Client,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct ChannelKey {
    peer: DeviceId,
    channel: u32,
    side: Side,
}

enum Input {
    Frame(RelayFrame),
    Undeliverable,
}

impl Node {
    pub fn new(
        config: NodeConfig,
    ) -> Result<(Self, mpsc::UnboundedReceiver<NodeEvent>), RelayError> {
        let trust_file = TrustFile::new(config.trust_path.clone());
        let trust = trust_file.load()?;
        let (events, receiver) = mpsc::unbounded_channel();
        let name = config.name.clone();
        let node = Self {
            inner: Arc::new(Inner {
                config,
                trust_file,
                state: Mutex::new(State {
                    trust,
                    name,
                    ..State::default()
                }),
                events,
                access: watch::Sender::new(0),
                presence: watch::Sender::new(0),
            }),
        };
        Ok((node, receiver))
    }

    pub fn device_id(&self) -> DeviceId {
        self.inner.config.identity.id()
    }

    // Connects to the relay at `url` with an access token and serves until the link drops.
    pub async fn run(&self, url: &str, token: &str) -> Result<(), RelayError> {
        if self.inner.state().link.is_some() {
            return Err(RelayError::AlreadyRunning);
        }
        let socket = link::connect(url, token).await?;
        let (inbound_tx, inbound_rx) = mpsc::channel(INBOX);
        let (outbound_tx, outbound_rx) = mpsc::channel(INBOX);
        let (pumped, ()) = tokio::join!(
            link::pump(socket, inbound_tx, outbound_rx),
            self.route(inbound_rx, outbound_tx),
        );
        pumped
    }

    pub fn is_connected(&self) -> bool {
        self.inner.state().link.is_some()
    }

    pub fn peers(&self) -> Vec<Presence> {
        self.inner.state().peers.values().copied().collect()
    }

    // Waits until this device is on the relay and `device_id` is online and letting clients in.
    pub async fn wait_until_reachable(&self, device_id: DeviceId) {
        let mut changes = self.inner.presence.subscribe();
        loop {
            let reachable = {
                let state = self.inner.state();
                state.link.is_some()
                    && state
                        .peers
                        .get(&device_id)
                        .is_some_and(|peer| peer.online && peer.accepting)
            };
            if reachable || changes.changed().await.is_err() {
                return;
            }
        }
    }

    // What hosts show for this device from now on.
    pub fn set_name(&self, name: impl Into<String>) {
        self.inner.state().name = name.into();
    }

    pub fn trust(&self) -> Trust {
        self.inner.state().trust.clone()
    }

    pub fn set_accepting(&self, accepting: bool) {
        let mut state = self.inner.state();
        if state.accepting == accepting {
            return;
        }
        state.accepting = accepting;
        if let Some(link) = &state.link {
            _ = link.try_send(Outbound::Accepting(accepting));
        }
        if !accepting {
            for (_, pending) in state.pairings.drain() {
                _ = pending.send(false);
            }
        }
        drop(state);
        self.inner.access.send_modify(|generation| *generation += 1);
    }

    pub fn respond(&self, id: PairingId, allow: bool) {
        if let Some(pending) = self.inner.state().pairings.remove(&id) {
            _ = pending.send(allow);
        }
    }

    // Takes back a client's access; it's cut off right away if it's connected.
    pub fn remove_client(&self, device_id: DeviceId) -> Result<(), RelayError> {
        let removed = self
            .inner
            .update_trust(|trust| trust.remove_client(device_id))?;
        if removed {
            self.inner.access.send_modify(|generation| *generation += 1);
        }
        Ok(())
    }

    // Stops trusting a host; reconnecting to it takes pairing again.
    pub fn remove_host(&self, device_id: DeviceId) -> Result<(), RelayError> {
        self.inner
            .update_trust(|trust| trust.remove_host(device_id))?;
        Ok(())
    }

    // Connects to a host paired before, without asking it to pair again. A host that no longer
    // lets this device in is forgotten.
    pub async fn reconnect(&self, device_id: DeviceId) -> Result<Connection, DialError> {
        let pinned = self.inner.state().trust.host(device_id).cloned();
        let Some(host) = pinned else {
            return Err(DialError::NotPaired);
        };
        let target = DialTarget {
            device_id,
            name: host.name,
            public_key: host.public_key,
        };
        let result = self.open(target, None).await;
        if result
            .as_ref()
            .is_err_and(|error| *error == DialError::Denied)
        {
            self.remove_host(device_id)?;
        }
        result
    }

    pub async fn dial(
        &self,
        target: DialTarget,
        on_pending: impl FnOnce(PairingCode) + Send + 'static,
    ) -> Result<Connection, DialError> {
        self.open(target, Some(Box::new(on_pending))).await
    }

    async fn open(
        &self,
        target: DialTarget,
        on_pending: Option<Box<dyn FnOnce(PairingCode) + Send>>,
    ) -> Result<Connection, DialError> {
        let inner = &self.inner;
        let me = inner.config.identity.id();
        let may_pair = on_pending.is_some();
        let pinned = inner.state().trust.host(target.device_id).cloned();
        if let Some(pinned) = &pinned
            && pinned.public_key != target.public_key
        {
            return Err(DialError::KeyChanged);
        }
        let (channel, mut inbox, link) = inner.open_client_channel(target.device_id)?;
        let guard = ChannelGuard {
            inner: inner.clone(),
            key: ChannelKey {
                peer: target.device_id,
                channel,
                side: Side::Client,
            },
        };
        let out = Out {
            link,
            to: target.device_id,
            from: me,
            channel,
            sender: Sender::Client,
        };

        let private_key = inner.config.identity.private_key().to_bytes();
        let prologue = secure::prologue(me, target.device_id, channel);
        let mut handshake = Handshake::initiator(&private_key, &target.public_key, &prologue)?;
        let client_nonce = secure::nonce();
        let hello = ClientHello {
            name: inner.state().name.clone(),
            version: inner.config.version.clone(),
            paired: pinned.is_some(),
            may_pair,
            commit: secure::commit(&client_nonce),
        };
        out.send(FrameKind::Handshake, handshake.write(&json(&hello))?)
            .await?;

        let reply = match timeout(HANDSHAKE_TIMEOUT, next_frame(&mut inbox)).await {
            Err(_) => return Err(DialError::TimedOut),
            Ok(reply) => reply?,
        };
        if reply.kind != FrameKind::Handshake {
            return Err(RelayError::Protocol("expected the host's handshake".into()).into());
        }
        let host_hello: HostHello = parse(&handshake.read(&reply.payload)?)?;
        let (mut cipher, hash) = handshake.finish()?;
        out.seal(
            &mut cipher,
            &json(&ClientReveal {
                nonce: client_nonce,
            }),
        )
        .await?;
        let code = PairingCode::derive(&hash, &client_nonce, &host_hello.nonce);

        let mut on_pending = on_pending;
        let mut asked = false;
        loop {
            let wait = if !asked {
                HANDSHAKE_TIMEOUT
            } else {
                PAIRING_TIMEOUT + HANDSHAKE_TIMEOUT
            };
            let message = match timeout(wait, receive(&mut cipher, &mut inbox)).await {
                Err(_) => return Err(DialError::TimedOut),
                Ok(message) => message?,
            };
            let status: HostStatus = parse(&message)?;
            match status.status {
                Status::Pending => {
                    let Some(on_pending) = on_pending.take() else {
                        return Err(RelayError::Protocol("the host asked to pair".into()).into());
                    };
                    asked = true;
                    on_pending(code.clone());
                }
                Status::Accepted => break,
                Status::Denied => return Err(DialError::Denied),
                Status::Refused => return Err(DialError::Refused),
            }
        }

        if pinned.is_none() {
            let host = TrustedDevice {
                device_id: target.device_id,
                name: target.name.clone(),
                public_key: target.public_key,
                added_at: Timestamp::now(),
            };
            inner.update_trust(|trust| trust.add_host(host))?;
        }

        let (client_tx, client_rx) = mpsc::channel(CONNECTION_CAPACITY);
        let (host_tx, host_rx) = mpsc::channel(CONNECTION_CAPACITY);
        tokio::spawn(async move {
            let _guard = guard;
            if let Err(error) = pump_client(cipher, inbox, out.clone(), client_rx, host_tx).await {
                tracing::debug!(%error, "remote host channel ended");
            }
            out.close().await;
        });
        Ok(Connection {
            tx: client_tx,
            rx: host_rx,
        })
    }

    pub(crate) async fn route(
        &self,
        mut inbound: mpsc::Receiver<Inbound>,
        outbound: mpsc::Sender<Outbound>,
    ) {
        let inner = &self.inner;
        {
            let mut state = inner.state();
            state.link = Some(outbound.clone());
            _ = outbound.try_send(Outbound::Accepting(state.accepting));
        }
        let _link = LinkGuard(inner.clone());
        while let Some(message) = inbound.recv().await {
            match message {
                Inbound::Ready { peers } => {
                    {
                        let mut state = inner.state();
                        state.peers = (peers.iter())
                            .map(|peer| (peer.presence.device_id, peer.presence))
                            .collect();
                        state.connections = (peers.iter())
                            .map(|peer| (peer.presence.device_id, peer.connection))
                            .collect();
                    }
                    inner.presence.send_modify(|generation| *generation += 1);
                    let peers = peers.into_iter().map(|peer| peer.presence).collect();
                    inner.emit(NodeEvent::Connected { peers });
                }
                Inbound::Presence(Peer {
                    presence,
                    connection,
                }) => {
                    let device_id = presence.device_id;
                    let gone = {
                        let mut state = inner.state();
                        let gone = if presence.online {
                            state.peers.insert(device_id, presence);
                            let previous = state.connections.insert(device_id, connection);
                            previous.is_some_and(|previous| previous != connection)
                        } else {
                            state.peers.remove(&device_id);
                            state.connections.remove(&device_id);
                            true
                        };
                        if gone {
                            peer_channels(&state, device_id)
                        } else {
                            Vec::new()
                        }
                    };
                    // Its end of every channel went with its old connection, along with any
                    // frames still on the way to it.
                    for inbox in gone {
                        _ = inbox.send(Input::Undeliverable).await;
                    }
                    inner.presence.send_modify(|generation| *generation += 1);
                    inner.emit(NodeEvent::Presence(presence));
                }
                Inbound::Undeliverable { device_id, channel } => {
                    // The top bit says which side this device was on when it sent the frame.
                    let side = if channel & !MAX_CHANNEL == 0 {
                        Side::Client
                    } else {
                        Side::Host
                    };
                    let key = ChannelKey {
                        peer: device_id,
                        channel: channel & MAX_CHANNEL,
                        side,
                    };
                    let inbox = inner.state().channels.get(&key).cloned();
                    if let Some(inbox) = inbox {
                        _ = inbox.send(Input::Undeliverable).await;
                    }
                }
                Inbound::Frame(bytes) => self.route_frame(&bytes, &outbound).await,
            }
        }
    }

    async fn route_frame(&self, bytes: &[u8], outbound: &mpsc::Sender<Outbound>) {
        let frame = match RelayFrame::decode(bytes) {
            Ok(frame) => frame,
            Err(error) => {
                tracing::debug!(%error, "dropping a relay frame");
                return;
            }
        };
        let inner = &self.inner;
        if frame.to != inner.config.identity.id() {
            return;
        }
        let side = match frame.sender {
            Sender::Client => Side::Host,
            Sender::Host => Side::Client,
        };
        let key = ChannelKey {
            peer: frame.from,
            channel: frame.channel,
            side,
        };
        let inbox = {
            let mut state = inner.state();
            match state.channels.get(&key) {
                Some(inbox) => Some(inbox.clone()),
                None if side == Side::Host && frame.kind == FrameKind::Handshake => {
                    let open = (state.channels.keys())
                        .filter(|key| key.side == Side::Host)
                        .count();
                    if open >= MAX_HOST_CHANNELS {
                        tracing::warn!("too many remote clients; ignoring another");
                        None
                    } else {
                        let (tx, rx) = mpsc::channel(INBOX);
                        state.channels.insert(key, tx.clone());
                        let out = Out {
                            link: outbound.clone(),
                            to: frame.from,
                            from: frame.to,
                            channel: frame.channel,
                            sender: Sender::Host,
                        };
                        tokio::spawn(host_channel(inner.clone(), key, rx, out));
                        Some(tx)
                    }
                }
                None => None,
            }
        };
        if let Some(inbox) = inbox {
            _ = inbox.send(Input::Frame(frame)).await;
        }
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn emit(&self, event: NodeEvent) {
        _ = self.events.send(event);
    }

    fn update_trust<T>(&self, change: impl FnOnce(&mut Trust) -> T) -> Result<T, RelayError> {
        let mut state = self.state();
        let mut trust = state.trust.clone();
        let result = change(&mut trust);
        self.trust_file.save(&trust)?;
        state.trust = trust;
        drop(state);
        self.emit(NodeEvent::TrustChanged);
        Ok(result)
    }

    fn open_client_channel(
        &self,
        peer: DeviceId,
    ) -> Result<(u32, mpsc::Receiver<Input>, mpsc::Sender<Outbound>), DialError> {
        let mut state = self.state();
        let link = state.link.clone().ok_or(DialError::NotConnected)?;
        let channel = loop {
            let mut bytes = [0; 4];
            getrandom::fill(&mut bytes).expect("the OS random number generator works");
            let channel = u32::from_be_bytes(bytes) & MAX_CHANNEL;
            let key = ChannelKey {
                peer,
                channel,
                side: Side::Client,
            };
            if !state.channels.contains_key(&key) {
                break channel;
            }
        };
        let (tx, rx) = mpsc::channel(INBOX);
        let key = ChannelKey {
            peer,
            channel,
            side: Side::Client,
        };
        state.channels.insert(key, tx);
        Ok((channel, rx, link))
    }

    fn allowed(&self, key: &PublicKey) -> bool {
        let state = self.state();
        state.accepting && state.trust.client(key).is_some()
    }
}

// Clears everything tied to the link when routing ends, also when the task is aborted.
struct LinkGuard(Arc<Inner>);

impl Drop for LinkGuard {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.link = None;
        state.channels.clear();
        state.peers.clear();
        state.connections.clear();
        state.pairings.clear();
        drop(state);
        self.0.presence.send_modify(|generation| *generation += 1);
        self.0.emit(NodeEvent::Disconnected);
    }
}

struct ChannelGuard {
    inner: Arc<Inner>,
    key: ChannelKey,
}

impl Drop for ChannelGuard {
    fn drop(&mut self) {
        self.inner.state().channels.remove(&self.key);
    }
}

#[derive(Clone)]
struct Out {
    link: mpsc::Sender<Outbound>,
    to: DeviceId,
    from: DeviceId,
    channel: u32,
    sender: Sender,
}

impl Out {
    async fn send(&self, kind: FrameKind, payload: Vec<u8>) -> Result<(), RelayError> {
        let frame = RelayFrame {
            kind,
            to: self.to,
            from: self.from,
            channel: self.channel,
            sender: self.sender,
            payload,
        };
        let bytes = frame
            .encode()
            .map_err(|error| RelayError::Protocol(error.to_string()))?;
        self.link
            .send(Outbound::Frame(bytes))
            .await
            .map_err(|_| RelayError::LinkLost)
    }

    async fn seal(&self, cipher: &mut Cipher, message: &[u8]) -> Result<(), RelayError> {
        for (kind, payload) in cipher.seal(message)? {
            self.send(kind, payload).await?;
        }
        Ok(())
    }

    async fn close(&self) {
        _ = self.send(FrameKind::Close, Vec::new()).await;
    }
}

fn peer_channels(state: &State, peer: DeviceId) -> Vec<mpsc::Sender<Input>> {
    (state.channels.iter())
        .filter(|(key, _)| key.peer == peer)
        .map(|(_, inbox)| inbox.clone())
        .collect()
}

async fn next_frame(inbox: &mut mpsc::Receiver<Input>) -> Result<RelayFrame, RelayError> {
    match inbox.recv().await {
        Some(Input::Frame(frame)) if frame.kind == FrameKind::Close => {
            Err(RelayError::ChannelClosed)
        }
        Some(Input::Frame(frame)) => Ok(frame),
        Some(Input::Undeliverable) => Err(RelayError::Unreachable),
        None => Err(RelayError::LinkLost),
    }
}

async fn receive(
    cipher: &mut Cipher,
    inbox: &mut mpsc::Receiver<Input>,
) -> Result<Vec<u8>, RelayError> {
    loop {
        let frame = next_frame(inbox).await?;
        if let Some(message) = cipher.open(frame.kind, &frame.payload)? {
            return Ok(message);
        }
    }
}

async fn host_channel(
    inner: Arc<Inner>,
    key: ChannelKey,
    mut inbox: mpsc::Receiver<Input>,
    out: Out,
) {
    let _guard = ChannelGuard {
        inner: inner.clone(),
        key,
    };
    match serve_client(&inner, key, &mut inbox, &out).await {
        Ok(()) | Err(RelayError::ChannelClosed | RelayError::LinkLost) => {}
        Err(error) => tracing::debug!(peer = %key.peer, %error, "remote client channel ended"),
    }
    out.close().await;
}

async fn serve_client(
    inner: &Arc<Inner>,
    key: ChannelKey,
    inbox: &mut mpsc::Receiver<Input>,
    out: &Out,
) -> Result<(), RelayError> {
    let me = inner.config.identity.id();
    let first = timeout(HANDSHAKE_TIMEOUT, next_frame(inbox))
        .await
        .map_err(|_| RelayError::TimedOut)??;
    let private_key = inner.config.identity.private_key().to_bytes();
    let prologue = secure::prologue(key.peer, me, key.channel);
    let mut handshake = Handshake::responder(&private_key, &prologue)?;
    let hello: ClientHello = parse(&handshake.read(&first.payload)?)?;
    let client_key = handshake
        .remote_key()
        .ok_or_else(|| RelayError::Protocol("no client key".into()))?;
    let host_nonce = secure::nonce();
    out.send(
        FrameKind::Handshake,
        handshake.write(&json(&HostHello { nonce: host_nonce }))?,
    )
    .await?;
    let (mut cipher, hash) = handshake.finish()?;
    let reveal: ClientReveal = parse(
        &timeout(HANDSHAKE_TIMEOUT, receive(&mut cipher, inbox))
            .await
            .map_err(|_| RelayError::TimedOut)??,
    )?;
    if secure::commit(&reveal.nonce) != hello.commit {
        return Err(RelayError::Protocol(
            "the client's nonce doesn't match its commitment".into(),
        ));
    }
    let code = PairingCode::derive(&hash, &reveal.nonce, &host_nonce);
    let status = |status| json(&HostStatus { status });

    let (accepting, trusted) = {
        let state = inner.state();
        (state.accepting, state.trust.client(&client_key).is_some())
    };
    if !accepting {
        out.seal(&mut cipher, &status(Status::Refused)).await?;
        return Ok(());
    }
    // A client without this host pinned can't tell it's really talking to this host, so it
    // pairs again even if this host already lets it in.
    if !(trusted && hello.paired) {
        if !hello.may_pair {
            out.seal(&mut cipher, &status(Status::Denied)).await?;
            return Ok(());
        }
        out.seal(&mut cipher, &status(Status::Pending)).await?;
        if !pair(inner, key.peer, &hello.name, code, inbox).await? {
            out.seal(&mut cipher, &status(Status::Denied)).await?;
            return Ok(());
        }
        let client = TrustedDevice {
            device_id: key.peer,
            name: hello.name.clone(),
            public_key: client_key,
            added_at: Timestamp::now(),
        };
        inner.update_trust(|trust| trust.add_client(client))?;
    }
    out.seal(&mut cipher, &status(Status::Accepted)).await?;

    let name = inner
        .state()
        .trust
        .client(&client_key)
        .map_or(hello.name, |client| client.name.clone());
    inner.emit(NodeEvent::ClientConnected {
        device_id: key.peer,
        name,
    });
    let result = pump_host(inner, &client_key, cipher, inbox, out).await;
    inner.emit(NodeEvent::ClientDisconnected {
        device_id: key.peer,
    });
    result
}

async fn pair(
    inner: &Arc<Inner>,
    device_id: DeviceId,
    name: &str,
    code: PairingCode,
    inbox: &mut mpsc::Receiver<Input>,
) -> Result<bool, RelayError> {
    let (decision_tx, decision_rx) = oneshot::channel();
    let id = {
        let mut state = inner.state();
        state.next_pairing += 1;
        let id = PairingId(state.next_pairing);
        state.pairings.insert(id, decision_tx);
        id
    };
    inner.emit(NodeEvent::PairingRequested(PairingRequest {
        id,
        device_id,
        name: name.to_owned(),
        code,
    }));
    let decision = tokio::select! {
        decision = decision_rx => Ok(decision.unwrap_or(false)),
        () = tokio::time::sleep(PAIRING_TIMEOUT) => Ok(false),
        // Nothing else is expected while waiting: any frame or the link ending means it's over.
        input = next_frame(inbox) => input.and(Err(RelayError::ChannelClosed)),
    };
    inner.state().pairings.remove(&id);
    inner.emit(NodeEvent::PairingEnded { id });
    decision
}

async fn pump_host(
    inner: &Arc<Inner>,
    client_key: &PublicKey,
    mut cipher: Cipher,
    inbox: &mut mpsc::Receiver<Input>,
    out: &Out,
) -> Result<(), RelayError> {
    let crate::Connection { tx, mut rx } = (inner.config.serve)();
    let mut access = inner.access.subscribe();
    loop {
        tokio::select! {
            frame = next_frame(inbox) => {
                let frame = frame?;
                if let Some(bytes) = cipher.open(frame.kind, &frame.payload)? {
                    let message: ClientMessage = protocol::decode(&bytes)
                        .map_err(|error| RelayError::Protocol(error.to_string()))?;
                    if tx.send(message).await.is_err() {
                        return Ok(());
                    }
                }
            }
            message = rx.recv() => {
                let Some(message) = message else { return Ok(()) };
                out.seal(&mut cipher, &encode(&message)?).await?;
            }
            changed = access.changed() => {
                if changed.is_err() || !inner.allowed(client_key) {
                    return Ok(());
                }
            }
        }
    }
}

async fn pump_client(
    mut cipher: Cipher,
    mut inbox: mpsc::Receiver<Input>,
    out: Out,
    mut outgoing: mpsc::Receiver<ClientMessage>,
    incoming: mpsc::Sender<HostMessage>,
) -> Result<(), RelayError> {
    loop {
        tokio::select! {
            frame = next_frame(&mut inbox) => {
                let frame = frame?;
                if let Some(bytes) = cipher.open(frame.kind, &frame.payload)? {
                    let message: HostMessage = protocol::decode(&bytes)
                        .map_err(|error| RelayError::Protocol(error.to_string()))?;
                    if incoming.send(message).await.is_err() {
                        return Ok(());
                    }
                }
            }
            message = outgoing.recv() => {
                let Some(message) = message else { return Ok(()) };
                out.seal(&mut cipher, &encode(&message)?).await?;
            }
        }
    }
}

fn encode<T: Serialize>(message: &T) -> Result<Vec<u8>, RelayError> {
    protocol::encode(message).map_err(|error| RelayError::Protocol(error.to_string()))
}

fn json<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).expect("serializes")
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RelayError> {
    serde_json::from_slice(bytes).map_err(|error| RelayError::Protocol(error.to_string()))
}
