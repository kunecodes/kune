pub mod connection;
pub mod git;
pub mod harness;
pub mod host;
pub mod store;
pub mod thread;

use std::{io, path::PathBuf};

use identity::Identity;

pub use connection::Connection;
pub use git::GitError;
pub use harness::Harness;
pub use host::Host;
pub use store::{Store, StoreError};

/// Everything the host needs from outside. The app fills it from its settings; the host never
/// reads the `settings` crate, so it can run without GPUI.
#[derive(Debug)]
pub struct HostConfig {
    pub identity: Identity,
    pub db_file: PathBuf,
    pub worktrees_dir: PathBuf,
    /// The `claude` binary. `None` looks it up on `PATH`.
    pub claude_path: Option<PathBuf>,
}

impl HostConfig {
    /// Uses the default locations from `paths`.
    pub fn new(identity: Identity) -> Self {
        Self {
            identity,
            db_file: paths::host_db_file().to_owned(),
            worktrees_dir: paths::worktrees_dir().to_owned(),
            claude_path: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("failed to build the host runtime")]
    Runtime(#[source] io::Error),
    #[error("failed to spawn the host thread")]
    Spawn(#[source] io::Error),
}
