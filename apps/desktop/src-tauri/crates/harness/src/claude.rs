use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use kune_proto::{AgentEvent, DoneStatus, UserOption, UserQuestion};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    sync::mpsc,
    time::Instant,
};

use crate::{Harness, HarnessError, Input, RunEvent, Session, StartRequest};

const NAME: &str = "claude";
// How long an interrupted turn gets to report its end before the process is killed.
const INTERRUPT_SETTLE: Duration = Duration::from_secs(5);
const DENIED: &str = "The user denied this";
const DISMISSED: &str = "The user dismissed the questions";

pub struct Claude;

impl Harness for Claude {
    fn id(&self) -> &'static str {
        NAME
    }

    fn start(&self, request: StartRequest) -> Result<Session, HarnessError> {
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
            "default",
            // Routes permission checks to us as `can_use_tool` control requests.
            "--permission-prompt-tool",
            "stdio",
            "--thinking-display",
            "summarized",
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

        let (events_tx, events) = mpsc::unbounded_channel();
        let (input, mut input_rx) = mpsc::unbounded_channel();

        tokio::spawn(async move {
            let stderr = tokio::spawn(async move {
                let mut text = String::new();
                let _ = stderr.read_to_string(&mut text).await;
                text
            });

            let mut stdin = Some(stdin);
            let mut requests = 0u64;
            requests += 1;
            write(&mut stdin, &control_line("initialize", requests)).await;

            let mut lines = BufReader::new(stdout).lines();
            let mut listening = true;
            let mut turn_open = false;
            let mut interrupt_deadline: Option<Instant> = None;
            // Open permission requests by id, with the input an allow sends back.
            let mut pending: HashMap<String, Value> = HashMap::new();

            loop {
                tokio::select! {
                    input = input_rx.recv(), if listening => match input {
                        Some(Input::Prompt(text)) => {
                            write(&mut stdin, &user_line(&text)).await;
                            turn_open = true;
                        }
                        Some(Input::Interrupt) => {
                            if turn_open && interrupt_deadline.is_none() {
                                requests += 1;
                                write(&mut stdin, &control_line("interrupt", requests)).await;
                                interrupt_deadline = Some(Instant::now() + INTERRUPT_SETTLE);
                            }
                        }
                        Some(Input::Answer { id, allow }) => {
                            if let Some(tool_input) = pending.remove(&id) {
                                let response = if allow {
                                    json!({ "behavior": "allow", "updatedInput": tool_input })
                                } else {
                                    json!({ "behavior": "deny", "message": DENIED })
                                };
                                write(&mut stdin, &control_response_line(&id, response)).await;
                                let _ = events_tx.send(RunEvent::Agent(AgentEvent::PermissionResolved { id, allowed: allow }));
                            }
                        }
                        Some(Input::Answers { id, answers }) => {
                            if let Some(tool_input) = pending.remove(&id) {
                                let response = match &answers {
                                    Some(answers) => json!({ "behavior": "allow", "updatedInput": with_answers(&tool_input, answers) }),
                                    None => json!({ "behavior": "deny", "message": DISMISSED }),
                                };
                                write(&mut stdin, &control_response_line(&id, response)).await;
                                let _ = events_tx.send(RunEvent::Agent(AgentEvent::QuestionsAnswered { id, answers }));
                            }
                        }
                        // Closing stdin lets the CLI finish and exit; stdout then ends the loop.
                        None => {
                            listening = false;
                            stdin = None;
                        }
                    },
                    line = lines.next_line() => {
                        let Ok(Some(line)) = line else { break };
                        let Ok(frame) = serde_json::from_str::<Value>(&line) else { continue };
                        if let Some(id) = permission_id(&frame) {
                            pending.insert(id.to_owned(), frame["request"]["input"].clone());
                        }
                        let interrupted = interrupt_deadline.is_some();
                        for event in normalize(&frame) {
                            let event = match event {
                                // An interrupted turn's result reports an error; stopping isn't one.
                                RunEvent::Agent(AgentEvent::Error { .. }) if interrupted => continue,
                                RunEvent::Agent(AgentEvent::Done { .. }) if interrupted => {
                                    RunEvent::Agent(AgentEvent::Done { status: DoneStatus::Interrupted })
                                }
                                event => event,
                            };
                            let _ = events_tx.send(event);
                        }
                        if frame["type"] == "result" {
                            turn_open = false;
                            interrupt_deadline = None;
                            pending.clear();
                        }
                    },
                    _ = tokio::time::sleep_until(interrupt_deadline.unwrap_or_else(Instant::now)), if interrupt_deadline.is_some() => {
                        let _ = child.start_kill();
                        break;
                    }
                }
            }
            drop(stdin);

            let exit = child.wait().await.ok();
            if turn_open {
                let status = if interrupt_deadline.is_some() {
                    DoneStatus::Interrupted
                } else {
                    let code = exit
                        .and_then(|s| s.code())
                        .map_or("unknown".to_owned(), |c| c.to_string());
                    let stderr = stderr.await.unwrap_or_default();
                    let mut message = format!("claude exited unexpectedly (exit code {code})");
                    if !stderr.trim().is_empty() {
                        message.push('\n');
                        message.push_str(stderr.trim());
                    }
                    let _ = events_tx.send(RunEvent::Agent(AgentEvent::Error { message }));
                    DoneStatus::Failed
                };
                let _ = events_tx.send(RunEvent::Agent(AgentEvent::Done { status }));
            }
        });

        Ok(Session { events, input })
    }
}

