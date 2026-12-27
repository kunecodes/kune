use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    ids::{DeviceId, PublicKey, Timestamp},
    version::ProtocolVersion,
};

pub const NOISE_PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_MAX_MESSAGE: usize = 65_535;
pub const NOISE_MAX_PLAINTEXT: usize = NOISE_MAX_MESSAGE - 16;

pub const RELAY_VERSION: u8 = 2;
pub const RELAY_SUBPROTOCOL: &str = "kune-relay.2";
pub const HEADER_LEN: usize = 4 + 16 + 8;
pub const MAX_RELAY_FRAME: usize = HEADER_LEN + NOISE_MAX_MESSAGE;

const INITIATOR: u8 = 0b0000_0001;
const PROLOGUE_LABEL: &[u8] = b"kune-relay/2";
const PAIRING_CODE_LABEL: &[u8] = b"kune-sas/2";
const PAIRING_COMMITMENT_LABEL: &[u8] = b"kune-sas-commitment/1";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum FrameKind {
    Handshake = 1,
    Chunk = 2,
    Final = 3,
    // Unauthenticated: a hint to drop the channel, nothing more.
    Abort = 4,
}

impl TryFrom<u8> for FrameKind {
    type Error = RelayError;

    fn try_from(byte: u8) -> Result<Self, RelayError> {
        Ok(match byte {
            1 => Self::Handshake,
            2 => Self::Chunk,
            3 => Self::Final,
            4 => Self::Abort,
            _ => return Err(RelayError::UnknownKind(byte)),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChannelId(u64);

impl ChannelId {
    pub const fn from_u64(id: u64) -> Self {
        Self(id)
    }

    pub const fn as_u64(&self) -> u64 {
        self.0
    }
}

impl fmt::Display for ChannelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl fmt::Debug for ChannelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ChannelId({self})")
    }
}

// Hex in JSON: a u64 doesn't survive JavaScript's numbers.
impl Serialize for ChannelId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ChannelId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text.len() != 16 {
            return Err(de::Error::custom("channel id must be 16 hex digits"));
        }
        u64::from_str_radix(&text, 16)
            .map(Self)
            .map_err(de::Error::custom)
    }
}

// The sender sets `peer` to the destination; the relay replaces it with the authenticated
// sender before delivering, so a receiver's `peer` is always who sent it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RelayFrame {
    pub kind: FrameKind,
    pub initiator: bool,
    pub peer: DeviceId,
    pub channel: ChannelId,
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
    #[error("relay frame has reserved bits set")]
    ReservedBits,
    #[error("relay frame payload is {len} bytes, over the {NOISE_MAX_MESSAGE} byte limit")]
    PayloadTooLarge { len: usize },
}

impl RelayFrame {
    pub fn encode(&self) -> Result<Vec<u8>, RelayError> {
        check_payload(self.payload.len())?;
        let mut bytes = Vec::with_capacity(HEADER_LEN + self.payload.len());
        bytes.push(RELAY_VERSION);
        bytes.push(self.kind as u8);
        bytes.push(if self.initiator { INITIATOR } else { 0 });
        bytes.push(0);
        bytes.extend_from_slice(self.peer.as_uuid().as_bytes());
        bytes.extend_from_slice(&self.channel.0.to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RelayError> {
        let Some((header, payload)) = bytes.split_first_chunk::<HEADER_LEN>() else {
            return Err(RelayError::TooShort { len: bytes.len() });
        };
        let [version, kind, flags, reserved] = [header[0], header[1], header[2], header[3]];
        if version != RELAY_VERSION {
            return Err(RelayError::UnsupportedVersion(version));
        }
        let kind = FrameKind::try_from(kind)?;
        if flags & !INITIATOR != 0 || reserved != 0 {
            return Err(RelayError::ReservedBits);
        }
        check_payload(payload.len())?;
        let (peer, channel) = header[4..].split_at(16);
        Ok(Self {
            kind,
            initiator: flags & INITIATOR != 0,
            peer: DeviceId::from_uuid(Uuid::from_bytes(peer.try_into().expect("16-byte id"))),
            channel: ChannelId(u64::from_be_bytes(
                channel.try_into().expect("8-byte channel"),
            )),
            payload: payload.to_vec(),
        })
    }
}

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

// Binds a channel's handshake to its account, both devices and the channel, so a frame the
// relay routes anywhere else fails the handshake.
pub fn prologue(
    account: Uuid,
    initiator: DeviceId,
    responder: DeviceId,
    channel: ChannelId,
) -> Vec<u8> {
    let mut prologue = Vec::with_capacity(PROLOGUE_LABEL.len() + 16 * 3 + 8);
    prologue.extend_from_slice(PROLOGUE_LABEL);
    prologue.extend_from_slice(account.as_bytes());
    prologue.extend_from_slice(initiator.as_uuid().as_bytes());
    prologue.extend_from_slice(responder.as_uuid().as_bytes());
    prologue.extend_from_slice(&channel.0.to_be_bytes());
    prologue
}

macro_rules! hex_bytes {
    ($($name:ident),* $(,)?) => {$(
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub struct $name([u8; 32]);

        impl $name {
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&hex::encode(self.0))
            }
        }

        impl FromStr for $name {
            type Err = hex::FromHexError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                let mut bytes = [0; 32];
                hex::decode_to_slice(s, &mut bytes)?;
                Ok(Self(bytes))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let s = String::deserialize(deserializer)?;
                s.parse().map_err(de::Error::custom)
            }
        }
    )*};
}

