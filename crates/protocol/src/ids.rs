use std::{
    fmt,
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use uuid::Uuid;

use crate::command::{ErrorCode, ProtocolError};

macro_rules! define_id {
    ($($name:ident),* $(,)?) => {$(
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// A new UUIDv7, so IDs sort by creation time.
            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }

            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self)
            }
        }
    )*};
}

define_id!(
    DeviceId, ProjectId, ThreadId, SessionId, TurnId, ItemId, ApprovalId, RequestId,
);

/// A raw 32-byte X25519 public key, as used by Noise.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

impl FromStr for PublicKey {
    type Err = hex::FromHexError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(s, &mut bytes)?;
        Ok(Self(bytes))
    }
}

impl Serialize for PublicKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PublicKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(de::Error::custom)
    }
}

/// Position in an event stream. The first event is `Seq(1)`; `Seq::ZERO` means none yet.
#[derive(
    Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Seq(pub u64);

impl Seq {
    pub const ZERO: Self = Self(0);

    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

impl fmt::Display for Seq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Unix time in milliseconds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(pub i64);

impl Timestamp {
    pub fn now() -> Self {
        let millis = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(since) => i64::try_from(since.as_millis()).unwrap_or(i64::MAX),
            Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
        };
        Self(millis)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

impl ProtocolVersion {
    pub const CURRENT: Self = Self { major: 0, minor: 2 };

    /// Minor versions only add things the other side can ignore, so only majors must match.
    pub const fn is_compatible(&self, other: &Self) -> bool {
        self.major == other.major
    }

    /// The error the host sends in `Rejected` when a client's version isn't compatible.
    pub fn check(&self, other: &Self) -> Result<(), ProtocolError> {
        if self.is_compatible(other) {
            Ok(())
        } else {
            Err(ProtocolError::new(
                ErrorCode::VersionMismatch,
                format!("protocol {other} is not compatible with {self}"),
            ))
        }
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_debug() {
        let id = ThreadId::from_uuid(Uuid::from_u128(1));
        assert_eq!(id.to_string(), "00000000-0000-0000-0000-000000000001");
        assert_eq!(id.to_string().parse::<ThreadId>().unwrap(), id);
        assert_eq!(
            format!("{id:?}"),
            "ThreadId(00000000-0000-0000-0000-000000000001)"
        );
        assert_eq!(ThreadId::generate().as_uuid().get_version_num(), 7);
    }

    #[test]
    fn public_key_round_trips_through_hex() {
        let key = PublicKey::from_bytes([0xab; 32]);
        assert_eq!(key.to_string().parse::<PublicKey>().unwrap(), key);
        assert_eq!(
            serde_json::to_value(key).unwrap(),
            serde_json::json!("ab".repeat(32))
        );
        assert!("abcd".parse::<PublicKey>().is_err());
    }

    #[test]
    fn seq_next() {
        assert_eq!(Seq::ZERO.next(), Seq(1));
        assert_eq!(Seq::default(), Seq::ZERO);
    }

    #[test]
    fn versions_match_on_major() {
        let current = ProtocolVersion::CURRENT;
        assert!(
            current
                .check(&ProtocolVersion { major: 0, minor: 7 })
                .is_ok()
        );
        let error = current
            .check(&ProtocolVersion { major: 1, minor: 0 })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::VersionMismatch);
    }

    #[test]
    fn timestamp_now_is_after_2024() {
        assert!(Timestamp::now().0 > 1_704_067_200_000);
    }
}
