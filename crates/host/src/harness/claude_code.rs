mod cli;
mod generate;
mod models;
mod parser;
mod process;
mod skills;
mod wire;

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, RwLock},
};

use protocol::{HarnessId, HarnessInfo, HarnessStatus, HostPath, Skill};
use tokio::process::Command;

use self::{parser::Parser, process::Process};
use super::{
    GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture, HarnessOutput,
    HarnessSession, SignIn, StartOptions,
};

// `--permission-prompt-tool stdio` is undocumented but needed: without it `--permission-prompts
// host` denies every prompt instead of sending `can_use_tool` requests. Allowing
// `bypassPermissions` only lets the session switch to it; the mode comes from the config.
const ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--permission-prompts",
    "host",
    "--permission-prompt-tool",
    "stdio",
    "--allow-dangerously-skip-permissions",
];

pub struct ClaudeCode {
    path: Arc<RwLock<Option<PathBuf>>>,
    binary: Arc<RwLock<Option<PathBuf>>>,
    version: Arc<RwLock<Option<String>>>,
    releases_url: Option<String>,
}

impl ClaudeCode {
    pub const NAME: &str = "Claude Code";

    // `path` overrides the `PATH` lookup. The version is read in the background, so it's
    // missing from `info()` until `claude --version` has answered.
    pub fn new(path: Option<&Path>) -> Self {
        let binary = cli::find(path);
        let version = Arc::new(RwLock::new(None));
        if let Some(binary) = binary.clone() {
            let version = version.clone();
            let spawned = std::thread::Builder::new()
                .name("kune-claude-version".into())
                .spawn(move || {
                    let found = read_version(&binary);
                    let mut version = write(&version);
                    if version.is_none() {
                        *version = found;
                    }
                });
            if let Err(error) = spawned {
                tracing::warn!(%error, "couldn't read the claude version");
            }
        }
        Self {
            path: Arc::new(RwLock::new(path.map(Path::to_owned))),
            binary: Arc::new(RwLock::new(binary)),
            version,
            releases_url: Some(cli::RELEASES_URL.to_owned()),
        }
    }

    // `latest_version` answers `None` instead of asking Anthropic's servers.
    pub fn without_update_check(mut self) -> Self {
        self.releases_url = None;
        self
    }

    fn binary(&self) -> Option<PathBuf> {
        read(&self.binary).clone()
    }

    fn not_installed() -> HarnessError {
        HarnessError::NotInstalled(Self::NAME.to_owned())
    }
}

impl Harness for ClaudeCode {
    fn info(&self) -> HarnessInfo {
        let binary = self.binary();
        HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: Self::NAME.to_owned(),
            available: binary.is_some(),
            version: read(&self.version).clone(),
            models: models::catalog(),
            default_model: Some(models::DEFAULT_MODEL.to_owned()),
            access: models::ACCESS.to_vec(),
            status: HarnessStatus {
                path: binary.as_deref().map(HostPath::from),
                ..HarnessStatus::default()
            },
            skills: true,
        }
    }

    fn skills(&self, root: &Path) -> Vec<Skill> {
        skills::find(cli::config_dir().as_deref(), root)
    }

    fn check(&self) -> HarnessFuture<HarnessCheck> {
        let (path, binary, version) =
            (self.path.clone(), self.binary.clone(), self.version.clone());
        Box::pin(async move {
            // Again if `set_path` changed it meanwhile.
            let (requested, found) = loop {
                let requested = read(&path).clone();
                let lookup = requested.clone();
                let found = tokio::task::spawn_blocking(move || cli::find(lookup.as_deref()))
                    .await
                    .ok()
                    .flatten();
                if *read(&path) == requested {
                    break (requested, found);
                }
            };
            *write(&binary) = found.clone();
            let Some(found) = found else {
                *write(&version) = None;
                let error = requested.map(|path| format!("{} wasn't found.", path.display()));
                return HarnessCheck {
                    account: None,
                    error,
                };
            };
            let (found_version, account) = tokio::join!(cli::version(&found), cli::account(&found));
            *write(&version) = found_version;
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
        let binary = self.binary();
        Box::pin(async move { cli::sign_in(binary.ok_or_else(Self::not_installed)?).await })
    }

    fn sign_out(&self) -> HarnessFuture<Result<(), HarnessError>> {
        let binary = self.binary();
        Box::pin(async move { cli::sign_out(binary.ok_or_else(Self::not_installed)?).await })
    }

    fn update(&self) -> HarnessFuture<Result<(), HarnessError>> {
        let binary = self.binary();
        Box::pin(async move { cli::update(binary.ok_or_else(Self::not_installed)?).await })
    }

    fn set_path(&self, path: Option<PathBuf>) {
        let found = cli::find(path.as_deref());
        *write(&self.path) = path;
        *write(&self.binary) = found;
        *write(&self.version) = None;
    }

    // A new session gets the Kune session ID as its `--session-id`; a resumed one keeps its
    // ID. Either way the ID is reported first, so it's saved before any output.
    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError> {
        let Some(binary) = self.binary() else {
            return Err(Self::not_installed());
        };
        let (flag, harness_session_id) = match options.resume {
            Some(id) => ("--resume", id),
            None => ("--session-id", options.session_id.to_string()),
        };
        let mut command = Command::new(binary);
        command
            .args(ARGS)
            .arg(flag)
            .arg(&harness_session_id)
            .current_dir(&options.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command.args(models::config_args(&options.config));
        for dir in options.add_dirs.iter().filter(|dir| dir.is_dir()) {
            command.arg("--add-dir").arg(dir);
        }
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        let child = command.spawn().map_err(|source| HarnessError::Spawn {
            name: Self::NAME.to_owned(),
            source,
        })?;

        let (session, io) = HarnessSession::pair();
        let _ = io.output.try_send(HarnessOutput::SessionInfo {
            harness_session_id: Some(harness_session_id.clone()),
            model: None,
        });
        let parser = Parser::new(options.session_id, Some(harness_session_id));
        tokio::spawn(Process::new(child, parser, io).run());
        Ok(session)
    }

    fn generate(&self, options: GenerateOptions) -> Generation {
        let binary = self.binary();
        Box::pin(async move {
            let binary = binary.ok_or_else(Self::not_installed)?;
            generate::run(&binary, options).await
        })
    }
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

// Without this, a GUI app spawning a console program flashes a window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn read_version(binary: &Path) -> Option<String> {
    let mut command = std::process::Command::new(binary);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    let output = command.output().ok()?;
    cli::parse_version(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(test)]
mod tests {
    use protocol::{SessionId, ThreadId};

    use super::*;

    #[test]
    fn a_missing_binary_is_unavailable() {
        let harness = ClaudeCode::new(Some(Path::new("/nonexistent/claude")));
        let info = harness.info();
        assert_eq!(info.id, HarnessId::CLAUDE_CODE);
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