async fn write(stdin: &mut Option<ChildStdin>, line: &str) {
    let Some(pipe) = stdin.as_mut() else { return };
    if pipe.write_all(line.as_bytes()).await.is_err() || pipe.flush().await.is_err() {
        *stdin = None;
    }
}

fn user_line(prompt: &str) -> String {
    line(json!({
        "type": "user",
        "message": { "role": "user", "content": prompt },
        "parent_tool_use_id": null,
    }))
}

fn control_line(subtype: &str, id: u64) -> String {
    line(json!({
        "type": "control_request",
        "request_id": format!("kune-{id}"),
        "request": { "subtype": subtype },
    }))
}

fn control_response_line(request_id: &str, response: Value) -> String {
    line(json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": response },
    }))
}

fn line(value: Value) -> String {
    let mut line = value.to_string();
    line.push('\n');
    line
}

fn permission_id(frame: &Value) -> Option<&str> {
    if frame["type"] == "control_request" && frame["request"]["subtype"] == "can_use_tool" {
        frame["request_id"].as_str()
    } else {
        None
    }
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
        Some("stream_event") if main && frame["event"]["type"] == "content_block_delta" => {
            let delta = &frame["event"]["delta"];
            let event = match (
                delta["type"].as_str(),
                delta["text"].as_str(),
                delta["thinking"].as_str(),
            ) {
                (Some("text_delta"), Some(text), _) if !text.is_empty() => AgentEvent::TextDelta {
                    text: text.to_owned(),
                },
                (Some("thinking_delta"), _, Some(text)) if !text.is_empty() => {
                    AgentEvent::ReasoningDelta {
                        text: text.to_owned(),
                    }
                }
                _ => return Vec::new(),
            };
            vec![RunEvent::Agent(event)]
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
        Some("control_request") => permission_id(frame)
            .map(|id| {
                let request = &frame["request"];
                let event = if request["tool_name"] == "AskUserQuestion" {
                    AgentEvent::Questions {
                        id: id.to_owned(),
                        questions: parse_questions(&request["input"]),
                    }
                } else {
                    AgentEvent::PermissionRequest {
                        id: id.to_owned(),
                        tool: request["tool_name"].as_str().unwrap_or("tool").to_owned(),
                        input: request["input"].clone(),
                    }
                };
                RunEvent::Agent(event)
            })
            .into_iter()
            .collect(),
        Some("result") => {
            let failed = frame["is_error"].as_bool().unwrap_or(false);
            let mut events = Vec::new();
            if failed {
                let message = frame["result"]
                    .as_str()
                    .or(frame["subtype"].as_str())
                    .unwrap_or("claude failed")
                    .to_owned();
                events.push(RunEvent::Agent(AgentEvent::Error { message }));
            }
            let status = if failed {
                DoneStatus::Failed
            } else {
                DoneStatus::Completed
            };
            events.push(RunEvent::Agent(AgentEvent::Done { status }));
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

// Options come as `{ label, description }` objects, or plain strings.
fn parse_questions(input: &Value) -> Vec<UserQuestion> {
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|question| UserQuestion {
            question: question["question"].as_str().unwrap_or_default().to_owned(),
            header: question["header"].as_str().unwrap_or_default().to_owned(),
            options: question["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|option| match option.as_str() {
                    Some(label) => UserOption {
                        label: label.to_owned(),
                        description: String::new(),
                    },
                    None => UserOption {
                        label: option["label"].as_str().unwrap_or_default().to_owned(),
                        description: option["description"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    },
                })
                .collect(),
            multi_select: question["multiSelect"].as_bool().unwrap_or(false),
        })
        .collect()
}

// The tool's input plus `answers`, keyed by question text, as the CLI expects back.
fn with_answers(input: &Value, answers: &[String]) -> Value {
    let mut updated = input.as_object().cloned().unwrap_or_default();
    let by_question: serde_json::Map<String, Value> = input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .zip(answers)
        .filter_map(|(question, answer)| {
            Some((
                question["question"].as_str()?.to_owned(),
                Value::from(answer.as_str()),
            ))
        })
        .collect();
    updated.insert("answers".into(), Value::Object(by_question));
    Value::Object(updated)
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
    fn thinking_deltas_stream_as_reasoning() {
        let delta = json!({
            "type": "stream_event",
            "parent_tool_use_id": null,
            "event": { "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "hmm" } },
        });
        assert!(matches!(
            normalize(&delta).as_slice(),
            [RunEvent::Agent(AgentEvent::ReasoningDelta { text })] if text == "hmm"
        ));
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
    fn permission_requests_ask() {
        let request = json!({
            "type": "control_request",
            "request_id": "r1",
            "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } },
        });
        assert_eq!(permission_id(&request), Some("r1"));
        assert!(matches!(
            normalize(&request).as_slice(),
            [RunEvent::Agent(AgentEvent::PermissionRequest { id, tool, input })]
                if id == "r1" && tool == "Bash" && input["command"] == "ls"
        ));
    }

    #[test]
    fn other_control_requests_are_ignored() {
        let other = json!({ "type": "control_request", "request_id": "r2", "request": { "subtype": "hook_callback" } });
        assert_eq!(permission_id(&other), None);
        assert!(normalize(&other).is_empty());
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
    fn failed_results_end_failed() {
        let failed = json!({ "type": "result", "is_error": true, "result": "boom" });
        assert!(matches!(
            normalize(&failed).as_slice(),
            [
                RunEvent::Agent(AgentEvent::Error { .. }),
                RunEvent::Agent(AgentEvent::Done {
                    status: DoneStatus::Failed
                })
            ]
        ));
    }

    #[test]
    fn successful_results_end_completed() {
        let ok = json!({ "type": "result", "is_error": false, "result": "hi" });
        assert!(matches!(
            normalize(&ok).as_slice(),
            [RunEvent::Agent(AgentEvent::Done {
                status: DoneStatus::Completed
            })]
        ));
    }

    #[test]
    fn ask_user_question_becomes_questions() {
        let request = json!({
            "type": "control_request",
            "request_id": "r1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "input": { "questions": [
                    { "header": "DB", "question": "Which db?", "options": [{ "label": "SQLite", "description": "local" }, "Postgres"] },
                    { "question": "Extras?", "options": ["Auth", "Logs"], "multiSelect": true },
                ] },
            },
        });
        let events = normalize(&request);
        let [RunEvent::Agent(AgentEvent::Questions { id, questions })] = events.as_slice() else {
            panic!("expected questions");
        };
        assert_eq!(id, "r1");
        assert_eq!(questions[0].options[0].description, "local");
        assert_eq!(questions[0].options[1].label, "Postgres");
        assert!(questions[1].multi_select);
    }

    #[test]
    fn answers_are_keyed_by_question_text() {
        let input =
            json!({ "questions": [{ "question": "Which db?" }, { "question": "Extras?" }] });
        let updated = with_answers(&input, &["SQLite".into(), "Auth, Logs".into()]);
        assert_eq!(
            updated["answers"],
            json!({ "Which db?": "SQLite", "Extras?": "Auth, Logs" })
        );
        assert!(updated["questions"].is_array());
    }
}
