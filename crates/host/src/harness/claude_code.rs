mod cli;
mod endpoint;
mod generate;
mod goal;
mod models;
mod ollama;
mod parser;
mod recent;
mod skills;
mod subagents;
mod usage;
mod wire;

use std::{
    collections::VecDeque,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
};

use protocol::{EndReason, HarnessId, HarnessInfo, HarnessStatus, HostPath, Skill, UsageLimit};
use serde_json::json;
use tempfile::NamedTempFile;
use tokio::sync::mpsc;

use self::{endpoint::Endpoint, parser::Parser};
use super::{
    GenerateOptions, Generation, Harness, HarnessCheck, HarnessError, HarnessFuture, HarnessInput,
    HarnessOutput, HarnessSession, RecentUse, SignIn, StartOptions,
    cli::Binary,
    process::{Process, Protocol, before_start},
};

// `--permission-prompt-tool stdio` is undocumented but needed: without it `--permission-prompts
// host` denies every prompt instead of sending `can_use_tool` requests. Allowing
// `bypassPermissions` only lets the session switch to it; the mode comes from the config.
// `--thinking-display` is undocumented too: newer models send their thinking empty without it.
const ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--replay-user-messages",
    "--permission-prompts",
    "host",
    "--permission-prompt-tool",
    "stdio",
    "--allow-dangerously-skip-permissions",
    "--thinking-display",
    "summarized",
    "--forward-subagent-text",
];

pub struct ClaudeCode {
    binary: Binary,
    releases_url: Option<String>,
    // Another provider's models instead of Anthropic's. It's a harness of its own then, without
    // an account, limits or updates.
    endpoint: Option<Endpoint>,
}

impl ClaudeCode {
    pub const NAME: &str = "Claude Code";

    // `path` overrides the `PATH` lookup. The version is read in the background, so it's
    // missing from `info()` until `claude --version` has answered.
    pub fn new(path: Option<&Path>) -> Self {
        Self {
            binary: Binary::new("claude", path),
            releases_url: Some(cli::RELEASES_URL.to_owned()),
            endpoint: None,
        }
    }

    // The same Claude Code, on Ollama's models. `host` is `OLLAMA_HOST`, if it's set.
    pub fn ollama(&self, host: Option<&str>) -> Self {
        Self {
            binary: self.binary.clone(),
            releases_url: None,
            endpoint: Some(Endpoint::ollama(host)),
        }
    }

    // `latest_version` answers `None` instead of asking Anthropic's servers.
    pub fn without_update_check(mut self) -> Self {
        self.releases_url = None;
        self
    }

    fn binary(&self) -> Option<PathBuf> {
        self.binary.found()
    }

    fn not_installed() -> HarnessError {
        HarnessError::NotInstalled(Self::NAME.to_owned())
    }

    // What Claude Code does with its own account and updates.
    fn own(&self, what: &'static str) -> Result<PathBuf, HarnessError> {
        if let Some(endpoint) = &self.endpoint {
            return Err(HarnessError::Unsupported {
                name: endpoint.name().to_owned(),
                what,
            });
        }
        self.binary().ok_or_else(Self::not_installed)
    }
}

const SUGGESTIONS_ENV: &str = "CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION";

impl Harness for ClaudeCode {
    fn leaves_waiting(&self, tool: &str) -> bool {
        matches!(
            tool,
            "CronCreate" | "ScheduleWakeup" | "Monitor" | "Workflow"
        )
    }

