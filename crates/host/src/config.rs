use std::{path::PathBuf, sync::Arc, time::Duration};

use identity::Identity;

use crate::Harness;

pub struct HostConfig {
    pub identity: Identity,
    pub db_path: PathBuf,
    // Where uploaded attachments go; next to the database unless set.
    pub attachments_dir: PathBuf,
    pub harnesses: Vec<Arc<dyn Harness>>,
    // How long a stopped session gets to exit before the host drops it.
    pub stop_grace: Duration,
}

impl HostConfig {
    pub const STOP_GRACE: Duration = Duration::from_secs(5);

    pub fn new(identity: Identity, db_path: impl Into<PathBuf>) -> Self {
        let db_path = db_path.into();
        let attachments_dir = db_path
            .parent()
            .map(|dir| dir.join("attachments"))
            .unwrap_or_else(|| PathBuf::from("attachments"));
        Self {
            identity,
            db_path,
            attachments_dir,
            harnesses: Vec::new(),
            stop_grace: Self::STOP_GRACE,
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

    pub fn attachments_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.attachments_dir = dir.into();
        self
    }
}
