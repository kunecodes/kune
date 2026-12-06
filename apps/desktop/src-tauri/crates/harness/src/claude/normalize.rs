use kune_proto::{AgentEvent, DoneStatus, UserOption, UserQuestion};
use serde_json::{Map, Value};

use crate::RunEvent;

pub fn permission_id(frame: &Value) -> Option<&str> {
    if frame["type"] == "control_request" && frame["request"]["subtype"] == "can_use_tool" {
        frame["request_id"].as_str()
    } else {
        None
    }
}

pub fn normalize(frame: &Value) -> Vec<RunEvent> {
    // Subagents' frames carry their parent's tool call id; only the main agent's are shown for now.
    let main = frame["parent_tool_use_id"].is_null();
    match frame["type"].as_str() {
        Some("system") if frame["subtype"] == "init" => frame["session_id"]
            .as_str()
            .map(|id| RunEvent::Session(id.to_owned()))
            .into_iter()
            .collect(),
        Some("stream_event") if main && frame["event"]["type"] == "content_block_delta" => {
            delta(&frame["event"]["delta"])
                .map(RunEvent::from)
                .into_iter()
                .collect()
        }
        // Text already came as deltas; whole messages only add their tool calls.
        Some("assistant") if main => content(frame, "tool_use")
            .filter_map(|block| {
                Some(RunEvent::from(AgentEvent::ToolCall {
                    id: block["id"].as_str()?.to_owned(),
                    name: block["name"].as_str()?.to_owned(),
                    input: block["input"].clone(),
                }))
            })
            .collect(),
        Some("user") if main => content(frame, "tool_result")
            .filter_map(|block| {
                Some(RunEvent::from(AgentEvent::ToolResult {
                    id: block["tool_use_id"].as_str()?.to_owned(),
                    output: result_text(&block["content"]),
                    is_error: block["is_error"].as_bool().unwrap_or(false),
                }))
            })
            .collect(),
        Some("control_request") => permission_id(frame)
            .map(|id| RunEvent::from(permission_request(id, &frame["request"])))
            .into_iter()
            .collect(),
        Some("result") => result(frame).into_iter().map(RunEvent::from).collect(),
        _ => Vec::new(),
    }
}

fn delta(delta: &Value) -> Option<AgentEvent> {
    let (field, event): (_, fn(String) -> AgentEvent) = match delta["type"].as_str()? {
        "text_delta" => ("text", |text| AgentEvent::TextDelta { text }),
        "thinking_delta" => ("thinking", |text| AgentEvent::ReasoningDelta { text }),
        _ => return None,
    };
    let text = delta[field].as_str().filter(|text| !text.is_empty())?;
    Some(event(text.to_owned()))
}

fn permission_request(id: &str, request: &Value) -> AgentEvent {
    if request["tool_name"] == "AskUserQuestion" {
        AgentEvent::Questions {
            id: id.to_owned(),
            questions: questions(&request["input"]),
        }
    } else {
        AgentEvent::PermissionRequest {
            id: id.to_owned(),
            tool: request["tool_name"].as_str().unwrap_or("tool").to_owned(),
            input: request["input"].clone(),
        }
    }
}

