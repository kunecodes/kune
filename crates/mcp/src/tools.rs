use protocol::{
    ContentBlock, HostState, Item, ItemKind, ItemStatus, Thread, ThreadId, ThreadStatus, Timestamp,
    ToolKind,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::{Backend, Origin};

const DEFAULT_READ_LIMIT: usize = 30;
const MAX_READ_LIMIT: usize = 200;
// Per message, in characters, so one long answer can't crowd out the rest.
const MAX_TEXT: usize = 4000;

struct Tool {
    name: &'static str,
    description: &'static str,
    input_schema: fn() -> Value,
    read_only: bool,
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "whoami",
        description: "Which Kune thread you run in (its title, harness and model), its project and \
            working folder, and the device hosting it.",
        input_schema: no_arguments,
        read_only: true,
    },
    Tool {
        name: "list_threads",
        description: "The other Kune threads in your project, or with `all` every thread on this \
            device: each one's ID, title, harness (the coding agent), model, status (running, \
            waiting for the user, idle or errored), worktree and branch, and when it was last \
            updated, most recent first. Check it to see what other agents are working on before \
            touching the same files.",
        input_schema: list_threads_schema,
        read_only: true,
    },
    Tool {
        name: "read_thread",
        description: "Another Kune thread's latest conversation, oldest first: the user's and the \
            agent's messages, a line per tool call or edited file, and errors. Takes a thread ID \
            from `list_threads`.",
        input_schema: read_thread_schema,
        read_only: true,
    },
];

fn no_arguments() -> Value {
    json!({ "type": "object", "properties": {} })
}

fn list_threads_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "all": {
                "type": "boolean",
                "description": "Every thread on this device, not only your project's. Default false.",
            },
        },
    })
}

