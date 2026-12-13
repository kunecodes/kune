use std::path::PathBuf;

use identity::Identity;

pub struct HostConfig {
    pub identity: Identity,
    pub db_path: PathBuf,
}

impl HostConfig {
    pub fn new(identity: Identity, db_path: impl Into<PathBuf>) -> Self {
        Self {
            identity,
            db_path: db_path.into(),
        }
    }
}
