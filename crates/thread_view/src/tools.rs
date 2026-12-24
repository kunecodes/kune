use std::ops::{AddAssign, Range};

use client::under;
use diff::Diff;
use protocol::{
    HarnessId, Item, ItemKind, ItemStatus, SubagentState, ThreadStatus, Timestamp, ToolCall,
    ToolKind,
};
use serde_json::Value;

use crate::attachments::ImageRef;

// Characters of a subagent's preview; wider than a row shows.
const PREVIEW: usize = 300;

/// Lines a call added and removed.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Change {
    pub added: usize,
    pub removed: usize,
}

impl AddAssign for Change {
    fn add_assign(&mut self, other: Self) {
        self.added += other.added;
        self.removed += other.removed;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tone {
    Pass,
    Fail,
}

/// The verb while running and once done: "Reading", "Read".
pub(crate) fn verbs(kind: ToolKind) -> (&'static str, &'static str) {
    match kind {
        ToolKind::Shell => ("Running", "Ran"),
        ToolKind::Read => ("Reading", "Read"),
        ToolKind::Edit => ("Editing", "Edited"),
        ToolKind::Write => ("Writing", "Wrote"),
        ToolKind::Search => ("Searching", "Searched"),
        ToolKind::Fetch => ("Fetching", "Fetched"),
        ToolKind::Task => ("Running agent", "Ran agent"),
        ToolKind::Question => ("Asking", "Asked"),
        ToolKind::Other => ("Calling", "Called"),
    }
}

// The `mcp` crate's `NAME`: the server the host gives every session.
const KUNE_TOOLS: &str = "mcp__kune__";

/// How a row reads for a call that has its own words instead of its kind's.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Wording {
    pub live: &'static str,
    pub done: &'static str,
    // Empty when the verb says it all.
    pub target: String,
}

/// `None` for anything but Kune's own tools; one without its own wording reads like any MCP
/// call, by its name.
pub(crate) fn kune_tool(call: &ToolCall) -> Option<Wording> {
    let tool = call.name.strip_prefix(KUNE_TOOLS)?;
    Some(match tool {
        "whoami" => Wording {
            live: "Looking up",
            done: "Looked up",
            target: "this thread".into(),
        },
        "list_threads" => Wording {
            live: "Looking at",
            done: "Looked at",
            target: match call.input.get("all").and_then(Value::as_bool) {
                Some(true) => "every thread".into(),
                _ => "the project's threads".into(),
            },
        },
        "read_thread" => Wording {
            live: "Reading",
            done: "Read",
            target: answered_title(call).unwrap_or_else(|| "a thread".into()),
        },
        "list_agents" => Wording {
            live: "Looking at",
            done: "Looked at",
            target: "the coding agents".into(),
        },
        "start_thread" => Wording {
            live: "Starting",
            done: "Started",
            target: answered_title(call).unwrap_or_else(|| {
                match harness_id(&call.input["harness"]) {
                    Some(id) if id == HarnessId::CLAUDE_CODE => "a Claude Code thread".into(),
                    Some(_) => "a Codex thread".into(),
                    None => "a thread".into(),
                }
            }),
        },
        "send_message" => Wording {
            live: "Messaging",
            done: "Messaged",
            target: answered_title(call).unwrap_or_else(|| "a thread".into()),
        },
        "wait_thread" => Wording {
            live: "Waiting for",
            done: "Waited for",
            target: answered_title(call).unwrap_or_else(|| "a thread".into()),
        },
        "stop_thread" => Wording {
            live: "Stopping",
            done: "Stopped",
            target: answered_title(call).unwrap_or_else(|| "a thread".into()),
        },
        // Once it's done, the image takes the row's place.
        "show_image" => Wording {
            live: "Showing",
            done: "Showed",
            target: path_of(call)
                .map(|path| split_path(&path, None).1)
                .unwrap_or_else(|| "an image".into()),
        },
        "request_secret" => Wording {
            live: "Asking for",
            done: "Asked for",
            target: (call.input.get("label").and_then(Value::as_str))
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .unwrap_or("a secret")
                .to_owned(),
        },
        "request_approval" => Wording {
            live: "Asking for approval",
            done: "Asked for approval",
            target: (call.input.get("title").and_then(Value::as_str))
                .map_or_else(String::new, |title| title.trim().to_owned()),
        },
        other => Wording {
            live: "Calling",
            done: "Called",
            target: other.to_owned(),
        },
    })
}

/// The image a `show_image` call put in the thread, or one Codex generated; `None` until it's
/// there, and for other items.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct ShownImage {
    pub image: ImageRef,
    pub name: String,
    pub caption: Option<String>,
    pub width: f32,
    pub height: f32,
}

pub(crate) fn shown_image(item: &Item) -> Option<ShownImage> {
    let ItemKind::ToolCall(call) = &item.kind else {
        return None;
    };
    let shows = call.name.strip_prefix(KUNE_TOOLS) == Some("show_image") || is_generation(call);
    if item.status != ItemStatus::Completed || !shows {
        return None;
    }
    let answer: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let image = &answer["image"];
    let side = |side: &Value| side.as_f64().filter(|side| *side >= 1.);
    Some(ShownImage {
        image: ImageRef::Stored(image["path"].as_str()?.into()),
        name: image["name"].as_str()?.to_owned(),
        caption: answer["caption"].as_str().map(str::to_owned),
        width: side(&image["width"])? as f32,
        height: side(&image["height"])? as f32,
    })
}

pub(crate) fn is_generation(call: &ToolCall) -> bool {
    call.tool == ToolKind::Other && call.name == "imageGeneration"
}

/// What Codex does itself rather than call a tool for; `None` for anything else.
pub(crate) fn codex_step(call: &ToolCall) -> Option<Wording> {
    if call.tool != ToolKind::Other {
        return None;
    }
    match call.name.as_str() {
        "sleep" => Some(Wording {
            live: "Sleeping for",
            done: "Slept for",
            target: duration(call.input["duration_ms"].as_i64()?),
        }),
        // Once it's done, the image takes the row's place.
        "imageGeneration" => Some(Wording {
            live: "Generating image",
            done: "Generated image",
            target: String::new(),
        }),
        _ => None,
    }
}

/// What `wait_thread` answered; `None` until it has answered readably.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Waited {
    pub harness: Option<HarnessId>,
    pub status: ThreadStatus,
    pub answer: Option<String>,
    pub error: Option<String>,
}

pub(crate) fn waited(call: &ToolCall) -> Option<Waited> {
    if call.name.strip_prefix(KUNE_TOOLS) != Some("wait_thread") {
        return None;
    }
    let answer: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let thread = answer.get("thread")?;
    let text = |value: &Value| {
        value
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    };
    Some(Waited {
        harness: harness_id(&thread["harness"]),
        status: thread_status(&thread["status"]),
        answer: text(&answer["answer"]),
        error: text(&answer["error"]),
    })
}

/// What `start_thread` or `send_message` sent the other thread, and who it went to (known from
/// the input for a thread being started, else once it has answered).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Sent {
    pub harness: Option<HarnessId>,
    pub agent: Option<String>,
    pub text: String,
}

