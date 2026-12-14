mod generate;
mod models;
mod parser;
mod process;
mod wire;

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, OnceLock},
};

use protocol::{HarnessId, HarnessInfo};
use tokio::process::Command;

use self::{parser::Parser, process::Process};
use super::{
    GenerateOptions, Generation, Harness, HarnessError, HarnessOutput, HarnessSession, StartOptions,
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
    binary: Option<PathBuf>,
    version: Arc<OnceLock<String>>,
}

impl ClaudeCode {
    pub const NAME: &str = "Claude Code";

    // `path` overrides the `PATH` lookup. The version is read in the background, so it's
    // missing from `info()` until `claude --version` has answered.
    pub fn new(path: Option<&Path>) -> Self {
        let binary = which::which(path.unwrap_or(Path::new("claude"))).ok();
        let version = Arc::new(OnceLock::new());
        if let Some(binary) = binary.clone() {
            let version = version.clone();
            let spawned = std::thread::Builder::new()
                .name("kune-claude-version".into())
                .spawn(move || {
                    if let Some(found) = read_version(&binary) {
                        let _ = version.set(found);
                    }
                });
            if let Err(error) = spawned {
                tracing::warn!(%error, "couldn't read the claude version");
            }
        }
        Self { binary, version }
    }
}

impl Harness for ClaudeCode {
    fn info(&self) -> HarnessInfo {
        HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: Self::NAME.to_owned(),
            available: self.binary.is_some(),
            version: self.version.get().cloned(),
            models: models::catalog(),
            default_model: Some(models::DEFAULT_MODEL.to_owned()),
            access: models::ACCESS.to_vec(),
        }
    }

    // A new session gets the Kune session ID as its `--session-id`; a resumed one keeps its
    // ID. Either way the ID is reported first, so it's saved before any output.
    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError> {
        let Some(binary) = &self.binary else {
            return Err(HarnessError::NotInstalled(Self::NAME.to_owned()));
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
        let binary = self.binary.clone();
        Box::pin(async move {
            let binary = binary.ok_or_else(|| HarnessError::NotInstalled(Self::NAME.to_owned()))?;
            generate::run(&binary, options).await
        })
    }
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
    let stdout = String::from_utf8(output.stdout).ok()?;
    stdout.split_whitespace().next().map(str::to_owned)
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
