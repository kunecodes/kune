use std::{
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use futures::{SinkExt, StreamExt, future::BoxFuture};
use protocol::{
    ClientMessage, DeviceId, HostMessage, PublicKey,
    relay::{
        ChannelId, DenyReason, DirectoryDevice, FrameKind, PairingCode, RelayControl, RelayFrame,
        RevokedKey, close,
    },
};
use tokio::{
    runtime,
    sync::{mpsc, oneshot, watch},
    time::{MissedTickBehavior, sleep, timeout},
};
use tokio_tungstenite::tungstenite::{Bytes, Message};
use uuid::Uuid;
use x25519_dalek::StaticSecret;

use crate::{
    DialError, Gatekeeper,
    channel::{self, Local, Wire},
    mux::{Mux, Routed},
    socket::{self, ConnectError, Socket},
};

const READY_TIMEOUT: Duration = Duration::from_secs(10);
const PING_INTERVAL: Duration = Duration::from_secs(20);
// Nothing heard for this long (not even a pong) means the socket is dead.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(45);
const BACKOFF_START: Duration = Duration::from_millis(500);
const BACKOFF_CAP: Duration = Duration::from_secs(30);
// A socket that lasted this long starts the backoff over.
const STABLE: Duration = Duration::from_secs(60);
const SUPERSEDED_BACKOFF: Duration = Duration::from_secs(60);
const RESTART_RETRY: Duration = Duration::from_secs(5);
const WAKE_CHECK: Duration = Duration::from_secs(5);
// A check this much later than due means the machine slept, and the socket likely died with it.
const WAKE_GAP: Duration = Duration::from_secs(10);

pub struct Connection {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

pub trait TokenSource: Send + Sync + 'static {
    // A current access token, and not `rejected`, the last one the relay refused.
    fn token(&self, rejected: Option<String>) -> BoxFuture<'static, Result<String, TokenError>>;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TokenError {
    // Until `reconnect_now`.
    SignedOut,
    // Signed in, but the server can't be reached or won't answer now.
    Unavailable,
}

pub struct LinkConfig {
    pub url: String,
    // The signed-in account's user ID: every channel's handshake is bound to it.
    pub account: Uuid,
    pub device_id: DeviceId,
    pub private_key: StaticSecret,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    pub tokens: Arc<dyn TokenSource>,
    // `None`: other devices can't connect to this one.
    pub gatekeeper: Option<Arc<dyn Gatekeeper>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkStatus {
    Connecting { attempt: u32 },
    Ready,
    // These wait for `reconnect_now`.
    SignedOut,
    Removed,
    Incompatible,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinkState {
    pub status: LinkStatus,
    pub epoch: u64,
    // The account's devices, this one included, kept current from the relay.
    pub devices: Vec<DirectoryDevice>,
    pub revoked: Vec<RevokedKey>,
}

impl LinkState {
    pub fn device(&self, id: DeviceId) -> Option<&DirectoryDevice> {
        self.devices.iter().find(|device| device.id == id)
    }

    fn revoked_at(&self, id: DeviceId, key: PublicKey) -> Option<protocol::Timestamp> {
        self.revoked
            .iter()
            .filter(|revoked| revoked.device_id == id && revoked.public_key == key)
            .map(|revoked| revoked.revoked_at)
            .max()
    }
}

// This device's socket to the relay, on its own thread. Dropping it closes the socket and
// every channel.
pub struct Link {
    shared: Arc<Shared>,
    runtime: runtime::Handle,
    control: mpsc::UnboundedSender<Control>,
}

enum Control {
    ReconnectNow,
    Shutdown,
}

struct Shared {
    local: Arc<Local>,
    gatekeeper: Option<Arc<dyn Gatekeeper>>,
    mux: Mutex<Mux>,
    out: mpsc::Sender<RelayFrame>,
    state: watch::Sender<LinkState>,
}

impl Shared {
    fn mux(&self) -> std::sync::MutexGuard<'_, Mux> {
        self.mux.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_status(&self, status: LinkStatus) {
        self.state.send_if_modified(|state| {
            let changed = state.status != status;
            state.status = status;
            changed
        });
    }
}

impl Link {
    pub fn start(config: LinkConfig) -> io::Result<Self> {
        let runtime = runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (out_tx, out_rx) = mpsc::channel(256);
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let (state, _) = watch::channel(LinkState {
            status: LinkStatus::Connecting { attempt: 0 },
            epoch: 0,
            devices: Vec::new(),
            revoked: Vec::new(),
        });
        let shared = Arc::new(Shared {
            local: Arc::new(Local {
                account: config.account,
                device_id: config.device_id,
                private_key: config.private_key,
                name: config.name,
                platform: config.platform,
                app_version: config.app_version,
            }),
            gatekeeper: config.gatekeeper,
            mux: Mutex::default(),
            out: out_tx,
            state,
        });
        let handle = runtime.handle().clone();
        let run_shared = shared.clone();
        std::thread::Builder::new()
            .name("kune-relay".into())
            .spawn(move || {
                runtime.block_on(run(
                    run_shared,
                    config.url,
                    config.tokens,
                    out_rx,
                    control_rx,
                ));
            })?;
        Ok(Self {
            shared,
            runtime: handle,
            control: control_tx,
        })
    }

    pub fn state(&self) -> watch::Receiver<LinkState> {
        self.shared.state.subscribe()
    }

    // A channel to `peer`'s host. `host_key` is the key we trust for it (pinned, or the
    // directory's the first time); a directory saying otherwise fails with `IdentityChanged`.
    // With `pairing`, an unknown controller asks to pair and gets the code to show; without,
    // it fails with `PairingRequired`. Works on any executor. Dropping it closes the channel,
    // which also withdraws a pairing request.
    pub fn dial(
        &self,
        peer: DeviceId,
        host_key: PublicKey,
        pairing: Option<oneshot::Sender<PairingCode>>,
    ) -> impl Future<Output = Result<Connection, DialError>> + Send + use<> {
        let (mut tx, rx) = oneshot::channel();
        let shared = self.shared.clone();
        self.runtime.spawn(async move {
            let result = dial(shared, peer, host_key, pairing, tx.closed()).await;
            let _ = tx.send(result);
        });
        async move { rx.await.unwrap_or(Err(DialError::RelayUnavailable)) }
    }

    // Closes channels other devices opened to this one: `peer`'s after revoking it, or
    // everyone's (`None`) when incoming connections are turned off.
    pub fn close_incoming(&self, peer: Option<DeviceId>) {
        self.shared.mux().close(peer, false);
    }

    // Closes the channels this device opened to `peer`: after forgetting it.
    pub fn close_outgoing(&self, peer: DeviceId) {
        self.shared.mux().close(Some(peer), true);
    }

    // Reconnects now: after signing in again, or when the network is back.
    pub fn reconnect_now(&self) {
        let _ = self.control.send(Control::ReconnectNow);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Shutdown);
    }
}

async fn dial(
    shared: Arc<Shared>,
    peer: DeviceId,
    host_key: PublicKey,
    pairing: Option<oneshot::Sender<PairingCode>>,
    cancelled: impl Future<Output = ()>,
) -> Result<Connection, DialError> {
    let mut state = shared.state.subscribe();
    let ready = timeout(
        READY_TIMEOUT,
        state.wait_for(|state| state.status == LinkStatus::Ready),
    )
    .await
    .map_err(|_| DialError::RelayUnavailable)?
    .map_err(|_| DialError::RelayUnavailable)?
    .clone();
    let device = ready.device(peer).ok_or(DialError::UnknownDevice)?;
    if device.public_key != host_key {
        return Err(DialError::IdentityChanged);
    }
    if !device.online {
        return Err(DialError::Offline);
    }
    let channel = ChannelId::from_u64(getrandom::u64().map_err(|_| DialError::Closed)?);
    let frames = shared.mux().open(peer, channel);
    let wire = Wire {
        peer,
        channel,
        initiator: true,
        frames,
        out: shared.out.clone(),
    };
    channel::dial(wire, shared.local.clone(), host_key, pairing, cancelled).await
}

enum Outcome {
    Retry(Duration),
    // Until `reconnect_now`.
    Stop(LinkStatus),
    Shutdown,
}

async fn run(
    shared: Arc<Shared>,
    url: String,
    tokens: Arc<dyn TokenSource>,
    mut out: mpsc::Receiver<RelayFrame>,
    mut control: mpsc::UnboundedReceiver<Control>,
) {
    let mut attempt = 0;
    let mut auth_failures = 0;
    let mut rejected = None;
    loop {
        shared.set_status(LinkStatus::Connecting { attempt });
        let outcome = match tokens.token(rejected.clone()).await {
            Err(TokenError::SignedOut) => Outcome::Stop(LinkStatus::SignedOut),
            Err(TokenError::Unavailable) => {
                tracing::debug!("couldn't get an access token for the relay");
                Outcome::Retry(backoff(attempt))
            }
            Ok(token) => match socket::connect(&url, &token).await {
                Err(ConnectError::Unauthorized) => {
                    rejected = Some(token);
                    auth_failures += 1;
                    if auth_failures >= 2 {
                        Outcome::Stop(LinkStatus::SignedOut)
                    } else {
                        Outcome::Retry(Duration::ZERO)
                    }
                }
                Err(ConnectError::Incompatible) => Outcome::Stop(LinkStatus::Incompatible),
                Err(ConnectError::Failed(error)) => {
                    tracing::debug!(%error, "couldn't reach the relay");
                    Outcome::Retry(backoff(attempt))
                }
                Ok(socket) => {
                    let started = Instant::now();
                    let end = session(&shared, socket, &mut out, &mut control).await;
                    shared.mux().clear();
                    shared.state.send_modify(|state| {
                        for device in &mut state.devices {
                            device.online = false;
                        }
                    });
                    if end.ready {
                        auth_failures = 0;
                    }
                    if started.elapsed() >= STABLE {
                        attempt = 0;
                    }
                    match end.reason {
                        EndReason::Shutdown => Outcome::Shutdown,
                        EndReason::ReconnectNow => Outcome::Retry(Duration::ZERO),
                        EndReason::Lost => Outcome::Retry(backoff(attempt)),
                        EndReason::Closed(code) => match code {
                            close::SIGNED_OUT => {
                                rejected = Some(token);
                                auth_failures += 1;
                                if auth_failures >= 2 {
                                    Outcome::Stop(LinkStatus::SignedOut)
                                } else {
                                    Outcome::Retry(Duration::ZERO)
                                }
                            }
                            close::DEVICE_REMOVED => Outcome::Stop(LinkStatus::Removed),
                            close::SUPERSEDED => {
                                tracing::warn!(
                                    "another socket took over this device's relay connection"
                                );
                                Outcome::Retry(SUPERSEDED_BACKOFF)
                            }
                            1001 | close::SERVER_RESTART => {
                                Outcome::Retry(jitter(end.retry_after.unwrap_or(RESTART_RETRY)))
                            }
                            _ => Outcome::Retry(backoff(attempt)),
                        },
                    }
                }
            },
        };
        match outcome {
            Outcome::Shutdown => return,
            Outcome::Retry(delay) => {
                attempt += 1;
                tokio::select! {
                    _ = sleep(delay) => {}
                    message = control.recv() => match message {
                        Some(Control::ReconnectNow) => attempt = 0,
                        Some(Control::Shutdown) | None => return,
                    },
                }
            }
            Outcome::Stop(status) => {
                shared.set_status(status);
                match control.recv().await {
                    Some(Control::ReconnectNow) => {
                        attempt = 0;
                        auth_failures = 0;
                    }
                    Some(Control::Shutdown) | None => return,
                }
            }
        }
    }
}

// Full jitter: anywhere from nothing to the doubled delay, so devices don't come back at once.
fn backoff(attempt: u32) -> Duration {
    jitter(
        BACKOFF_START
            .saturating_mul(1 << attempt.min(16))
            .min(BACKOFF_CAP),
    )
}

fn jitter(max: Duration) -> Duration {
    let fraction = getrandom::u64().unwrap_or(u64::MAX / 2) as f64 / u64::MAX as f64;
    max.mul_f64(fraction)
}

struct End {
    reason: EndReason,
    ready: bool,
    retry_after: Option<Duration>,
}

enum EndReason {
    Shutdown,
    ReconnectNow,
    Lost,
    Closed(u16),
}

async fn session(
    shared: &Arc<Shared>,
    socket: Socket,
    out: &mut mpsc::Receiver<RelayFrame>,
    control: &mut mpsc::UnboundedReceiver<Control>,
) -> End {
    let (mut sink, mut stream) = socket.split();
    // Frames queued while disconnected belong to channels that are gone.
    while out.try_recv().is_ok() {}
    let mut end = End {
        reason: EndReason::Lost,
        ready: false,
        retry_after: None,
    };
    let started = Instant::now();
    let mut last_heard = Instant::now();
    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.tick().await;
    let mut wake = tokio::time::interval(WAKE_CHECK);
    wake.set_missed_tick_behavior(MissedTickBehavior::Delay);
    wake.tick().await;
    let mut clocks = Clocks::now();
    loop {
        tokio::select! {
            message = stream.next() => {
                let Some(Ok(message)) = message else { return end };
                last_heard = Instant::now();
                match message {
                    Message::Binary(bytes) if end.ready => match RelayFrame::decode(&bytes) {
                        Ok(frame) => route(shared, frame),
                        Err(error) => tracing::warn!(%error, "bad frame from the relay"),
                    },
                    Message::Text(text) => match serde_json::from_str::<RelayControl>(&text) {
                        Ok(message) => handle_control(shared, message, &mut end),
                        Err(error) => tracing::warn!(%error, "bad control message from the relay"),
                    },
                    Message::Close(frame) => {
                        end.reason = EndReason::Closed(frame.map_or(1005, |frame| frame.code.into()));
                        return end;
                    }
                    _ => {}
                }
            }
            frame = out.recv() => {
                let Some(frame) = frame else {
                    end.reason = EndReason::Shutdown;
                    return end;
                };
                match frame.encode() {
                    Ok(bytes) => {
                        if sink.send(Message::Binary(bytes.into())).await.is_err() {
                            return end;
                        }
                    }
                    Err(error) => tracing::warn!(%error, "dropping an oversized frame"),
                }
            }
            _ = ping.tick() => {
                let waited = if end.ready { last_heard.elapsed() > SILENCE_TIMEOUT } else { started.elapsed() > READY_TIMEOUT };
                if waited || sink.send(Message::Ping(Bytes::new())).await.is_err() {
                    return end;
                }
            }
            _ = wake.tick() => {
                if clocks.slept() {
                    tracing::info!("woke from sleep, reconnecting to the relay");
                    end.reason = EndReason::ReconnectNow;
                    let _ = sink.close().await;
                    return end;
                }
            }
            message = control.recv() => {
                end.reason = match message {
                    Some(Control::ReconnectNow) => EndReason::ReconnectNow,
                    Some(Control::Shutdown) | None => EndReason::Shutdown,
                };
                let _ = sink.close().await;
                return end;
            }
        }
    }
}

// Monotonic time stops during sleep on macOS and Linux but not on Windows, so either clock
// running well past the check counts.
struct Clocks {
    wall: SystemTime,
    monotonic: Instant,
}

impl Clocks {
    fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            monotonic: Instant::now(),
        }
    }

    fn slept(&mut self) -> bool {
        let now = Self::now();
        let wall = now.wall.duration_since(self.wall).unwrap_or_default();
        let monotonic = now.monotonic - self.monotonic;
        *self = now;
        slept(wall, monotonic)
    }
}

