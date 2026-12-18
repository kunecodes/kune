use serde_json::{Value, json};

use crate::{Backend, Origin};

struct Tool {
    name: &'static str,
    description: &'static str,
    input_schema: fn() -> Value,
    read_only: bool,
}

const TOOLS: &[Tool] = &[Tool {
    name: "whoami",
    description: "Which Kune thread you run in (its title, harness and model), its project and \
        working folder, and the device hosting it.",
    input_schema: no_arguments,
    read_only: true,
}];

fn no_arguments() -> Value {
    json!({ "type": "object", "properties": {} })
}

pub(crate) fn list() -> Vec<Value> {
    (TOOLS.iter())
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": (tool.input_schema)(),
                "annotations": { "readOnlyHint": tool.read_only },
            })
        })
        .collect()
}

pub(crate) fn has(name: &str) -> bool {
    TOOLS.iter().any(|tool| tool.name == name)
}

// A failed call is a result with `isError`, which the agent reads; not a JSON-RPC error.
pub(crate) async fn call(backend: &dyn Backend, origin: Origin, name: &str) -> Value {
    let result = match name {
        "whoami" => whoami(backend, origin).await,
        other => Err(format!("unknown tool: {other}")),
    };
    match result {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": pretty(&value) }],
            "structuredContent": value,
            "isError": false,
        }),
        Err(message) => json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true,
        }),
    }
}

async fn whoami(backend: &dyn Backend, origin: Origin) -> Result<Value, String> {
    let state = (backend.state().await).ok_or("Kune's host is stopping.")?;
    let thread = (state.threads.iter())
        .find(|thread| thread.id == origin.thread_id)
        .ok_or("This thread no longer exists.")?;
    let project = (state.projects.iter()).find(|project| project.id == thread.project_id);
    let harness = (state.harnesses.iter()).find(|harness| harness.id == thread.harness);
    let model = (thread.config.model.clone())
        .or_else(|| harness.and_then(|harness| harness.default_model.clone()));
    let cwd = match &thread.worktree {
        Some(worktree) => Some(worktree.path.as_str()),
        None => project.map(|project| project.root.as_str()),
    };
    let device = backend.device();
    Ok(json!({
        "thread": {
            "id": thread.id,
            "title": thread.title,
            "harness": harness.map_or(thread.harness.to_string(), |harness| harness.name.clone()),
            "model": model,
        },
        "sessionId": origin.session_id,
        "project": project.map(|project| json!({
            "id": project.id,
            "name": project.name,
            "root": project.root.as_str(),
        })),
        "worktree": thread.worktree.as_ref().map(|worktree| json!({
            "path": worktree.path.as_str(),
            "branch": worktree.branch,
        })),
        "cwd": cwd,
        "device": { "id": device.id, "name": device.name },
    }))
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}
