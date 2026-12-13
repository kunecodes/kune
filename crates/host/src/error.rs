use std::io;

use protocol::{ErrorCode, ProtocolError};

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("{0}")]
    Unsupported(String),
    #[error("failed to build the host runtime")]
    Runtime(#[source] io::Error),
    #[error("failed to spawn a host thread")]
    Spawn(#[source] io::Error),
}

impl HostError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Unsupported(_) => ErrorCode::Unsupported,
            Self::Runtime(_) | Self::Spawn(_) => ErrorCode::Internal,
        }
    }
}

impl From<HostError> for ProtocolError {
    fn from(error: HostError) -> Self {
        ProtocolError::new(error.code(), error.to_string())
    }
}
