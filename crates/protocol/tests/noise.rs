use protocol::{
    ClientMessage, Command, ContentBlock, DeviceId, PublicKey, RequestId, ThreadId, decode, encode,
    relay::{FrameKind, NOISE_MAX_MESSAGE, NOISE_PATTERN, RelayFrame, Sender, split_message},
};
use snow::{Builder, TransportState};
use uuid::Uuid;
use x25519_dalek::StaticSecret;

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

fn wire(frame: RelayFrame) -> RelayFrame {
    RelayFrame::decode(&frame.encode().unwrap()).unwrap()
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
            wire(RelayFrame {
                kind,
                to: to.id,
                from: from.id,
                channel: 1,
                sender: Sender::Client,
                payload,
            })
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

    let mut initiator = Builder::new(NOISE_PATTERN.parse().unwrap())
        .local_private_key(client.secret.as_bytes())
        .unwrap()
        .remote_public_key(host.public_key().as_bytes())
        .unwrap()
        .build_initiator()
        .unwrap();
    let mut responder = Builder::new(NOISE_PATTERN.parse().unwrap())
        .local_private_key(host.secret.as_bytes())
        .unwrap()
        .build_responder()
        .unwrap();

    let mut buf = vec![0; NOISE_MAX_MESSAGE];
    let len = initiator.write_message(&[], &mut buf).unwrap();
    let frame = wire(RelayFrame {
        kind: FrameKind::Handshake,
        to: host.id,
        from: client.id,
        channel: 1,
        sender: Sender::Client,
        payload: buf[..len].to_vec(),
    });
    assert_eq!((frame.to, frame.from), (host.id, client.id));
    responder.read_message(&frame.payload, &mut buf).unwrap();
    // The host learns who's connecting from the handshake and checks it against paired devices.
    assert_eq!(
        responder.get_remote_static(),
        Some(&client.public_key().as_bytes()[..])
    );

    let len = responder.write_message(&[], &mut buf).unwrap();
    let frame = wire(RelayFrame {
        kind: FrameKind::Handshake,
        to: client.id,
        from: host.id,
        channel: 1,
        sender: Sender::Host,
        payload: buf[..len].to_vec(),
    });
    initiator.read_message(&frame.payload, &mut buf).unwrap();

    let mut client_transport = initiator.into_transport_mode().unwrap();
    let mut host_transport = responder.into_transport_mode().unwrap();

    let small = ClientMessage::Ping;
    let large = ClientMessage::Request {
        id: RequestId::from_uuid(Uuid::from_u128(3)),
        command: Command::SendMessage {
            thread_id: ThreadId::from_uuid(Uuid::from_u128(4)),
            content: vec![ContentBlock::Text {
                text: "x".repeat(200_000),
            }],
        },
    };
    for message in [small, large] {
        let bytes = encode(&message).unwrap();
        let frames = send(&mut client_transport, &client, &host, &bytes);
        assert_eq!(
            frames.len(),
            bytes.len().div_ceil(NOISE_MAX_MESSAGE - 16).max(1)
        );
        let received: ClientMessage = decode(&receive(&mut host_transport, &frames)).unwrap();
        assert_eq!(received, message);
    }
}
