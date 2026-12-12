use std::path::{Path, PathBuf};

use protocol::HarnessId;

use super::Harness;

pub struct ClaudeCode {
    binary: Option<PathBuf>,
}

impl ClaudeCode {
    /// `path` overrides the `PATH` lookup for `claude`.
    pub fn new(path: Option<&Path>) -> Self {
        let binary = which::which(path.unwrap_or(Path::new("claude"))).ok();
        Self { binary }
    }
}

impl Harness for ClaudeCode {
    fn id(&self) -> HarnessId {
        HarnessId::CLAUDE_CODE
    }

    fn name(&self) -> &'static str {
        "Claude Code"
    }

    fn binary(&self) -> Option<&Path> {
        self.binary.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_override_is_unavailable() {
        let harness = ClaudeCode::new(Some(Path::new("/nonexistent/claude")));
        assert!(!harness.info().available);
    }
}