fn read_thread_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The thread's ID." },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": MAX_READ_LIMIT,
                "description": format!(
                    "How many of the latest entries (messages, tool calls, errors). Default {DEFAULT_READ_LIMIT}."
                ),
            },
        },
        "required": ["id"],
    })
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
        Ok(args) => match name {
            "whoami" => whoami(backend, origin).await,
            "list_threads" => list_threads(backend, origin, &args).await,
            "read_thread" => read_thread(backend, &args).await,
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

async fn host_state(backend: &dyn Backend) -> Result<HostState, String> {
    (backend.state().await).ok_or_else(|| "Kune's host is stopping.".into())
}

fn own_thread(state: &HostState, origin: Origin) -> Result<&Thread, String> {
    (state.threads.iter())
        .find(|thread| thread.id == origin.thread_id)
        .ok_or_else(|| "This thread no longer exists.".into())
}

async fn whoami(backend: &dyn Backend, origin: Origin) -> Result<Value, String> {
    let state = host_state(backend).await?;
    let thread = own_thread(&state, origin)?;
    let project = (state.projects.iter()).find(|project| project.id == thread.project_id);
    let cwd = match &thread.worktree {
        Some(worktree) => Some(worktree.path.as_str()),
        None => project.map(|project| project.root.as_str()),
    };
    let device = backend.device();
    Ok(json!({
        "thread": {
            "id": thread.id,
            "title": thread.title,
            "harness": harness_name(&state, thread),
            "model": model(&state, thread),
        },
        "sessionId": origin.session_id,
        "project": project.map(|project| json!({
            "id": project.id,
            "name": project.name,
            "root": project.root.as_str(),
        })),
        "worktree": worktree(thread),
        "cwd": cwd,
        "device": { "id": device.id, "name": device.name },
    }))
}

async fn list_threads(
    backend: &dyn Backend,
    origin: Origin,
    args: &Args<'_>,
) -> Result<Value, String> {
    let all = args.optional::<bool>("all")?.unwrap_or(false);
    let state = host_state(backend).await?;
    let project_id = (!all)
        .then(|| own_thread(&state, origin).map(|thread| thread.project_id))
        .transpose()?;
    let mut threads: Vec<&Thread> = (state.threads.iter())
        .filter(|thread| thread.id != origin.thread_id && !thread.archived)
        .filter(|thread| project_id.is_none_or(|id| thread.project_id == id))
        .collect();
    threads.sort_by_key(|thread| std::cmp::Reverse(thread.updated_at));
    let threads: Vec<Value> = (threads.into_iter())
        .map(|thread| {
            let mut entry = thread_summary(&state, thread);
            if all {
                let project =
                    (state.projects.iter()).find(|project| project.id == thread.project_id);
                entry["project"] = json!(project.map(|project| project.name.as_str()));
            }
            entry["updatedAt"] = json!(time(thread.updated_at));
            entry
        })
        .collect();
    Ok(json!({ "threads": threads }))
}

async fn read_thread(backend: &dyn Backend, args: &Args<'_>) -> Result<Value, String> {
    let thread_id: ThreadId = args.required("id")?;
    let limit = args
        .optional::<usize>("limit")?
        .unwrap_or(DEFAULT_READ_LIMIT);
    if !(1..=MAX_READ_LIMIT).contains(&limit) {
        return Err(format!(
            "invalid argument limit: expected 1 to {MAX_READ_LIMIT}"
        ));
    }
    let state = host_state(backend).await?;
    let thread = (state.threads.iter())
        .find(|thread| thread.id == thread_id)
        .ok_or_else(|| format!("No thread {thread_id} on this device."))?;
    let events = (backend.thread(thread_id).await)
        .ok_or_else(|| format!("Couldn't read thread {thread_id}."))?;
    let entries: Vec<Value> = events.items.iter().filter_map(entry).collect();
    let earlier = entries.len().saturating_sub(limit);
    let mut summary = thread_summary(&state, thread);
    let project = (state.projects.iter()).find(|project| project.id == thread.project_id);
    summary["project"] = json!(project.map(|project| project.name.as_str()));
    Ok(json!({
        "thread": summary,
        "earlier": earlier,
        "entries": &entries[earlier..],
    }))
}

fn thread_summary(state: &HostState, thread: &Thread) -> Value {
    json!({
        "id": thread.id,
        "title": thread.title,
        "harness": harness_name(state, thread),
        "model": model(state, thread),
        "status": status(thread.status),
        "worktree": worktree(thread),
    })
}

// One line of a thread as `read_thread` gives it; reasoning and compactions are left out.
fn entry(item: &Item) -> Option<Value> {
    let mut entry = match &item.kind {
        ItemKind::UserMessage { content } => {
            json!({ "type": "user", "text": clip(&user_text(content)) })
        }
        ItemKind::AssistantMessage { text } => json!({ "type": "assistant", "text": clip(text) }),
        ItemKind::Error { message } => json!({ "type": "error", "message": clip(message) }),
        ItemKind::ToolCall(call) => {
            let file = matches!(call.tool, ToolKind::Edit | ToolKind::Write)
                .then(|| {
                    (call
                        .input
                        .get("file_path")
                        .or_else(|| call.input.get("notebook_path")))
                    .and_then(Value::as_str)
                })
                .flatten();
            match file {
                Some(file) => json!({ "type": "edit", "file": file }),
                None => json!({
                    "type": "tool",
                    "kind": call.tool,
                    "name": call.name,
                    "title": call.title,
                }),
            }
        }
        ItemKind::Reasoning { .. } | ItemKind::Compaction(_) | ItemKind::Unknown => return None,
    };
    if item.status != ItemStatus::Completed {
        entry["status"] = json!(item.status);
    }
    Some(entry)
}

// As the agent got it: file references and skills inline, back-to-back texts on their own lines.
fn user_text(content: &[ContentBlock]) -> String {
    let mut text = String::new();
    let mut separate = false;
    for block in content {
        match block {
            ContentBlock::Text { text: part } => {
                if separate {
                    text.push('\n');
                }
                text.push_str(part);
                separate = true;
                continue;
            }
            ContentBlock::FileRef { path } => text.push_str(&format!("@{path}")),
            ContentBlock::Skill { name } => text.push_str(&format!("[skill: {name}]")),
            ContentBlock::Image { .. } => text.push_str("[image]"),
            ContentBlock::Attachment(attachment) => {
                text.push_str(&format!("[attachment: {}]", attachment.name));
            }
            ContentBlock::Unknown => {}
        }
        separate = false;
    }
    text
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn harness_name(state: &HostState, thread: &Thread) -> String {
    (state.harnesses.iter())
        .find(|harness| harness.id == thread.harness)
        .map_or_else(
            || thread.harness.to_string(),
            |harness| harness.name.clone(),
        )
}

// The thread's pick, else its harness's default.
fn model(state: &HostState, thread: &Thread) -> Option<String> {
    thread.config.model.clone().or_else(|| {
        (state.harnesses.iter())
            .find(|harness| harness.id == thread.harness)
            .and_then(|harness| harness.default_model.clone())
    })
}

fn worktree(thread: &Thread) -> Value {
    json!(thread.worktree.as_ref().map(|worktree| json!({
        "path": worktree.path.as_str(),
        "branch": worktree.branch,
    })))
}

fn status(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "idle",
        ThreadStatus::Running => "running",
        ThreadStatus::AwaitingApproval => "waiting",
        ThreadStatus::Errored => "errored",
        ThreadStatus::Unknown => "unknown",
    }
}

// RFC 3339 in UTC, to the second.
fn time(timestamp: Timestamp) -> Option<String> {
    let time = jiff::Timestamp::from_millisecond(timestamp.0).ok()?;
    Some(time.round(jiff::Unit::Second).ok()?.to_string())
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}