    fn info(&self) -> HarnessInfo {
        let binary = self.binary();
        if let Some(endpoint) = &self.endpoint {
            return endpoint.info(binary.is_some());
        }
        HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: Self::NAME.to_owned(),
            available: binary.is_some(),
            version: self.binary.version(),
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

    // Reads files, so off the runtime.
    fn skills(&self, root: PathBuf) -> HarnessFuture<Result<Vec<Skill>, HarnessError>> {
        Box::pin(async move {
            let find = move || skills::find(cli::config_dir().as_deref(), &root);
            (tokio::task::spawn_blocking(find).await)
                .map_err(|error| HarnessError::Failed(format!("Couldn't list skills: {error}")))
        })
    }

    fn load(&self) -> HarnessFuture<bool> {
        let binary = self.binary.clone();
        let endpoint = self.endpoint.clone();
        Box::pin(async move {
            let found = binary.load().await;
            match endpoint {
                Some(endpoint) => endpoint.refresh().await.unwrap_or_default() || found,
                None => found,
            }
        })
    }

    fn check(&self) -> HarnessFuture<HarnessCheck> {
        let binary = self.binary.clone();
        if let Some(endpoint) = self.endpoint.clone() {
            return Box::pin(async move {
                let checked = endpoint.check(binary.locate().await.is_ok()).await;
                HarnessCheck {
                    account: None,
                    error: checked.err().map(|error| error.to_string()),
                }
            });
        }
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

    fn latest_version(&self) -> HarnessFuture<Result<Option<String>, HarnessError>> {
        match self.releases_url.clone() {
            Some(url) => Box::pin(cli::latest_version(url)),
            None => Box::pin(std::future::ready(Ok(None))),
        }
    }

    fn usage(&self) -> HarnessFuture<Result<Vec<UsageLimit>, HarnessError>> {
        if self.endpoint.is_some() {
            return Box::pin(std::future::ready(Ok(Vec::new())));
        }
        let binary = self.binary();
        Box::pin(async move { usage::read(&binary.ok_or_else(Self::not_installed)?).await })
    }

    fn recent_folders(&self, limit: usize) -> HarnessFuture<Vec<RecentUse>> {
        // They're in the same logs as Claude Code's own.
        if self.endpoint.is_some() {
            return Box::pin(std::future::ready(Vec::new()));
        }
        Box::pin(async move {
            let find = move || cli::config_dir().map(|dir| recent::find(&dir, limit));
            let found = tokio::task::spawn_blocking(find).await;
            found.ok().flatten().unwrap_or_default()
        })
    }

    fn sign_in(&self) -> HarnessFuture<Result<SignIn, HarnessError>> {
        let binary = self.own("sign in");
        Box::pin(async move { cli::sign_in(binary?).await })
    }

    fn sign_out(&self) -> HarnessFuture<Result<(), HarnessError>> {
        let binary = self.own("sign out");
        Box::pin(async move { cli::sign_out(binary?).await })
    }

    fn update(&self) -> HarnessFuture<Result<(), HarnessError>> {
        let binary = self.own("update");
        Box::pin(async move { cli::update(binary?).await })
    }

    fn set_path(&self, path: Option<PathBuf>) {
        self.binary.set_path(path);
    }

    // On an endpoint Claude starts once the model's context is known, which can take a while.
    //
    // A new session gets the Kune session ID as its `--session-id`, a copy of another one too; a
    // resumed one keeps its ID. Either way the ID is reported first, so it's saved before any output.
    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError> {
        let Some(binary) = self.binary() else {
            return Err(Self::not_installed());
        };
        let new_id = options.session_id.to_string();
        let mut session_args = Vec::new();
        if let Some(id) = &options.resume {
            session_args.extend(["--resume", id]);
        }
        let harness_session_id = match &options.resume {
            Some(id) if !options.fork => id.clone(),
            resume => {
                if resume.is_some() {
                    session_args.push("--fork-session");
                }
                session_args.extend(["--session-id", &new_id]);
                new_id.clone()
            }
        };
        let mcp_config = (options.mcp.as_ref()).and_then(|endpoint| {
            (mcp_config(endpoint))
                .inspect_err(|error| {
                    tracing::warn!(%error, "couldn't write the MCP config; starting without Kune's tools")
                })
                .ok()
        });
        let mut command = super::cli::command(&binary);
        command.args(ARGS);
        // A suggestion is another request, which a local model would keep the user waiting with.
        if options.suggest && self.endpoint.is_none() {
            command.args(["--prompt-suggestions", "true"]);
            // Without it Claude can leave them out, whatever the flag says.
            if std::env::var_os(SUGGESTIONS_ENV).is_none() {
                command.env(SUGGESTIONS_ENV, "true");
            }
        }
        if let Some(file) = &mcp_config {
            command
                .arg("--mcp-config")
                .arg(file.path())
                .arg(format!("--allowedTools=mcp__{}", mcp::NAME));
        }
        command
            .args(session_args)
            .current_dir(&options.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command.args(models::config_args(&options.config, options.auto_compact));
        for dir in options.add_dirs.iter().filter(|dir| dir.is_dir()) {
            command.arg("--add-dir").arg(dir);
        }
        let spawn_error = |source| HarnessError::Spawn {
            name: Self::NAME.to_owned(),
            source,
        };

        let (session, mut io) = HarnessSession::pair();
        let _ = io.output.try_send(HarnessOutput::SessionInfo {
            harness_session_id: Some(harness_session_id.clone()),
            model: None,
        });
        let thread_id = options.thread_id;
        let parser =
            Parser::new(options.session_id, Some(harness_session_id)).continuing(options.resume);
        let Some(endpoint) = self.endpoint.clone() else {
            let child = command.spawn().map_err(spawn_error)?;
            tokio::spawn(async move {
                let _mcp_config = mcp_config;
                Process::new("claude", thread_id, child, parser, io)
                    .run()
                    .await;
            });
            return Ok(session);
        };
        let model = options.config.model.unwrap_or_default();
        tokio::spawn(async move {
            let _mcp_config = mcp_config;
            let Some((context, held)) = context_for(&endpoint, &model, &mut io.input).await else {
                let _ = (io.output.send(HarnessOutput::Exited(EndReason::Stopped))).await;
                return;
            };
            let started = context.and_then(|context| {
                command.envs(endpoint.env(&model, context));
                Ok((command.spawn().map_err(spawn_error)?, context))
            });
            match started {
                Ok((child, context)) => {
                    let parser = parser.on_endpoint(context);
                    Process::new("claude", thread_id, child, parser, io)
                        .with_held(held)
                        .run()
                        .await;
                }
                Err(error) => {
                    let mut parser = parser;
                    // Else the thread would lose the message that ran into it.
                    let mut outputs: Vec<_> = (held.into_iter())
                        .flat_map(|input| parser.input(input).outputs)
                        .collect();
                    outputs.extend(parser.fail(error.to_string()).outputs);
                    for output in outputs {
                        let _ = io.output.send(output).await;
                    }
                    let reason = EndReason::Crashed {
                        code: None,
                        message: Some(error.to_string()),
                    };
                    let _ = io.output.send(HarnessOutput::Exited(reason)).await;
                }
            }
        });
        Ok(session)
    }

    fn generate(&self, options: GenerateOptions) -> Generation {
        let binary = self.binary();
        let endpoint = self.endpoint.clone();
        Box::pin(async move {
            let binary = binary.ok_or_else(Self::not_installed)?;
            generate::run(&binary, endpoint, options).await
        })
    }
}

// The model's context, and what the session was told meanwhile; `None` when it's stopped first. A
// session prepared for a message can fail before that comes. It waits for it, to have where to
// say so, and tries again then: the user may have fixed it.
async fn context_for(
    endpoint: &Endpoint,
    model: &str,
    input: &mut mpsc::Receiver<HarnessInput>,
) -> Option<(Result<Option<u64>, HarnessError>, VecDeque<HarnessInput>)> {
    let mut held = VecDeque::new();
    loop {
        let (context, more) = before_start(endpoint.context(model), input).await?;
        held.extend(more);
        let asked = (held.iter()).any(|input| matches!(input, HarnessInput::UserMessage { .. }));
        if context.is_ok() || asked {
            return Some((context, held));
        }
        match input.recv().await? {
            HarnessInput::Stop => return None,
            input => held.push_back(input),
        }
    }
}

// A file only this user can read, kept for the session: on the command line the token would be
// readable by anyone on the machine.
fn mcp_config(endpoint: &mcp::Endpoint) -> io::Result<NamedTempFile> {
    let config = json!({
        "mcpServers": {
            (mcp::NAME): {
                "type": "http",
                "url": endpoint.url,
                "headers": { "Authorization": endpoint.authorization() },
                "timeout": mcp::TOOL_TIMEOUT.as_millis() as u64,
            },
        },
    });
    let mut file = tempfile::Builder::new()
        .prefix("kune-mcp-")
        .suffix(".json")
        .tempfile()?;
    file.write_all(config.to_string().as_bytes())?;
    file.flush()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use protocol::{SessionId, ThreadId};

    use super::*;

    #[test]
    fn the_mcp_config_names_the_server_and_its_token() {
        let endpoint = mcp::Endpoint {
            url: "http://127.0.0.1:1234/mcp".into(),
            token: "t".into(),
        };
        let file = mcp_config(&endpoint).unwrap();
        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file.path()).unwrap()).unwrap();
        assert_eq!(
            config["mcpServers"]["kune"],
            json!({
                "type": "http",
                "url": "http://127.0.0.1:1234/mcp",
                "headers": { "Authorization": "Bearer t" },
                "timeout": 86_400_000,
            })
        );
    }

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
