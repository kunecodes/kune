use std::{sync::Arc, time::Duration};

use protocol::{
    DeviceId, MAX_FRAME, ProtocolVersion, PublicKey, Timestamp, decode, encode,
    relay::{
        ChannelId, DenyReason, DirectoryDevice, FrameKind, GateReply, GateRequest,
        NOISE_MAX_MESSAGE, NOISE_PATTERN, PairingCode, RelayFrame, prologue, split_message,
    },
};
use serde::{Serialize, de::DeserializeOwned};
use snow::{Builder, TransportState};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;
use x25519_dalek::StaticSecret;

use crate::{
    Admission, Gatekeeper, Peer,
    error::{ChannelError, DialError},
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
// The controller waits this long for the user on the host to approve.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(150);

pub(crate) struct Frame {
    pub kind: FrameKind,
    pub payload: Vec<u8>,
}

// One channel's frames: in from the mux, out to the relay socket.
pub(crate) struct Wire {
    pub peer: DeviceId,
    pub channel: ChannelId,
    pub initiator: bool,
    pub frames: mpsc::Receiver<Frame>,
    pub out: mpsc::Sender<RelayFrame>,
}

impl Wire {
    async fn send(&self, kind: FrameKind, payload: Vec<u8>) -> Result<(), ChannelError> {
        self.out
            .send(RelayFrame {
                kind,
                initiator: self.initiator,
                peer: self.peer,
                channel: self.channel,
                payload,
            })
            .await
            .map_err(|_| ChannelError::Closed)
    }

    async fn recv(&mut self) -> Result<Frame, ChannelError> {
        match self.frames.recv().await {
            Some(Frame {
                kind: FrameKind::Abort,
                ..
            })
            | None => Err(ChannelError::Closed),
            Some(frame) => Ok(frame),
        }
    }

    // Best effort: the relay or the peer may already be gone.
    fn abort(&self) {
        let _ = self.out.try_send(RelayFrame {
            kind: FrameKind::Abort,
            initiator: self.initiator,
            peer: self.peer,
            channel: self.channel,
            payload: Vec::new(),
        });
    }
}

// The keys and names a channel needs from the link.
pub(crate) struct Local {
    pub account: Uuid,
    pub device_id: DeviceId,
    pub private_key: StaticSecret,
    pub name: String,
    pub platform: String,
    pub app_version: String,
}

struct Noise {
    transport: TransportState,
    buffer: Vec<u8>,
    message: Vec<u8>,
}

impl Noise {
    fn new(transport: TransportState) -> Self {
        Self {
            transport,
            buffer: vec![0; NOISE_MAX_MESSAGE],
            message: Vec::new(),
        }
    }

    async fn send<T: Serialize>(&mut self, wire: &Wire, value: &T) -> Result<(), ChannelError> {
        let bytes = encode(value)?;
        for (kind, piece) in split_message(&bytes) {
            let len = self.transport.write_message(piece, &mut self.buffer)?;
            wire.send(kind, self.buffer[..len].to_vec()).await?;
        }
        Ok(())
    }

    // `Some` once a `Final` completes a message.
    fn receive<T: DeserializeOwned>(&mut self, frame: Frame) -> Result<Option<T>, ChannelError> {
        if !matches!(frame.kind, FrameKind::Chunk | FrameKind::Final) {
            return Err(ChannelError::Unexpected(
                "handshake frame after the handshake",
            ));
        }
        let len = self
            .transport
            .read_message(&frame.payload, &mut self.buffer)?;
        if self.message.len() + len > MAX_FRAME {
            return Err(ChannelError::TooLarge);
        }
        self.message.extend_from_slice(&self.buffer[..len]);
        if frame.kind == FrameKind::Chunk {
            return Ok(None);
        }
        let message = std::mem::take(&mut self.message);
        Ok(Some(decode(&message)?))
    }

    async fn recv<T: DeserializeOwned>(&mut self, wire: &mut Wire) -> Result<T, ChannelError> {
        loop {
            if let Some(value) = self.receive(wire.recv().await?)? {
                return Ok(value);
            }
        }
    }
}

fn builder<'a>(local: &'a Local, prologue: &'a [u8]) -> Result<Builder<'a>, snow::Error> {
    let pattern = NOISE_PATTERN.parse().expect("valid noise pattern");
    Builder::new(pattern)
        .local_private_key(local.private_key.as_bytes())?
        .prologue(prologue)
}

// The controller's side: handshake, gate, and if asked, pairing. On success the channel
// carries `ClientMessage`s out and `HostMessage`s in.
pub(crate) async fn dial(
    mut wire: Wire,
    local: Arc<Local>,
    host_key: PublicKey,
    pairing: Option<oneshot::Sender<PairingCode>>,
) -> Result<crate::Connection, DialError> {
    let result = async {
        let prologue = prologue(local.account, local.device_id, wire.peer, wire.channel);
        let mut handshake = builder(&local, &prologue)?
            .remote_public_key(host_key.as_bytes())?
            .build_initiator()?;
        let mut buffer = vec![0; NOISE_MAX_MESSAGE];
        let len = handshake.write_message(&[], &mut buffer)?;
        wire.send(FrameKind::Handshake, buffer[..len].to_vec())
            .await?;
        let reply = timeout(HANDSHAKE_TIMEOUT, wire.recv()).await??;
        if reply.kind != FrameKind::Handshake {
            return Err(ChannelError::Unexpected("expected the handshake's reply"));
        }
        handshake.read_message(&reply.payload, &mut buffer)?;
        let code = PairingCode::from_handshake_hash(handshake.get_handshake_hash());
        let mut noise = Noise::new(handshake.into_transport_mode()?);

        let open = GateRequest::Open {
            name: local.name.clone(),
            platform: local.platform.clone(),
            app_version: local.app_version.clone(),
            protocol: ProtocolVersion::CURRENT,
        };
        noise.send(&wire, &open).await?;
        match timeout(HANDSHAKE_TIMEOUT, noise.recv(&mut wire)).await?? {
            GateReply::Admitted => {}
            GateReply::PairingRequired => {
                let Some(pairing) = pairing else {
                    return Err(DialError::PairingRequired.into());
                };
                let _ = pairing.send(code);
                noise.send(&wire, &GateRequest::PairingRequest).await?;
                match timeout(APPROVAL_TIMEOUT, noise.recv(&mut wire)).await?? {
                    GateReply::Paired => {}
                    GateReply::Denied { reason } => return Err(DialError::Denied(reason).into()),
                    _ => return Err(ChannelError::Unexpected("expected paired or denied")),
                }
            }
            GateReply::Denied { reason } => return Err(DialError::Denied(reason).into()),
            _ => return Err(ChannelError::Unexpected("expected a gate reply")),
        }
        Ok(noise)
    }
    .await;

    let noise = match result {
        Ok(noise) => noise,
        Err(error) => {
            wire.abort();
            return Err(error.into());
        }
    };
    let (client_tx, client_rx) = mpsc::channel(256);
    let (host_tx, host_rx) = mpsc::channel(256);
    let host = wire.peer;
    tokio::spawn(async move {
        // The host must say it's the device we dialed.
        let check = |message: &protocol::HostMessage| match message {
            protocol::HostMessage::Welcome { host_id, .. } => *host_id == host,
            _ => true,
        };
        if let Err(error) = pump(noise, &mut wire, client_rx, host_tx, check).await {
            tracing::debug!(%error, peer = %wire.peer, "channel ended");
        }
        wire.abort();
    });
    Ok(crate::Connection {
        tx: client_tx,
        rx: host_rx,
    })
}

// The host's side of a channel whose first handshake frame just arrived. `lookup` finds the
// initiator in the account's directory and checks its key there.
pub(crate) async fn accept(
    mut wire: Wire,
    first: Frame,
    local: Arc<Local>,
    gatekeeper: Arc<dyn Gatekeeper>,
    lookup: impl FnOnce(PublicKey) -> Result<(DirectoryDevice, Option<Timestamp>), DenyReason>,
) {
    let result = async {
        let prologue = prologue(local.account, wire.peer, local.device_id, wire.channel);
        let mut handshake = builder(&local, &prologue)?.build_responder()?;
        let mut buffer = vec![0; NOISE_MAX_MESSAGE];
        handshake.read_message(&first.payload, &mut buffer)?;
        let key = handshake
            .get_remote_static()
            .and_then(|key| <[u8; 32]>::try_from(key).ok())
            .map(PublicKey::from_bytes)
            .ok_or(ChannelError::Unexpected("no static key"))?;
        let len = handshake.write_message(&[], &mut buffer)?;
        wire.send(FrameKind::Handshake, buffer[..len].to_vec())
            .await?;
        let code = PairingCode::from_handshake_hash(handshake.get_handshake_hash());
        let mut noise = Noise::new(handshake.into_transport_mode()?);

        // IK's first message can be replayed, so nothing is admitted until a transport
        // message from the initiator decrypts.
        let GateRequest::Open {
            app_version,
            protocol,
            ..
        } = timeout(HANDSHAKE_TIMEOUT, noise.recv(&mut wire)).await??
        else {
            return Err(ChannelError::Unexpected("expected open"));
        };
        let peer = match lookup(key) {
            Ok((device, revoked_at)) => Peer {
                device,
                revoked_at,
                code,
                app_version,
                protocol,
            },
            Err(reason) => {
                noise.send(&wire, &GateReply::Denied { reason }).await?;
                return Ok(None);
            }
        };
        let admission = if ProtocolVersion::CURRENT.is_compatible(&protocol) {
            gatekeeper.open(&peer).await
        } else {
            Admission::Denied(DenyReason::Incompatible)
        };
        match admission {
            Admission::Admitted => noise.send(&wire, &GateReply::Admitted).await?,
            Admission::PairingRequired => {
                noise.send(&wire, &GateReply::PairingRequired).await?;
                let GateRequest::PairingRequest =
                    timeout(HANDSHAKE_TIMEOUT, noise.recv(&mut wire)).await??
                else {
                    return Err(ChannelError::Unexpected("expected a pairing request"));
                };
                match gatekeeper.pair(&peer).await {
                    Ok(()) => noise.send(&wire, &GateReply::Paired).await?,
                    Err(reason) => {
                        noise.send(&wire, &GateReply::Denied { reason }).await?;
                        return Ok(None);
                    }
                }
            }
            Admission::Denied(reason) => {
                noise.send(&wire, &GateReply::Denied { reason }).await?;
                return Ok(None);
            }
        }
        Ok(Some((noise, peer)))
    }
    .await;

    let (noise, peer) = match result {
        Ok(Some(admitted)) => admitted,
        Ok(None) => return,
        Err(error) => {
            tracing::debug!(%error, peer = %wire.peer, "incoming channel refused");
            wire.abort();
            return;
        }
    };
    tracing::info!(peer = %wire.peer, "remote device connected");
    let connection = gatekeeper.connect(&peer);
    let (tx, rx) = (connection.tx, connection.rx);
    if let Err(error) = pump(noise, &mut wire, rx, tx, |_| true).await {
        tracing::debug!(%error, peer = %wire.peer, "channel ended");
    }
    tracing::info!(peer = %wire.peer, "remote device disconnected");
    wire.abort();
}

// Moves messages both ways until either side closes.
async fn pump<Out: Serialize, In: DeserializeOwned>(
    mut noise: Noise,
    wire: &mut Wire,
    mut outgoing: mpsc::Receiver<Out>,
    incoming: mpsc::Sender<In>,
    check: impl Fn(&In) -> bool,
) -> Result<(), ChannelError> {
    loop {
        tokio::select! {
            frame = wire.recv() => {
                let Some(message) = noise.receive::<In>(frame?)? else { continue };
                if !check(&message) {
                    return Err(ChannelError::Unexpected("not the device we dialed"));
                }
                if incoming.send(message).await.is_err() {
                    return Ok(());
                }
            }
            message = outgoing.recv() => {
                let Some(message) = message else { return Ok(()) };
                noise.send(wire, &message).await?;
            }
        }
    }
}