pub(crate) fn sent(call: &ToolCall) -> Option<Sent> {
    let field = match call.name.strip_prefix(KUNE_TOOLS)? {
        "start_thread" => "prompt",
        "send_message" => "text",
        _ => return None,
    };
    let sent = str_field(call, field)?.trim();
    if sent.is_empty() {
        return None;
    }
    let answer: Option<Value> =
        (call.output.as_deref()).and_then(|output| serde_json::from_str(output.trim()).ok());
    let to = (answer.as_ref())
        .and_then(|answer| answer.get("thread"))
        .unwrap_or(&call.input);
    Some(Sent {
        harness: harness_id(&to["harness"]),
        agent: agent(to),
        text: sent.to_owned(),
    })
}

// "Codex · gpt-6-luna": a thread's harness and model, as much as it says.
fn agent(thread: &Value) -> Option<String> {
    let text = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let name = match harness_id(&thread["harness"]) {
        Some(id) if id == HarnessId::CLAUDE_CODE => Some("Claude Code".to_owned()),
        Some(id) if id == HarnessId::CODEX => Some("Codex".to_owned()),
        _ => text(&thread["harness"]),
    };
    match (name, text(&thread["model"])) {
        (Some(name), Some(model)) => Some(format!("{name} · {model}")),
        (name, model) => name.or(model),
    }
}

/// What `stop_thread` answered; `None` until it has answered readably.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Stopped {
    pub harness: Option<HarnessId>,
    pub agent: Option<String>,
    pub outcome: StopOutcome,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StopOutcome {
    Stopped,
    Stopping,
    NotWorking,
}

