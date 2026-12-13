use std::io;

use protocol::{ErrorCode, ProtocolError};

use crate::StoreError;

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    InvalidState(String),
    #[error("{0}")]
    NotFound(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the host is stopping")]
    Stopped,
    #[error("failed to build the host runtime")]
    Runtime(#[source] io::Error),
    #[error("failed to spawn a host thread")]
    Spawn(#[source] io::Error),
}

impl HostError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Unsupported(_) => ErrorCode::Unsupported,
            Self::InvalidRequest(_) => ErrorCode::InvalidRequest,
            Self::InvalidState(_) => ErrorCode::InvalidState,
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::Store(_) | Self::Stopped | Self::Runtime(_) | Self::Spawn(_) => {
                ErrorCode::Internal
            }
        }
    }
}

impl From<HostError> for ProtocolError {
    fn from(error: HostError) -> Self {
        ProtocolError::new(error.code(), error.to_string())
    }
}
