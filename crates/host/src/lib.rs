mod connection;
pub mod git;
pub mod harness;
mod host;
mod store;
mod thread;

use std::{io, path::PathBuf, sync::Arc};

use identity::Identity;
use protocol::Seq;

pub use connection::Connection;
pub use git::GitError;
pub use harness::{
    ClaudeCode, FakeHarness, FakeStep, Harness, HarnessError, HarnessInput, HarnessOutput,
    HarnessSession, StartOptions,
};
pub use host::Host;
pub use store::{Store, StoreError, StoreHandle};

/// Everything the host needs from outside. The app fills it from its settings; the host never
/// reads the `settings` crate, so it can run without GPUI.
pub struct HostConfig {
    pub identity: Identity,
    pub db_file: PathBuf,
    pub worktrees_dir: PathBuf,
    /// The `claude` binary. `None` looks it up on `PATH`.
    pub claude_path: Option<PathBuf>,
    /// Added to the built-in harnesses; one with a built-in's ID replaces it. Tests put a
    /// `FakeHarness` here.
    pub harnesses: Vec<Arc<dyn Harness>>,
}

impl HostConfig {
    /// Uses the default locations from `paths`.
    pub fn new(identity: Identity) -> Self {
        Self {
            identity,
            db_file: paths::host_db_file().to_owned(),
            worktrees_dir: paths::worktrees_dir().to_owned(),
            claude_path: None,
            harnesses: Vec::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("failed to build the host runtime")]
    Runtime(#[source] io::Error),
    #[error("failed to spawn a host thread")]
    Spawn(#[source] io::Error),
}

/// How a new subscriber catches up before live events.
pub(crate) enum Start<S, E> {
    Snapshot(S),
    Replay(Vec<(Seq, E)>),
}
