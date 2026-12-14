use std::{fmt, time::Duration};

use protocol::{
    ClientMessage, DeviceId, HostMessage, PublicKey, decode, encode,
    relay::{FrameKind, RelayFrame},
};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::{Handshake, LinkError, Session, Socket};

/// Reaching the relay and the host's handshake reply, together.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

const CHANNEL_CAPACITY: usize = 256;

/// This device: who it says it is to the relay, and the key it proves it with to the host.
#[derive(Clone)]
pub struct LocalDevice {
    pub id: DeviceId,
    pub private_key: Zeroizing<[u8; 32]>,
}

impl LocalDevice {
    pub fn new(id: DeviceId, private_key: [u8; 32]) -> Self {
        Self {
            id,
            private_key: Zeroizing::new(private_key),
        }
    }
}

impl fmt::Debug for LocalDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalDevice")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// A paired host, reached through a relay.
#[derive(Clone, Debug)]
pub struct HostTarget {
    pub relay_url: String,
    pub host_id: DeviceId,
    pub host_key: PublicKey,
}

/// Plain messages; framing and encryption happen in a task on the caller's tokio runtime.
/// Dropping `tx` or `rx` ends the session with a `Close` frame.
pub struct HostLink {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

/// Must run inside a tokio runtime, which keeps the link's task.
pub async fn connect_to_host(
    local: &LocalDevice,
    target: &HostTarget,
) -> Result<HostLink, LinkError> {
    connect_to_host_within(local, target, HANDSHAKE_TIMEOUT).await
}

pub async fn connect_to_host_within(
    local: &LocalDevice,
    target: &HostTarget,
    timeout: Duration,
) -> Result<HostLink, LinkError> {
    let (socket, session) = tokio::time::timeout(timeout, handshake(local, target))
        .await
        .map_err(|_| LinkError::Timeout)??;
    let (client_tx, client_rx) = mpsc::channel(CHANNEL_CAPACITY);
    let (host_tx, host_rx) = mpsc::channel(CHANNEL_CAPACITY);
    let route = Route {
        local: local.id,
        host: target.host_id,
    };
    tokio::spawn(pump(socket, session, route, client_rx, host_tx));
    Ok(HostLink {
        tx: client_tx,
        rx: host_rx,
    })
}

#[derive(Clone, Copy)]
struct Route {
    local: DeviceId,
    host: DeviceId,
}

impl Route {
    fn frame(self, kind: FrameKind, payload: Vec<u8>) -> RelayFrame {
        RelayFrame {
            kind,
            to: self.host,
            from: self.local,
            payload,
        }
    }

    /// The relay only forwards what's addressed to us, but it isn't trusted to.
    fn is_from_host(self, frame: &RelayFrame) -> bool {
        frame.from == self.host && frame.to == self.local
    }
}

async fn handshake(
    local: &LocalDevice,
    target: &HostTarget,
) -> Result<(Socket, Session), LinkError> {
    let route = Route {
        local: local.id,
        host: target.host_id,
    };
    let mut socket = Socket::connect(&target.relay_url, local.id).await?;
    let mut handshake = Handshake::initiator(&local.private_key, &target.host_key)?;
    socket
        .send(&route.frame(FrameKind::Handshake, handshake.write()?))
        .await?;
    loop {
        let frame = socket.recv().await?.ok_or(LinkError::RelayClosed)?;
        if !route.is_from_host(&frame) {
            continue;
        }
        match frame.kind {
            FrameKind::Handshake => {
                handshake.read(&frame.payload)?;
                break;
            }
            FrameKind::Close => return Err(LinkError::PeerClosed),
            // Left over from an earlier session.
            FrameKind::Chunk | FrameKind::Final => {}
        }
    }
    Ok((socket, handshake.finish()?))
}

enum End {
    Dropped,
    HostClosed,
    Failed(LinkError),
}

async fn pump(
    mut socket: Socket,
    mut session: Session,
    route: Route,
    mut outgoing: mpsc::Receiver<ClientMessage>,
    incoming: mpsc::Sender<HostMessage>,
) {
    let end = loop {
        tokio::select! {
            message = outgoing.recv() => {
                let Some(message) = message else { break End::Dropped };
                if let Err(error) = send(&mut socket, &mut session, route, &message).await {
                    break End::Failed(error);
                }
            }
            frame = socket.recv() => {
                let frame = match frame {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break End::Failed(LinkError::RelayClosed),
                    Err(error) => break End::Failed(error),
                };
                if !route.is_from_host(&frame) {
                    continue;
                }
                if frame.kind == FrameKind::Close {
                    break End::HostClosed;
                }
                let message = match open(&mut session, &frame) {
                    Ok(Some(message)) => message,
                    Ok(None) => continue,
                    Err(error) => break End::Failed(error),
                };
                if incoming.send(message).await.is_err() {
                    break End::Dropped;
                }
            }
            () = incoming.closed() => break End::Dropped,
        }
    };
    match &end {
        End::Dropped => tracing::debug!("relay link closed by the client"),
        End::HostClosed => tracing::info!("host ended the relay session"),
        End::Failed(error) => tracing::warn!(%error, "relay link failed"),
    }
    if !matches!(end, End::HostClosed) {
        let _ = socket
            .send(&route.frame(FrameKind::Close, Vec::new()))
            .await;
    }
    socket.close().await;
}

async fn send(
    socket: &mut Socket,
    session: &mut Session,
    route: Route,
    message: &ClientMessage,
) -> Result<(), LinkError> {
    for (kind, payload) in session.seal(&encode(message)?)? {
        socket.send(&route.frame(kind, payload)).await?;
    }
    Ok(())
}

fn open(session: &mut Session, frame: &RelayFrame) -> Result<Option<HostMessage>, LinkError> {
    match session.open(frame.kind, &frame.payload)? {
        Some(bytes) => Ok(Some(decode(&bytes)?)),
        None => Ok(None),
    }
}