hex_bytes!(PairingNonce, PairingCommitment);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum PairingRole {
    Controller = 1,
    Host = 2,
}

impl PairingNonce {
    // Bound to the side and the handshake, so a commitment can't be passed on or sent back.
    pub fn commit(&self, role: PairingRole, handshake_hash: &[u8]) -> PairingCommitment {
        let digest = Sha256::new()
            .chain_update(PAIRING_COMMITMENT_LABEL)
            .chain_update([role as u8])
            .chain_update(handshake_hash)
            .chain_update(self.0)
            .finalize();
        PairingCommitment(digest.into())
    }
}

// The six digits both screens show while pairing. Someone in the middle runs two
// handshakes, which hash differently. Six digits are quick to search, so each side commits
// to its nonce before it sees the other's: nobody can pick a value that makes them match.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PairingCode(u32);

impl PairingCode {
    pub fn new(handshake_hash: &[u8], controller: &PairingNonce, host: &PairingNonce) -> Self {
        let digest = Sha256::new()
            .chain_update(PAIRING_CODE_LABEL)
            .chain_update(handshake_hash)
            .chain_update(controller.0)
            .chain_update(host.0)
            .finalize();
        let head = u32::from_be_bytes(digest[..4].try_into().expect("4 bytes"));
        Self(head % 1_000_000)
    }

    pub const fn as_u32(&self) -> u32 {
        self.0
    }
}

