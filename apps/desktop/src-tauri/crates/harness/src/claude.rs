use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use kune_proto::AgentEvent;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
};

use crate::{Events, Harness, HarnessError, RunEvent, RunRequest};

const NAME: &str = "claude";
// Headless runs can't ask yet, so anything beyond edits (e.g. Bash) is denied until permission prompts exist.
const PERMISSION_MODE: &str = "acceptEdits";

pub struct Claude;

impl Harness for Claude {
    fn id(&self) -> &'static str {
        NAME
    }

    fn run(&self, request: RunRequest) -> Result<Events, HarnessError> {
        let exe = find().ok_or(HarnessError::NotInstalled(NAME))?;
        let mut cmd = command(&exe);
        cmd.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-mode",
            PERMISSION_MODE,
        ])
        .current_dir(&request.cwd)
        .env_remove("CLAUDECODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        if let Some(session) = &request.resume {
            cmd.args(["--resume", session]);
        }

        let mut child = cmd.spawn().map_err(|e| HarnessError::Spawn(NAME, e))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");

        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let stderr = tokio::spawn(async move {
                let mut text = String::new();
                let _ = stderr.read_to_string(&mut text).await;
                text
            });

            // Stays open until the turn's `result`: closing it is what lets the CLI exit.
            let mut stdin = Some(stdin);
            if let Some(pipe) = stdin.as_mut() {
                let _ = pipe.write_all(user_line(&request.prompt).as_bytes()).await;
                let _ = pipe.flush().await;
            }

            let mut finished = false;
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                for event in normalize(&frame) {
                    let _ = tx.send(event);
                }
                if frame["type"] == "result" {
                    finished = true;
                    stdin = None;
                }
            }
            drop(stdin);

            let status = child.wait().await.ok();
            if !finished {
                let code = status
                    .and_then(|s| s.code())
                    .map_or("unknown".to_owned(), |c| c.to_string());
                let stderr = stderr.await.unwrap_or_default();
                let mut message = format!("claude exited unexpectedly (exit code {code})");
                if !stderr.trim().is_empty() {
                    message.push('\n');
                    message.push_str(stderr.trim());
                }
                let _ = tx.send(RunEvent::Agent(AgentEvent::Error { message }));
                let _ = tx.send(RunEvent::Agent(AgentEvent::Done));
            }
        });
        Ok(rx)
    }
}

fn user_line(prompt: &str) -> String {
    let mut line = json!({
        "type": "user",
        "message": { "role": "user", "content": prompt },
        "parent_tool_use_id": null,
    })
    .to_string();
    line.push('\n');
    line
}

fn normalize(frame: &Value) -> Vec<RunEvent> {
    // Subagents' frames carry their parent's tool call id; only the main agent's are shown for now.
    let main = frame["parent_tool_use_id"].is_null();
    match frame["type"].as_str() {
        Some("system") if frame["subtype"] == "init" => frame["session_id"]
            .as_str()
            .map(|id| RunEvent::Session(id.to_owned()))
            .into_iter()
            .collect(),
        Some("stream_event") if main => {
            let event = &frame["event"];
            match (
                event["type"].as_str(),
                event["delta"]["type"].as_str(),
                event["delta"]["text"].as_str(),
            ) {
                (Some("content_block_delta"), Some("text_delta"), Some(text))
                    if !text.is_empty() =>
                {
                    vec![RunEvent::Agent(AgentEvent::TextDelta {
                        text: text.to_owned(),
                    })]
                }
                _ => Vec::new(),
            }
        }
        // Text already came as deltas; whole messages only add their tool calls.
        Some("assistant") if main => content(frame)
            .filter(|block| block["type"] == "tool_use")
            .filter_map(|block| {
                Some(RunEvent::Agent(AgentEvent::ToolCall {
                    id: block["id"].as_str()?.to_owned(),
                    name: block["name"].as_str()?.to_owned(),
                    input: block["input"].clone(),
                }))
            })
            .collect(),
        Some("user") if main => content(frame)
            .filter(|block| block["type"] == "tool_result")
            .filter_map(|block| {
                Some(RunEvent::Agent(AgentEvent::ToolResult {
                    id: block["tool_use_id"].as_str()?.to_owned(),
                    output: result_text(&block["content"]),
                    is_error: block["is_error"].as_bool().unwrap_or(false),
                }))
            })
            .collect(),
        Some("result") => {
            let mut events = Vec::new();
            if frame["is_error"].as_bool().unwrap_or(false) {
                let message = frame["result"]
                    .as_str()
                    .or(frame["subtype"].as_str())
                    .unwrap_or("claude failed")
                    .to_owned();
                events.push(RunEvent::Agent(AgentEvent::Error { message }));
            }
            events.push(RunEvent::Agent(AgentEvent::Done));
            events
        }
        _ => Vec::new(),
    }
}

