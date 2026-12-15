use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use identity::Identity;
use protocol::{
    DeviceId, ErrorCode, HostMessage, ProtocolError, PublicKey, decode, encode,
    relay::{FrameKind, RelayFrame},
};
use relay::{Handshake, LinkError, Session, Socket};
use tokio::sync::{
    mpsc::{self, error::TrySendError},
    oneshot, watch,
};

use crate::{
    connection::{self, Connection, Origin},
    shared::Shared,
};

const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const OUTBOX_CAPACITY: usize = 256;
// Frames waiting for one device's session; past this the device is dropped rather than
// stalling every other session on the same socket. Fits a 16 MiB message.
const INBOX_CAPACITY: usize = 512;

#[derive(Clone, Debug)]
pub struct PairedDevices(Arc<watch::Sender<HashMap<DeviceId, PublicKey>>>);

impl Default for PairedDevices {
    fn default() -> Self {
        Self(Arc::new(watch::channel(HashMap::new()).0))
    }
}

impl PairedDevices {
    pub fn insert(&self, device: DeviceId, key: PublicKey) {
        self.0.send_modify(|paired| {
            paired.insert(device, key);
        });
    }

    pub fn remove(&self, device: DeviceId) {
        self.0.send_modify(|paired| {
            paired.remove(&device);
        });
    }

    pub fn get(&self, device: DeviceId) -> Option<PublicKey> {
        self.0.borrow().get(&device).copied()
    }

    /// A device is its static key; `device` is only the ID the relay routes it under, and the
    /// key must be the one paired with it.
    fn authorizes(&self, device: DeviceId, key: PublicKey) -> bool {
        self.get(device) == Some(key)
    }
}

#[derive(Clone, Debug)]
pub struct RelayConfig {
    pub url: String,
    pub paired: PairedDevices,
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
        identity: Arc<Identity>,
        core: Shared,
    ) -> Self {
        let (stop, stop_rx) = oneshot::channel();
        runtime.spawn(listen(config, identity, core, stop_rx));
        Self { stop: Some(stop) }
    }
}

async fn listen(
    config: RelayConfig,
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
            Ok(socket) => {
                tracing::info!(url = config.url, "listening on the relay");
                attempt = 0;
                let listener = Listener {
                    paired: &config.paired,
                    identity: &identity,
                    core: &core,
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
        async move { device_session(first, &paired, identity, core, frames, outbox).await }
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
    let reject = async |reason: &str| {
        let error = ProtocolError::new(ErrorCode::Unauthorized, reason);
        if let Ok(true) = send(&HostMessage::Rejected { error }).await {
            let _ = outbox.send(route.frame(FrameKind::Close, Vec::new())).await;
        }
    };

    // Finishing the handshake first lets an unpaired device hear why it was turned away.
    if !paired.authorizes(device, key) {
        tracing::warn!(?device, %key, "refused a relay session from an unpaired device");
        reject("this device isn't paired with the host").await;
        return;
    }
    tracing::info!(?device, "relay session started");
    let (connection, peer) = Connection::pair();
    tokio::spawn(connection::serve(
        peer,
        Origin::Paired(device),
        identity.clone(),
        core,
    ));
    let Connection {
        tx: to_serve,
        rx: mut from_serve,
    } = connection;
    let mut changes = paired.0.subscribe();

    let inbound = async {
        while let Some(relay_frame) = frames.recv().await {
            let opened = lock().open(relay_frame.kind, &relay_frame.payload);
            let message = match opened {
                Ok(Some(bytes)) => match decode(&bytes) {
                    Ok(message) => message,
                    Err(error) => return SessionEnd::Failed(error.into()),
                },
                Ok(None) => continue,
                Err(error) => return SessionEnd::Failed(error),
            };
            if to_serve.send(message).await.is_err() {
                return SessionEnd::Served;
            }
        }
        SessionEnd::Dropped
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
        SessionEnd::Failed(error) => tracing::warn!(?device, %error, "relay session failed"),
    }
    match end {
        SessionEnd::Dropped => {}
        SessionEnd::Unpaired => reject("this device is no longer paired with the host").await,
        SessionEnd::Served | SessionEnd::Failed(_) => {
            let _ = outbox.send(route.frame(FrameKind::Close, Vec::new())).await;
        }
    }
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
