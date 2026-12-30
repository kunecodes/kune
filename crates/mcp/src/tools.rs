use std::{collections::HashSet, time::Duration};

use protocol::{
    ActionDetail, ActionRequest, ContentBlock, Effort, HarnessId, HarnessInfo, HostState, Item,
    ItemId, ItemKind, ItemStatus, RunConfig, Thread, ThreadId, ThreadStatus, Timestamp, ToolKind,
    file_mention,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::{ApprovalAsk, Backend, NewThread, Origin, SecretAsk, TOOL_TIMEOUT, computer};

const DEFAULT_READ_LIMIT: usize = 30;
const MAX_READ_LIMIT: usize = 200;
// Per message, in characters, so one long answer can't crowd out the rest.
const MAX_TEXT: usize = 4000;
// Of one entry read by its ID.
const MAX_WHOLE: usize = 50_000;

pub(crate) struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: fn() -> Value,
    pub read_only: bool,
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
            from `list_threads`, or yours. `from` reads on from an entry instead of the latest \
            ones; `item` gives one entry whole, a tool call with its input and output.",
        input_schema: read_thread_schema,
        read_only: true,
    },
    Tool {
        name: "list_agents",
        description: "The coding agents (harnesses) the user has turned on in Kune on this device: \
            each one's ID and name, whether it's installed, its default model, and its models with the effort \
            levels each takes. Check it before `start_thread` to pick a harness, model or effort.",
        input_schema: no_arguments,
        read_only: true,
    },
    Tool {
        name: "start_thread",
        description: "Starts a new Kune thread in your project with a coding agent (another \
            harness, or yours) and sends it `prompt`: to ask Codex for a review, say, or to hand \
            off part of the work. The user may have to approve it in Kune first. The thread works \
            on its own; call `wait_thread` with its ID for the answer. A thread started this way \
            can't start or message others.",
        input_schema: start_thread_schema,
        read_only: false,
    },
    Tool {
        name: "send_message",
        description: "Sends `text` to another Kune thread as its next message, like a follow-up \
            to a thread you started; then call `wait_thread` for the reply. Refused while that \
            thread is still working: wait for it first. Messaging a thread you didn't start may \
            need the user's approval.",
        input_schema: send_message_schema,
        read_only: false,
    },
    Tool {
        name: "wait_thread",
        description: "Waits for a Kune thread to finish its turn, then gives its status and latest \
            answer. With `until_done` it returns only once the thread has finished, however long \
            that takes: best when you have nothing else to do until then. Without it, it waits up \
            to `timeout` seconds; if the thread is still `running`, do other work and call it \
            again. `waiting` means it needs the user's approval in Kune, shown on your thread too: \
            keep calling it, it goes on once they answer. If you call it from a script that yields \
            while it runs, give it a long yield time and keep waiting on it: don't end your turn \
            before it answers.",
        input_schema: wait_thread_schema,
        read_only: true,
    },
    Tool {
        name: "stop_thread",
        description: "Stops the turn a Kune thread you started is working on, when it's going the \
            wrong way or no longer needed. Only for threads you started; needs no approval. What \
            it already did stays, and so does the thread: `send_message` can set it on the right \
            track.",
        input_schema: stop_thread_schema,
        read_only: false,
    },
    Tool {
        name: "show_image",
        description: "Shows the user an image file in your Kune thread, right where you call it: \
            a screenshot you took, a plot, a diagram. Use it when they'd want to see one: images \
            you only read or write don't show, but one your own image generation tool made \
            already does. PNG, JPEG, GIF, WebP or SVG (shown on white; embed \
            any images it uses), at most 10 MB, inside your thread's working folder. It keeps a \
            copy, so you can change or delete the file afterwards.",
        input_schema: show_image_schema,
        read_only: true,
    },
    Tool {
        name: "render_html",
        description: "Gives the user an HTML page you wrote: an interactive chart, a diagram, a \
            mockup, a small tool to try things in. It shows as a card in your Kune thread, right \
            where you call it, with a picture of the top of the page as it first looks; a click opens the page live beside the chat. Use it when seeing or \
            trying something beats reading about it, not for plain text. The page must be one \
            self-contained document: inline all CSS, JavaScript, images and data, as it has no \
            network and can't load CDNs or files. It opens in a panel about 400 to 700 pixels \
            wide, so make it responsive, and set your own background and text colors; \
            `prefers-color-scheme` follows the app's theme. At most about 1 MB. To change a page, \
            call this again with the whole new document.",
        input_schema: render_html_schema,
        read_only: true,
    },
    Tool {
        name: "request_secret",
        description: "Asks the user for a key, token or password, without its value showing up in \
            the chat. Always use it instead of asking for one in chat. They get a card with your \
            `label` and `reason` and a masked field; what they enter goes to a private file, and \
            you get only the file's `path`. Use the file inside commands, with the path in single \
            quotes: TOKEN=\"$(cat '<path>')\" some-cli login. Never print, log or copy the value, \
            never read the file on its own, and never write the value into the project: anything \
            you print ends up in the transcript. If a sandbox keeps a command from reading the \
            file, ask to run that command outside it. It's one line of text. The file is deleted \
            when your session ends, unless the user saved it to the project, so call this again \
            if it's gone. Fails if the user declines \
            or doesn't answer in time; don't ask again unless they say so.",
        input_schema: request_secret_schema,
        read_only: false,
    },
    Tool {
        name: "request_approval",
        description: "Asks the user for a yes before you do something that can't be undone or \
            that others will see: a deploy, a release, a payment, an email, deleting or changing \
            production data. They get a card with what you're about to do and a button that does \
            it, and it asks whatever your permissions are. Call it right before the action, and \
            put in `details` what they need to decide: where, how much, the exact command. One \
            call can cover several steps if the details list them all. Don't use it for \
            ordinary commands and edits, for what the user just told you to do in so many words, \
            or for questions with more than one answer. A yes covers only what the card says: if \
            anything changes, ask again. Fails if the user declines or doesn't answer in time: \
            then don't do it, not in another way either, and don't ask again unless they say so.",
        input_schema: request_approval_schema,
        read_only: false,
    },
];

