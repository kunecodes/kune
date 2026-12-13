//! The Claude Code adapter: one long-running `claude -p` per session, speaking `stream-json`
//! on stdin and stdout.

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
use super::{Harness, HarnessError, HarnessOutput, HarnessSession, StartOptions};

const NAME: &str = "Claude Code";
/// `--permission-prompt-tool stdio` is undocumented but needed: without it `--permission-prompts
/// host` denies every prompt instead of sending `can_use_tool` requests. The mode is forced to
/// `manual` so a user's default (e.g. `bypassPermissions`) can't skip Kune's approvals.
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
    "--permission-mode",
    "manual",
];

pub struct ClaudeCode {
    binary: Option<PathBuf>,
    version: Arc<OnceLock<String>>,
}

impl ClaudeCode {
    /// `path` overrides the `PATH` lookup for `claude`. The version is read from
    /// `claude --version` in the background.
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
                tracing::warn!(%error, "failed to read the claude version");
            }
        }
        Self { binary, version }
    }
}

impl Harness for ClaudeCode {
    fn info(&self) -> HarnessInfo {
        HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: NAME.to_owned(),
            available: self.binary.is_some(),
            version: self.version.get().cloned(),
        }
    }

    /// A new session gets the Kune session ID as its `--session-id`; a resumed one keeps the
    /// ID it had. Either way the ID is reported first, so it is saved before any output.
    fn start(&self, opts: StartOptions) -> Result<HarnessSession, HarnessError> {
        let Some(binary) = &self.binary else {
            return Err(HarnessError::NotInstalled(NAME.to_owned()));
        };
        let (flag, harness_session_id) = match opts.resume {
            Some(id) => ("--resume", id),
            None => ("--session-id", opts.session_id.to_string()),
        };
        let mut command = Command::new(binary);
        command
            .args(ARGS)
            .arg(flag)
            .arg(&harness_session_id)
            .current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(model) = &opts.model {
            command.arg("--model").arg(model);
        }
        let child = command.spawn().map_err(|source| HarnessError::Spawn {
            name: NAME.to_owned(),
            source,
        })?;

        let (session, io) = HarnessSession::pair();
        let _ = io.output.try_send(HarnessOutput::SessionInfo {
            harness_session_id: Some(harness_session_id.clone()),
            model: None,
        });
        let parser = Parser::new(opts.session_id, Some(harness_session_id));
        tokio::spawn(Process::new(child, parser, io).run());
        Ok(session)
    }
}

fn read_version(binary: &Path) -> Option<String> {
    let output = std::process::Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let stdout = String::from_utf8(output.stdout).ok()?;
    stdout.split_whitespace().next().map(str::to_owned)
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
