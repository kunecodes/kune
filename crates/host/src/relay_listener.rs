use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use identity::Identity;
use protocol::{
    ClientMessage, DeviceId, ErrorCode, HostMessage, PairedDevice, ProtocolError, PublicKey,
    Timestamp, decode, encode,
    relay::{FrameKind, RelayFrame},
};
use relay::{Handshake, Keepalive, LinkError, Session, Socket};
use tokio::sync::{
    mpsc::{self, error::TrySendError},
    oneshot,
};

use crate::{
    connection::{self, Connection, Origin},
    pairing::{PairedDevices, device_name},
    shared::Shared,
};

const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const OUTBOX_CAPACITY: usize = 256;
// Frames waiting for one device's session; past this the device is dropped rather than
// stalling every other session on the same socket. Fits a 16 MiB message.
const INBOX_CAPACITY: usize = 512;
// A device sends `Hello` or `Pair` right after its handshake.
const FIRST_MESSAGE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
pub struct RelayConfig {
    pub url: String,
    pub keepalive: Keepalive,
    // A device session with nothing from the device for this long is dropped; clients ping
    // well within it.
    pub device_timeout: Duration,
}

impl RelayConfig {
    pub const DEVICE_TIMEOUT: Duration = Duration::from_secs(60);

    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            keepalive: Keepalive::DEFAULT,
            device_timeout: Self::DEVICE_TIMEOUT,
        }
    }
}

pub struct RelayListener {
    stop: Option<oneshot::Sender<()>>,
}

impl Drop for RelayListener {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl RelayListener {
    pub(crate) fn spawn(
        runtime: &tokio::runtime::Handle,
        config: RelayConfig,
        paired: PairedDevices,
        identity: Arc<Identity>,
        core: Shared,
    ) -> Self {
        let (stop, stop_rx) = oneshot::channel();
        runtime.spawn(listen(config, paired, identity, core, stop_rx));
        Self { stop: Some(stop) }
    }
}

async fn listen(
    config: RelayConfig,
    paired: PairedDevices,
    identity: Arc<Identity>,
    core: Shared,
    mut stop: oneshot::Receiver<()>,
) {
    let mut attempt = 0;
    loop {
        let socket = tokio::select! {
            socket = Socket::connect(&config.url, identity.id(), identity.private_key().as_bytes()) => socket,
            _ = &mut stop => return,
        };
        match socket {
            Ok(mut socket) => {
                tracing::info!(url = config.url, "listening on the relay");
                attempt = 0;
                socket.set_keepalive(config.keepalive);
                let listener = Listener {
                    paired: &paired,
                    identity: &identity,
                    core: &core,
                    device_timeout: config.device_timeout,
                };
                match listener.run(socket, &mut stop).await {
                    Ended::Stopped => return,
                    Ended::Lost(error) => tracing::warn!(%error, "lost the relay connection"),
                }
            }
            Err(error) => tracing::warn!(%error, "couldn't reach the relay"),
        }
        attempt += 1;
        tokio::select! {
            () = tokio::time::sleep(backoff(attempt)) => {}
            _ = &mut stop => return,
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    MIN_BACKOFF
        .saturating_mul(1 << attempt.saturating_sub(1).min(16))
        .min(MAX_BACKOFF)
}

enum Ended {
    Stopped,
    Lost(LinkError),
}

struct Listener<'a> {
    paired: &'a PairedDevices,
    identity: &'a Arc<Identity>,
    core: &'a Shared,
    device_timeout: Duration,
}

struct DeviceSession {
    id: u64,
    inbox: mpsc::Sender<RelayFrame>,
}

impl Listener<'_> {
    // Sessions don't survive a lost socket: frames may have been dropped, and every frame
    // advances the Noise nonce.
    async fn run(&self, mut socket: Socket, stop: &mut oneshot::Receiver<()>) -> Ended {
        let host_id = self.identity.id();
        let (outbox, mut outgoing) = mpsc::channel(OUTBOX_CAPACITY);
        let (done_tx, mut done) = mpsc::unbounded_channel();
        let mut sessions: HashMap<DeviceId, DeviceSession> = HashMap::new();
        let mut next_id = 0;
        let ended = loop {
            tokio::select! {
                _ = &mut *stop => break Ended::Stopped,
                frame = outgoing.recv() => {
                    let frame = frame.expect("the listener holds a sender");
                    if let Err(error) = socket.send(&frame).await {
                        break Ended::Lost(error);
                    }
                }
                Some((device, id)) = done.recv() => {
                    if sessions.get(&device).is_some_and(|session| session.id == id) {
                        sessions.remove(&device);
                    }
                }
                frame = socket.recv() => {
                    let frame = match frame {
                        Ok(Some(frame)) => frame,
                        Ok(None) => break Ended::Lost(LinkError::RelayClosed),
                        Err(error) => break Ended::Lost(error),
                    };
                    if frame.to != host_id {
                        continue;
                    }
                    let device = frame.from;
                    match frame.kind {
                        FrameKind::Handshake => {
                            next_id += 1;
                            let (inbox, frames) = mpsc::channel(INBOX_CAPACITY);
                            let session = DeviceSession { id: next_id, inbox };
                            let done = done_tx.clone();
                            let run = self.session(frame, frames, outbox.clone());
                            tokio::spawn(async move {
                                run.await;
                                let _ = done.send((device, next_id));
                            });
                            sessions.insert(device, session);
                        }
                        FrameKind::Close => {
                            sessions.remove(&device);
                        }
                        FrameKind::Chunk | FrameKind::Final => {
                            let delivered = match sessions.get(&device) {
                                Some(session) => session.inbox.try_send(frame),
                                None => Err(TrySendError::Closed(frame)),
                            };
                            if let Err(error) = delivered {
                                // No session (the host restarted, or it ended) or one too far
                                // behind: tell the device, so it reconnects.
                                if matches!(error, TrySendError::Full(_)) {
                                    tracing::warn!(?device, "relay session fell behind, closing it");
                                }
                                sessions.remove(&device);
                                if let Err(error) = socket.send(&close(host_id, device)).await {
                                    break Ended::Lost(error);
                                }
                            }
                        }
                    }
                }
            }
        };
        for device in sessions.keys() {
            let _ = socket.send(&close(host_id, *device)).await;
        }
        if matches!(ended, Ended::Stopped) {
            socket.close().await;
        }
        ended
    }

    fn session(
        &self,
        first: RelayFrame,
        frames: mpsc::Receiver<RelayFrame>,
        outbox: mpsc::Sender<RelayFrame>,
    ) -> impl Future<Output = ()> + Send + 'static {
        let paired = self.paired.clone();
        let identity = self.identity.clone();
        let core = self.core.clone();
        let timeout = self.device_timeout;
        async move { device_session(first, &paired, identity, core, frames, outbox, timeout).await }
    }
}

