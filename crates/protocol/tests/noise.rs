use protocol::{
    ClientMessage, Command, ContentBlock, DeviceId, PublicKey, RequestId, ThreadId, decode, encode,
    relay::{
        ChannelId, FrameKind, NOISE_MAX_MESSAGE, NOISE_PATTERN, PairingCode, PairingNonce,
        PairingRole, RelayFrame, prologue, split_message,
    },
};
use snow::{Builder, HandshakeState, TransportState};
use uuid::Uuid;
use x25519_dalek::StaticSecret;

const ACCOUNT: Uuid = Uuid::from_u128(77);
const CHANNEL: ChannelId = ChannelId::from_u64(0xdead_beef);

struct Device {
    id: DeviceId,
    secret: StaticSecret,
}

impl Device {
    fn new(n: u8) -> Self {
        Self {
            id: DeviceId::from_uuid(Uuid::from_u128(n.into())),
            secret: StaticSecret::from([n; 32]),
        }
    }

    // How `identity` derives its public key.
    fn public_key(&self) -> PublicKey {
        PublicKey::from_bytes(x25519_dalek::PublicKey::from(&self.secret).to_bytes())
    }
}

fn initiator(client: &Device, host_key: PublicKey, prologue: &[u8]) -> HandshakeState {
    Builder::new(NOISE_PATTERN.parse().unwrap())
        .local_private_key(client.secret.as_bytes())
        .unwrap()
        .remote_public_key(host_key.as_bytes())
        .unwrap()
        .prologue(prologue)
        .unwrap()
        .build_initiator()
        .unwrap()
}

fn responder(host: &Device, prologue: &[u8]) -> HandshakeState {
    Builder::new(NOISE_PATTERN.parse().unwrap())
        .local_private_key(host.secret.as_bytes())
        .unwrap()
        .prologue(prologue)
        .unwrap()
        .build_responder()
        .unwrap()
}

// What the relay does: the sender addresses the frame to its peer, and the receiver gets it
// with the sender stamped in its place.
fn relay(frame: RelayFrame, sender: &Device) -> RelayFrame {
    let mut delivered = RelayFrame::decode(&frame.encode().unwrap()).unwrap();
    delivered.peer = sender.id;
    RelayFrame::decode(&delivered.encode().unwrap()).unwrap()
}

fn handshake_frame(payload: &[u8], to: &Device, initiator: bool) -> RelayFrame {
    RelayFrame {
        kind: FrameKind::Handshake,
        initiator,
        peer: to.id,
        channel: CHANNEL,
        payload: payload.to_vec(),
    }
}

struct Session {
    client: HandshakeState,
    host: HandshakeState,
    first: Vec<u8>,
}

// Runs the two IK messages through the relay.
fn handshake(client: &Device, host: &Device) -> Session {
    let prologue = prologue(ACCOUNT, client.id, host.id, CHANNEL);
    let mut client_hs = initiator(client, host.public_key(), &prologue);
    let mut host_hs = responder(host, &prologue);
    let mut buf = vec![0; NOISE_MAX_MESSAGE];

    let len = client_hs.write_message(&[], &mut buf).unwrap();
    let first = buf[..len].to_vec();
    let frame = relay(handshake_frame(&first, host, true), client);
    assert_eq!(frame.peer, client.id);
    assert!(frame.initiator);
    host_hs.read_message(&frame.payload, &mut buf).unwrap();
    // The host learns who's connecting from the handshake and checks it against paired devices.
    assert_eq!(
        host_hs.get_remote_static(),
        Some(&client.public_key().as_bytes()[..])
    );

    let len = host_hs.write_message(&[], &mut buf).unwrap();
    let frame = relay(handshake_frame(&buf[..len], client, false), host);
    assert_eq!(frame.peer, host.id);
    client_hs.read_message(&frame.payload, &mut buf).unwrap();

    Session {
        client: client_hs,
        host: host_hs,
        first,
    }
}

fn send(
    transport: &mut TransportState,
    from: &Device,
    to: &Device,
    message: &[u8],
) -> Vec<RelayFrame> {
    split_message(message)
        .map(|(kind, piece)| {
            let mut payload = vec![0; NOISE_MAX_MESSAGE];
            let len = transport.write_message(piece, &mut payload).unwrap();
            payload.truncate(len);
            let frame = RelayFrame {
                kind,
                initiator: true,
                peer: to.id,
                channel: CHANNEL,
                payload,
            };
            relay(frame, from)
        })
        .collect()
}

fn receive(transport: &mut TransportState, frames: &[RelayFrame]) -> Vec<u8> {
    let mut message = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        let expected = if index + 1 == frames.len() {
            FrameKind::Final
        } else {
            FrameKind::Chunk
        };
        assert_eq!(frame.kind, expected);
        let mut plaintext = vec![0; NOISE_MAX_MESSAGE];
        let len = transport
            .read_message(&frame.payload, &mut plaintext)
            .unwrap();
        message.extend_from_slice(&plaintext[..len]);
    }
    message
}

#[test]
fn ik_handshake_then_framed_messages() {
    let client = Device::new(1);
    let host = Device::new(2);
    let Session {
        client: c, host: h, ..
    } = handshake(&client, &host);
    let mut client_transport = c.into_transport_mode().unwrap();
    let mut host_transport = h.into_transport_mode().unwrap();

    let small = ClientMessage::Ping;
    let large = ClientMessage::Request {
        id: RequestId::from_uuid(Uuid::from_u128(3)),
        command: Command::SendMessage {
            thread_id: ThreadId::from_uuid(Uuid::from_u128(4)),
            content: vec![ContentBlock::Text {
                text: "x".repeat(200_000),
            }],
            message_id: None,
            steer: false,
            suggest: false,
        },
    };
    for message in [small, large] {
        let bytes = encode(&message).unwrap();
        let frames = send(&mut client_transport, &client, &host, &bytes);
        assert_eq!(
            frames.len(),
            bytes.len().div_ceil(NOISE_MAX_MESSAGE - 16).max(1)
        );
        assert!(
            frames
                .iter()
                .all(|f| f.peer == client.id && f.channel == CHANNEL)
        );
        let received: ClientMessage = decode(&receive(&mut host_transport, &frames)).unwrap();
        assert_eq!(received, message);
    }
}

