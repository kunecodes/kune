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
    match frame["type"].as_str() {
        Some("system") if frame["subtype"] == "init" => frame["session_id"]
            .as_str()
            .map(|id| RunEvent::Session(id.to_owned()))
            .into_iter()
            .collect(),
        // Subagents' messages carry their parent's tool call id; only the main agent's are shown for now.
        Some("assistant") if frame["parent_tool_use_id"].is_null() => frame["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .filter(|text| !text.trim().is_empty())
            .map(|text| {
                RunEvent::Agent(AgentEvent::Text {
                    text: text.to_owned(),
                })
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
    fn frames_normalize() {
        let init = json!({ "type": "system", "subtype": "init", "session_id": "abc" });
        assert!(matches!(normalize(&init).as_slice(), [RunEvent::Session(id)] if id == "abc"));

        let text = json!({
            "type": "assistant",
            "parent_tool_use_id": null,
            "message": { "content": [{ "type": "text", "text": "hi" }, { "type": "tool_use", "name": "Read" }] },
        });
        assert!(
            matches!(normalize(&text).as_slice(), [RunEvent::Agent(AgentEvent::Text { text })] if text == "hi")
        );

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