fn slept(wall: Duration, monotonic: Duration) -> bool {
    wall.max(monotonic) > WAKE_CHECK + WAKE_GAP
}

fn route(shared: &Arc<Shared>, frame: RelayFrame) {
    let peer = frame.peer;
    let channel = frame.channel;
    let routed = shared.mux().route(frame, shared.gatekeeper.is_some());
    let (first, frames) = match routed {
        Routed::Incoming(first, frames) => (first, frames),
        Routed::Refused => {
            let _ = shared.out.try_send(RelayFrame {
                kind: FrameKind::Abort,
                initiator: false,
                peer,
                channel,
                payload: Vec::new(),
            });
            return;
        }
        Routed::Delivered | Routed::Dropped => return,
    };
    let Some(gatekeeper) = shared.gatekeeper.clone() else {
        return;
    };
    let wire = Wire {
        peer,
        channel,
        initiator: false,
        frames,
        out: shared.out.clone(),
    };
    let lookup_shared = shared.clone();
    let lookup = move |key: PublicKey| {
        let state = lookup_shared.state.borrow();
        let device = state.device(peer).ok_or(DenyReason::Revoked)?;
        if device.public_key != key {
            return Err(DenyReason::IdentityChanged);
        }
        Ok((device.clone(), state.revoked_at(peer, key)))
    };
    tokio::spawn(channel::accept(
        wire,
        first,
        shared.local.clone(),
        gatekeeper,
        lookup,
    ));
}