fn content(frame: &Value) -> impl Iterator<Item = &Value> {
    frame["message"]["content"].as_array().into_iter().flatten()
}

// A result is a string or a list of blocks; only the text blocks are kept for now.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn find() -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) {
        &["exe", "cmd"]
    } else {
        &[""]
    };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(NAME).with_extension(ext))
            .find(|candidate| candidate.is_file())
    })
}

// npm installs a `.cmd` shim, which only runs through `cmd /C`.
fn command(exe: &Path) -> Command {
    let batch = exe
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"));
    let mut cmd = if batch {
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(exe);
        cmd
    } else {
        Command::new(exe)
    };
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_reports_the_session() {
        let init = json!({ "type": "system", "subtype": "init", "session_id": "abc" });
        assert!(matches!(normalize(&init).as_slice(), [RunEvent::Session(id)] if id == "abc"));
    }

    #[test]
    fn text_deltas_stream() {
        let delta = json!({
            "type": "stream_event",
            "parent_tool_use_id": null,
            "event": { "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "hi" } },
        });
        assert!(
            matches!(normalize(&delta).as_slice(), [RunEvent::Agent(AgentEvent::TextDelta { text })] if text == "hi")
        );
    }

    #[test]
    fn whole_messages_give_only_their_tool_calls() {
        let message = json!({
            "type": "assistant",
            "parent_tool_use_id": null,
            "message": { "content": [
                { "type": "text", "text": "reading it" },
                { "type": "tool_use", "id": "t1", "name": "Read", "input": { "file_path": "a.rs" } },
            ] },
        });
        assert!(matches!(
            normalize(&message).as_slice(),
            [RunEvent::Agent(AgentEvent::ToolCall { id, name, input })]
                if id == "t1" && name == "Read" && input["file_path"] == "a.rs"
        ));
    }

    #[test]
    fn tool_results_keep_their_text() {
        let result = json!({
            "type": "user",
            "parent_tool_use_id": null,
            "message": { "content": [{
                "type": "tool_result",
                "tool_use_id": "t1",
                "is_error": true,
                "content": [{ "type": "text", "text": "denied" }],
            }] },
        });
        assert!(matches!(
            normalize(&result).as_slice(),
            [RunEvent::Agent(AgentEvent::ToolResult { id, output, is_error: true })] if id == "t1" && output == "denied"
        ));
    }

    #[test]
    fn subagent_frames_are_skipped() {
        let nested = json!({
            "type": "assistant",
            "parent_tool_use_id": "t0",
            "message": { "content": [{ "type": "tool_use", "id": "t1", "name": "Read", "input": {} }] },
        });
        assert!(normalize(&nested).is_empty());
    }

    #[test]
    fn failed_results_end_with_an_error() {
        let failed = json!({ "type": "result", "is_error": true, "result": "boom" });
        assert!(matches!(
            normalize(&failed).as_slice(),
            [
                RunEvent::Agent(AgentEvent::Error { .. }),
                RunEvent::Agent(AgentEvent::Done)
            ]
        ));
    }
}
