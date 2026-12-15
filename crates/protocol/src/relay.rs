use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ids::{DeviceId, PublicKey};

pub const LOGIN_CONTEXT: &[u8] = b"kune relay login v1\0";
pub const LOGIN_NONCE_LEN: usize = 32;
pub const LOGIN_REFUSED: u16 = 4001;
pub const LOGIN_REPLACED: u16 = 4002;

/// Text WebSocket messages, before any frame: the relay's `Challenge`, the device's `Login`,
/// and the relay's `Welcome`. A refused login is a close with `LOGIN_REFUSED` and a reason.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LoginMessage {
    Challenge {
        nonce: String,
    },
    Login {
        device_id: DeviceId,
        public_key: PublicKey,
        signature: String,
    },
    Welcome,
    #[serde(other)]
    Unknown,
}

pub fn login_payload(nonce: &[u8; LOGIN_NONCE_LEN], device_id: DeviceId) -> Vec<u8> {
    let mut payload = LOGIN_CONTEXT.to_vec();
    payload.extend_from_slice(nonce);
    payload.extend_from_slice(device_id.as_uuid().as_bytes());
    payload
}

pub const NOISE_PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_MAX_MESSAGE: usize = 65_535;
pub const NOISE_MAX_PLAINTEXT: usize = NOISE_MAX_MESSAGE - 16;

pub const RELAY_VERSION: u8 = 1;
pub const HEADER_LEN: usize = 2 + 16 + 16;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum FrameKind {
    /// A Noise handshake message.
    Handshake = 1,
    /// Part of a message too large for one Noise message; more follow.
    Chunk = 2,
    /// The last (often only) part of a message.
    Final = 3,
    /// The sender is ending the session. Empty payload.
    Close = 4,
}

impl TryFrom<u8> for FrameKind {
    type Error = RelayError;

    fn try_from(byte: u8) -> Result<Self, RelayError> {
        Ok(match byte {
            1 => Self::Handshake,
            2 => Self::Chunk,
            3 => Self::Final,
            4 => Self::Close,
            _ => return Err(RelayError::UnknownKind(byte)),
        })
    }
}

/// The relay must check that `from` is the device that logged in on this connection.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RelayFrame {
    pub kind: FrameKind,
    pub to: DeviceId,
    pub from: DeviceId,
    pub payload: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq, Debug, thiserror::Error)]
pub enum RelayError {
    #[error("relay frame is {len} bytes, shorter than the {HEADER_LEN} byte header")]
    TooShort { len: usize },
    #[error("unsupported relay frame version {0}")]
    UnsupportedVersion(u8),
    #[error("unknown relay frame kind {0}")]
    UnknownKind(u8),
    #[error("relay frame payload is {len} bytes, over the {NOISE_MAX_MESSAGE} byte limit")]
    PayloadTooLarge { len: usize },
}

