use std::{path::Path, process::Stdio, time::Duration};

use protocol::Effort;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use super::{ClaudeCode, endpoint::Endpoint};
use crate::harness::{GenerateOptions, HarnessError};

// Under the client's 30 s request timeout, so a slow answer is killed rather than left running.
const TIMEOUT: Duration = Duration::from_secs(25);

// Replaces Claude Code's own system prompt, which is long and all about working on code.
const SYSTEM_PROMPT: &str = "You write short pieces of text for a desktop app, like titles. \
Reply with exactly the text asked for: no preamble, no explanation, no quotes, no markdown.";

// No tools, no MCP servers and no saved session. It runs in the temp folder so no project's
// CLAUDE.md comes along; the prompt goes on stdin, which has no length limit.
const ARGS: &[&str] = &[
    "-p",
    "--output-format",
    "json",
    "--tools",
    "",
    "--strict-mcp-config",
    "--no-session-persistence",
    "--system-prompt",
    SYSTEM_PROMPT,
];

#[derive(Deserialize)]
struct Output {
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    result: Option<String>,
}

pub(super) async fn run(
    binary: &Path,
    endpoint: Option<Endpoint>,
    options: GenerateOptions,
) -> Result<String, HarnessError> {
    let name = endpoint.as_ref().map_or(ClaudeCode::NAME, Endpoint::name);
    let failed = |message: String| HarnessError::Generate {
        name: name.to_owned(),
        message,
    };
    let mut command = crate::harness::cli::command(binary);
    command
        .args(ARGS)
        .args(config_args(&options))
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(endpoint) = &endpoint {
        let model = options.config.model.as_deref().unwrap_or_default();
        command
            .envs(endpoint.env(model, None))
            // A small model can think past the timeout.
            .env("MAX_THINKING_TOKENS", "0");
    }
    let mut child = command.spawn().map_err(|source| HarnessError::Spawn {
        name: name.to_owned(),
        source,
    })?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let prompt = options.prompt;
    let finished = tokio::time::timeout(TIMEOUT, async move {
        stdin.write_all(prompt.as_bytes()).await?;
        drop(stdin);
        child.wait_with_output().await
    })
    .await;
    let output = match finished {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(failed(error.to_string())),
        Err(_) => return Err(failed(format!("no answer after {}s", TIMEOUT.as_secs()))),
    };
    let parsed = serde_json::from_slice::<Output>(&output.stdout).ok();
    match parsed {
        Some(Output {
            is_error: false,
            result: Some(text),
        }) if output.status.success() => Ok(text.trim().to_owned()),
        Some(Output {
            result: Some(message),
            ..
        }) => Err(failed(message)),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = (stderr.lines().rev())
                .find(|line| !line.trim().is_empty())
                .map_or_else(|| format!("exited with {}", output.status), str::to_owned);
            Err(failed(message))
        }
    }
}

// Fast mode costs more and buys nothing for a few words.
fn config_args(options: &GenerateOptions) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(model) = options.config.model.as_deref().filter(|m| !m.is_empty()) {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = options.config.effort.filter(|e| *e != Effort::Unknown) {
        args.extend(["--effort".into(), effort.as_str().into()]);
    }
    args
}
