mod approvals;
mod cli;
mod commands;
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
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard, RwLock},
    time::{Duration, Instant},
};

use protocol::{
    Access, EndReason, HarnessId, HarnessInfo, HarnessStatus, HostPath, Skill, UsageLimit,
};
use tokio::sync::oneshot;

use self::{cli::Probe, models::Catalog, parser::Parser};
use super::{
    AutoCompact, GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture,
    HarnessOutput, HarnessSession, RecentUse, SignIn, StartOptions, cli::Binary, process::Process,
};

const ACCESS: [Access; 4] = [
    Access::Supervised,
    Access::AcceptEdits,
    Access::Auto,
    Access::FullAccess,
];
// How long a session's app-server may hold up the next one's start.
const START_TIMEOUT: Duration = Duration::from_secs(20);
const SKILLS_TTL: Duration = Duration::from_secs(30);

type SkillsCache = Arc<Mutex<HashMap<PathBuf, (Instant, Vec<Skill>)>>>;

// OpenAI's Codex CLI, through `codex app-server` (JSON-RPC over stdio).
pub struct Codex {
    binary: Binary,
    // From `model/list` (it depends on the account), at `load` and each `check`.
    catalog: Arc<RwLock<Catalog>>,
    releases_url: Option<String>,
    // Each folder's skills, as last listed.
    skills: SkillsCache,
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
            skills: SkillsCache::default(),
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
    // app-server of their own; kept for `SKILLS_TTL`, as the menu asks on every `$`.
    fn skills(&self, root: PathBuf) -> HarnessFuture<Result<Vec<Skill>, HarnessError>> {
        let binary = self.binary.found();
        let cache = self.skills.clone();
        Box::pin(async move {
            let cached = (lock(&cache).get(&root))
                .filter(|(at, _)| at.elapsed() < SKILLS_TTL)
                .map(|(_, skills)| skills.clone());
            if let Some(skills) = cached {
                return Ok(skills);
            }
            let binary = binary.ok_or_else(Self::not_installed)?;
            let mut probe = Probe::start(&binary).await.map_err(HarnessError::Failed)?;
            let skills = (cli::skills(&mut probe, &root).await).map_err(HarnessError::Failed)?;
            lock(&cache).insert(root, (Instant::now(), skills.clone()));
            Ok(skills)
        })
    }

    fn load(&self) -> HarnessFuture<bool> {
        let binary = self.binary.clone();
        let catalog = self.catalog.clone();
        Box::pin(async move {
            let found_now = binary.load().await;
            let Some(binary) = binary.found() else {
                return false;
            };
            match Probe::start(&binary).await {
                Ok(mut probe) => Self::refresh_models(&mut probe, &catalog).await || found_now,
                Err(error) => {
                    tracing::debug!(%error, "couldn't start codex to list its models");
                    found_now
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

    fn usage(&self) -> HarnessFuture<Result<Vec<UsageLimit>, HarnessError>> {
        let binary = self.binary.found();
        Box::pin(async move {
            let binary = binary.ok_or_else(Self::not_installed)?;
            let mut probe = Probe::start(&binary).await.map_err(HarnessError::Failed)?;
            usage::read(&mut probe).await.map_err(HarnessError::Failed)
        })
    }

    fn recent_folders(&self, limit: usize) -> HarnessFuture<Vec<RecentUse>> {
        Box::pin(async move {
            let find = move || recent::home().map(|home| recent::find(&home, limit));
            let found = tokio::task::spawn_blocking(find).await;
            found.ok().flatten().unwrap_or_default()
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
        lock(&self.skills).clear();
    }

    // One app-server per session, spawned once no other is starting (`cli::starting`); one that
    // can't be is a crashed session. A resumed thread's ID is reported first; a new one's once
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
        if let AutoCompact::At(tokens) = options.auto_compact {
            command.args(["-c", &format!("model_auto_compact_token_limit={tokens}")]);
        }

        let (session, io) = HarnessSession::pair();
        if let Some(thread_id) = options.resume.as_ref().filter(|_| !options.fork) {
            let _ = io.output.try_send(HarnessOutput::SessionInfo {
                harness_session_id: Some(thread_id.clone()),
                model: None,
            });
        }
        let add_dirs = (options.add_dirs.into_iter())
            .filter(|dir| dir.is_dir())
            .collect();
        let thread_id = options.thread_id;
        let parser = Parser::new(
            options.session_id,
            options.cwd,
            options.config,
            options.resume,
        )
        .with_add_dirs(add_dirs)
        .with_fork(options.fork)
        .with_mcp(options.mcp)
        .with_suggest(options.suggest);
        let (started, initialized) = oneshot::channel();
        let parser = parser.on_started(started);
        tokio::spawn(async move {
            let starting = cli::starting().await;
            let child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    let reason = EndReason::Crashed {
                        code: None,
                        message: Some(format!("Couldn't run Codex: {error}")),
                    };
                    let _ = io.output.send(HarnessOutput::Exited(reason)).await;
                    return;
                }
            };
            tokio::spawn(async move {
                let _ = tokio::time::timeout(START_TIMEOUT, initialized).await;
                drop(starting);
            });
            Process::new("codex", thread_id, child, parser, io)
                .run()
                .await;
        });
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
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
            fork: false,
            config: Default::default(),
            mcp: None,
            suggest: false,
            auto_compact: Default::default(),
        };
        assert!(matches!(
            harness.start(options),
            Err(HarnessError::NotInstalled(_))
        ));
    }
}
