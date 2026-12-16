use std::{path::Path, time::Duration};

use serde_json::{Value, json};

use super::{Codex, cli::Probe, wire};
use crate::harness::{GenerateOptions, HarnessError};

// Under the client's 30 s request timeout, so a slow answer is stopped rather than left running.
const TIMEOUT: Duration = Duration::from_secs(25);

// Replaces Codex's own instructions, which are long and all about working on code.
const INSTRUCTIONS: &str = "You write short pieces of text for a desktop app, like titles. \
Reply with exactly the text asked for: no preamble, no explanation, no quotes, no markdown.";

// One turn on an ephemeral, read-only thread of an app-server of its own, in the temp folder so
// no project's AGENTS.md comes along. Fast mode costs more and buys nothing for a few words.
pub(super) async fn run(binary: &Path, options: GenerateOptions) -> Result<String, HarnessError> {
    match tokio::time::timeout(TIMEOUT, generate(binary, options)).await {
        Ok(result) => result.map_err(failed),
        Err(_) => Err(failed(format!("no answer after {}s", TIMEOUT.as_secs()))),
    }
}

async fn generate(binary: &Path, options: GenerateOptions) -> Result<String, String> {
    let mut probe = Probe::start(binary).await?;
    let mut thread = json!({
        "cwd": std::env::temp_dir().to_string_lossy(),
        "approvalPolicy": "never",
        "sandbox": "read-only",
        "ephemeral": true,
        "baseInstructions": INSTRUCTIONS,
    });
    if let Some(model) = options.config.model.as_deref().filter(|m| !m.is_empty()) {
        thread["model"] = json!(model);
    }
    let started = probe.request("thread/start", thread).await?;
    let thread_id = (started["thread"]["id"].as_str())
        .ok_or("Codex didn't say which thread it started.")?
        .to_owned();
    let mut turn = json!({
        "threadId": thread_id,
        "input": [{ "type": "text", "text": options.prompt, "text_elements": [] }],
    });
    if let Some(effort) = options.config.effort.and_then(wire::effort) {
        turn["effort"] = json!(effort);
    }
    probe.request("turn/start", turn).await?;
    let mut answer = Answer::default();
    loop {
        if let Some(result) = answer.read(&probe.notification().await?) {
            return result;
        }
    }
}

// The turn's last message, until it ends.
#[derive(Default)]
struct Answer {
    text: Option<String>,
    error: Option<String>,
}

impl Answer {
    fn read(&mut self, message: &Value) -> Option<Result<String, String>> {
        let params = &message["params"];
        match message["method"].as_str()? {
            "item/completed" if params["item"]["type"] == "agentMessage" => {
                let text = params["item"]["text"].as_str().unwrap_or_default().trim();
                if !text.is_empty() {
                    self.text = Some(text.to_owned());
                }
            }
            "error" if params["willRetry"] != true => {
                self.error = params["error"]["message"].as_str().map(str::to_owned);
            }
            "turn/completed" => {
                let turn = &params["turn"];
                let error = (turn["error"]["message"].as_str().map(str::to_owned))
                    .or_else(|| self.error.take());
                return Some(match (turn["status"].as_str(), self.text.take()) {
                    (Some("completed"), Some(text)) => Ok(text),
                    (Some("completed"), None) => Err("no answer".into()),
                    _ => Err(error.unwrap_or_else(|| "the turn didn't complete".into())),
                });
            }
            _ => {}
        }
        None
    }
}

fn failed(message: String) -> HarnessError {
    HarnessError::Generate {
        name: Codex::NAME.to_owned(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(messages: &[Value]) -> Option<Result<String, String>> {
        let mut answer = Answer::default();
        messages.iter().find_map(|message| answer.read(message))
    }

    fn message(text: &str) -> Value {
        json!({ "method": "item/completed", "params": { "item": { "type": "agentMessage", "text": text } } })
    }

    fn completed(status: &str, error: Value) -> Value {
        json!({ "method": "turn/completed", "params": { "turn": { "status": status, "error": error } } })
    }

    #[test]
    fn the_answer_is_the_last_message_once_the_turn_ends() {
        let ok = completed("completed", Value::Null);
        let reasoning =
            json!({ "method": "item/completed", "params": { "item": { "type": "reasoning" } } });
        assert_eq!(
            read(&[
                message("Draft"),
                reasoning,
                message("  A title\n"),
                ok.clone()
            ]),
            Some(Ok("A title".into()))
        );
        assert_eq!(read(&[message("A title")]), None);
        assert_eq!(read(&[message(""), ok]), Some(Err("no answer".into())));
    }

    #[tokio::test]
    #[ignore = "runs this machine's codex, for a few tokens"]
    async fn the_real_cli_writes_a_title() {
        let binary = which::which("codex").expect("codex on PATH");
        let options = GenerateOptions {
            prompt: "Write a title of at most 6 words for a chat that starts with: \
                     how do I read a file line by line in rust"
                .into(),
            config: protocol::RunConfig {
                model: Some("gpt-6-luna".into()),
                effort: Some(protocol::Effort::Low),
                ..Default::default()
            },
        };
        let title = run(&binary, options).await.unwrap();
        assert!(
            !title.is_empty() && title.split_whitespace().count() <= 8,
            "{title}"
        );
    }

    #[test]
    fn a_failed_turn_says_why() {
        let retrying = json!({ "method": "error", "params": { "willRetry": true, "error": { "message": "retrying" } } });
        let error = json!({ "method": "error", "params": { "willRetry": false, "error": { "message": "usage limit" } } });
        let failed = completed("failed", Value::Null);
        assert_eq!(
            read(&[retrying, error, failed.clone()]),
            Some(Err("usage limit".into()))
        );
        let own = completed("failed", json!({ "message": "bad model" }));
        assert_eq!(read(&[own]), Some(Err("bad model".into())));
        assert_eq!(
            read(&[failed]),
            Some(Err("the turn didn't complete".into()))
        );
    }
}
