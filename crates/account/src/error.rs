use thiserror::Error;

#[derive(Debug, Clone, Error)]
pub enum AccountError {
    #[error("Couldn't reach {server}: {reason}")]
    Network { server: String, reason: String },
    #[error("{0}")]
    Rejected(String),
    #[error("Unexpected answer from the server: {0}")]
    Protocol(String),
    #[error("Couldn't use the system keychain: {0}")]
    Keychain(String),
    #[error("Couldn't use the saved sign-in: {0}")]
    TokenFile(String),
    #[error("Sign-in failed: {0}")]
    Callback(String),
    #[error("Sign-in timed out")]
    TimedOut,
    #[error("Sign-in was cancelled")]
    Cancelled,
    #[error("Not signed in")]
    SignedOut,
}

impl AccountError {
    pub fn is_rejected(&self) -> bool {
        matches!(self, Self::Rejected(_))
    }
}
