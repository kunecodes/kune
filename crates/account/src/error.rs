use thiserror::Error;

#[derive(Debug, Clone, Error)]
pub enum AccountError {
    #[error("Couldn't reach {server}: {reason}")]
    Network { server: String, reason: String },
    // The server answered no. `code` is its `error`, when it's the server that answered and not
    // something in between.
    #[error("{message}")]
    Rejected {
        code: Option<String>,
        message: String,
    },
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
    // A refresh that failed with this means the session is over. Any other refusal, such as too
    // many requests, says nothing about it.
    pub fn ends_session(&self) -> bool {
        match self {
            Self::Rejected { code, .. } => code.as_deref() == Some("invalid_grant"),
            Self::SignedOut => true,
            _ => false,
        }
    }

    // Trying again later may work, without the user doing anything.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Network { .. } | Self::Protocol(_) => true,
            Self::Rejected { .. } => !self.ends_session(),
            _ => false,
        }
    }
}
