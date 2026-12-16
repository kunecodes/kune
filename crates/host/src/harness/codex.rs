mod cli;

use std::path::{Path, PathBuf};

use protocol::{HarnessId, HarnessInfo, HarnessStatus, HostPath};

use super::{
    GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture,
    HarnessSession, StartOptions, cli::Binary,
};

// OpenAI's Codex CLI, through `codex app-server` (JSON-RPC over stdio). So far only the CLI
// itself: where it is, its version and who's signed in.
pub struct Codex {
    binary: Binary,
}

impl Codex {
    pub const NAME: &str = "Codex";

    // `path` overrides the `PATH` lookup. The version is read in the background, so it's
    // missing from `info()` until `codex --version` has answered.
    pub fn new(path: Option<&Path>) -> Self {
        Self {
            binary: Binary::new("codex", path),
        }
    }

    fn not_installed() -> HarnessError {
        HarnessError::NotInstalled(Self::NAME.to_owned())
    }

    fn unsupported(what: &'static str) -> HarnessError {
        HarnessError::Unsupported {
            name: Self::NAME.to_owned(),
            what,
        }
    }
}

impl Harness for Codex {
    fn info(&self) -> HarnessInfo {
        let binary = self.binary.found();
        HarnessInfo {
            id: HarnessId::CODEX,
            name: Self::NAME.to_owned(),
            available: binary.is_some(),
            version: self.binary.version(),
            models: Vec::new(),
            default_model: None,
            access: Vec::new(),
            status: HarnessStatus {
                path: binary.as_deref().map(HostPath::from),
                ..HarnessStatus::default()
            },
            skills: false,
        }
    }

    fn check(&self) -> HarnessFuture<HarnessCheck> {
        let binary = self.binary.clone();
        Box::pin(async move {
            let found = match binary.locate().await {
                Ok(found) => found,
                Err(error) => {
                    return HarnessCheck {
                        account: None,
                        error,
                    };
                }
            };
            let (version, account) = tokio::join!(cli::version(&found), cli::account(&found));
            binary.set_version(version);
            match account {
                Ok(account) => HarnessCheck {
                    account: Some(account),
                    error: None,
                },
                Err(error) => HarnessCheck {
                    account: None,
                    error: Some(error),
                },
            }
        })
    }

    fn set_path(&self, path: Option<PathBuf>) {
        self.binary.set_path(path);
    }

    fn start(&self, _options: StartOptions) -> Result<HarnessSession, HarnessError> {
        match self.binary.found() {
            Some(_) => Err(Self::unsupported("run threads yet")),
            None => Err(Self::not_installed()),
        }
    }

    fn generate(&self, _options: GenerateOptions) -> Generation {
        let error = match self.binary.found() {
            Some(_) => Self::unsupported("write text yet"),
            None => Self::not_installed(),
        };
        Box::pin(std::future::ready(Err(error)))
    }
}

#[cfg(test)]
mod tests {
    use protocol::{SessionId, ThreadId};

    use super::*;

    #[test]
    fn a_missing_binary_is_unavailable() {
        let harness = Codex::new(Some(Path::new("/nonexistent/codex")));
        let info = harness.info();
        assert_eq!(info.id, HarnessId::CODEX);
        assert!(!info.available);
        let options = StartOptions {
            session_id: SessionId::generate(),
            thread_id: ThreadId::generate(),
            cwd: PathBuf::from("/"),
            add_dirs: Vec::new(),
            resume: None,
            config: Default::default(),
        };
        assert!(matches!(
            harness.start(options),
            Err(HarnessError::NotInstalled(_))
        ));
    }
}