const DEFAULT_WAIT: u64 = 30;
// For an agent with other work to do in between; `until_done` is for longer waits.
const MAX_WAIT: u64 = 50;
// Short of the agents' tool timeout, so a thread that never ends still gets them an answer.
const UNTIL_DONE: Duration = Duration::from_secs(TOOL_TIMEOUT.as_secs() - 60);
// For a stopped thread to wind down, so the reply says whether it has.
const STOP_WAIT: Duration = Duration::from_secs(10);

pub(crate) fn no_arguments() -> Value {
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
                    "How many of the latest entries (messages, tool calls, errors), or of those after `from`. Default {DEFAULT_READ_LIMIT}."
                ),
            },
            "from": {
                "type": "string",
                "description": "The ID of the entry to start at, itself included.",
            },
            "item": {
                "type": "string",
                "description": "The ID of the only entry to read, whole.",
            },
        },
        "required": ["id"],
    })
}

fn start_thread_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "harness": {
                "type": "string",
                "description": "The coding agent to run: `claude_code`, `codex`, `grok` or `ollama` (its ID or name).",
            },
            "prompt": { "type": "string", "description": "Its first message." },
            "model": {
                "type": "string",
                "description": "One of the harness's model IDs, as `list_agents` gives them; its default if left out.",
            },
            "effort": {
                "type": "string",
                "description": "One of the model's effort levels, as `list_agents` gives them; its default if left out.",
            },
            "title": {
                "type": "string",
                "description": "A short title for Kune's sidebar; the prompt's first line if left out.",
            },
            "worktree": {
                "type": "boolean",
                "description": "Run it in a git worktree of its own, on a new branch, instead of this thread's folder. Uncommitted changes aren't in it. Default false.",
            },
        },
        "required": ["harness", "prompt"],
    })
}

fn send_message_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "thread_id": { "type": "string", "description": "The thread's ID." },
            "text": { "type": "string", "description": "The message." },
        },
        "required": ["thread_id", "text"],
    })
}