pub(crate) fn stopped(call: &ToolCall) -> Option<Stopped> {
    if call.name.strip_prefix(KUNE_TOOLS) != Some("stop_thread") {
        return None;
    }
    let answer: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let thread = answer.get("thread")?;
    Some(Stopped {
        harness: harness_id(&thread["harness"]),
        agent: agent(thread),
        outcome: match answer["result"].as_str() {
            Some("not_working") => StopOutcome::NotWorking,
            Some("stopping") => StopOutcome::Stopping,
            _ => StopOutcome::Stopped,
        },
    })
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ListedAgent {
    pub harness: Option<HarnessId>,
    pub name: String,
    pub installed: bool,
    pub models: Vec<ListedModel>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ListedModel {
    pub name: String,
    pub default: bool,
    // "low – max"; `None` when it takes none.
    pub efforts: Option<String>,
}

/// What `list_agents` answered; `None` until it has answered readably.
pub(crate) fn listed_agents(call: &ToolCall) -> Option<Vec<ListedAgent>> {
    if call.name.strip_prefix(KUNE_TOOLS) != Some("list_agents") {
        return None;
    }
    let answer: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let model = |model: &Value, default: Option<&str>| {
        let efforts: Vec<&str> = (model["efforts"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        ListedModel {
            name: text(&model["name"]),
            default: default.is_some() && model["id"].as_str() == default,
            efforts: match efforts.as_slice() {
                [] => None,
                [only] => Some((*only).to_owned()),
                [lowest, .., highest] => Some(format!("{lowest} – {highest}")),
            },
        }
    };
    let agents = (answer["agents"].as_array()?.iter())
        .map(|agent| ListedAgent {
            harness: harness_id(&agent["id"]),
            name: text(&agent["name"]),
            installed: agent["installed"] == true,
            models: (agent["models"].as_array().into_iter().flatten())
                .map(|listed| model(listed, agent["defaultModel"].as_str()))
                .collect(),
        })
        .collect();
    Some(agents)
}

fn thread_status(status: &Value) -> ThreadStatus {
    match status.as_str() {
        Some("running") => ThreadStatus::Running,
        Some("waiting") => ThreadStatus::AwaitingApproval,
        Some("errored") => ThreadStatus::Errored,
        _ => ThreadStatus::Idle,
    }
}

// The thread's title in a Kune tool's answer; none until it has answered.
fn answered_title(call: &ToolCall) -> Option<String> {
    let read: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let title = read["thread"]["title"].as_str()?.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ListedThread {
    pub title: String,
    pub status: ThreadStatus,
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
    pub branch: Option<String>,
    pub project: Option<String>,
    pub updated_at: Option<Timestamp>,
}

/// What `list_threads` answered, a row per thread; `None` until it has answered readably.
pub(crate) fn listed_threads(call: &ToolCall) -> Option<Vec<ListedThread>> {
    if call.name.strip_prefix(KUNE_TOOLS) != Some("list_threads") {
        return None;
    }
    let answer: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let text = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let threads = (answer["threads"].as_array()?.iter())
        .map(|thread| ListedThread {
            title: text(&thread["title"]).unwrap_or_else(|| "Untitled".into()),
            status: thread_status(&thread["status"]),
            harness: harness_id(&thread["harness"]),
            model: text(&thread["model"]),
            branch: text(&thread["worktree"]["branch"]),
            project: text(&thread["project"]),
            updated_at: (thread["updatedAt"].as_str())
                .and_then(|at| at.parse::<jiff::Timestamp>().ok())
                .map(|at| Timestamp(at.as_millisecond())),
        })
        .collect();
    Some(threads)
}

// Kune's tools name the harness for the agent (agents may pass its ID); its mark needs the ID.
fn harness_id(name: &Value) -> Option<HarnessId> {
    match name.as_str()?.trim().to_ascii_lowercase().as_str() {
        "claude code" | "claude_code" => Some(HarnessId::CLAUDE_CODE),
        "codex" => Some(HarnessId::CODEX),
        _ => None,
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ReadThread {
    pub harness: Option<HarnessId>,
    pub earlier: u64,
    pub entries: Vec<ReadEntry>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ReadEntry {
    pub kind: ReadKind,
    // "in progress", "failed", "interrupted"; `None` once completed.
    pub status: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ReadKind {
    User(String),
    Assistant(String),
    Edit(String),
    Tool {
        kind: ToolKind,
        name: String,
        title: String,
    },
    Error(String),
}

/// What `read_thread` answered; `None` until it has answered readably. Entries of a kind it
/// doesn't know are left out.
pub(crate) fn read_thread(call: &ToolCall) -> Option<ReadThread> {
    if call.name.strip_prefix(KUNE_TOOLS) != Some("read_thread") {
        return None;
    }
    let answer: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let entries = (answer["entries"].as_array()?.iter())
        .filter_map(|entry| {
            let kind = match entry["type"].as_str()? {
                "user" => ReadKind::User(text(&entry["text"])),
                "assistant" => ReadKind::Assistant(text(&entry["text"])),
                "edit" => ReadKind::Edit(text(&entry["file"])),
                "error" => ReadKind::Error(text(&entry["message"])),
                "tool" => {
                    let name = entry["name"].as_str().unwrap_or_default();
                    let title = text(&entry["title"]);
                    ReadKind::Tool {
                        kind: serde_json::from_value(entry["kind"].clone())
                            .unwrap_or(ToolKind::Other),
                        // A call with nothing to say titles itself by its name.
                        title: if title == name { String::new() } else { title },
                        name: tool_name(name),
                    }
                }
                _ => return None,
            };
            let status = entry["status"]
                .as_str()
                .map(|status| status.replace('_', " "));
            Some(ReadEntry { kind, status })
        })
        .collect();
    Some(ReadThread {
        harness: harness_id(&answer["thread"]["harness"]),
        earlier: answer["earlier"].as_u64().unwrap_or(0),
        entries,
    })
}

pub(crate) struct Fact {
    pub label: &'static str,
    pub value: String,
    pub mono: bool,
}

/// What `whoami` answered, a row per fact; `None` until it has answered readably.
pub(crate) fn whoami_facts(call: &ToolCall) -> Option<Vec<Fact>> {
    if call.name.strip_prefix(KUNE_TOOLS) != Some("whoami") {
        return None;
    }
    let me: Value = serde_json::from_str(call.output.as_deref()?.trim()).ok()?;
    let text = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let thread = &me["thread"];
    let agent = match (text(&thread["harness"]), text(&thread["model"])) {
        (Some(harness), Some(model)) => Some(format!("{harness} · {model}")),
        (harness, model) => harness.or(model),
    };
    let facts = [
        ("Thread", text(&thread["title"]), false),
        ("Agent", agent, false),
        ("Project", text(&me["project"]["name"]), false),
        ("Folder", text(&me["cwd"]), true),
        ("Branch", text(&me["worktree"]["branch"]), true),
        ("Device", text(&me["device"]["name"]), false),
        ("Thread ID", text(&thread["id"]), true),
        ("Session", text(&me["sessionId"]), true),
    ];
    let facts: Vec<Fact> = (facts.into_iter())
        .filter_map(|(label, value, mono)| {
            Some(Fact {
                label,
                value: value?,
                mono,
            })
        })
        .collect();
    (!facts.is_empty()).then_some(facts)
}

fn str_field<'a>(call: &'a ToolCall, field: &str) -> Option<&'a str> {
    call.input.get(field).and_then(Value::as_str)
}

pub(crate) fn path_of(call: &ToolCall) -> Option<String> {
    ["file_path", "notebook_path", "path"]
        .into_iter()
        .find_map(|field| str_field(call, field))
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

/// A command as its row shows it: its first line, without a leading `cd … &&`.
pub(crate) fn command(call: &ToolCall) -> String {
    let full = str_field(call, "command").unwrap_or(&call.title);
    let first = full.lines().next().unwrap_or_default().trim();
    let first = match first
        .strip_prefix("cd ")
        .and_then(|rest| rest.split_once("&&"))
    {
        Some((_, rest)) if !rest.trim().is_empty() => rest.trim(),
        _ => first,
    };
    let more = full.trim().lines().count().saturating_sub(1);
    match more {
        0 => first.to_owned(),
        _ => format!("{first} +{more} lines"),
    }
}

/// All of a command, for its card.
pub(crate) fn full_command(call: &ToolCall) -> &str {
    str_field(call, "command").unwrap_or(&call.title).trim()
}

/// A command in a word or two, for a row that names several: "cargo test", "git".
pub(crate) fn command_name(call: &ToolCall) -> String {
    let command = command(call);
    let is_variable = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let mut rest = command.trim();
    while let Some((word, after)) = rest.split_once(' ') {
        if !is_variable(word) {
            break;
        }
        rest = after.trim_start();
    }
    let quoted = (rest.strip_prefix('"')).and_then(|inner| inner.split_once('"'));
    let (program, rest) = match quoted {
        Some(split) => split,
        None => rest.split_once(' ').unwrap_or((rest, "")),
    };
    let ends = program.ends_with(';');
    let program = program.trim_end_matches(';');
    let program = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let program = program.strip_suffix(".exe").unwrap_or(program);
    let is_subcommand = |word: &&str| {
        word.starts_with(|c: char| c.is_ascii_alphabetic())
            && (word.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '_'))
    };
    match rest.split_whitespace().next().filter(is_subcommand) {
        Some(subcommand) if !ends => format!("{program} {subcommand}"),
        _ => program.to_owned(),
    }
}

/// Where a search looked, unless that's the whole project.
pub(crate) fn search_scope(call: &ToolCall, root: Option<&str>) -> Option<String> {
    let path = str_field(call, "path")?.replace('\\', "/");
    let path = path.trim_end_matches('/');
    let is_root = root.is_some_and(|root| {
        (root.replace('\\', "/").trim_end_matches('/')).eq_ignore_ascii_case(path)
    });
    if is_root || path.is_empty() || path == "." {
        return None;
    }
    let shown = root.and_then(|root| under(path, root));
    Some(format!("in {}", shown.as_deref().unwrap_or(path)))
}

// Inputs that say best what a call is about, the most telling first.
const TELLING: [&str; 10] = [
    "query",
    "title",
    "name",
    "url",
    "path",
    "file_path",
    "command",
    "message",
    "description",
    "prompt",
];

/// The one input that tells what a call is about, on one line; `None` when none stands out.
pub(crate) fn argument(call: &ToolCall) -> Option<String> {
    if call.tool != ToolKind::Other {
        return None;
    }
    let input = call.input.as_object()?;
    let telling = (TELLING.iter()).find_map(|field| input.get(*field)?.as_str());
    let text = telling.or_else(|| match input.len() {
        1 => input.values().next()?.as_str(),
        _ => None,
    })?;
    let start: String = text.chars().take(PREVIEW).collect();
    let line = start.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// A call's inputs by name, for tools without a form of their own.
pub(crate) fn fields(call: &ToolCall) -> Option<Vec<(String, String)>> {
    if call.tool != ToolKind::Other {
        return None;
    }
    let input = call.input.as_object().filter(|input| !input.is_empty())?;
    let fields = input.iter().map(|(name, value)| {
        let value = match value {
            Value::String(text) => text.trim().to_owned(),
            value => value.to_string(),
        };
        (name.clone(), value)
    });
    Some(fields.collect())
}

/// What a row names: the command, pattern, URL or tool.
pub(crate) fn title(call: &ToolCall) -> String {
    match call.tool {
        ToolKind::Shell => command(call),
        ToolKind::Search => {
            str_field(call, "pattern").map_or_else(|| call.title.clone(), str::to_owned)
        }
        ToolKind::Fetch => {
            let url = str_field(call, "url").unwrap_or(&call.title);
            (url.split_once("://").map_or(url, |(_, rest)| rest))
                .trim_end_matches('/')
                .to_owned()
        }
        ToolKind::Other => tool_name(&call.name),
        _ if call.title.is_empty() => call.name.clone(),
        _ => call.title.clone(),
    }
}

/// `mcp__server__tool` as "server · tool"; other names as they are.
fn tool_name(name: &str) -> String {
    match name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
    {
        Some((server, tool)) => format!("{server} · {tool}"),
        None => name.to_owned(),
    }
}

// The last thing a subagent said; while it works, what it does now.
pub(crate) fn subagent_preview(state: &SubagentState, root: Option<&str>) -> String {
    let running = state.subagent.is_running();
    let last = state.items.iter().rev().find_map(|item| match &item.kind {
        ItemKind::AssistantMessage { text } if !text.trim().is_empty() => Some(plain(text)),
        ItemKind::Error { message } => Some(plain(message)),
        ItemKind::Reasoning { .. } if running => Some("Thinking".to_owned()),
        ItemKind::ToolCall(call) if running => Some(step(call, item.status, root)),
        _ => None,
    });
    last.unwrap_or_else(|| {
        let text = match state.subagent.status {
            ItemStatus::InProgress => "Starting",
            ItemStatus::Completed => "Done",
            ItemStatus::Failed => "Failed",
            ItemStatus::Interrupted | ItemStatus::Unknown => "Stopped",
        };
        text.to_owned()
    })
}

// A call as its row words it, like "Reading main.rs".
fn step(call: &ToolCall, status: ItemStatus, root: Option<&str>) -> String {
    let (live, done, target) = match kune_tool(call).or_else(|| codex_step(call)) {
        Some(wording) => (wording.live, wording.done, wording.target),
        None => {
            let (live, done) = verbs(call.tool);
            let target = match (call.tool, path_of(call)) {
                (ToolKind::Read | ToolKind::Edit | ToolKind::Write, Some(path)) => {
                    split_path(&path, root).1
                }
                _ => title(call),
            };
            (live, done, target)
        }
    };
    let verb = match status {
        ItemStatus::InProgress => live,
        _ => done,
    };
    plain(&format!("{verb} {target}"))
}

// On one line, without the markdown that would show as its marks; only as much as a row fits.
fn plain(text: &str) -> String {
    let start: String = text.chars().take(PREVIEW).collect();
    let start = start.replace("**", "").replace('`', "");
    (start.split_whitespace().collect::<Vec<_>>()).join(" ")
}

/// What a row's copy button copies, with its tooltip.
pub(crate) fn copy_text(call: &ToolCall) -> Option<(&'static str, String)> {
    match call.tool {
        ToolKind::Read | ToolKind::Edit | ToolKind::Write => {
            path_of(call).map(|path| ("Copy path", path))
        }
        ToolKind::Shell => str_field(call, "command").map(|c| ("Copy command", c.to_owned())),
        ToolKind::Search => str_field(call, "pattern").map(|p| ("Copy pattern", p.to_owned())),
        ToolKind::Fetch => str_field(call, "url").map(|u| ("Copy URL", u.to_owned())),
        ToolKind::Task | ToolKind::Question | ToolKind::Other => None,
    }
}

/// What a call asked for, when its row cut it short.
pub(crate) fn invocation(call: &ToolCall) -> Option<String> {
    let text = match call.tool {
        ToolKind::Search => {
            let pattern = str_field(call, "pattern")?;
            match str_field(call, "path") {
                Some(path) => format!("{pattern}\nin {path}"),
                None => pattern.to_owned(),
            }
        }
        ToolKind::Fetch => {
            let url = str_field(call, "url")?;
            match str_field(call, "prompt") {
                Some(prompt) => format!("{url}\n{prompt}"),
                None => url.to_owned(),
            }
        }
        ToolKind::Task => str_field(call, "prompt")
            .or(str_field(call, "description"))?
            .to_owned(),
        ToolKind::Question => questions(call)?,
        _ => match &call.input {
            Value::Null => return None,
            Value::Object(map) if map.is_empty() => return None,
            input => serde_json::to_string_pretty(input).ok()?,
        },
    };
    (!text.trim().is_empty()).then_some(text)
}

pub(crate) struct Asked {
    pub question: String,
    // Each option's label, and whether it was picked.
    pub options: Vec<(String, bool)>,
    // The user's own words.
    pub own: Option<String>,
}

// A question call's questions with what was answered, from the `answers` the host keeps on
// its input (keyed by question; several picks joined with ", ").
pub(crate) fn asked(call: &ToolCall) -> Vec<Asked> {
    let Some(questions) = call.input.get("questions").and_then(Value::as_array) else {
        return Vec::new();
    };
    let answers = call.input.get("answers");
    questions
        .iter()
        .filter_map(|question| {
            let text = question.get("question")?.as_str()?.to_owned();
            let labels: Vec<&str> = (question.get("options").and_then(Value::as_array))
                .into_iter()
                .flatten()
                .filter_map(|option| option.get("label")?.as_str())
                .collect();
            let answer = answers
                .and_then(|answers| answers.get(&text))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let parts: Vec<&str> = match labels.contains(&answer) {
                true => vec![answer],
                false => answer.split(", ").filter(|p| !p.is_empty()).collect(),
            };
            let own: Vec<&str> = (parts.iter().copied())
                .filter(|part| !labels.contains(part))
                .collect();
            Some(Asked {
                options: (labels.iter())
                    .map(|label| (label.to_string(), parts.contains(label)))
                    .collect(),
                own: (!own.is_empty()).then(|| own.join(", ")),
                question: text,
            })
        })
        .collect()
}

// Each question with its options under it.
fn questions(call: &ToolCall) -> Option<String> {
    let questions = call.input.get("questions")?.as_array()?;
    let text: Vec<String> = (questions.iter())
        .filter_map(|question| {
            let mut lines = vec![question.get("question")?.as_str()?.to_owned()];
            let options = question.get("options").and_then(Value::as_array);
            lines.extend(
                (options.into_iter().flatten())
                    .filter_map(|option| option.get("label")?.as_str())
                    .map(|label| format!("  - {label}")),
            );
            Some(lines.join("\n"))
        })
        .collect();
    (!text.is_empty()).then(|| text.join("\n\n"))
}

/// "L120–236" for a read of part of a file.
pub(crate) fn read_start(call: &ToolCall) -> Option<u32> {
    let offset = call.input.get("offset").and_then(Value::as_u64)?;
    offset.try_into().ok()
}

pub(crate) fn read_range(call: &ToolCall) -> Option<String> {
    let offset = call.input.get("offset").and_then(Value::as_u64)?;
    Some(match call.input.get("limit").and_then(Value::as_u64) {
        Some(limit) if limit > 0 => format!("L{offset}–{}", offset + limit - 1),
        _ => format!("from L{offset}"),
    })
}

// What an edit or write replaced, as (old, new) pairs; a write replaces nothing.
fn edits(call: &ToolCall) -> Vec<(&str, &str)> {
    fn text<'a>(value: &'a Value, field: &str) -> &'a str {
        value.get(field).and_then(Value::as_str).unwrap_or_default()
    }
    let edit = |value| (text(value, "old_string"), text(value, "new_string"));
    match call.tool {
        ToolKind::Write => vec![("", text(&call.input, "content"))],
        ToolKind::Edit => match call.input.get("edits").and_then(Value::as_array) {
            Some(edits) => edits.iter().map(edit).collect(),
            None => vec![edit(&call.input)],
        },
        _ => Vec::new(),
    }
}

/// Lines an edit or write changed, from what the call asked for.
pub(crate) fn change(call: &ToolCall) -> Change {
    let mut total = Change::default();
    for (old, new) in edits(call) {
        let (added, removed) = diff::line_changes(old, new);
        total += Change { added, removed };
    }
    total
}

/// Whether a call's row opens onto its `diff`; a failed one says why instead.
pub(crate) fn has_diff(item: &Item, call: &ToolCall) -> bool {
    item.status != ItemStatus::Failed
        && (edits(call).into_iter()).any(|(old, new)| diff::differs(old, new))
}

pub(crate) fn diff(call: &ToolCall) -> Diff {
    let path = path_of(call).unwrap_or_default();
    match call.tool {
        ToolKind::Write => Diff::created(&path, str_field(call, "content").unwrap_or_default()),
        _ => Diff::snippets(&path, edits(call)),
    }
}

/// "3 files", "no matches": what a search found, from its output.
pub(crate) fn search_hits(output: &str) -> Option<String> {
    let first = output.lines().next()?.trim();
    if first.starts_with("No ") {
        return Some("no matches".to_owned());
    }
    if let Some(found) = first.strip_prefix("Found ") {
        let words: Vec<&str> = found.split_whitespace().take(2).collect();
        return Some(words.join(" "));
    }
    let count = output.lines().filter(|l| !l.trim().is_empty()).count();
    Some(plural(count, "result", "results"))
}

pub(crate) fn asks_for_secret(call: &ToolCall) -> bool {
    call.name.strip_prefix(KUNE_TOOLS) == Some("request_secret")
}

pub(crate) fn asks_for_approval(call: &ToolCall) -> bool {
    call.name.strip_prefix(KUNE_TOOLS) == Some("request_approval")
}

const DENIALS: [&str; 4] = [
    "The user denied this.",
    "The user declined.",
    "The user skipped these questions.",
    "doesn't want to proceed",
];

pub(crate) fn is_denied(output: Option<&str>) -> bool {
    output.is_some_and(|output| DENIALS.iter().any(|denial| output.contains(denial)))
}

/// A failed call's note: "exit 101" when its output starts with Claude's "Exit code 101".
pub(crate) fn failure(output: Option<&str>) -> String {
    output
        .and_then(|output| output.trim_start().strip_prefix("Exit code "))
        .and_then(|rest| rest.split_whitespace().next())
        .map_or_else(|| "failed".to_owned(), |code| format!("exit {code}"))
}

/// Whether an output line reads as a pass or a failure.
pub(crate) fn tone(line: &str) -> Option<Tone> {
    let trimmed = line.trim_start();
    let lower = trimmed.to_lowercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| trimmed.starts_with(p));
    if starts(&["✓", "√", "✔", "PASS"])
        || lower.starts_with("ok ")
        || lower.ends_with("... ok")
        || lower.starts_with("test result: ok")
    {
        return Some(Tone::Pass);
    }
    if starts(&["✗", "×", "✘", "FAIL"])
        || lower.ends_with("... failed")
        || lower.contains("error")
        || lower.contains("panicked")
    {
        return Some(Tone::Fail);
    }
    None
}

pub(crate) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "4s", "1m 5s", "2h 3m".
pub(crate) fn duration(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s / 60 % 60),
    }
}

/// How long a turn ran: from its first item (the user's message) to the last one finishing.
/// `work` is any range inside the turn.
pub(crate) fn turn_duration(items: &[Item], work: Range<usize>) -> Option<i64> {
    let turn = items.get(work.start)?.turn_id?;
    let same = |ix: &usize| items[*ix].turn_id == Some(turn);
    let first = (0..work.start)
        .rev()
        .take_while(same)
        .last()
        .unwrap_or(work.start);
    let end = (work.start..items.len()).take_while(same).map(|ix| {
        let item = &items[ix];
        item.completed_at.unwrap_or(item.created_at).0
    });
    Some(end.max()? - items[first].created_at.0)
}

/// A path as a row shows it: under `root` relative to it, split into its folder (with a
/// trailing slash) and name.
pub(crate) fn split_path(path: &str, root: Option<&str>) -> (String, String) {
    let path = path.replace('\\', "/");
    let relative = root.and_then(|root| under(&path, root)).unwrap_or(path);
    match relative.rsplit_once('/') {
        Some((dir, name)) => (format!("{dir}/"), name.to_owned()),
        None => (String::new(), relative),
    }
}

const PREVIEW_CHARS: usize = 120;

/// A thought's line: the heading it opens with (the latest while live), else its first
/// sentence.
pub(crate) fn thought_preview(text: &str, live: bool) -> Option<String> {
    let headings = text.lines().filter_map(|line| {
        let line = line.trim();
        let inner = line.strip_prefix("**")?.strip_suffix("**")?;
        (!inner.is_empty() && !inner.contains("**")).then_some(inner)
    });
    let mut headings = headings;
    let heading = if live {
        headings.next_back()
    } else {
        headings.next()
    };
    let plain: String = match heading {
        Some(heading) => heading.to_owned(),
        None => {
            let flat = text.replace("**", "").replace('`', "");
            let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
            match flat.find(['.', '?', '!']) {
                Some(end) => flat[..=end].to_owned(),
                None => flat,
            }
        }
    };
    let plain = plain.trim();
    if plain.is_empty() {
        return None;
    }
    Some(match plain.char_indices().nth(PREVIEW_CHARS) {
        Some((cut, _)) => format!("{}…", plain[..cut].trim_end()),
        None => plain.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(tool: ToolKind, name: &str, input: Value) -> ToolCall {
        ToolCall {
            name: name.into(),
            title: String::new(),
            tool,
            input,
            output: None,
        }
    }

    #[test]
    fn a_subagents_preview_is_what_it_does_then_what_it_said() {
        use protocol::{ItemId, SessionId, Subagent, TurnId};

        let session = SessionId::generate();
        let subagent = Subagent::new(ItemId::generate(), session, TurnId::generate());
        let mut state = SubagentState {
            subagent,
            items: Vec::new(),
        };
        let preview = |state: &SubagentState| subagent_preview(state, Some("/repo"));
        assert_eq!(preview(&state), "Starting");
        let add = |state: &mut SubagentState, status, kind| {
            let item = Item::new(session, Some(subagent.turn_id), status, kind);
            state.items.push(item);
        };
        let text = "**Found** it:\n\n- `main.rs`".into();
        let said = ItemKind::AssistantMessage { text };
        add(&mut state, ItemStatus::Completed, said);
        let read = call(
            ToolKind::Read,
            "Read",
            json!({ "file_path": "/repo/src/main.rs" }),
        );
        add(&mut state, ItemStatus::InProgress, ItemKind::ToolCall(read));
        assert_eq!(preview(&state), "Reading main.rs");
        state.items[1].status = ItemStatus::Completed;
        assert_eq!(preview(&state), "Read main.rs");
        state.subagent = subagent.finished(ItemStatus::Completed);
        assert_eq!(preview(&state), "Found it: - main.rs");
        state.items.clear();
        assert_eq!(preview(&state), "Done");
    }

    #[test]
    fn questions_show_what_was_picked() {
        let options = |labels: &[&str]| {
            let options: Vec<Value> = (labels.iter())
                .map(|label| json!({ "label": label }))
                .collect();
            options
        };
        let ask = call(
            ToolKind::Question,
            "AskUserQuestion",
            json!({
                "questions": [
                    { "question": "One?", "options": options(&["A", "B, C"]) },
                    { "question": "Many?", "options": options(&["X", "Y", "Z"]) },
                    { "question": "Skipped?", "options": options(&["P"]) },
                ],
                "answers": { "One?": "B, C", "Many?": "X, Z, my own" },
            }),
        );
        let asked = asked(&ask);
        let picked = |ix: usize| -> Vec<bool> { asked[ix].options.iter().map(|o| o.1).collect() };
        assert_eq!(picked(0), [false, true]);
        assert_eq!(asked[0].own, None);
        assert_eq!(picked(1), [true, false, true]);
        assert_eq!(asked[1].own.as_deref(), Some("my own"));
        assert_eq!(picked(2), [false]);
        assert_eq!(asked[2].own, None);
    }

    #[test]
    fn edits_count_every_edit() {
        let multi = call(
            ToolKind::Edit,
            "MultiEdit",
            json!({ "edits": [
                { "old_string": "a", "new_string": "b" },
                { "old_string": "c", "new_string": "c\nd" },
            ] }),
        );
        assert_eq!(
            change(&multi),
            Change {
                added: 2,
                removed: 1
            }
        );
        let write = call(ToolKind::Write, "Write", json!({ "content": "1\n2\n3\n" }));
        assert_eq!(
            change(&write),
            Change {
                added: 3,
                removed: 0
            }
        );
    }

    #[test]
    fn commands_drop_cd_and_count_extra_lines() {
        let cd = call(
            ToolKind::Shell,
            "Bash",
            json!({ "command": "cd /repo && cargo test" }),
        );
        assert_eq!(command(&cd), "cargo test");
        let multi = call(
            ToolKind::Shell,
            "Bash",
            json!({ "command": "set -e\nmake\nmake test" }),
        );
        assert_eq!(command(&multi), "set -e +2 lines");
    }

    #[test]
    fn command_names_are_the_program_and_its_subcommand() {
        let name = |command: &str| {
            command_name(&call(
                ToolKind::Shell,
                "Bash",
                json!({ "command": command }),
            ))
        };
        assert_eq!(name("cargo test -p thread_view"), "cargo test");
        assert_eq!(name("cd /repo && git status --short"), "git status");
        assert_eq!(name("bun scripts/dev.ts"), "bun");
        assert_eq!(name("RUST_LOG=debug CI=1 cargo run"), "cargo run");
        assert_eq!(name(r#""C:\Program Files\Git\git.exe" log -1"#), "git log");
        assert_eq!(name("./target/debug/kune.exe --help"), "kune");
        assert_eq!(name("ls; pwd"), "ls");
        assert_eq!(name("ls\npwd"), "ls");
        assert_eq!(name(""), "");
    }

    #[test]
    fn searches_say_where_unless_its_the_project() {
        let scope = |path: &str| {
            let search = call(
                ToolKind::Search,
                "Grep",
                json!({ "pattern": "x", "path": path }),
            );
            search_scope(&search, Some(r"C:\dev\kune"))
        };
        assert_eq!(scope(r"C:\dev\kune\crates\ui"), Some("in crates/ui".into()));
        assert_eq!(scope("crates/ui/"), Some("in crates/ui".into()));
        assert_eq!(scope("/etc"), Some("in /etc".into()));
        assert_eq!(scope(r"c:\dev\kune\"), None);
        assert_eq!(scope("."), None);
    }

    #[test]
    fn calls_show_their_telling_input() {
        let other = |input| call(ToolKind::Other, "mcp__github__search_issues", input);
        let issues = other(json!({ "page": 2, "query": "updater\n crash", "state": "open" }));
        assert_eq!(argument(&issues), Some("updater crash".into()));
        assert_eq!(
            fields(&issues),
            Some(vec![
                ("page".into(), "2".into()),
                ("query".into(), "updater\n crash".into()),
                ("state".into(), "open".into()),
            ])
        );
        assert_eq!(
            argument(&other(json!({ "task_id": "b3f2" }))),
            Some("b3f2".into())
        );
        assert_eq!(argument(&other(json!({ "a": "x", "b": "y" }))), None);
        assert_eq!(fields(&other(json!({}))), None);
    }

    #[test]
    fn notes_from_output() {
        assert_eq!(failure(Some("Exit code 101\nerror: …")), "exit 101");
        assert_eq!(failure(Some("boom")), "failed");
        assert!(is_denied(Some("The user denied this.")));
        assert!(is_denied(Some("The user declined.")));
        assert_eq!(
            search_hits("Found 3 files\na\nb\nc").as_deref(),
            Some("3 files")
        );
        assert_eq!(search_hits("No files found").as_deref(), Some("no matches"));
        assert_eq!(search_hits("a.rs\nb.rs\n").as_deref(), Some("2 results"));
        assert_eq!(tone("test a ... ok"), Some(Tone::Pass));
        assert_eq!(tone("error[E0425]: cannot find value"), Some(Tone::Fail));
        assert_eq!(tone("   Compiling ui"), None);
    }

    #[test]
    fn paths_split_under_the_root() {
        assert_eq!(
            split_path(r"C:\dev\kune\crates\ui\src\lib.rs", Some(r"C:\dev\kune")),
            ("crates/ui/src/".to_owned(), "lib.rs".to_owned())
        );
        assert_eq!(
            split_path("/etc/hosts", Some("/home/me/kune")),
            ("/etc/".to_owned(), "hosts".to_owned())
        );
        assert_eq!(
            split_path("README.md", None),
            (String::new(), "README.md".to_owned())
        );
    }

    #[test]
    fn names_and_previews() {
        assert_eq!(tool_name("mcp__github__get_me"), "github · get_me");
        let whoami = kune_tool(&call(ToolKind::Other, "mcp__kune__whoami", json!({}))).unwrap();
        assert_eq!(
            (whoami.done, whoami.target.as_str()),
            ("Looked up", "this thread")
        );
        let list = call(
            ToolKind::Other,
            "mcp__kune__list_threads",
            json!({ "all": true }),
        );
        let list = kune_tool(&list).unwrap();
        assert_eq!(
            (list.done, list.target.as_str()),
            ("Looked at", "every thread")
        );
        let mut read = call(
            ToolKind::Other,
            "mcp__kune__read_thread",
            json!({ "id": "x" }),
        );
        assert_eq!(kune_tool(&read).unwrap().target, "a thread");
        read.output = Some(json!({ "thread": { "title": "Fix the relay" } }).to_string());
        assert_eq!(kune_tool(&read).unwrap().target, "Fix the relay");
        let input = json!({ "harness": "codex", "prompt": "Review" });
        let mut started = call(ToolKind::Other, "mcp__kune__start_thread", input);
        assert_eq!(kune_tool(&started).unwrap().target, "a Codex thread");
        started.output = Some(json!({ "thread": { "title": "Review" } }).to_string());
        let started = kune_tool(&started).unwrap();
        assert_eq!(
            (started.done, started.target.as_str()),
            ("Started", "Review")
        );
        let wait = call(
            ToolKind::Other,
            "mcp__kune__wait_thread",
            json!({ "id": "x" }),
        );
        assert_eq!(kune_tool(&wait).unwrap().live, "Waiting for");
        let agents = call(ToolKind::Other, "mcp__kune__list_agents", json!({}));
        assert_eq!(kune_tool(&agents).unwrap().target, "the coding agents");
        let mut stop = call(
            ToolKind::Other,
            "mcp__kune__stop_thread",
            json!({ "id": "x" }),
        );
        assert_eq!(kune_tool(&stop).unwrap().live, "Stopping");
        stop.output = Some(json!({ "thread": { "title": "Review" } }).to_string());
        assert_eq!(kune_tool(&stop).unwrap().target, "Review");
        let input = json!({ "label": "Stripe API key", "reason": "To run the webhook tests." });
        let secret = call(ToolKind::Other, "mcp__kune__request_secret", input);
        assert!(asks_for_secret(&secret));
        let secret = kune_tool(&secret).unwrap();
        assert_eq!(
            (secret.live, secret.target.as_str()),
            ("Asking for", "Stripe API key")
        );
        let input = json!({ "title": "Drop the table?", "reason": "r", "action": "Drop table" });
        let approval = call(ToolKind::Other, "mcp__kune__request_approval", input);
        assert!(asks_for_approval(&approval) && !asks_for_secret(&approval));
        let approval = kune_tool(&approval).unwrap();
        assert_eq!(
            (approval.done, approval.target.as_str()),
            ("Asked for approval", "Drop the table?")
        );
        let later = kune_tool(&call(ToolKind::Other, "mcp__kune__later", json!({}))).unwrap();
        assert_eq!((later.done, later.target.as_str()), ("Called", "later"));
        assert_eq!(
            kune_tool(&call(ToolKind::Other, "mcp__github__get_me", json!({}))),
            None
        );
        assert_eq!(duration(4_200), "4s");
        assert_eq!(duration(65_000), "1m 5s");
        let thought = "**Mapping it**\n\nThe row is inline.\n\n**Then this**";
        assert_eq!(
            thought_preview(thought, false).as_deref(),
            Some("Mapping it")
        );
        assert_eq!(thought_preview(thought, true).as_deref(), Some("Then this"));
        assert_eq!(
            thought_preview("First this. Then that.", false).as_deref(),
            Some("First this.")
        );
    }

    #[test]
    fn list_threads_reads_as_rows() {
        let mut list = call(ToolKind::Other, "mcp__kune__list_threads", json!({}));
        assert!(listed_threads(&list).is_none(), "no answer yet");
        let answer = json!({ "threads": [
            {
                "title": "Fix the relay",
                "harness": "Codex",
                "model": "gpt-6-luna",
                "status": "waiting",
                "worktree": { "path": "/src/relay", "branch": "relay" },
                "updatedAt": "2027-01-15T08:00:00Z",
                "project": "kune",
            },
            { "title": "", "harness": "Other", "status": "idle", "worktree": null },
        ]});
        list.output = Some(answer.to_string());
        let threads = listed_threads(&list).unwrap();
        assert_eq!(
            threads[0],
            ListedThread {
                title: "Fix the relay".into(),
                status: ThreadStatus::AwaitingApproval,
                harness: Some(HarnessId::CODEX),
                model: Some("gpt-6-luna".into()),
                branch: Some("relay".into()),
                project: Some("kune".into()),
                updated_at: Some(Timestamp(1_800_000_000_000)),
            }
        );
        assert_eq!(threads[1].title, "Untitled");
        assert_eq!(
            (threads[1].harness.clone(), threads[1].branch.clone()),
            (None, None)
        );

        list.output = Some(json!({ "threads": [] }).to_string());
        assert_eq!(listed_threads(&list), Some(Vec::new()));
        list.output = Some("not json".into());
        assert!(listed_threads(&list).is_none());
    }

    #[test]
    fn read_thread_reads_as_a_transcript() {
        let mut read = call(
            ToolKind::Other,
            "mcp__kune__read_thread",
            json!({ "id": "x" }),
        );
        assert!(super::read_thread(&read).is_none(), "no answer yet");
        let answer = json!({
            "thread": { "title": "Fix the relay", "harness": "Claude Code" },
            "earlier": 4,
            "entries": [
                { "type": "user", "text": "look at @src/relay.rs" },
                { "type": "assistant", "text": "On it." },
                { "type": "edit", "file": "src/relay.rs" },
                { "type": "tool", "kind": "shell", "name": "Bash", "title": "cargo test", "status": "in_progress" },
                { "type": "tool", "kind": "later", "name": "mcp__github__get_me", "title": "mcp__github__get_me" },
                { "type": "error", "message": "Overloaded" },
                { "type": "later" },
            ],
        });
        read.output = Some(answer.to_string());
        let read = super::read_thread(&read).unwrap();
        assert_eq!(read.harness, Some(HarnessId::CLAUDE_CODE));
        assert_eq!(read.earlier, 4);
        let kinds: Vec<ReadKind> = read.entries.iter().map(|e| e.kind.clone()).collect();
        assert_eq!(
            kinds,
            [
                ReadKind::User("look at @src/relay.rs".into()),
                ReadKind::Assistant("On it.".into()),
                ReadKind::Edit("src/relay.rs".into()),
                ReadKind::Tool {
                    kind: ToolKind::Shell,
                    name: "Bash".into(),
                    title: "cargo test".into(),
                },
                ReadKind::Tool {
                    kind: ToolKind::Other,
                    name: "github · get_me".into(),
                    title: String::new(),
                },
                ReadKind::Error("Overloaded".into()),
            ]
        );
        assert_eq!(read.entries[3].status.as_deref(), Some("in progress"));
        assert_eq!(read.entries[0].status, None);
    }

    #[test]
    fn wait_thread_reads_as_its_answer() {
        let mut wait = call(
            ToolKind::Other,
            "mcp__kune__wait_thread",
            json!({ "id": "x" }),
        );
        assert!(waited(&wait).is_none(), "no answer yet");
        let answer = json!({
            "thread": { "title": "Review", "harness": "Codex", "status": "errored" },
            "answer": "Looks good.",
            "error": "Overloaded",
        });
        wait.output = Some(answer.to_string());
        assert_eq!(
            waited(&wait),
            Some(Waited {
                harness: Some(HarnessId::CODEX),
                status: ThreadStatus::Errored,
                answer: Some("Looks good.".into()),
                error: Some("Overloaded".into()),
            })
        );
        let running = json!({ "thread": { "status": "running" }, "next": "Still working" });
        wait.output = Some(running.to_string());
        let running = waited(&wait).unwrap();
        assert_eq!(
            (running.status, running.answer),
            (ThreadStatus::Running, None)
        );
    }

    #[test]
    fn list_agents_reads_as_agents_and_models() {
        let mut list = call(ToolKind::Other, "mcp__kune__list_agents", json!({}));
        assert!(listed_agents(&list).is_none(), "no answer yet");
        let answer = json!({ "agents": [
            {
                "id": "claude_code", "name": "Claude Code", "installed": true,
                "defaultModel": "opus",
                "models": [
                    { "id": "opus", "name": "Opus", "efforts": ["low", "high", "max"] },
                    { "id": "haiku", "name": "Haiku", "efforts": [] },
                ],
            },
            { "id": "codex", "name": "Codex", "installed": false, "defaultModel": null, "models": [] },
        ]});
        list.output = Some(answer.to_string());
        let model = |name: &str, default, efforts: Option<&str>| ListedModel {
            name: name.into(),
            default,
            efforts: efforts.map(str::to_owned),
        };
        assert_eq!(
            listed_agents(&list).unwrap(),
            [
                ListedAgent {
                    harness: Some(HarnessId::CLAUDE_CODE),
                    name: "Claude Code".into(),
                    installed: true,
                    models: vec![
                        model("Opus", true, Some("low – max")),
                        model("Haiku", false, None),
                    ],
                },
                ListedAgent {
                    harness: Some(HarnessId::CODEX),
                    name: "Codex".into(),
                    installed: false,
                    models: Vec::new(),
                },
            ]
        );
        list.output = Some("not json".into());
        assert!(listed_agents(&list).is_none());
    }

    #[test]
    fn stop_thread_reads_as_its_outcome() {
        let mut stop = call(
            ToolKind::Other,
            "mcp__kune__stop_thread",
            json!({ "id": "x" }),
        );
        assert!(stopped(&stop).is_none(), "no answer yet");
        for (result, outcome) in [
            ("stopped", StopOutcome::Stopped),
            ("stopping", StopOutcome::Stopping),
            ("not_working", StopOutcome::NotWorking),
        ] {
            let thread = json!({ "harness": "Codex", "model": "gpt-6-luna" });
            stop.output = Some(json!({ "thread": thread, "result": result }).to_string());
            assert_eq!(
                stopped(&stop),
                Some(Stopped {
                    harness: Some(HarnessId::CODEX),
                    agent: Some("Codex · gpt-6-luna".into()),
                    outcome,
                })
            );
        }
    }

    #[test]
    fn sent_messages_read_as_text() {
        let input = json!({ "harness": "codex", "title": "Review", "prompt": "Review it.\n" });
        let mut start = call(ToolKind::Other, "mcp__kune__start_thread", input);
        let started = |agent: &str| Sent {
            harness: Some(HarnessId::CODEX),
            agent: Some(agent.into()),
            text: "Review it.".into(),
        };
        assert_eq!(sent(&start), Some(started("Codex")), "no answer yet");
        let answer = json!({ "thread": { "harness": "Codex", "model": "gpt-6-luna" } });
        start.output = Some(answer.to_string());
        assert_eq!(sent(&start), Some(started("Codex · gpt-6-luna")));
        start.output = Some("The user declined.".into());
        assert_eq!(sent(&start), Some(started("Codex")));

        let input = json!({ "thread_id": "x", "text": "Ping" });
        let mut message = call(ToolKind::Other, "mcp__kune__send_message", input);
        let unanswered = sent(&message).unwrap();
        assert_eq!((unanswered.agent, unanswered.text), (None, "Ping".into()));
        message.output = Some(answer.to_string());
        assert_eq!(sent(&message).unwrap().harness, Some(HarnessId::CODEX));

        let wait = call(ToolKind::Other, "mcp__kune__wait_thread", json!({}));
        assert!(sent(&wait).is_none());
    }

    #[test]
    fn show_image_reads_as_its_image() {
        let input = json!({ "path": r"shots\home.png" });
        let call = call(ToolKind::Other, "mcp__kune__show_image", input);
        assert_eq!(kune_tool(&call).unwrap().target, "home.png");
        let item = |status, output: Option<Value>| {
            let call = ToolCall {
                output: output.map(|output| output.to_string()),
                ..call.clone()
            };
            let session = protocol::SessionId::generate();
            Item::new(session, None, status, ItemKind::ToolCall(call))
        };
        let answer = |width| {
            json!({
                "image": { "name": "home.png", "path": "/kept/home.png", "width": width, "height": 480 },
                "caption": "Home",
            })
        };
        assert_eq!(shown_image(&item(ItemStatus::InProgress, None)), None);
        assert_eq!(
            shown_image(&item(ItemStatus::Failed, Some(answer(640)))),
            None
        );
        assert_eq!(
            shown_image(&item(ItemStatus::Completed, Some(answer(0)))),
            None
        );
        assert_eq!(
            shown_image(&item(ItemStatus::Completed, Some(answer(640)))),
            Some(ShownImage {
                image: ImageRef::Stored("/kept/home.png".into()),
                name: "home.png".into(),
                caption: Some("Home".into()),
                width: 640.,
                height: 480.,
            })
        );

        let mut generated = item(ItemStatus::Completed, Some(answer(640)));
        let ItemKind::ToolCall(call) = &mut generated.kind else {
            unreachable!();
        };
        call.name = "imageGeneration".into();
        assert_eq!(shown_image(&generated).unwrap().name, "home.png");
        let ItemKind::ToolCall(call) = &mut generated.kind else {
            unreachable!();
        };
        call.output = Some("/codex/fox.png".into());
        assert_eq!(shown_image(&generated), None, "the host has no copy");
    }

    #[test]
    fn whoami_reads_as_facts() {
        let mut whoami = call(ToolKind::Other, "mcp__kune__whoami", json!({}));
        assert!(whoami_facts(&whoami).is_none(), "no answer yet");
        let answer = json!({
            "thread": { "id": "t1", "title": "Fix it", "harness": "Claude Code", "model": "haiku" },
            "sessionId": "s1",
            "project": { "id": "p1", "name": "kune", "root": "/src/kune" },
            "worktree": null,
            "cwd": "/src/kune",
            "device": { "id": "d1", "name": "Studio" },
        });
        whoami.output = Some(answer.to_string());
        let found = whoami_facts(&whoami).unwrap();
        let facts: Vec<(&str, &str)> = (found.iter())
            .map(|fact| (fact.label, fact.value.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                ("Thread", "Fix it"),
                ("Agent", "Claude Code · haiku"),
                ("Project", "kune"),
                ("Folder", "/src/kune"),
                ("Device", "Studio"),
                ("Thread ID", "t1"),
                ("Session", "s1"),
            ]
        );
        whoami.output = Some("not json".into());
        assert!(whoami_facts(&whoami).is_none());
    }

    #[test]
    fn codex_steps_have_their_own_words() {
        let sleep = call(ToolKind::Other, "sleep", json!({ "duration_ms": 10_000 }));
        assert_eq!(codex_step(&sleep).unwrap().target, "10s");
        let unknown = call(ToolKind::Other, "sleep", json!({}));
        assert_eq!(codex_step(&unknown), None);
        let image = call(ToolKind::Other, "imageGeneration", json!({}));
        assert_eq!(codex_step(&image).unwrap().live, "Generating image");
        assert_eq!(codex_step(&call(ToolKind::Shell, "sleep", json!({}))), None);
    }
}