#[test]
fn reordered_frames_fail_to_decrypt() {
    let client = Device::new(1);
    let host = Device::new(2);
    let Session {
        client: c, host: h, ..
    } = handshake(&client, &host);
    let mut client_transport = c.into_transport_mode().unwrap();
    let mut host_transport = h.into_transport_mode().unwrap();

    send(&mut client_transport, &client, &host, b"one");
    let second = send(&mut client_transport, &client, &host, b"two");
    let mut buf = vec![0; NOISE_MAX_MESSAGE];
    assert!(
        host_transport
            .read_message(&second[0].payload, &mut buf)
            .is_err()
    );
}

#[test]
fn replayed_frames_fail_to_decrypt() {
    let client = Device::new(1);
    let host = Device::new(2);
    let Session {
        client: c, host: h, ..
    } = handshake(&client, &host);
    let mut client_transport = c.into_transport_mode().unwrap();
    let mut host_transport = h.into_transport_mode().unwrap();

    let frames = send(&mut client_transport, &client, &host, b"one");
    let mut buf = vec![0; NOISE_MAX_MESSAGE];
    host_transport
        .read_message(&frames[0].payload, &mut buf)
        .unwrap();
    assert!(
        host_transport
            .read_message(&frames[0].payload, &mut buf)
            .is_err()
    );
}

#[test]
fn both_sides_derive_the_same_pairing_code() {
    let session = handshake(&Device::new(1), &Device::new(2));
    let on_client = session.client.get_handshake_hash();
    let on_host = session.host.get_handshake_hash();
    let [a, b, c] = [1, 2, 3].map(|n| PairingNonce::from_bytes([n; 32]));
    let code = PairingCode::new(on_client, &a, &b);
    assert_eq!(code, PairingCode::new(on_host, &a, &b));
    assert_ne!(code, PairingCode::new(on_host, &c, &b));
    assert_ne!(code, PairingCode::new(on_host, &a, &c));
}

// With the directory's key swapped, someone in the middle has a handshake with each side.
#[test]
fn a_pairing_commitment_only_fits_its_nonce_side_and_handshake() {
    let client = Device::new(1);
    let host = Device::new(2);
    let attacker = Device::new(3);
    let to_attacker = handshake(&client, &attacker);
    let to_host = handshake(&attacker, &host);
    let hash = to_host.host.get_handshake_hash();
    let nonce = PairingNonce::from_bytes([1; 32]);
    let commitment = nonce.commit(PairingRole::Host, hash);

    assert_eq!(
        commitment,
        nonce.commit(PairingRole::Host, to_host.client.get_handshake_hash())
    );
    assert_ne!(
        commitment,
        PairingNonce::from_bytes([2; 32]).commit(PairingRole::Host, hash)
    );
    assert_ne!(commitment, nonce.commit(PairingRole::Controller, hash));
    assert_ne!(
        commitment,
        nonce.commit(PairingRole::Host, to_attacker.client.get_handshake_hash())
    );
}

#[test]
fn rerouted_handshakes_fail() {
    let client = Device::new(1);
    let host = Device::new(2);
    let other = Device::new(3);
    let sent = prologue(ACCOUNT, client.id, host.id, CHANNEL);
    let mut buf = vec![0; NOISE_MAX_MESSAGE];

    let mut client_hs = initiator(&client, host.public_key(), &sent);
    let len = client_hs.write_message(&[], &mut buf).unwrap();
    let first = buf[..len].to_vec();

    for received in [
        prologue(ACCOUNT, client.id, host.id, ChannelId::from_u64(1)),
        prologue(Uuid::from_u128(78), client.id, host.id, CHANNEL),
        prologue(ACCOUNT, other.id, host.id, CHANNEL),
    ] {
        let mut host_hs = responder(&host, &received);
        assert!(host_hs.read_message(&first, &mut buf).is_err());
    }

    // The right prologue at a device without the host's key can't read it either.
    let mut wrong_host = responder(&other, &sent);
    assert!(wrong_host.read_message(&first, &mut buf).is_err());
}

#[test]
fn a_replayed_first_message_gets_no_working_session() {
    let client = Device::new(1);
    let host = Device::new(2);
    let session = handshake(&client, &host);
    let mut client_transport = session.client.into_transport_mode().unwrap();
    let message = send(&mut client_transport, &client, &host, b"hello");

    // IK's first message replays fine: the host can't admit anything on it alone.
    let prologue = prologue(ACCOUNT, client.id, host.id, CHANNEL);
    let mut replayed = responder(&host, &prologue);
    let mut buf = vec![0; NOISE_MAX_MESSAGE];
    replayed.read_message(&session.first, &mut buf).unwrap();
    replayed.write_message(&[], &mut buf).unwrap();
    let mut replayed = replayed.into_transport_mode().unwrap();

    // Without the client's ephemeral key, nothing the replayer sends decrypts, not even the
    // client's own first message from the real session.
    assert!(
        replayed
            .read_message(&message[0].payload, &mut buf)
            .is_err()
    );
}
