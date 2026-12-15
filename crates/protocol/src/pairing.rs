use std::{fmt, str::FromStr};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use uuid::Uuid;

use crate::ids::{DeviceId, PublicKey, Timestamp};

pub const PAIRING_CODE_PREFIX: &str = "kune-pair:";
pub const PAIRING_SECRET_LEN: usize = 16;
const CODE_LEN: usize = 16 + 32 + PAIRING_SECRET_LEN;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PairedDevice {
    pub id: DeviceId,
    pub name: String,
    pub public_key: PublicKey,
    pub paired_at: Timestamp,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairingSecret([u8; PAIRING_SECRET_LEN]);

impl PairingSecret {
    pub const fn from_bytes(bytes: [u8; PAIRING_SECRET_LEN]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; PAIRING_SECRET_LEN] {
        &self.0
    }

    /// Takes the same time wherever the two differ.
    pub fn matches(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(other.0)
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
    }
}

impl fmt::Debug for PairingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingSecret(..)")
    }
}

impl Serialize for PairingSecret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(self.0))
    }
}

impl<'de> Deserialize<'de> for PairingSecret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        let mut bytes = [0; PAIRING_SECRET_LEN];
        hex::decode_to_slice(&s, &mut bytes).map_err(de::Error::custom)?;
        Ok(Self(bytes))
    }
}

/// What a host shows to pair a new device: where to find it, the key to expect, and a
/// one-time secret proving the device was shown the code.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PairingCode {
    pub host_id: DeviceId,
    pub host_key: PublicKey,
    pub secret: PairingSecret,
}

#[derive(Clone, PartialEq, Eq, Debug, thiserror::Error)]
pub enum PairingCodeError {
    #[error("not a Kune pairing code")]
    Prefix,
    #[error("the pairing code is damaged")]
    Encoding,
}

impl fmt::Display for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut bytes = Vec::with_capacity(CODE_LEN);
        bytes.extend_from_slice(self.host_id.as_uuid().as_bytes());
        bytes.extend_from_slice(self.host_key.as_bytes());
        bytes.extend_from_slice(self.secret.as_bytes());
        write!(f, "{PAIRING_CODE_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
    }
}

impl FromStr for PairingCode {
    type Err = PairingCodeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let encoded = s
            .trim()
            .strip_prefix(PAIRING_CODE_PREFIX)
            .ok_or(PairingCodeError::Prefix)?;
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| PairingCodeError::Encoding)?;
        let bytes: [u8; CODE_LEN] = bytes.try_into().map_err(|_| PairingCodeError::Encoding)?;
        let (id, rest) = bytes.split_at(16);
        let (key, secret) = rest.split_at(32);
        Ok(Self {
            host_id: DeviceId::from_uuid(Uuid::from_bytes(id.try_into().unwrap())),
            host_key: PublicKey::from_bytes(key.try_into().unwrap()),
            secret: PairingSecret(secret.try_into().unwrap()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code() -> PairingCode {
        PairingCode {
            host_id: DeviceId::from_uuid(Uuid::from_u128(1)),
            host_key: PublicKey::from_bytes([0xab; 32]),
            secret: PairingSecret::from_bytes([7; PAIRING_SECRET_LEN]),
        }
    }

    #[test]
    fn code_format_is_fixed() {
        let text = code().to_string();
        assert_eq!(
            text,
            "kune-pair:AAAAAAAAAAAAAAAAAAAAAaurq6urq6urq6urq6urq6urq6urq6urq6urq6urq6urBwcHBwcHBwcHBwcHBwcHBw"
        );
        assert_eq!(text.parse::<PairingCode>().unwrap(), code());
        assert_eq!(
            format!("  {text}\n").parse::<PairingCode>().unwrap(),
            code()
        );
    }

    #[test]
    fn rejects_bad_codes() {
        let text = code().to_string();
        let encoded = text.strip_prefix(PAIRING_CODE_PREFIX).unwrap();
        assert_eq!(
            encoded.parse::<PairingCode>(),
            Err(PairingCodeError::Prefix)
        );
        assert_eq!(
            text[..text.len() - 2].parse::<PairingCode>(),
            Err(PairingCodeError::Encoding)
        );
        assert_eq!(
            format!("{text}!").parse::<PairingCode>(),
            Err(PairingCodeError::Encoding)
        );
    }

    #[test]
    fn secrets_match_only_themselves() {
        let secret = PairingSecret::from_bytes([1; PAIRING_SECRET_LEN]);
        let mut other = [1; PAIRING_SECRET_LEN];
        other[15] = 2;
        assert!(secret.matches(&secret));
        assert!(!secret.matches(&PairingSecret::from_bytes(other)));
        assert_eq!(format!("{secret:?}"), "PairingSecret(..)");
    }
}
