use std::{sync::Arc, time::Duration};

use protocol::{
    DeviceId, MAX_FRAME, ProtocolVersion, PublicKey, Timestamp, decode, encode,
    relay::{
        ChannelId, DenyReason, DirectoryDevice, FrameKind, GateReply, GateRequest,
        NOISE_MAX_MESSAGE, NOISE_PATTERN, PairingCode, PairingNonce, PairingRole, RelayFrame,
        prologue, split_message,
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
const ABORT_TIMEOUT: Duration = Duration::from_secs(5);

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

fn pairing_nonce() -> Result<PairingNonce, ChannelError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| ChannelError::Random)?;
    Ok(PairingNonce::from_bytes(bytes))
}

// The controller's side: handshake, gate, and if asked, pairing. On success the channel
// carries `ClientMessage`s out and `HostMessage`s in. `cancelled` ends it early.
pub(crate) async fn dial(
    mut wire: Wire,
    local: Arc<Local>,
    host_key: PublicKey,
    pairing: Option<oneshot::Sender<PairingCode>>,
    cancelled: impl Future<Output = ()>,
) -> Result<crate::Connection, DialError> {
    let connecting = async {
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
        if handshake.read_message(&reply.payload, &mut buffer)? != 0 {
            return Err(ChannelError::Unexpected("payload in the handshake"));
        }
        let hash = handshake.get_handshake_hash().to_vec();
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
            GateReply::PairingRequired { commitment } => {
                let Some(pairing) = pairing else {
                    return Err(DialError::PairingRequired.into());
                };
                let Some(commitment) = commitment else {
                    return Err(DialError::Denied(DenyReason::Incompatible).into());
                };
                let nonce = pairing_nonce()?;
                let request = GateRequest::PairingRequest {
                    commitment: Some(nonce.commit(PairingRole::Controller, &hash)),
                };
                noise.send(&wire, &request).await?;
                let host_nonce = match timeout(HANDSHAKE_TIMEOUT, noise.recv(&mut wire)).await?? {
                    GateReply::PairingReveal { nonce } => nonce,
                    GateReply::Denied { reason } => return Err(DialError::Denied(reason).into()),
                    _ => return Err(ChannelError::Unexpected("expected the host's nonce")),
                };
                if host_nonce.commit(PairingRole::Host, &hash) != commitment {
                    return Err(ChannelError::Unexpected(
                        "nonce doesn't match its commitment",
                    ));
                }
                noise
                    .send(&wire, &GateRequest::PairingReveal { nonce })
                    .await?;
                let _ = pairing.send(PairingCode::new(&hash, &nonce, &host_nonce));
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
    };
    let result: Result<Noise, ChannelError> = tokio::select! {
        biased;
        () = cancelled => Err(ChannelError::Closed),
        result = connecting => result,
    };

    let noise = match result {
        Ok(noise) => noise,
        Err(error) => {
            // Waits for room: without it, the host keeps asking its user to approve.
            let abort = wire.send(FrameKind::Abort, Vec::new());
            let _ = timeout(ABORT_TIMEOUT, abort).await;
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
        if handshake.read_message(&first.payload, &mut buffer)? != 0 {
            return Err(ChannelError::Unexpected("payload in the handshake"));
        }
        let key = handshake
            .get_remote_static()
            .and_then(|key| <[u8; 32]>::try_from(key).ok())
            .map(PublicKey::from_bytes)
            .ok_or(ChannelError::Unexpected("no static key"))?;
        let len = handshake.write_message(&[], &mut buffer)?;
        wire.send(FrameKind::Handshake, buffer[..len].to_vec())
            .await?;
        let hash = handshake.get_handshake_hash().to_vec();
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
                let nonce = pairing_nonce()?;
                let required = GateReply::PairingRequired {
                    commitment: Some(nonce.commit(PairingRole::Host, &hash)),
                };
                noise.send(&wire, &required).await?;
                let GateRequest::PairingRequest { commitment } =
                    timeout(HANDSHAKE_TIMEOUT, noise.recv(&mut wire)).await??
                else {
                    return Err(ChannelError::Unexpected("expected a pairing request"));
                };
                let allowed = commitment
                    .ok_or(DenyReason::Incompatible)
                    .and_then(|commitment| gatekeeper.start_pairing(&peer).map(|()| commitment));
                let commitment = match allowed {
                    Ok(commitment) => commitment,
                    Err(reason) => {
                        noise.send(&wire, &GateReply::Denied { reason }).await?;
                        return Ok(None);
                    }
                };
                noise
                    .send(&wire, &GateReply::PairingReveal { nonce })
                    .await?;
                let GateRequest::PairingReveal {
                    nonce: controller_nonce,
                } = timeout(HANDSHAKE_TIMEOUT, noise.recv(&mut wire)).await??
                else {
                    return Err(ChannelError::Unexpected("expected the controller's nonce"));
                };
                if controller_nonce.commit(PairingRole::Controller, &hash) != commitment {
                    return Err(ChannelError::Unexpected(
                        "nonce doesn't match its commitment",
                    ));
                }
                let code = PairingCode::new(&hash, &controller_nonce, &nonce);
                // The controller waits too, so all that can come is the channel closing: it
                // cancelled or went away. That goes first, and drops the user's answer.
                let answer = tokio::select! {
                    biased;
                    frame = wire.recv() => {
                        frame?;
                        return Err(ChannelError::Unexpected("expected to wait for the user"));
                    }
                    answer = gatekeeper.pair(&peer, code) => answer,
                };
                match answer {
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use futures::{FutureExt, future::BoxFuture};

    use super::*;
    use crate::Connection;

    fn device(n: u8) -> Local {
        Local {
            account: Uuid::from_u128(9),
            device_id: DeviceId::from_uuid(Uuid::from_u128(n.into())),
            private_key: StaticSecret::from([n; 32]),
            name: "Laptop".into(),
            platform: "windows".into(),
            app_version: "0.1.0".into(),
        }
    }

    fn public_key(local: &Local) -> PublicKey {
        PublicKey::from_bytes(x25519_dalek::PublicKey::from(&local.private_key).to_bytes())
    }

    // The controller's wire and the host's, with a relay between them.
    fn wires(controller: &Local, host: &Local) -> (Wire, Wire) {
        let wire = |peer: &Local, initiator| {
            let (out, mut sent) = mpsc::channel::<RelayFrame>(16);
            let (tx, frames) = mpsc::channel(16);
            let wire = Wire {
                peer: peer.device_id,
                channel: ChannelId::from_u64(5),
                initiator,
                frames,
                out,
            };
            let forward = move |to: mpsc::Sender<Frame>| {
                tokio::spawn(async move {
                    while let Some(RelayFrame { kind, payload, .. }) = sent.recv().await {
                        if to.send(Frame { kind, payload }).await.is_err() {
                            break;
                        }
                    }
                });
            };
            (wire, tx, forward)
        };
        let (controller_wire, to_controller, forward_controller) = wire(host, true);
        let (host_wire, to_host, forward_host) = wire(controller, false);
        forward_controller(to_host);
        forward_host(to_controller);
        (controller_wire, host_wire)
    }

    #[derive(Default)]
    struct Gate {
        calls: Mutex<Vec<&'static str>>,
    }

    impl Gatekeeper for Gate {
        fn open(&self, _peer: &Peer) -> BoxFuture<'static, Admission> {
            async { Admission::PairingRequired }.boxed()
        }

        fn start_pairing(&self, _peer: &Peer) -> Result<(), DenyReason> {
            self.calls.lock().unwrap().push("start");
            Ok(())
        }

        fn pair(
            &self,
            _peer: &Peer,
            _code: PairingCode,
        ) -> BoxFuture<'static, Result<(), DenyReason>> {
            self.calls.lock().unwrap().push("pair");
            async { Err(DenyReason::Declined) }.boxed()
        }

        fn connect(&self, _peer: &Peer) -> Connection {
            unreachable!("nobody is admitted")
        }
    }

    // Dials a host that answers the handshake with `payload`, then follows `script`.
    async fn dial_scripted<F: Future<Output = ()> + Send + 'static>(
        payload: &'static [u8],
        script: impl FnOnce(Wire, Noise, Vec<u8>) -> F + Send + 'static,
    ) -> (DialError, Option<PairingCode>) {
        let (controller, host) = (device(1), device(2));
        let host_key = public_key(&host);
        let (controller_wire, mut wire) = wires(&controller, &host);
        tokio::spawn(async move {
            let prologue = prologue(host.account, wire.peer, host.device_id, wire.channel);
            let mut handshake = builder(&host, &prologue)
                .unwrap()
                .build_responder()
                .unwrap();
            let mut buffer = vec![0; NOISE_MAX_MESSAGE];
            let first = wire.recv().await.unwrap();
            handshake.read_message(&first.payload, &mut buffer).unwrap();
            let len = handshake.write_message(payload, &mut buffer).unwrap();
            wire.send(FrameKind::Handshake, buffer[..len].to_vec())
                .await
                .unwrap();
            let hash = handshake.get_handshake_hash().to_vec();
            let noise = Noise::new(handshake.into_transport_mode().unwrap());
            script(wire, noise, hash).await;
        });
        let (code_tx, code_rx) = oneshot::channel();
        let error = dial(
            controller_wire,
            Arc::new(controller),
            host_key,
            Some(code_tx),
            std::future::pending(),
        )
        .await
        .err()
        .expect("the dial should fail");
        (error, code_rx.await.ok())
    }

    #[tokio::test]
    async fn a_handshake_with_a_payload_is_refused() {
        let (error, code) = dial_scripted(b"extra", |mut wire, _, _| async move {
            let _ = wire.recv().await;
        })
        .await;
        assert_eq!((error, code), (DialError::Closed, None));
    }

    #[tokio::test]
    async fn a_host_that_doesnt_commit_is_refused() {
        let (error, code) = dial_scripted(b"", |mut wire, mut noise, _| async move {
            let _: GateRequest = noise.recv(&mut wire).await.unwrap();
            let required = GateReply::PairingRequired { commitment: None };
            noise.send(&wire, &required).await.unwrap();
            let _ = wire.recv().await;
        })
        .await;
        assert_eq!(
            (error, code),
            (DialError::Denied(DenyReason::Incompatible), None)
        );
    }

    #[tokio::test]
    async fn a_host_that_changes_its_nonce_is_refused() {
        let (error, code) = dial_scripted(b"", |mut wire, mut noise, hash| async move {
            let _: GateRequest = noise.recv(&mut wire).await.unwrap();
            let committed = PairingNonce::from_bytes([1; 32]);
            let required = GateReply::PairingRequired {
                commitment: Some(committed.commit(PairingRole::Host, &hash)),
            };
            noise.send(&wire, &required).await.unwrap();
            let _: GateRequest = noise.recv(&mut wire).await.unwrap();
            let nonce = PairingNonce::from_bytes([2; 32]);
            noise
                .send(&wire, &GateReply::PairingReveal { nonce })
                .await
                .unwrap();
            // It never gets the controller's nonce.
            assert!(noise.recv::<GateRequest>(&mut wire).await.is_err());
        })
        .await;
        assert_eq!((error, code), (DialError::Closed, None));
    }

    // Connects to a host as a controller up to `PairingRequired`, then asks to pair.
    async fn ask_to_pair(
        request: impl FnOnce(&[u8]) -> GateRequest,
    ) -> (Arc<Gate>, Wire, Noise, Result<GateReply, ChannelError>) {
        let (controller, host) = (device(1), device(2));
        let (mut wire, mut host_wire) = wires(&controller, &host);
        let gate = Arc::new(Gate::default());
        let directory = DirectoryDevice {
            id: controller.device_id,
            name: "Laptop".into(),
            platform: "windows".into(),
            version: "0.1.0".into(),
            public_key: public_key(&controller),
            created_at: Timestamp(1),
            last_seen_at: Timestamp(1),
            accepts_remote: true,
            online: true,
        };
        let prologue = prologue(
            controller.account,
            controller.device_id,
            host.device_id,
            wire.channel,
        );
        let mut handshake = builder(&controller, &prologue)
            .unwrap()
            .remote_public_key(public_key(&host).as_bytes())
            .unwrap()
            .build_initiator()
            .unwrap();
        let mut buffer = vec![0; NOISE_MAX_MESSAGE];
        let len = handshake.write_message(&[], &mut buffer).unwrap();
        wire.send(FrameKind::Handshake, buffer[..len].to_vec())
            .await
            .unwrap();
        let first = host_wire.recv().await.unwrap();
        tokio::spawn(accept(
            host_wire,
            first,
            Arc::new(host),
            gate.clone(),
            move |_| Ok((directory, None)),
        ));
        let reply = wire.recv().await.unwrap();
        handshake.read_message(&reply.payload, &mut buffer).unwrap();
        let hash = handshake.get_handshake_hash().to_vec();
        let mut noise = Noise::new(handshake.into_transport_mode().unwrap());
        let open = GateRequest::Open {
            name: "Laptop".into(),
            platform: "windows".into(),
            app_version: "0.1.0".into(),
            protocol: ProtocolVersion::CURRENT,
        };
        noise.send(&wire, &open).await.unwrap();
        assert!(matches!(
            noise.recv(&mut wire).await.unwrap(),
            GateReply::PairingRequired {
                commitment: Some(_)
            }
        ));
        noise.send(&wire, &request(&hash)).await.unwrap();
        let reply = noise.recv(&mut wire).await;
        (gate, wire, noise, reply)
    }

    #[tokio::test]
    async fn a_controller_that_doesnt_commit_is_refused() {
        let (gate, _wire, _noise, reply) =
            ask_to_pair(|_| GateRequest::PairingRequest { commitment: None }).await;
        assert_eq!(
            reply.unwrap(),
            GateReply::Denied {
                reason: DenyReason::Incompatible
            }
        );
        assert!(gate.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_controller_that_changes_its_nonce_is_refused() {
        let committed = PairingNonce::from_bytes([1; 32]);
        let (gate, mut wire, mut noise, reply) = ask_to_pair(|hash| GateRequest::PairingRequest {
            commitment: Some(committed.commit(PairingRole::Controller, hash)),
        })
        .await;
        assert!(matches!(reply.unwrap(), GateReply::PairingReveal { .. }));
        let nonce = PairingNonce::from_bytes([2; 32]);
        noise
            .send(&wire, &GateRequest::PairingReveal { nonce })
            .await
            .unwrap();
        assert!(noise.recv::<GateReply>(&mut wire).await.is_err());
        assert_eq!(*gate.calls.lock().unwrap(), ["start"]);
    }
}
