use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use identity::Identity;
use protocol::{HarnessId, WorktreeOptions};

use computer_use::KnownApp;

use crate::{AutoCompact, CursorLook, Harness, Shell, WorktreeConfig, WorktreeLocation};

pub struct HostConfig {
    pub identity: Identity,
    pub db_path: PathBuf,
    // Where uploaded attachments go; next to the database unless set.
    pub attachments_dir: PathBuf,
    // Where the secrets users give their agents are kept while a session runs; next to the
    // database unless set. The host empties it when it starts.
    pub secrets_dir: PathBuf,
    // Where the projects' saved secrets are; next to the database unless set.
    pub project_secrets_dir: PathBuf,
    // In `worktrees`, next to the database, unless set.
    pub worktrees: WorktreeConfig,
    pub harnesses: Vec<Arc<dyn Harness>>,
    // Not for agents to start threads with; the threads they have still run.
    pub harnesses_off: HashSet<HarnessId>,
    // A harness without an entry uses its own default.
    pub auto_compact: HashMap<HarnessId, AutoCompact>,
    // Compact big idle threads by itself, just before their prompt cache expires.
    pub compact_idle: bool,
    // Lets agents use this device's apps.
    pub computer_use: Option<ComputerUse>,
    // What terminals run; `None` is this device's usual one.
    pub shell: Option<Shell>,
    // Ask the agents in use how much of their limits is gone, every few minutes. Off, that's only
    // when their status is refreshed.
    pub watch_usage: bool,
    // How long a stopped session gets to exit before the host drops it.
    pub stop_grace: Duration,
    // How long a session may have nothing to do before the host ends it, until the next message.
    pub idle_timeout: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComputerUse {
    pub look: CursorLook,
    // Each thread, before it first uses them.
    pub ask: bool,
    // Typing and shortcuts, which need the user's focus.
    pub typing: bool,
    // As if they weren't there.
    pub blocked: Vec<KnownApp>,
}

impl From<CursorLook> for ComputerUse {
    fn from(look: CursorLook) -> Self {
        Self {
            look,
            ask: true,
            typing: true,
            blocked: Vec::new(),
        }
    }
}

impl HostConfig {
    pub const STOP_GRACE: Duration = Duration::from_secs(5);
    pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

    pub fn new(identity: Identity, db_path: impl Into<PathBuf>) -> Self {
        let db_path = db_path.into();
        let beside = |name: &str| match db_path.parent() {
            Some(dir) => dir.join(name),
            None => PathBuf::from(name),
        };
        let attachments_dir = beside("attachments");
        let secrets_dir = beside("secrets");
        let project_secrets_dir = beside("project-secrets");
        let worktrees = WorktreeConfig {
            location: WorktreeLocation::Folder(beside("worktrees")),
            options: WorktreeOptions {
                prefix: "kune/".into(),
                ..WorktreeOptions::default()
            },
        };
        Self {
            identity,
            db_path,
            attachments_dir,
            secrets_dir,
            project_secrets_dir,
            worktrees,
            harnesses: Vec::new(),
            harnesses_off: HashSet::new(),
            auto_compact: HashMap::new(),
            compact_idle: false,
            computer_use: None,
            shell: None,
            watch_usage: false,
            stop_grace: Self::STOP_GRACE,
            idle_timeout: Self::IDLE_TIMEOUT,
        }
    }

    pub fn harness(mut self, harness: impl Harness) -> Self {
        self.harnesses.push(Arc::new(harness));
        self
    }

    pub fn stop_grace(mut self, grace: Duration) -> Self {
        self.stop_grace = grace;
        self
    }

    pub fn idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout;
        self
    }

    pub fn attachments_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.attachments_dir = dir.into();
        self
    }

    pub fn worktrees(mut self, worktrees: WorktreeConfig) -> Self {
        self.worktrees = worktrees;
        self
    }

    pub fn harnesses_off(mut self, harnesses_off: HashSet<HarnessId>) -> Self {
        self.harnesses_off = harnesses_off;
        self
    }

    pub fn auto_compact(mut self, auto_compact: HashMap<HarnessId, AutoCompact>) -> Self {
        self.auto_compact = auto_compact;
        self
    }

    pub fn compact_idle(mut self, compact_idle: bool) -> Self {
        self.compact_idle = compact_idle;
        self
    }

    pub fn computer_use(mut self, computer_use: Option<ComputerUse>) -> Self {
        self.computer_use = computer_use;
        self
    }

    pub fn shell(mut self, shell: Option<Shell>) -> Self {
        self.shell = shell;
        self
    }

    pub fn watch_usage(mut self, watch_usage: bool) -> Self {
        self.watch_usage = watch_usage;
        self
    }

    pub fn secrets_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.secrets_dir = dir.into();
        self
    }
}