fn result(frame: &Value) -> Vec<AgentEvent> {
    if !frame["is_error"].as_bool().unwrap_or(false) {
        return vec![AgentEvent::Done {
            status: DoneStatus::Completed,
        }];
    }
    let message = frame["result"]
        .as_str()
        .or(frame["subtype"].as_str())
        .unwrap_or("claude failed")
        .to_owned();
    vec![
        AgentEvent::Error { message },
        AgentEvent::Done {
            status: DoneStatus::Failed,
        },
    ]
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn content<'a>(frame: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    items(&frame["message"]["content"]).filter(move |block| block["type"] == kind)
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

fn str_field(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

// Options come as `{ label, description }` objects, or plain strings.
fn questions(input: &Value) -> Vec<UserQuestion> {
    items(&input["questions"])
        .map(|question| UserQuestion {
            question: str_field(question, "question"),
            header: str_field(question, "header"),
            options: items(&question["options"])
                .map(|option| match option.as_str() {
                    Some(label) => UserOption {
                        label: label.to_owned(),
                        description: String::new(),
                    },
                    None => UserOption {
                        label: str_field(option, "label"),
                        description: str_field(option, "description"),
                    },
                })
                .collect(),
            multi_select: question["multiSelect"].as_bool().unwrap_or(false),
        })
        .collect()
}

// The tool's input plus `answers`, keyed by question text, as the CLI expects back.
pub fn with_answers(input: &Value, answers: &[String]) -> Value {
    let by_question: Map<String, Value> = items(&input["questions"])
        .zip(answers)
        .filter_map(|(question, answer)| {
            Some((
                question["question"].as_str()?.to_owned(),
                answer.as_str().into(),
            ))
        })
        .collect();
    let mut updated = input.as_object().cloned().unwrap_or_default();
    updated.insert("answers".into(), Value::Object(by_question));
    Value::Object(updated)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn agent_events(frames: &[Value]) -> Vec<AgentEvent> {
        frames
            .iter()
            .flat_map(normalize)
            .filter_map(|event| match event {
                RunEvent::Agent(event) => Some(event),
                RunEvent::Session(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_turn_transcript_becomes_agent_events() {
        let delta = |kind: &str, field: &str, text: &str| {
            json!({
                "type": "stream_event",
                "parent_tool_use_id": null,
                "event": { "type": "content_block_delta", "delta": { "type": kind, field: text } },
            })
        };
        let transcript = [
            json!({ "type": "system", "subtype": "init", "session_id": "s1" }),
            delta("thinking_delta", "thinking", "hmm"),
            delta("text_delta", "text", "reading it"),
            delta("text_delta", "text", ""),
            json!({
                "type": "assistant",
                "parent_tool_use_id": null,
                "message": { "content": [
                    { "type": "text", "text": "reading it" },
                    { "type": "tool_use", "id": "t1", "name": "Read", "input": { "file_path": "a.rs" } },
                ] },
            }),
            json!({
                "type": "assistant",
                "parent_tool_use_id": "t1",
                "message": { "content": [{ "type": "tool_use", "id": "t2", "name": "Grep", "input": {} }] },
            }),
            json!({ "type": "control_request", "request_id": "r0", "request": { "subtype": "hook_callback" } }),
            json!({
                "type": "control_request",
                "request_id": "r1",
                "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } },
            }),
            json!({
                "type": "user",
                "parent_tool_use_id": null,
                "message": { "content": [{
                    "type": "tool_result",
                    "tool_use_id": "t1",
                    "is_error": true,
                    "content": [{ "type": "text", "text": "no such file" }],
                }] },
            }),
            json!({ "type": "result", "is_error": false, "result": "done" }),
        ];

        assert!(
            matches!(normalize(&transcript[0]).as_slice(), [RunEvent::Session(id)] if id == "s1")
        );
        let events = agent_events(&transcript);
        assert!(
            matches!(
                events.as_slice(),
                [
                    AgentEvent::ReasoningDelta { text: thinking },
                    AgentEvent::TextDelta { text },
                    AgentEvent::ToolCall { id: call, name, input: call_input },
                    AgentEvent::PermissionRequest { id: request, tool, input: request_input },
                    AgentEvent::ToolResult { id: result, output, is_error: true },
                    AgentEvent::Done { status: DoneStatus::Completed },
                ] if thinking == "hmm"
                    && text == "reading it"
                    && call == "t1" && name == "Read" && call_input["file_path"] == "a.rs"
                    && request == "r1" && tool == "Bash" && request_input["command"] == "ls"
                    && result == "t1" && output == "no such file"
            ),
            "{events:?}"
        );

        let failed = json!({ "type": "result", "is_error": true, "result": "boom" });
        assert!(matches!(
            agent_events(&[failed]).as_slice(),
            [AgentEvent::Error { message }, AgentEvent::Done { status: DoneStatus::Failed }] if message == "boom"
        ));
    }
}