impl fmt::Display for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:03} {:03}", self.0 / 1000, self.0 % 1000)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GateRequest {
    Open {
        name: String,
        platform: String,
        app_version: String,
        protocol: ProtocolVersion,
    },
    // Without a commitment it's from before 0.57, and must be refused.
    PairingRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commitment: Option<PairingCommitment>,
    },
    PairingReveal {
        nonce: PairingNonce,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GateReply {
    Admitted,
    // Without a commitment it's from before 0.57, and pairing must be refused.
    PairingRequired {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commitment: Option<PairingCommitment>,
    },
    PairingReveal {
        nonce: PairingNonce,
    },
    Paired,
    Denied {
        reason: DenyReason,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    Revoked,
    IncomingDisabled,
    IdentityChanged,
    RateLimited,
    Incompatible,
    Declined,
    Expired,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RelayControl {
    // Always first; nothing is routed to a socket before it.
    Ready {
        device_id: DeviceId,
        epoch: u64,
        devices: Vec<DirectoryDevice>,
        revoked_keys: Vec<RevokedKey>,
    },
    // A new `epoch` means the device has a new socket and every channel with it is gone.
    Presence {
        device_id: DeviceId,
        online: bool,
        epoch: u64,
        accepts_remote: bool,
    },
    DeviceUpdated(DirectoryDevice),
    DeviceRevoked(RevokedKey),
    Undeliverable {
        peer: DeviceId,
        channel: ChannelId,
        reason: UndeliverableReason,
    },
    ChannelReset {
        peer: DeviceId,
        channel: ChannelId,
    },
    GoingAway {
        retry_after_ms: u64,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DirectoryDevice {
    pub id: DeviceId,
    pub name: String,
    pub platform: String,
    pub version: String,
    pub public_key: PublicKey,
    pub created_at: Timestamp,
    pub last_seen_at: Timestamp,
    pub accepts_remote: bool,
    pub online: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct RevokedKey {
    pub device_id: DeviceId,
    pub public_key: PublicKey,
    // Trust given to this key after this time (a re-pairing) still stands.
    pub revoked_at: Timestamp,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UndeliverableReason {
    Offline,
    UnknownDevice,
    Busy,
    #[serde(other)]
    Unknown,
}

pub mod close {
    pub const SIGNED_OUT: u16 = 4401;
    pub const DEVICE_REMOVED: u16 = 4403;
    pub const HEARTBEAT_TIMEOUT: u16 = 4408;
    pub const SUPERSEDED: u16 = 4409;
    pub const FRAME_REJECTED: u16 = 4413;
    pub const RATE_LIMITED: u16 = 4429;
    pub const SERVER_RESTART: u16 = 4500;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> DeviceId {
        DeviceId::from_uuid(Uuid::from_u128(n))
    }

    fn frame(kind: FrameKind, payload: Vec<u8>) -> RelayFrame {
        RelayFrame {
            kind,
            initiator: true,
            peer: id(1),
            channel: ChannelId::from_u64(0x0102_0304_0506_0708),
            payload,
        }
    }

    #[test]
    fn header_layout_is_fixed() {
        let frame = frame(FrameKind::Final, vec![0xaa, 0xbb]);
        let bytes = frame.encode().unwrap();
        let mut expected = vec![2, 3, 1, 0];
        expected.extend_from_slice(&1u128.to_be_bytes());
        expected.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        expected.extend_from_slice(&[0xaa, 0xbb]);
        assert_eq!(bytes, expected);
        assert_eq!(RelayFrame::decode(&bytes).unwrap(), frame);

        let responder = RelayFrame {
            initiator: false,
            ..frame
        };
        let bytes = responder.encode().unwrap();
        assert_eq!(bytes[2], 0);
        assert_eq!(RelayFrame::decode(&bytes).unwrap(), responder);
    }

    #[test]
    fn rejects_bad_frames() {
        assert_eq!(
            RelayFrame::decode(&[2; 10]),
            Err(RelayError::TooShort { len: 10 })
        );
        let good = frame(FrameKind::Abort, Vec::new()).encode().unwrap();
        assert!(RelayFrame::decode(&good).is_ok());

        let corrupt = |index: usize, value: u8| {
            let mut bytes = good.clone();
            bytes[index] = value;
            RelayFrame::decode(&bytes)
        };
        assert_eq!(corrupt(0, 1), Err(RelayError::UnsupportedVersion(1)));
        assert_eq!(corrupt(1, 9), Err(RelayError::UnknownKind(9)));
        assert_eq!(corrupt(1, 0), Err(RelayError::UnknownKind(0)));
        assert_eq!(corrupt(2, 0b10), Err(RelayError::ReservedBits));
        assert_eq!(corrupt(3, 1), Err(RelayError::ReservedBits));

        let oversized = frame(FrameKind::Chunk, vec![0; NOISE_MAX_MESSAGE + 1]);
        assert!(matches!(
            oversized.encode(),
            Err(RelayError::PayloadTooLarge { .. })
        ));
        let mut bytes = good.clone();
        bytes.resize(MAX_RELAY_FRAME + 1, 0);
        assert!(matches!(
            RelayFrame::decode(&bytes),
            Err(RelayError::PayloadTooLarge { .. })
        ));
        bytes.truncate(MAX_RELAY_FRAME);
        assert!(RelayFrame::decode(&bytes).is_ok());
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

    #[test]
    fn prologue_binds_every_routing_field() {
        let account = Uuid::from_u128(9);
        let channel = ChannelId::from_u64(5);
        let base = prologue(account, id(1), id(2), channel);
        assert_eq!(&base[..PROLOGUE_LABEL.len()], PROLOGUE_LABEL);
        assert_eq!(base.len(), PROLOGUE_LABEL.len() + 56);
        for other in [
            prologue(Uuid::from_u128(8), id(1), id(2), channel),
            prologue(account, id(2), id(1), channel),
            prologue(account, id(1), id(3), channel),
            prologue(account, id(1), id(2), ChannelId::from_u64(6)),
        ] {
            assert_ne!(other, base);
        }
    }
}