fn close(host_id: DeviceId, device: DeviceId) -> RelayFrame {
    RelayFrame {
        kind: FrameKind::Close,
        to: device,
        from: host_id,
        payload: Vec::new(),
    }
}

enum SessionEnd {
    // The listener let go of it: the device closed or reconnected, or the listener stopped.
    Dropped,
    Served,
    Unpaired,
    Silent,
    Failed(LinkError),
}

struct Route {
    device: DeviceId,
    host: DeviceId,
}

impl Route {
    fn frame(&self, kind: FrameKind, payload: Vec<u8>) -> RelayFrame {
        RelayFrame {
            kind,
            to: self.device,
            from: self.host,
            payload,
        }
    }
}

async fn device_session(
    first: RelayFrame,
    paired: &PairedDevices,
    identity: Arc<Identity>,
    core: Shared,
    mut frames: mpsc::Receiver<RelayFrame>,
    outbox: mpsc::Sender<RelayFrame>,
    timeout: Duration,
) {
    let device = first.from;
    let route = Route {
        device,
        host: identity.id(),
    };
    let (session, key, reply) = match handshake(&first, &identity) {
        Ok(accepted) => accepted,
        Err(error) => {
            tracing::warn!(?device, %error, "relay handshake failed");
            let _ = outbox.send(route.frame(FrameKind::Close, Vec::new())).await;
            return;
        }
    };
    if outbox
        .send(route.frame(FrameKind::Handshake, reply))
        .await
        .is_err()
    {
        return;
    }
    // Both directions advance the same Noise state; each lock is held only to seal or open.
    let session = Mutex::new(session);
    let lock = || session.lock().unwrap_or_else(PoisonError::into_inner);
    let send = async |message: &HostMessage| -> Result<bool, LinkError> {
        let pieces = lock().seal(&encode(message)?)?;
        for (kind, payload) in pieces {
            if outbox.send(route.frame(kind, payload)).await.is_err() {
                return Ok(false);
            }
        }
        Ok(true)
    };
    let send_and_close = async |message: HostMessage| {
        if let Ok(true) = send(&message).await {
            let _ = outbox.send(route.frame(FrameKind::Close, Vec::new())).await;
        }
    };
    let reject = async |code: ErrorCode, reason: &str| {
        let error = ProtocolError::new(code, reason);
        send_and_close(HostMessage::Rejected { error }).await;
    };

    // Finishing the handshake first lets an unpaired device pair, or hear why it was turned
    // away.
    let first = tokio::time::timeout(FIRST_MESSAGE_TIMEOUT, next_message(&mut frames, &session));
    let first = match first.await {
        Ok(Ok(Some(message))) => message,
        Ok(Ok(None)) => return,
        Ok(Err(error)) => {
            tracing::warn!(?device, %error, "relay session failed");
            let _ = outbox.send(route.frame(FrameKind::Close, Vec::new())).await;
            return;
        }
        Err(_) => {
            tracing::warn!(?device, "relay device sent nothing after the handshake");
            let _ = outbox.send(route.frame(FrameKind::Close, Vec::new())).await;
            return;
        }
    };
    let first = match first {
        ClientMessage::Pair { secret, name } => {
            if !paired.redeem(&secret) {
                tracing::warn!(
                    ?device,
                    "refused a pairing request with a wrong or stale code"
                );
                let reason = "the pairing code is wrong, expired or already used";
                reject(ErrorCode::Unauthorized, reason).await;
                return;
            }
            let record = PairedDevice {
                id: device,
                name: device_name(&name),
                public_key: key,
                paired_at: Timestamp::now(),
            };
            let insert = {
                let (paired, record) = (paired.clone(), record.clone());
                tokio::task::spawn_blocking(move || paired.insert(record))
            };
            match insert.await {
                Ok(Ok(())) => {
                    tracing::info!(?device, name = record.name, "paired a device");
                    let host_name = identity.name().to_owned();
                    send_and_close(HostMessage::Paired { host_name }).await;
                }
                Ok(Err(error)) => {
                    tracing::error!(?device, %error, "couldn't store a paired device");
                    reject(ErrorCode::Internal, "the host couldn't store the pairing").await;
                }
                Err(_) => {}
            }
            return;
        }
        message if paired.authorizes(device, key) => message,
        _ => {
            tracing::warn!(?device, %key, "refused a relay session from an unpaired device");
            reject(
                ErrorCode::Unauthorized,
                "this device isn't paired with the host",
            )
            .await;
            return;
        }
    };
    tracing::info!(?device, "relay session started");
    let (connection, peer) = Connection::pair();
    tokio::spawn(connection::serve(
        peer,
        Origin::Paired(device),
        identity.clone(),
        core,
        paired.clone(),
    ));
    let Connection {
        tx: to_serve,
        rx: mut from_serve,
    } = connection;
    let mut changes = paired.subscribe();

    let inbound = async {
        let mut message = first;
        loop {
            if to_serve.send(message).await.is_err() {
                return SessionEnd::Served;
            }
            let next = tokio::time::timeout(timeout, next_message(&mut frames, &session));
            message = match next.await {
                Ok(Ok(Some(message))) => message,
                Ok(Ok(None)) => return SessionEnd::Dropped,
                Ok(Err(error)) => return SessionEnd::Failed(error),
                Err(_) => return SessionEnd::Silent,
            };
        }
    };
    let outbound = async {
        while let Some(message) = from_serve.recv().await {
            match send(&message).await {
                Ok(true) => {}
                Ok(false) => return SessionEnd::Dropped,
                Err(error) => return SessionEnd::Failed(error),
            }
        }
        SessionEnd::Served
    };
    let unpaired = async {
        while changes.changed().await.is_ok() {
            if !paired.authorizes(device, key) {
                return SessionEnd::Unpaired;
            }
        }
        std::future::pending().await
    };
    let end = tokio::select! {
        end = inbound => end,
        end = outbound => end,
        end = unpaired => end,
    };
    match &end {
        SessionEnd::Dropped => tracing::info!(?device, "relay session ended"),
        SessionEnd::Served => tracing::info!(?device, "relay session closed by the host"),
        SessionEnd::Unpaired => tracing::info!(?device, "device unpaired, ending its session"),
        SessionEnd::Silent => tracing::info!(?device, "device went quiet, ending its session"),
        SessionEnd::Failed(error) => tracing::warn!(?device, %error, "relay session failed"),
    }
    match end {
        SessionEnd::Dropped => {}
        SessionEnd::Unpaired => {
            let reason = "this device is no longer paired with the host";
            reject(ErrorCode::Unauthorized, reason).await;
        }
        SessionEnd::Served | SessionEnd::Silent | SessionEnd::Failed(_) => {
            let _ = outbox.send(route.frame(FrameKind::Close, Vec::new())).await;
        }
    }
}

// `None` once the listener lets go of the session.
async fn next_message(
    frames: &mut mpsc::Receiver<RelayFrame>,
    session: &Mutex<Session>,
) -> Result<Option<ClientMessage>, LinkError> {
    while let Some(frame) = frames.recv().await {
        let opened = session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open(frame.kind, &frame.payload)?;
        if let Some(bytes) = opened {
            return Ok(Some(decode(&bytes)?));
        }
    }
    Ok(None)
}

/// Any device can complete it; whether its key is paired is decided after.
fn handshake(
    first: &RelayFrame,
    identity: &Identity,
) -> Result<(Session, PublicKey, Vec<u8>), LinkError> {
    let mut handshake = Handshake::responder(identity.private_key().as_bytes())?;
    handshake.read(&first.payload)?;
    let key = handshake
        .remote_key()
        .expect("IK reveals the initiator's key in its first message");
    let reply = handshake.write()?;
    Ok((handshake.finish()?, key, reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_to_its_cap() {
        assert_eq!(backoff(1), MIN_BACKOFF);
        assert_eq!(backoff(2), MIN_BACKOFF * 2);
        assert_eq!(backoff(4), MIN_BACKOFF * 8);
        assert_eq!(backoff(100), MAX_BACKOFF);
    }
}
