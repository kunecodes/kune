use std::{path::PathBuf, sync::Arc};

use identity::Identity;

use crate::Harness;

pub struct HostConfig {
    pub identity: Identity,
    pub db_path: PathBuf,
    pub harnesses: Vec<Arc<dyn Harness>>,
}

impl HostConfig {
    pub fn new(identity: Identity, db_path: impl Into<PathBuf>) -> Self {
        Self {
            identity,
            db_path: db_path.into(),
            harnesses: Vec::new(),
        }
    }

    pub fn harness(mut self, harness: impl Harness) -> Self {
        self.harnesses.push(Arc::new(harness));
        self
    }
}
