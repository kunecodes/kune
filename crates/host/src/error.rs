use std::{error::Error, fmt, io};

use protocol::{ErrorCode, HostPath, ProtocolError};

use crate::{git::GitError, harness::HarnessError, store::StoreError};

/// Everything that can go wrong in the host. Commands fail with it internally; a connection
/// turns it into a `ProtocolError` when it answers (see `From<HostError> for ProtocolError`).
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Harness(#[from] HarnessError),
    #[error("{path} is not a git repository")]
    NotARepo {
        path: HostPath,
        #[source]
        source: GitError,
    },
    /// What wasn't found, e.g. `thread <id>`.
    #[error("{0} not found")]
    NotFound(String),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    InvalidState(String),
    #[error("{0}")]
    Unsupported(String),
    /// The host stopped, or the actor handling a request went away before answering.
    #[error("the host stopped before answering")]
    Stopped,
    #[error("failed to build the host runtime")]
    Runtime(#[source] io::Error),
    #[error("failed to spawn a host thread")]
    Spawn(#[source] io::Error),
}

impl HostError {
    pub(crate) fn not_found(what: impl Into<String>) -> Self {
        Self::NotFound(what.into())
    }

    pub(crate) fn invalid_request(message: impl Into<String>) -> Self {
        Self::InvalidRequest(message.into())
    }

    pub(crate) fn invalid_state(message: impl Into<String>) -> Self {
        Self::InvalidState(message.into())
    }

    pub fn code(&self) -> ErrorCode {
        match self {
            Self::NotARepo { .. } | Self::InvalidRequest(_) => ErrorCode::InvalidRequest,
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::Git(GitError::Failed { .. })
            | Self::Harness(HarnessError::NotInstalled(_))
            | Self::InvalidState(_) => ErrorCode::InvalidState,
            Self::Harness(HarnessError::Unsupported(_)) | Self::Unsupported(_) => {
                ErrorCode::Unsupported
            }
            Self::Store(_)
            | Self::Git(GitError::Spawn(_))
            | Self::Harness(HarnessError::Spawn { .. })
            | Self::Stopped
            | Self::Runtime(_)
            | Self::Spawn(_) => ErrorCode::Internal,
        }
    }
}

/// Client mistakes and refusals carry their own message. Internal failures are logged with
/// their full cause and sent as a short summary, so database and OS details stay on the host.
impl From<HostError> for ProtocolError {
    fn from(error: HostError) -> Self {
        let code = error.code();
        let message = match &error {
            HostError::Git(GitError::Failed { stderr, .. }) => format!("git: {stderr}"),
            HostError::Store(_) => "failed to access the host database".to_owned(),
            _ => error.to_string(),
        };
        if code == ErrorCode::Internal {
            tracing::error!(error = %Chain(&error), "request failed");
        }
        ProtocolError::new(code, message)
    }
}

/// An error and its sources, `: `-separated.
struct Chain<'a>(&'a dyn Error);

impl fmt::Display for Chain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)?;
        let mut source = self.0.source();
        while let Some(error) = source {
            write!(f, ": {error}")?;
            source = error.source();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protocol(error: HostError) -> ProtocolError {
        error.into()
    }

    #[test]
    fn errors_map_to_protocol_codes() {
        let failed = || GitError::Failed {
            args: "rev-parse --show-toplevel".into(),
            stderr: "fatal: not a git repository".into(),
        };
        let not_a_repo = protocol(HostError::NotARepo {
            path: "/tmp/x".into(),
            source: failed(),
        });
        assert_eq!(not_a_repo.code, ErrorCode::InvalidRequest);
        assert_eq!(not_a_repo.message, "/tmp/x is not a git repository");

        let git = protocol(HostError::Git(failed()));
        assert_eq!(git.code, ErrorCode::InvalidState);
        assert_eq!(git.message, "git: fatal: not a git repository");

        let missing = protocol(HostError::NotFound("thread 1".into()));
        assert_eq!(missing.code, ErrorCode::NotFound);
        assert_eq!(missing.message, "thread 1 not found");

        let installed = HarnessError::NotInstalled("Claude Code".into());
        assert_eq!(protocol(installed.into()).code, ErrorCode::InvalidState);
        let unsupported = HarnessError::Unsupported("no".into());
        assert_eq!(protocol(unsupported.into()).code, ErrorCode::Unsupported);
    }

    #[test]
    fn internal_errors_hide_their_cause() {
        let store = protocol(HostError::Store(StoreError::Closed));
        assert_eq!(store.code, ErrorCode::Internal);
        assert_eq!(store.message, "failed to access the host database");

        let spawn = protocol(HostError::Git(GitError::Spawn(io::Error::other("boom"))));
        assert_eq!(spawn.code, ErrorCode::Internal);
        assert_eq!(spawn.message, "failed to run git");
        assert_eq!(
            Chain(&HostError::Git(GitError::Spawn(io::Error::other("boom")))).to_string(),
            "failed to run git: boom"
        );
    }
}
