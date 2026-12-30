use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::Value;

use super::{Grok, cli, wire};
use crate::harness::{GenerateOptions, HarnessError};

// Under the client's 30 s request timeout, so a slow answer is stopped rather than left running.
const TIMEOUT: Duration = Duration::from_secs(25);
const FORGET_TIMEOUT: Duration = Duration::from_secs(20);

// Replaces Grok's own instructions, which are long and all about working on code.
const INSTRUCTIONS: &str = "You write short pieces of text for a desktop app, like titles. \
Reply with exactly the text asked for: no preamble, no explanation, no quotes, no markdown.";

// One turn of a session in `dir`, an empty folder, so no project's instructions come along. Grok
// can't leave the session out of its history, so it's deleted there afterwards.
pub(super) async fn run(
    binary: PathBuf,
    dir: PathBuf,
    options: GenerateOptions,
) -> Result<String, HarnessError> {
    std::fs::create_dir_all(&dir).map_err(|error| failed(error.to_string()))?;
    let mut command = cli::command(&binary);
    command.current_dir(&dir).args(args(&options));
    let output = match tokio::time::timeout(TIMEOUT, command.output()).await {
        Ok(output) => output.map_err(|error| failed(error.to_string()))?,
        Err(_) => return Err(failed(format!("no answer after {}s", TIMEOUT.as_secs()))),
    };
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    if let Some(session) = answer["sessionId"].as_str() {
        tokio::spawn(forget(binary, dir, session.to_owned()));
    }
    match answer["text"].as_str().map(str::trim) {
        Some(text) if !text.is_empty() && output.status.success() => Ok(text.to_owned()),
        Some(_) if output.status.success() => Err(failed("no answer".into())),
        _ => Err(failed(crate::harness::cli::complaint("Grok", &output))),
    }
}

// It has to have some tool, or it gets them all.
fn args(options: &GenerateOptions) -> Vec<String> {
    let mut args: Vec<&str> = vec![
        "-p",
        &options.prompt,
        "--system-prompt",
        INSTRUCTIONS,
        "--tools",
        "read_file",
        "--disable-web-search",
        "--no-subagents",
        "--no-memory",
        "--no-plan",
        "--max-turns",
        "1",
        "--output-format",
        "json",
    ];
    if let Some(model) = options.config.model.as_deref().filter(|m| !m.is_empty()) {
        args.extend(["-m", model]);
    }
    if let Some(effort) = options.config.effort.and_then(wire::effort) {
        args.extend(["--reasoning-effort", effort]);
    }
    args.into_iter().map(str::to_owned).collect()
}

async fn forget(binary: PathBuf, dir: PathBuf, session: String) {
    let mut command = cli::command(&binary);
    command
        .current_dir(&dir)
        .args(["sessions", "delete", &session]);
    let deleted = tokio::time::timeout(FORGET_TIMEOUT, command.output()).await;
    if !matches!(&deleted, Ok(Ok(output)) if output.status.success()) {
        tracing::debug!(session, "couldn't delete the session grok made for a title");
    }
}

fn failed(message: String) -> HarnessError {
    HarnessError::Generate {
        name: Grok::NAME.to_owned(),
        message,
    }
}

pub(super) fn folder(dir: &Path) -> PathBuf {
    dir.join("titles")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "runs this machine's grok, for a few tokens"]
    async fn the_real_cli_writes_a_title() {
        let binary = which::which("grok").expect("grok on PATH");
        let options = GenerateOptions {
            prompt: "Write a title of at most 6 words for a chat that starts with: \
                     how do I read a file line by line in rust"
                .into(),
            config: protocol::RunConfig {
                model: Some("composer-2.5".into()),
                ..Default::default()
            },
        };
        let dir = std::env::temp_dir().join("kune-grok-titles");
        let title = run(binary, dir, options).await.unwrap();
        assert!(
            !title.is_empty() && title.split_whitespace().count() <= 8,
            "{title}"
        );
    }
}