fn wait_thread_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The thread's ID." },
            "timeout": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_WAIT,
                "description": format!(
                    "Seconds to wait at most; 0 only looks. Default {DEFAULT_WAIT}, at most {MAX_WAIT}."
                ),
            },
            "until_done": {
                "type": "boolean",
                "description": "Wait until the thread has finished, however long it takes; `timeout` is ignored. Default false.",
            },
        },
        "required": ["id"],
    })
}

fn stop_thread_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The ID of a thread you started." },
        },
        "required": ["id"],
    })
}

fn show_image_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "The image file: relative to your thread's working folder (`cwd` in `whoami`), or an absolute path inside it.",
            },
            "caption": {
                "type": "string",
                "description": "A short line shown under it, saying what it is.",
            },
        },
        "required": ["path"],
    })
}

fn render_html_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "description": "What the page is, in a few words, e.g. \"Build times by crate\".",
            },
            "html": {
                "type": "string",
                "description": "The whole HTML document.",
            },
        },
        "required": ["title", "html"],
    })
}

fn request_secret_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "label": {
                "type": "string",
                "description": "What you need, in a few words, e.g. \"Stripe API key\".",
            },
            "reason": {
                "type": "string",
                "description": "What it's for and where to find it, e.g. \"To run the webhook tests. Get it from the Stripe dashboard.\"",
            },
            "placeholder": {
                "type": "string",
                "description": "What the value looks like, shown in the empty field, e.g. \"sk_test_…\". Never a real value.",
            },
        },
        "required": ["label", "reason"],
    })
}

// The card shows all of these whole, so a longer one is refused rather than cut: the user would
// say yes to something they can't see.
const MAX_APPROVAL_TITLE: usize = 80;
const MAX_APPROVAL_TEXT: usize = 300;
const MAX_APPROVAL_ACTION: usize = 24;
const MAX_DETAILS: usize = 5;
const MAX_DETAIL_LABEL: usize = 20;

fn request_approval_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "maxLength": MAX_APPROVAL_TITLE,
                "description": "What you want to do, as a question, e.g. \"Drop the sessions table in production?\"",
            },
            "reason": {
                "type": "string",
                "maxLength": MAX_APPROVAL_TEXT,
                "description": "Why, in a sentence, e.g. \"Nothing has read it since the move to tokens.\"",
            },
            "details": {
                "type": "array",
                "maxItems": MAX_DETAILS,
                "description": "The facts to decide by, most important first. Leave out what the title says.",
                "items": {
                    "type": "object",
                    "properties": {
                        "label": {
                            "type": "string",
                            "maxLength": MAX_DETAIL_LABEL,
                            "description": "A word or two, e.g. \"Database\".",
                        },
                        "value": {
                            "type": "string",
                            "maxLength": MAX_APPROVAL_TEXT,
                            "description": "One line, e.g. \"acme_prod\". A command goes in exactly as you'll run it.",
                        },
                        "code": {
                            "type": "boolean",
                            "description": "Whether the value is a command, path or ID, shown in a monospace font. Default false.",
                        },
                    },
                    "required": ["label", "value"],
                },
            },
            "warning": {
                "type": "string",
                "maxLength": MAX_APPROVAL_TEXT,
                "description": "What can't be undone, in a sentence, e.g. \"Rows added since yesterday's backup can't be recovered.\" Leave it out if everything can.",
            },
            "action": {
                "type": "string",
                "maxLength": MAX_APPROVAL_ACTION,
                "description": "The button that says yes: a verb and what it's done to, e.g. \"Drop table\". Not \"Yes\" or \"Allow\".",
            },
        },
        "required": ["title", "reason", "action"],
    })
}

pub(crate) fn list(uses_computer: bool) -> Vec<Value> {
    let listed = |tool: &Tool| {
        json!({
            "name": tool.name,
            "description": tool.description,
            "inputSchema": (tool.input_schema)(),
            "annotations": { "readOnlyHint": tool.read_only },
        })
    };
    let mut tools: Vec<Value> = TOOLS.iter().map(listed).collect();
    if uses_computer {
        tools.extend(computer::TOOLS.iter().map(|tool| {
            let mut tool = listed(tool);
            // Claude Code would only tell the agent their names, and it would lose a step to
            // looking them up.
            tool["_meta"] = json!({ "anthropic/alwaysLoad": true });
            tool
        }));
    }
    tools
}

