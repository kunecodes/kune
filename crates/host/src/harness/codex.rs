mod approvals;
mod cli;
mod commands;
mod generate;
mod models;
mod parser;
mod questions;
mod skills;
mod tools;
mod wire;

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, RwLock},
};

use protocol::{Access, HarnessId, HarnessInfo, HarnessStatus, HostPath, Skill};

use self::{cli::Probe, models::Catalog, parser::Parser};
use super::{
    GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture, HarnessOutput,
    HarnessSession, SignIn, StartOptions, cli::Binary, process::Process,
};

const ACCESS: [Access; 4] = [
    Access::Supervised,
    Access::AcceptEdits,
    Access::Auto,
    Access::FullAccess,
];

// OpenAI's Codex CLI, through `codex app-server` (JSON-RPC over stdio).
pub struct Codex {
    binary: Binary,
    // From `model/list` (it depends on the account), at `load` and each `check`.
    catalog: Arc<RwLock<Catalog>>,
    releases_url: Option<String>,
}

impl Codex {
    pub const NAME: &str = "Codex";

    // `path` overrides the `PATH` lookup. The version is read in the background, so it's
    // missing from `info()` until `codex --version` has answered; the models until `load`.
    pub fn new(path: Option<&Path>) -> Self {
        Self {
            binary: Binary::new("codex", path),
            catalog: Arc::default(),
            releases_url: Some(cli::RELEASES_URL.to_owned()),
        }
    }

    // `latest_version` answers `None` instead of asking npm.
    pub fn without_update_check(mut self) -> Self {
        self.releases_url = None;
        self
    }

    fn catalog(&self) -> Catalog {
        (self.catalog.read())
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    // Keeps the last models when Codex couldn't list them. `true` if they changed.
    async fn refresh_models(probe: &mut Probe, catalog: &RwLock<Catalog>) -> bool {
        let listed = match cli::models(probe).await {
            Ok(listed) => listed,
            Err(error) => {
                tracing::debug!(%error, "couldn't list codex's models");
                return false;
            }
        };
        let mut catalog = catalog.write().unwrap_or_else(|e| e.into_inner());
        let changed = *catalog != listed;
        *catalog = listed;
        changed
    }

    fn not_installed() -> HarnessError {
        HarnessError::NotInstalled(Self::NAME.to_owned())
    }
}

impl Harness for Codex {
    fn info(&self) -> HarnessInfo {
        let binary = self.binary.found();
        let catalog = self.catalog();
        HarnessInfo {
            id: HarnessId::CODEX,
            name: Self::NAME.to_owned(),
            available: binary.is_some(),
            version: self.binary.version(),
            models: catalog.models,
            default_model: catalog.default,
            access: ACCESS.to_vec(),
            status: HarnessStatus {
                path: binary.as_deref().map(HostPath::from),
                ..HarnessStatus::default()
            },
            skills: true,
        }
    }

    // As Codex finds them for the folder (its own, the user's, plugins', the repo's), from an
    // app-server of their own.
    fn skills(&self, root: PathBuf) -> HarnessFuture<Result<Vec<Skill>, HarnessError>> {
        let binary = self.binary.found();
        Box::pin(async move {
            let binary = binary.ok_or_else(Self::not_installed)?;
            let mut probe = Probe::start(&binary).await.map_err(HarnessError::Failed)?;
            (cli::skills(&mut probe, &root).await).map_err(HarnessError::Failed)
        })
    }

    fn load(&self) -> HarnessFuture<bool> {
        let binary = self.binary.found();
        let catalog = self.catalog.clone();
        Box::pin(async move {
            let Some(binary) = binary else {
                return false;
            };
            match Probe::start(&binary).await {
                Ok(mut probe) => Self::refresh_models(&mut probe, &catalog).await,
                Err(error) => {
                    tracing::debug!(%error, "couldn't start codex to list its models");
                    false
                }
            }
        })
    }

    // The account and the models from one app-server.
    fn check(&self) -> HarnessFuture<HarnessCheck> {
        let binary = self.binary.clone();
        let catalog = self.catalog.clone();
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
            let probe = async {
                let mut probe = Probe::start(&found).await?;
                let account = cli::account(&mut probe).await;
                Self::refresh_models(&mut probe, &catalog).await;
                account
            };
            let (version, account) = tokio::join!(cli::version(&found), probe);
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

    fn latest_version(&self) -> HarnessFuture<Result<Option<String>, HarnessError>> {
        match self.releases_url.clone() {
            Some(url) => Box::pin(cli::latest_version(url)),
            None => Box::pin(std::future::ready(Ok(None))),
        }
    }

    fn sign_in(&self) -> HarnessFuture<Result<SignIn, HarnessError>> {
        let binary = self.binary.found();
        Box::pin(async move { cli::sign_in(binary.ok_or_else(Self::not_installed)?).await })
    }

    fn sign_out(&self) -> HarnessFuture<Result<(), HarnessError>> {
        let binary = self.binary.found();
        Box::pin(async move { cli::sign_out(binary.ok_or_else(Self::not_installed)?).await })
    }

    fn update(&self) -> HarnessFuture<Result<(), HarnessError>> {
        let binary = self.binary.found();
        Box::pin(async move { cli::update(binary.ok_or_else(Self::not_installed)?).await })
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
        let add_dirs = (options.add_dirs.into_iter())
            .filter(|dir| dir.is_dir())
            .collect();
        let parser = Parser::new(
            options.session_id,
            options.cwd,
            options.config,
            options.resume,
        )
        .with_add_dirs(add_dirs);
        tokio::spawn(Process::new("codex", child, parser, io).run());
        Ok(session)
    }

    fn generate(&self, options: GenerateOptions) -> Generation {
        let binary = self.binary.found();
        Box::pin(async move {
            let binary = binary.ok_or_else(Self::not_installed)?;
            generate::run(&binary, options).await
        })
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
