use std::io;

use protocol::{ErrorCode, ProtocolError};

use crate::{HarnessError, StoreError};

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
    #[error("{0}")]
    Forbidden(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Harness(#[from] HarnessError),
    #[error("couldn't store the attachment")]
    Attachment(#[source] io::Error),
    #[error("couldn't save the value")]
    Secret(#[source] io::Error),
    #[error("couldn't delete the value")]
    RemoveSecret(#[source] io::Error),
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
            Self::Forbidden(_) => ErrorCode::Forbidden,
            Self::Harness(HarnessError::NotInstalled(_)) => ErrorCode::InvalidState,
            Self::Harness(HarnessError::Unsupported { .. }) => ErrorCode::Unsupported,
            Self::Harness(HarnessError::InvalidCode(_)) => ErrorCode::InvalidRequest,
            Self::Store(_)
            | Self::Harness(_)
            | Self::Attachment(_)
            | Self::Secret(_)
            | Self::RemoveSecret(_)
            | Self::Stopped
            | Self::Runtime(_)
            | Self::Spawn(_) => ErrorCode::Internal,
        }
    }
}

impl From<HostError> for ProtocolError {
    fn from(error: HostError) -> Self {
        ProtocolError::new(error.code(), error.to_string())
    }
}