pub(crate) fn has(name: &str) -> bool {
    (TOOLS.iter().chain(computer::TOOLS)).any(|tool| tool.name == name)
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
        Ok(args) if computer::TOOLS.iter().any(|tool| tool.name == name) => {
            return match computer::call(backend, origin, name, &args).await {
                Ok(content) => json!({ "content": content, "isError": false }),
                Err(message) => failure(&message),
            };
        }
        Ok(args) => match name {
            "whoami" => whoami(backend, origin).await,
            "list_threads" => list_threads(backend, origin, &args).await,
            "read_thread" => read_thread(backend, &args).await,
            "list_agents" => list_agents(backend).await,
            "start_thread" => start_thread(backend, origin, &args).await,
            "send_message" => send_message(backend, origin, &args).await,
            "wait_thread" => wait_thread(backend, &args).await,
            "stop_thread" => stop_thread(backend, origin, &args).await,
            "show_image" => show_image(backend, origin, &args).await,
            "render_html" => render_html(&args),
            "request_secret" => request_secret(backend, origin, &args).await,
            "request_approval" => request_approval(backend, origin, &args).await,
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
    let whole: Option<ItemId> = args.optional("item")?;
    let from: Option<ItemId> = args.optional("from")?;
    let read: Vec<(ItemId, Value)> = (events.items.iter())
        .filter_map(|item| {
            let max = match whole == Some(item.id) {
                true => MAX_WHOLE,
                false => MAX_TEXT,
            };
            Some((item.id, entry(item, max)?))
        })
        .collect();
    let position = |id: ItemId| {
        (read.iter().position(|(of, _)| *of == id))
            .ok_or_else(|| format!("Thread {thread_id} has no entry {id}."))
    };
    let range = match (whole, from) {
        (Some(id), _) => position(id)?..position(id)? + 1,
        (None, Some(id)) => position(id)?..read.len().min(position(id)? + limit),
        (None, None) => read.len().saturating_sub(limit)..read.len(),
    };
    let mut entries: Vec<Value> = (read[range.clone()].iter())
        .map(|(_, entry)| entry.clone())
        .collect();
    if let Some(id) = whole
        && let Some(ItemKind::ToolCall(call)) =
            (events.items.iter().find(|item| item.id == id)).map(|item| &item.kind)
    {
        entries[0]["input"] = json!(clip(&call.input.to_string(), MAX_WHOLE));
        entries[0]["output"] = json!(call.output.as_deref().map(|text| clip(text, MAX_WHOLE)));
    }
    let mut summary = thread_summary(&state, thread);
    let project = (state.projects.iter()).find(|project| project.id == thread.project_id);
    summary["project"] = json!(project.map(|project| project.name.as_str()));
    Ok(json!({
        "thread": summary,
        "earlier": range.start,
        "later": read.len() - range.end,
        "entries": entries,
    }))
}

async fn list_agents(backend: &dyn Backend) -> Result<Value, String> {
    let state = host_state(backend).await?;
    let off = backend.harnesses_off().await;
    let agents: Vec<Value> = (state.harnesses.iter())
        .filter(|harness| !off.contains(&harness.id))
        .map(|harness| {
            let models: Vec<Value> = (harness.models.iter())
                .map(|model| {
                    json!({
                        "id": model.id,
                        "name": model.label,
                        "description": model.description,
                        "efforts": model.efforts,
                        "defaultEffort": model.default_effort(),
                    })
                })
                .collect();
            json!({
                "id": harness.id,
                "name": harness.name,
                "installed": harness.available,
                "defaultModel": harness.model(&RunConfig::default()).map(|model| &model.id),
                "models": models,
            })
        })
        .collect();
    Ok(json!({ "agents": agents }))
}

async fn start_thread(
    backend: &dyn Backend,
    origin: Origin,
    args: &Args<'_>,
) -> Result<Value, String> {
    let wanted: String = args.required("harness")?;
    let prompt: String = args.required("prompt")?;
    let model: Option<String> = args.optional("model")?;
    if prompt.trim().is_empty() {
        return Err("invalid argument prompt: it's empty".into());
    }
    let state = host_state(backend).await?;
    let harness = find_harness(&state, &backend.harnesses_off().await, &wanted)?;
    if let Some(model) = &model
        && !harness.models.is_empty()
        && !harness.models.iter().any(|m| m.id == *model)
    {
        let ids: Vec<&str> = harness.models.iter().map(|m| m.id.as_str()).collect();
        return Err(format!(
            "{} has no model {model}; it has: {}.",
            harness.name,
            ids.join(", ")
        ));
    }
    let effort = args
        .optional::<String>("effort")?
        .map(|effort| find_effort(harness, model.as_deref(), &effort))
        .transpose()?;
    let new = NewThread {
        harness: harness.id.clone(),
        model,
        effort,
        title: args.optional("title")?,
        prompt,
        worktree: args.optional("worktree")?.unwrap_or(false),
    };
    let thread = backend.start_thread(origin, new).await?;
    Ok(json!({
        "thread": thread_summary(&state, &thread),
        "next": "It's working on it: call wait_thread with its id for the answer.",
    }))
}

async fn send_message(
    backend: &dyn Backend,
    origin: Origin,
    args: &Args<'_>,
) -> Result<Value, String> {
    let thread_id: ThreadId = args.required("thread_id")?;
    let text: String = args.required("text")?;
    if text.trim().is_empty() {
        return Err("invalid argument text: it's empty".into());
    }
    backend.send_message(origin, thread_id, text).await?;
    let state = host_state(backend).await?;
    let thread = find_thread(&state, thread_id)?;
    Ok(json!({
        "thread": thread_summary(&state, thread),
        "next": "Sent: call wait_thread with its id for the reply.",
    }))
}

async fn wait_thread(backend: &dyn Backend, args: &Args<'_>) -> Result<Value, String> {
    let thread_id: ThreadId = args.required("id")?;
    let wait = if args.optional::<bool>("until_done")?.unwrap_or(false) {
        UNTIL_DONE
    } else {
        let timeout = args.optional::<u64>("timeout")?.unwrap_or(DEFAULT_WAIT);
        if timeout > MAX_WAIT {
            return Err(format!(
                "invalid argument timeout: at most {MAX_WAIT} seconds; pass until_done to wait \
                 until it finishes"
            ));
        }
        Duration::from_secs(timeout)
    };
    find_thread(&host_state(backend).await?, thread_id)?;
    backend.settle(thread_id, wait).await;
    let state = host_state(backend).await?;
    let thread = find_thread(&state, thread_id)?;
    let mut reply = json!({ "thread": thread_summary(&state, thread) });
    match thread.status {
        ThreadStatus::Running => {
            reply["next"] = json!("Still working: call wait_thread again.");
        }
        ThreadStatus::AwaitingApproval => {
            reply["next"] = json!(
                "It's waiting for the user to approve or answer something in Kune; if you \
                 started it, they see that on your thread too. Call wait_thread again: it goes \
                 on once they answer, no need to ask them to tell you."
            );
        }
        _ => {
            let events = (backend.thread(thread_id).await)
                .ok_or_else(|| format!("Couldn't read thread {thread_id}."))?;
            let (answer, error) = latest_answer(&events.items);
            reply["answer"] = json!(answer.map(|text| clip(text, MAX_TEXT)));
            if let Some(error) = error {
                reply["error"] = json!(clip(error, MAX_TEXT));
            }
        }
    }
    Ok(reply)
}

async fn stop_thread(
    backend: &dyn Backend,
    origin: Origin,
    args: &Args<'_>,
) -> Result<Value, String> {
    let thread_id: ThreadId = args.required("id")?;
    let stopping = backend.stop_thread(origin, thread_id).await?;
    if stopping {
        backend.settle(thread_id, STOP_WAIT).await;
    }
    let state = host_state(backend).await?;
    let thread = find_thread(&state, thread_id)?;
    let (result, next) = match (stopping, thread.status) {
        (false, _) => (
            "not_working",
            "It wasn't working, so there was nothing to stop.",
        ),
        (true, ThreadStatus::Running | ThreadStatus::AwaitingApproval) => (
            "stopping",
            "Asked it to stop, but it hasn't yet: call wait_thread to see when it has.",
        ),
        (true, _) => (
            "stopped",
            "Stopped. send_message can give it something else to do.",
        ),
    };
    Ok(json!({ "thread": thread_summary(&state, thread), "result": result, "next": next }))
}

async fn show_image(
    backend: &dyn Backend,
    origin: Origin,
    args: &Args<'_>,
) -> Result<Value, String> {
    let path: String = args.required("path")?;
    if path.trim().is_empty() {
        return Err("invalid argument path: it's empty".into());
    }
    let caption = args
        .optional::<String>("caption")?
        .map(|caption| clip(caption.trim(), MAX_TEXT))
        .filter(|caption| !caption.is_empty());
    let shown = backend.show_image(origin, path).await?;
    Ok(shown.answer(caption.as_deref()))
}

// The timeline takes the page from the call itself, so there's nothing for the host to do.
fn render_html(args: &Args<'_>) -> Result<Value, String> {
    for name in ["title", "html"] {
        if args.required::<String>(name)?.trim().is_empty() {
            return Err(format!("invalid argument {name}: it's empty"));
        }
    }
    Ok(json!({ "shown": "as a card in the thread; the user opens it when they want to" }))
}

async fn request_secret(
    backend: &dyn Backend,
    origin: Origin,
    args: &Args<'_>,
) -> Result<Value, String> {
    let text = |name: &str| {
        let text: String = args.required(name)?;
        match text.trim() {
            "" => Err(format!("invalid argument {name}: it's empty")),
            text => Ok(text.to_owned()),
        }
    };
    let secret = SecretAsk {
        label: text("label")?,
        reason: text("reason")?,
        placeholder: (args.optional::<String>("placeholder")?)
            .map(|placeholder| placeholder.trim().to_owned())
            .filter(|placeholder| !placeholder.is_empty()),
    };
    let path = backend.request_secret(origin, secret).await?;
    Ok(json!({ "path": path.to_string_lossy() }))
}

async fn request_approval(
    backend: &dyn Backend,
    origin: Origin,
    args: &Args<'_>,
) -> Result<Value, String> {
    let details: Vec<ActionDetail> = args.optional("details")?.unwrap_or_default();
    if details.len() > MAX_DETAILS {
        return Err(format!(
            "invalid argument details: at most {MAX_DETAILS}, so keep what matters most"
        ));
    }
    let details = (details.into_iter())
        .map(|detail| {
            Ok(ActionDetail {
                label: one_line("details", &detail.label, MAX_DETAIL_LABEL)?,
                value: one_line("details", &detail.value, MAX_APPROVAL_TEXT)?,
                code: detail.code,
            })
        })
        .collect::<Result<_, String>>()?;
    let warning = (args.optional::<String>("warning")?)
        .filter(|warning| !warning.trim().is_empty())
        .map(|warning| one_line("warning", &warning, MAX_APPROVAL_TEXT))
        .transpose()?;
    let text = |name: &str, max| one_line(name, &args.required::<String>(name)?, max);
    let ask = ApprovalAsk {
        title: text("title", MAX_APPROVAL_TITLE)?,
        reason: text("reason", MAX_APPROVAL_TEXT)?,
        action: ActionRequest {
            label: text("action", MAX_APPROVAL_ACTION)?,
            details,
            warning,
        },
    };
    backend.request_approval(origin, ask).await?;
    Ok(json!({ "approved": true }))
}

fn one_line(name: &str, text: &str, max: usize) -> Result<String, String> {
    let text = text.trim();
    let wrong = if text.is_empty() {
        "it's empty".to_owned()
    } else if text.chars().any(char::is_control) {
        format!("{text:?} must be one line")
    } else if text.chars().count() > max {
        format!("{text:?} is longer than {max} characters")
    } else {
        return Ok(text.to_owned());
    };
    Err(format!("invalid argument {name}: {wrong}"))
}

// The agent's last message, and the last error, since the user's last message.
fn latest_answer(items: &[Item]) -> (Option<&str>, Option<&str>) {
    let since = (items.iter())
        .rposition(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
        .map_or(0, |at| at + 1);
    let mut answer = None;
    let mut error = None;
    for item in &items[since..] {
        match &item.kind {
            ItemKind::AssistantMessage { text } if !text.trim().is_empty() => {
                answer = Some(text.as_str())
            }
            ItemKind::Error { message } => error = Some(message.as_str()),
            _ => {}
        }
    }
    (answer, error)
}

fn find_thread(state: &HostState, thread_id: ThreadId) -> Result<&Thread, String> {
    (state.threads.iter())
        .find(|thread| thread.id == thread_id)
        .ok_or_else(|| format!("No thread {thread_id} on this device."))
}

fn find_harness<'a>(
    state: &'a HostState,
    off: &HashSet<HarnessId>,
    wanted: &str,
) -> Result<&'a HarnessInfo, String> {
    let wanted = wanted.trim();
    let harness = (state.harnesses.iter())
        .find(|harness| harness.id.as_str() == wanted || harness.name.eq_ignore_ascii_case(wanted));
    match harness {
        Some(harness) if !harness.available => {
            Err(format!("{} isn't installed on this device.", harness.name))
        }
        Some(harness) if off.contains(&harness.id) => Err(format!(
            "{} is turned off. The user can turn it on in Kune's settings, under Providers.",
            harness.name
        )),
        Some(harness) => Ok(harness),
        None => {
            let known: Vec<String> = (state.harnesses.iter())
                .filter(|harness| harness.available && !off.contains(&harness.id))
                .map(|harness| format!("{} ({})", harness.id, harness.name))
                .collect();
            Err(format!(
                "No harness {wanted}; this device has: {}.",
                known.join(", ")
            ))
        }
    }
}