fn handle_control(shared: &Arc<Shared>, message: RelayControl, end: &mut End) {
    match message {
        RelayControl::Ready {
            epoch,
            devices,
            revoked_keys,
            ..
        } => {
            end.ready = true;
            shared.state.send_modify(|state| {
                state.status = LinkStatus::Ready;
                state.epoch = epoch;
                state.devices = devices;
                state.revoked = revoked_keys;
            });
        }
        // Every presence is a socket opening or closing: channels with that device from
        // before it are gone.
        RelayControl::Presence {
            device_id,
            online,
            accepts_remote,
            ..
        } => {
            shared.mux().close_peer(device_id);
            shared.state.send_modify(|state| {
                if let Some(device) = state.devices.iter_mut().find(|d| d.id == device_id) {
                    device.online = online;
                    device.accepts_remote = accepts_remote;
                }
            });
        }
        RelayControl::DeviceUpdated(updated) => shared.state.send_modify(|state| {
            match state.devices.iter_mut().find(|d| d.id == updated.id) {
                Some(device) => *device = updated,
                None => state.devices.push(updated),
            }
        }),
        RelayControl::DeviceRevoked(revoked) => {
            shared.mux().close_peer(revoked.device_id);
            shared.state.send_modify(|state| {
                state.revoked.retain(|key| {
                    key.device_id != revoked.device_id || key.public_key != revoked.public_key
                });
                state.revoked.push(revoked);
                if let Some(device) = state
                    .devices
                    .iter()
                    .position(|d| d.id == revoked.device_id && d.public_key == revoked.public_key)
                {
                    state.devices.remove(device);
                }
            });
        }
        RelayControl::Undeliverable { peer, channel, .. }
        | RelayControl::ChannelReset { peer, channel } => {
            shared.mux().close_channel(peer, channel);
        }
        RelayControl::GoingAway { retry_after_ms } => {
            end.retry_after = Some(Duration::from_millis(retry_after_ms));
        }
        RelayControl::Unknown => {}
    }
}
