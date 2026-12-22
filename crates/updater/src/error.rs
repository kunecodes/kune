use std::{io, path::PathBuf};

use thiserror::Error;

#[derive(Clone, PartialEq, Eq, Debug, Error)]
pub enum UpdateError {
    #[error("Couldn't reach GitHub: {0}")]
    Network(String),
    #[error("GitHub's answer made no sense: {0}")]
    Protocol(String),
    // Not signed by us, or not what was signed.
    #[error("The download doesn't match its signature")]
    Signature,
    #[error("Kune can't change {}, where it's installed", .0.display())]
    ReadOnly(PathBuf),
    #[error("Move Kune to Applications first, then update it")]
    Translocated,
    #[error("This copy of Kune can't update itself")]
    Unsupported,
    #[error("Couldn't put the new version in place: {0}")]
    Install(String),
    #[error("Cancelled")]
    Cancelled,
}

impl UpdateError {
    pub(crate) fn install(error: io::Error) -> Self {
        Self::Install(error.to_string())
    }
}