// Checked against the model the thread would run, the harness's default if none was asked for.
fn find_effort(harness: &HarnessInfo, model: Option<&str>, wanted: &str) -> Result<Effort, String> {
    let effort = Effort::parse(&wanted.trim().to_ascii_lowercase());
    let config = RunConfig {
        model: model.map(str::to_owned),
        ..RunConfig::default()
    };
    let Some(model) = harness.model(&config) else {
        return match effort {
            Effort::Unknown => Err(format!("No effort level {wanted}.")),
            effort => Ok(effort),
        };
    };
    if effort != Effort::Unknown && model.efforts.contains(&effort) {
        return Ok(effort);
    }
    if model.efforts.is_empty() {
        return Err(format!(
            "{} has no effort levels: leave out `effort`.",
            model.id
        ));
    }
    let levels: Vec<&str> = model.efforts.iter().map(|effort| effort.as_str()).collect();
    Err(format!(
        "{} has no effort level {wanted}; it has: {}.",
        model.id,
        levels.join(", ")
    ))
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

// One line of a thread as `read_thread` gives it, its text up to `max` characters; reasoning,
// compactions, handoffs, background ends and goal checks are left out. `host`'s handoffs point at these by their ID.
fn entry(item: &Item, max: usize) -> Option<Value> {
    let mut entry = match &item.kind {
        ItemKind::UserMessage { content } => {
            json!({ "type": "user", "text": clip(&user_text(content), max) })
        }
        ItemKind::AssistantMessage { text } => {
            json!({ "type": "assistant", "text": clip(text, max) })
        }
        ItemKind::Error { message } => json!({ "type": "error", "message": clip(message, max) }),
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
        ItemKind::Reasoning { .. }
        | ItemKind::Compaction(_)
        | ItemKind::Handoff(_)
        | ItemKind::BackgroundEnded(_)
        | ItemKind::GoalChecked(_)
        | ItemKind::Unknown => return None,
    };
    entry["id"] = json!(item.id);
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
            ContentBlock::FileRef { path, lines } => {
                text.push_str(&file_mention(path.as_str(), *lines));
            }
            ContentBlock::Skill { name } => text.push_str(&format!("[skill: {name}]")),
            // Not where its value is: that's for the agent it was given to.
            ContentBlock::Secret { name, .. } => text.push_str(&format!("[secret: {name}]")),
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

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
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
