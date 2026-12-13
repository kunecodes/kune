use std::{path::PathBuf, sync::Arc};

use identity::Identity;

use crate::harness::Harness;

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
