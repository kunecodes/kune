use std::fmt;

use protocol::{
    DeviceId, MAX_FRAME, PublicKey,
    relay::{FrameKind, NOISE_MAX_MESSAGE, NOISE_PATTERN, split_message},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use snow::{HandshakeState, TransportState};

use crate::RelayError;

pub(crate) type Nonce = [u8; 32];

// The messages around the Noise handshake. The client commits to its nonce before it sees the
// host's and reveals it after, so neither side (nor a server swapping keys in the middle) can
// pick a nonce that makes two different sessions show the same pairing code.

#[derive(Serialize, Deserialize)]
pub(crate) struct ClientHello {
    pub name: String,
    pub version: String,
    // The client has this host's key pinned from an earlier pairing.
    pub paired: bool,
    // False when reconnecting on its own: no one's there to compare codes, so the host shouldn't
    // ask its user.
    #[serde(default = "yes")]
    pub may_pair: bool,
    #[serde(with = "hex::serde")]
    pub commit: [u8; 32],
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
pub(crate) struct HostHello {
    #[serde(with = "hex::serde")]
    pub nonce: Nonce,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ClientReveal {
    #[serde(with = "hex::serde")]
    pub nonce: Nonce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    // Waiting for someone to approve the pairing on the host.
    Pending,
    Accepted,
    Denied,
    // The host doesn't let other devices in right now.
    Refused,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct HostStatus {
    pub status: Status,
}

pub(crate) fn prologue(client: DeviceId, host: DeviceId, channel: u32) -> Vec<u8> {
    let mut prologue = b"kune-relay-1".to_vec();
    prologue.extend_from_slice(client.as_uuid().as_bytes());
    prologue.extend_from_slice(host.as_uuid().as_bytes());
    prologue.extend_from_slice(&channel.to_be_bytes());
    prologue
}

pub(crate) fn nonce() -> Nonce {
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).expect("the OS random number generator works");
    nonce
}

pub(crate) fn commit(nonce: &Nonce) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"kune-commit-1")
        .chain_update(nonce)
        .finalize()
        .into()
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct PairingCode(String);

impl PairingCode {
    pub(crate) fn derive(handshake_hash: &[u8], client: &Nonce, host: &Nonce) -> Self {
        let digest = Sha256::new()
            .chain_update(b"kune-pairing-1")
            .chain_update(handshake_hash)
            .chain_update(client)
            .chain_update(host)
            .finalize();
        let number = u32::from_be_bytes(digest[..4].try_into().expect("4 bytes")) % 1_000_000;
        Self(format!("{:03} {:03}", number / 1000, number % 1000))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub(crate) struct Handshake(HandshakeState);

impl Handshake {
    pub fn initiator(
        private_key: &[u8],
        host_key: &PublicKey,
        prologue: &[u8],
    ) -> Result<Self, RelayError> {
        let state = snow::Builder::new(params())
            .local_private_key(private_key)
            .and_then(|builder| builder.remote_public_key(host_key.as_bytes()))
            .and_then(|builder| builder.prologue(prologue))
            .and_then(|builder| builder.build_initiator())
            .map_err(noise)?;
        Ok(Self(state))
    }

    pub fn responder(private_key: &[u8], prologue: &[u8]) -> Result<Self, RelayError> {
        let state = snow::Builder::new(params())
            .local_private_key(private_key)
            .and_then(|builder| builder.prologue(prologue))
            .and_then(|builder| builder.build_responder())
            .map_err(noise)?;
        Ok(Self(state))
    }

    pub fn write(&mut self, payload: &[u8]) -> Result<Vec<u8>, RelayError> {
        let mut message = vec![0; NOISE_MAX_MESSAGE];
        let len = self.0.write_message(payload, &mut message).map_err(noise)?;
        message.truncate(len);
        Ok(message)
    }

    pub fn read(&mut self, message: &[u8]) -> Result<Vec<u8>, RelayError> {
        let mut payload = vec![0; NOISE_MAX_MESSAGE];
        let len = self.0.read_message(message, &mut payload).map_err(noise)?;
        payload.truncate(len);
        Ok(payload)
    }

    pub fn remote_key(&self) -> Option<PublicKey> {
        let key: [u8; 32] = self.0.get_remote_static()?.try_into().ok()?;
        Some(PublicKey::from_bytes(key))
    }

    pub fn finish(self) -> Result<(Cipher, Vec<u8>), RelayError> {
        let hash = self.0.get_handshake_hash().to_vec();
        let transport = self.0.into_transport_mode().map_err(noise)?;
        Ok((
            Cipher {
                transport,
                partial: Vec::new(),
            },
            hash,
        ))
    }
}

// Messages larger than one Noise message go out as several frames, put back together here.
pub(crate) struct Cipher {
    transport: TransportState,
    partial: Vec<u8>,
}

impl Cipher {
    pub fn seal(&mut self, message: &[u8]) -> Result<Vec<(FrameKind, Vec<u8>)>, RelayError> {
        split_message(message)
            .map(|(kind, piece)| {
                let mut sealed = vec![0; NOISE_MAX_MESSAGE];
                let len = self
                    .transport
                    .write_message(piece, &mut sealed)
                    .map_err(noise)?;
                sealed.truncate(len);
                Ok((kind, sealed))
            })
            .collect()
    }

    pub fn open(&mut self, kind: FrameKind, payload: &[u8]) -> Result<Option<Vec<u8>>, RelayError> {
        let mut plain = vec![0; NOISE_MAX_MESSAGE];
        let len = self
            .transport
            .read_message(payload, &mut plain)
            .map_err(noise)?;
        if self.partial.len() + len > MAX_FRAME {
            return Err(RelayError::Protocol("message too large".into()));
        }
        self.partial.extend_from_slice(&plain[..len]);
        match kind {
            FrameKind::Chunk => Ok(None),
            FrameKind::Final => Ok(Some(std::mem::take(&mut self.partial))),
            other => Err(RelayError::Protocol(format!("unexpected {other:?} frame"))),
        }
    }
}

fn params() -> snow::params::NoiseParams {
    NOISE_PATTERN.parse().expect("valid Noise pattern")
}

fn noise(error: snow::Error) -> RelayError {
    RelayError::Noise(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_codes_are_six_digits_and_depend_on_everything() {
        let code = PairingCode::derive(b"hash", &[1; 32], &[2; 32]);
        assert_eq!(code.as_str().len(), 7);
        assert!(
            code.as_str()
                .chars()
                .all(|c| c.is_ascii_digit() || c == ' ')
        );
        assert_eq!(code, PairingCode::derive(b"hash", &[1; 32], &[2; 32]));
        assert_ne!(code, PairingCode::derive(b"other", &[1; 32], &[2; 32]));
        assert_ne!(code, PairingCode::derive(b"hash", &[3; 32], &[2; 32]));
        assert_ne!(code, PairingCode::derive(b"hash", &[1; 32], &[3; 32]));
    }
}
