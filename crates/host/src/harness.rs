pub mod claude_code;

use std::path::Path;

use protocol::{HarnessId, HarnessInfo};

pub use claude_code::ClaudeCode;

use crate::HostConfig;

/// An agent CLI the host can run threads with.
pub trait Harness: Send + Sync + 'static {
    fn id(&self) -> HarnessId;

    fn name(&self) -> &'static str;

    /// The resolved executable, or `None` if it isn't installed.
    fn binary(&self) -> Option<&Path>;

    fn info(&self) -> HarnessInfo {
        HarnessInfo {
            id: self.id(),
            name: self.name().to_owned(),
            available: self.binary().is_some(),
            version: None,
        }
    }
}

pub fn all(config: &HostConfig) -> Vec<Box<dyn Harness>> {
    vec![Box::new(ClaudeCode::new(config.claude_path.as_deref()))]
}
