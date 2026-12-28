mod approvals;
mod cli;
mod gate;
mod generate;
mod models;
mod parser;
mod questions;
mod recent;
mod skills;
mod tools;
mod usage;
mod wire;

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, RwLock},
};

use protocol::{
    Access, EndReason, HarnessId, HarnessInfo, HarnessStatus, HostPath, Skill, UsageLimit,
};

use self::{models::Catalog, parser::Parser};
use super::{
    GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture, HarnessOutput,
    HarnessSession, RecentUse, SignIn, StartOptions, cli::Binary, process::Process,
};

// Kune answers what Grok asks (see `gate`). Grok's own auto mode isn't offered: under the gate it
// would ask about everything, and without it the user's Claude Code settings may allow it all.
const ACCESS: [Access; 3] = [Access::Supervised, Access::AcceptEdits, Access::FullAccess];

// xAI's Grok CLI, 2.0 or later, through `grok agent stdio` (ACP: JSON-RPC over stdio).
pub struct Grok {
    binary: Binary,
    // What Kune keeps for it: the permission gate, and a folder to write titles in.
    dir: PathBuf,
    // From the CLI (it depends on the account), at `load` and each `check`.
    catalog: Arc<RwLock<Catalog>>,
    // Only `usage` says it.
    plan: Arc<RwLock<Option<String>>>,
    check_updates: bool,
}

impl Grok {
    pub const NAME: &str = "Grok";

    // `path` overrides the `PATH` lookup.
    pub fn new(path: Option<&Path>, dir: PathBuf) -> Self {
        Self {
            binary: Binary::new("grok", path),
            dir,
            catalog: Arc::default(),
            plan: Arc::default(),
            check_updates: true,
        }
    }

    // `latest_version` answers `None` instead of asking xAI.
    pub fn without_update_check(mut self) -> Self {
        self.check_updates = false;
        self
    }

    fn catalog(&self) -> Catalog {
        read(&self.catalog)
    }

    // Keeps the last models when Grok couldn't list them. `true` if they changed.
    async fn refresh_models(binary: &Path, catalog: &RwLock<Catalog>) -> bool {
        match cli::models(binary).await {
            Ok(listed) => {
                let mut catalog = catalog.write().unwrap_or_else(|e| e.into_inner());
                let changed = *catalog != listed;
                *catalog = listed;
                changed
            }
            Err(error) => {
                tracing::debug!(%error, "couldn't list grok's models");
                false
            }
        }
    }

    fn not_installed() -> HarnessError {
        HarnessError::NotInstalled(Self::NAME.to_owned())
    }
}

impl Harness for Grok {
    fn leaves_waiting(&self, tool: &str) -> bool {
        matches!(tool, "scheduler_create" | "monitor" | "workflow")
    }

    fn info(&self) -> HarnessInfo {
        let binary = self.binary.found();
        let catalog = self.catalog();
        HarnessInfo {
            id: HarnessId::GROK,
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

    fn skills(&self, root: PathBuf) -> HarnessFuture<Result<Vec<Skill>, HarnessError>> {
        let binary = self.binary.found();
        Box::pin(async move { skills::find(&binary.ok_or_else(Self::not_installed)?, &root).await })
    }

    fn load(&self) -> HarnessFuture<bool> {
        let binary = self.binary.clone();
        let catalog = self.catalog.clone();
        Box::pin(async move {
            let found_now = binary.load().await;
            match binary.found() {
                Some(binary) => Self::refresh_models(&binary, &catalog).await || found_now,
                None => false,
            }
        })
    }

    fn check(&self) -> HarnessFuture<HarnessCheck> {
        let binary = self.binary.clone();
        let catalog = self.catalog.clone();
        let plan = self.plan.clone();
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
            let (version, account, _) = tokio::join!(
                cli::version(&found),
                cli::account(&found),
                Self::refresh_models(&found, &catalog),
            );
            binary.set_version(version);
            match account {
                Ok(mut account) => {
                    account.plan = read(&plan).filter(|_| account.signed_in);
                    HarnessCheck {
                        account: Some(account),
                        error: None,
                    }
                }
                Err(error) => HarnessCheck {
                    account: None,
                    error: Some(error.to_string()),
                },
            }
        })
    }

    fn latest_version(&self) -> HarnessFuture<Result<Option<String>, HarnessError>> {
        match self.binary.found().filter(|_| self.check_updates) {
            Some(binary) => Box::pin(cli::latest_version(binary)),
            None => Box::pin(std::future::ready(Ok(None))),
        }
    }

    fn usage(&self) -> HarnessFuture<Result<Vec<UsageLimit>, HarnessError>> {
        let binary = self.binary.found();
        let plan = self.plan.clone();
        Box::pin(async move {
            let usage = usage::read(&binary.ok_or_else(Self::not_installed)?).await?;
            *plan.write().unwrap_or_else(|e| e.into_inner()) = usage.plan;
            Ok(usage.limits)
        })
    }

    fn recent_folders(&self, limit: usize) -> HarnessFuture<Vec<RecentUse>> {
        // Only Kune works in there.
        let titles = generate::folder(&self.dir);
        Box::pin(async move {
            let find = move || recent::home().map(|home| recent::find(&home, limit));
            let found = tokio::task::spawn_blocking(find).await;
            let mut found = found.ok().flatten().unwrap_or_default();
            found.retain(|used| used.folder != titles);
            found
        })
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

    // One agent per session. A resumed session's ID is reported first; a new one's once Grok has
    // started it. Kune hands a conversation over rather than have Grok copy it
    // (`x.ai/session/fork`, not tried yet).
    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError> {
        let Some(binary) = self.binary.found() else {
            return Err(Self::not_installed());
        };
        let (session, io) = HarnessSession::pair();
        if options.fork {
            let _ = io.output.try_send(HarnessOutput::Lost);
            return Ok(session);
        }
        let gate = self.dir.join("gate");
        gate::write(&gate)?;
        let mut command = cli::command_in(&binary, &options.cwd);
        command
            .args(["--permission-mode", "default", "agent", "--no-leader"])
            .arg("--plugin-dir")
            .arg(&gate)
            .arg("stdio")
            .stdin(Stdio::piped());
        if let Some(grok_id) = &options.resume {
            let _ = io.output.try_send(HarnessOutput::SessionInfo {
                harness_session_id: Some(grok_id.clone()),
                model: None,
            });
        }
        let parser = Parser::new(
            options.session_id,
            options.cwd,
            options.config,
            options.resume,
        )
        .with_add_dirs(options.add_dirs)
        .with_mcp(options.mcp);
        let thread_id = options.thread_id;
        tokio::spawn(async move {
            match command.spawn() {
                Ok(child) => {
                    Process::new("grok", thread_id, child, parser, io)
                        .run()
                        .await;
                }
                Err(error) => {
                    let reason = EndReason::Crashed {
                        code: None,
                        message: Some(format!("Couldn't run Grok: {error}")),
                    };
                    let _ = io.output.send(HarnessOutput::Exited(reason)).await;
                }
            }
        });
        Ok(session)
    }

    fn generate(&self, options: GenerateOptions) -> Generation {
        let binary = self.binary.found();
        let dir = generate::folder(&self.dir);
        Box::pin(async move {
            generate::run(binary.ok_or_else(Self::not_installed)?, dir, options).await
        })
    }
}

fn read<T: Clone>(lock: &RwLock<T>) -> T {
    lock.read().unwrap_or_else(|e| e.into_inner()).clone()
}
