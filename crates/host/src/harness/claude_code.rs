use std::path::{Path, PathBuf};

use protocol::{HarnessId, HarnessInfo};

use super::{Harness, HarnessError, HarnessSession, StartOptions};

const NAME: &str = "Claude Code";

pub struct ClaudeCode {
    binary: Option<PathBuf>,
}

impl ClaudeCode {
    /// `path` overrides the `PATH` lookup for `claude`.
    pub fn new(path: Option<&Path>) -> Self {
        let binary = which::which(path.unwrap_or(Path::new("claude"))).ok();
        Self { binary }
    }

    /// The resolved executable, or `None` if it isn't installed.
    pub fn binary(&self) -> Option<&Path> {
        self.binary.as_deref()
    }
}

impl Harness for ClaudeCode {
    fn info(&self) -> HarnessInfo {
        HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: NAME.to_owned(),
            available: self.binary.is_some(),
            version: None,
        }
    }

    fn start(&self, _opts: StartOptions) -> Result<HarnessSession, HarnessError> {
        if self.binary.is_none() {
            return Err(HarnessError::NotInstalled(NAME.to_owned()));
        }
        Err(HarnessError::Unsupported(format!(
            "the {NAME} adapter is not implemented yet"
        )))
    }
}

#[cfg(test)]
mod tests {
    use protocol::{SessionId, ThreadId};

    use super::*;

    #[test]
    fn missing_override_is_unavailable() {
        let harness = ClaudeCode::new(Some(Path::new("/nonexistent/claude")));
        assert!(!harness.info().available);
        let opts = StartOptions {
            session_id: SessionId::generate(),
            thread_id: ThreadId::generate(),
            cwd: PathBuf::from("/"),
            resume: None,
            model: None,
        };
        assert!(matches!(
            harness.start(opts),
            Err(HarnessError::NotInstalled(_))
        ));
    }
}
