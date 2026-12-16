mod cli;
mod parser;
mod wire;

use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use protocol::{HarnessId, HarnessInfo, HarnessStatus, HostPath};

use self::parser::Parser;
use super::{
    GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture, HarnessOutput,
    HarnessSession, StartOptions, cli::Binary, process::Process,
};

// OpenAI's Codex CLI, through `codex app-server` (JSON-RPC over stdio).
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

    // One app-server per session. A resumed thread's ID is reported first; a new one's once
    // Codex has started it.
    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError> {
        let Some(binary) = self.binary.found() else {
            return Err(Self::not_installed());
        };
        let mut command = cli::command(&binary);
        command
            .arg("app-server")
            .current_dir(&options.cwd)
            .stdin(Stdio::piped());
        let child = command.spawn().map_err(|source| HarnessError::Spawn {
            name: Self::NAME.to_owned(),
            source,
        })?;

        let (session, io) = HarnessSession::pair();
        if let Some(thread_id) = &options.resume {
            let _ = io.output.try_send(HarnessOutput::SessionInfo {
                harness_session_id: Some(thread_id.clone()),
                model: None,
            });
        }
        let parser = Parser::new(
            options.session_id,
            options.cwd,
            options.config,
            options.resume,
        );
        tokio::spawn(Process::new("codex", child, parser, io).run());
        Ok(session)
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