impl RelayFrame {
    pub fn encode(&self) -> Result<Vec<u8>, RelayError> {
        check_payload(self.payload.len())?;
        let mut bytes = Vec::with_capacity(HEADER_LEN + self.payload.len());
        bytes.push(RELAY_VERSION);
        bytes.push(self.kind as u8);
        bytes.extend_from_slice(self.to.as_uuid().as_bytes());
        bytes.extend_from_slice(self.from.as_uuid().as_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RelayError> {
        let Some((header, payload)) = bytes.split_first_chunk::<HEADER_LEN>() else {
            return Err(RelayError::TooShort { len: bytes.len() });
        };
        let [version, kind, ids @ ..] = header;
        if *version != RELAY_VERSION {
            return Err(RelayError::UnsupportedVersion(*version));
        }
        let kind = FrameKind::try_from(*kind)?;
        check_payload(payload.len())?;
        let (to, from) = ids.split_at(16);
        let device = |bytes: &[u8]| {
            DeviceId::from_uuid(Uuid::from_bytes(bytes.try_into().expect("16-byte id")))
        };
        Ok(Self {
            kind,
            to: device(to),
            from: device(from),
            payload: payload.to_vec(),
        })
    }
}

/// All pieces but the last are `Chunk`s. An empty message is a single empty `Final`.
pub fn split_message(message: &[u8]) -> impl Iterator<Item = (FrameKind, &[u8])> {
    let count = message.len().div_ceil(NOISE_MAX_PLAINTEXT).max(1);
    (0..count).map(move |index| {
        let start = index * NOISE_MAX_PLAINTEXT;
        let end = (start + NOISE_MAX_PLAINTEXT).min(message.len());
        let kind = if index + 1 == count {
            FrameKind::Final
        } else {
            FrameKind::Chunk
        };
        (kind, &message[start..end])
    })
}

fn check_payload(len: usize) -> Result<(), RelayError> {
    if len > NOISE_MAX_MESSAGE {
        Err(RelayError::PayloadTooLarge { len })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_wire_format_is_fixed() {
        let login = LoginMessage::Login {
            device_id: id(1),
            public_key: PublicKey::from_bytes([0xab; 32]),
            signature: "00ff".into(),
        };
        let json = serde_json::to_value(&login).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "login",
                "device_id": "00000000-0000-0000-0000-000000000001",
                "public_key": "ab".repeat(32),
                "signature": "00ff",
            })
        );
        let challenge: LoginMessage =
            serde_json::from_str(r#"{"type":"challenge","nonce":"01"}"#).unwrap();
        assert_eq!(challenge, LoginMessage::Challenge { nonce: "01".into() });
        let welcome: LoginMessage = serde_json::from_str(r#"{"type":"welcome"}"#).unwrap();
        assert_eq!(welcome, LoginMessage::Welcome);

        let payload = login_payload(&[7; LOGIN_NONCE_LEN], id(1));
        assert_eq!(&payload[..LOGIN_CONTEXT.len()], LOGIN_CONTEXT);
        assert_eq!(payload.len(), LOGIN_CONTEXT.len() + LOGIN_NONCE_LEN + 16);
        assert_eq!(payload[payload.len() - 1], 1);
    }

    fn id(n: u128) -> DeviceId {
        DeviceId::from_uuid(Uuid::from_u128(n))
    }

    #[test]
    fn header_layout_is_fixed() {
        let frame = RelayFrame {
            kind: FrameKind::Final,
            to: id(1),
            from: id(2),
            payload: vec![0xaa, 0xbb],
        };
        let bytes = frame.encode().unwrap();
        let mut expected = vec![1, 3];
        expected.extend_from_slice(&1u128.to_be_bytes());
        expected.extend_from_slice(&2u128.to_be_bytes());
        expected.extend_from_slice(&[0xaa, 0xbb]);
        assert_eq!(bytes, expected);
        assert_eq!(RelayFrame::decode(&bytes).unwrap(), frame);
    }

    #[test]
    fn rejects_bad_frames() {
        assert_eq!(
            RelayFrame::decode(&[1; 10]),
            Err(RelayError::TooShort { len: 10 })
        );
        let mut bytes = RelayFrame {
            kind: FrameKind::Close,
            to: id(1),
            from: id(2),
            payload: Vec::new(),
        }
        .encode()
        .unwrap();
        bytes[1] = 9;
        assert_eq!(RelayFrame::decode(&bytes), Err(RelayError::UnknownKind(9)));
        bytes[0] = 2;
        assert_eq!(
            RelayFrame::decode(&bytes),
            Err(RelayError::UnsupportedVersion(2))
        );

        let oversized = RelayFrame {
            kind: FrameKind::Chunk,
            to: id(1),
            from: id(2),
            payload: vec![0; NOISE_MAX_MESSAGE + 1],
        };
        assert!(matches!(
            oversized.encode(),
            Err(RelayError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn splits_messages_into_noise_sized_pieces() {
        let kinds = |len: usize| {
            let message = vec![0; len];
            split_message(&message)
                .map(|(kind, piece)| (kind, piece.len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds(0), [(FrameKind::Final, 0)]);
        assert_eq!(kinds(10), [(FrameKind::Final, 10)]);
        assert_eq!(
            kinds(NOISE_MAX_PLAINTEXT),
            [(FrameKind::Final, NOISE_MAX_PLAINTEXT)]
        );
        assert_eq!(
            kinds(NOISE_MAX_PLAINTEXT * 2 + 1),
            [
                (FrameKind::Chunk, NOISE_MAX_PLAINTEXT),
                (FrameKind::Chunk, NOISE_MAX_PLAINTEXT),
                (FrameKind::Final, 1),
            ]
        );
    }
}
