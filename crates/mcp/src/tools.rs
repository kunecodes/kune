use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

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

// A failed call, bad arguments included, is a result with `isError`, which the agent reads and
// can correct; not a JSON-RPC error.
pub(crate) async fn call(
    backend: &dyn Backend,
    origin: Origin,
    name: &str,
    arguments: Option<&Value>,
) -> Value {
    let result = match Args::new(arguments) {
        Ok(_args) => match name {
            "whoami" => whoami(backend, origin).await,
            other => Err(format!("unknown tool: {other}")),
        },
        Err(message) => Err(message),
    };
    match result {
        Ok(value) => success(value),
        Err(message) => failure(&message),
    }
}

fn success(value: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": pretty(&value) }],
        "structuredContent": value,
        "isError": false,
    })
}

fn failure(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

// A call's `arguments`; absent or null is the same as `{}`, and so is a null value.
pub(crate) struct Args<'a>(Option<&'a Map<String, Value>>);

#[allow(dead_code, reason = "no tool takes arguments yet")]
impl<'a> Args<'a> {
    pub(crate) fn new(arguments: Option<&'a Value>) -> Result<Self, String> {
        match arguments {
            None | Some(Value::Null) => Ok(Self(None)),
            Some(Value::Object(map)) => Ok(Self(Some(map))),
            Some(_) => Err("invalid arguments: expected an object".into()),
        }
    }

    pub(crate) fn required<T: DeserializeOwned>(&self, name: &str) -> Result<T, String> {
        self.optional(name)?
            .ok_or_else(|| format!("missing argument: {name}"))
    }

    pub(crate) fn optional<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, String> {
        let Some(value) = (self.0)
            .and_then(|map| map.get(name))
            .filter(|value| !value.is_null())
        else {
            return Ok(None);
        };
        T::deserialize(value)
            .map(Some)
            .map_err(|error| format!("invalid argument {name}: {error}"))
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
