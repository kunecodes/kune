use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{ErrorCode, ProtocolError};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

impl ProtocolVersion {
    pub const CURRENT: Self = Self {
        major: 0,
        minor: 37,
    };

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
}
