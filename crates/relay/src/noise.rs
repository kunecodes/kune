use protocol::{
    MAX_FRAME, PublicKey,
    relay::{FrameKind, NOISE_MAX_MESSAGE, NOISE_PATTERN, split_message},
};
use snow::{Builder, HandshakeState, TransportState};

use crate::LinkError;

/// IK: the initiator knows the responder's static key up front, so it's one round trip.
pub struct Handshake(HandshakeState);

impl Handshake {
    pub fn initiator(private_key: &[u8; 32], remote: &PublicKey) -> Result<Self, LinkError> {
        let state = builder()
            .local_private_key(private_key)?
            .remote_public_key(remote.as_bytes())?
            .build_initiator()?;
        Ok(Self(state))
    }

    pub fn responder(private_key: &[u8; 32]) -> Result<Self, LinkError> {
        Ok(Self(
            builder()
                .local_private_key(private_key)?
                .build_responder()?,
        ))
    }

    pub fn write(&mut self) -> Result<Vec<u8>, LinkError> {
        let mut buf = vec![0; NOISE_MAX_MESSAGE];
        let len = self.0.write_message(&[], &mut buf)?;
        buf.truncate(len);
        Ok(buf)
    }

    pub fn read(&mut self, message: &[u8]) -> Result<(), LinkError> {
        let mut buf = vec![0; NOISE_MAX_MESSAGE];
        self.0.read_message(message, &mut buf)?;
        Ok(())
    }

    /// For a responder, who is connecting; known once the first message is read.
    pub fn remote_key(&self) -> Option<PublicKey> {
        let bytes = self.0.get_remote_static()?;
        Some(PublicKey::from_bytes(bytes.try_into().ok()?))
    }

    pub fn is_finished(&self) -> bool {
        self.0.is_handshake_finished()
    }

    pub fn finish(self) -> Result<Session, LinkError> {
        Ok(Session {
            transport: self.0.into_transport_mode()?,
            partial: Vec::new(),
        })
    }
}

fn builder() -> Builder<'static> {
    Builder::new(NOISE_PATTERN.parse().expect("valid Noise pattern"))
}

/// Frames must be opened in the order they were sealed: each one advances the Noise nonce.
pub struct Session {
    transport: TransportState,
    partial: Vec<u8>,
}

impl Session {
    /// One encrypted payload per piece of `split_message`, each to go in its own frame.
    pub fn seal(&mut self, message: &[u8]) -> Result<Vec<(FrameKind, Vec<u8>)>, LinkError> {
        if message.len() > MAX_FRAME {
            return Err(LinkError::TooLarge);
        }
        split_message(message)
            .map(|(kind, piece)| {
                let mut payload = vec![0; NOISE_MAX_MESSAGE];
                let len = self.transport.write_message(piece, &mut payload)?;
                payload.truncate(len);
                Ok((kind, payload))
            })
            .collect()
    }

    /// The whole message once its `Final` piece arrives.
    pub fn open(&mut self, kind: FrameKind, payload: &[u8]) -> Result<Option<Vec<u8>>, LinkError> {
        match kind {
            FrameKind::Chunk | FrameKind::Final => {}
            FrameKind::Handshake => return Err(LinkError::UnexpectedFrame("handshake")),
            FrameKind::Close => return Err(LinkError::UnexpectedFrame("close")),
        }
        let mut plaintext = vec![0; NOISE_MAX_MESSAGE];
        let len = self.transport.read_message(payload, &mut plaintext)?;
        if self.partial.len() + len > MAX_FRAME {
            self.partial = Vec::new();
            return Err(LinkError::TooLarge);
        }
        self.partial.extend_from_slice(&plaintext[..len]);
        Ok(match kind {
            FrameKind::Final => Some(std::mem::take(&mut self.partial)),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use protocol::relay::NOISE_MAX_PLAINTEXT;
    use x25519_dalek::StaticSecret;

    use super::*;

    fn public_key(secret: &[u8; 32]) -> PublicKey {
        let secret = StaticSecret::from(*secret);
        PublicKey::from_bytes(x25519_dalek::PublicKey::from(&secret).to_bytes())
    }

    fn pair() -> (Session, Session, Option<PublicKey>) {
        let (client_key, host_key) = ([1; 32], [2; 32]);
        let mut initiator = Handshake::initiator(&client_key, &public_key(&host_key)).unwrap();
        let mut responder = Handshake::responder(&host_key).unwrap();
        responder.read(&initiator.write().unwrap()).unwrap();
        let remote = responder.remote_key();
        initiator.read(&responder.write().unwrap()).unwrap();
        assert!(initiator.is_finished() && responder.is_finished());
        (
            initiator.finish().unwrap(),
            responder.finish().unwrap(),
            remote,
        )
    }

    fn deliver(from: &mut Session, to: &mut Session, message: &[u8]) -> Vec<Vec<u8>> {
        let mut received = Vec::new();
        for (kind, payload) in from.seal(message).unwrap() {
            received.extend(to.open(kind, &payload).unwrap());
        }
        received
    }

    #[test]
    fn responder_learns_the_initiators_key() {
        let (_, _, remote) = pair();
        assert_eq!(remote, Some(public_key(&[1; 32])));
    }

    #[test]
    fn messages_go_both_ways_whole() {
        let (mut client, mut host, _) = pair();
        let large = vec![7; NOISE_MAX_PLAINTEXT * 3 + 5];
        for message in [b"hi".to_vec(), Vec::new(), large] {
            assert_eq!(
                deliver(&mut client, &mut host, &message),
                std::slice::from_ref(&message)
            );
            assert_eq!(
                deliver(&mut host, &mut client, &message),
                std::slice::from_ref(&message)
            );
        }
    }

    #[test]
    fn wrong_host_key_fails_the_handshake() {
        let mut initiator = Handshake::initiator(&[1; 32], &public_key(&[3; 32])).unwrap();
        let mut responder = Handshake::responder(&[2; 32]).unwrap();
        assert!(matches!(
            responder.read(&initiator.write().unwrap()),
            Err(LinkError::Noise(_))
        ));
    }

    #[test]
    fn rejects_tampered_and_out_of_place_frames() {
        let (mut client, mut host, _) = pair();
        let (kind, mut payload) = client.seal(b"hello").unwrap().remove(0);
        payload[0] ^= 1;
        assert!(matches!(
            host.open(kind, &payload),
            Err(LinkError::Noise(_))
        ));
        assert!(matches!(
            host.open(FrameKind::Handshake, &[]),
            Err(LinkError::UnexpectedFrame("handshake"))
        ));
    }

    #[test]
    fn refuses_oversized_messages() {
        let (mut client, _, _) = pair();
        assert!(matches!(
            client.seal(&vec![0; MAX_FRAME + 1]),
            Err(LinkError::TooLarge)
        ));
    }
}
