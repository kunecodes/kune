use std::ops::{AddAssign, Range};

use client::under;
use diff::Diff;
use html_page::Page;
use protocol::{
    HarnessId, Item, ItemKind, ItemStatus, SubagentState, ThreadStatus, Timestamp, ToolCall,
    ToolKind,
};
use serde_json::Value;

use crate::{attachments::ImageRef, blocks::is_plumbing, mcp, output};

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
                    Some(id) if id == HarnessId::GROK => "a Grok thread".into(),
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
        // Once it's done, the page's card takes the row's place.
        "render_html" => Wording {
            live: "Making",
            done: "Made",
            target: (str_field(call, "title").map(str::trim))
                .filter(|title| !title.is_empty())
                .unwrap_or("a page")
                .to_owned(),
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
        "list_windows" => Wording {
            live: "Looking at",
            done: "Looked at",
            target: "the open windows".into(),
        },
        "open_app" => Wording {
            live: "Opening",
            done: "Opened",
            target: match (&call.output, call.input.get("app").and_then(Value::as_str)) {
                (None, Some(app)) => app.trim().to_owned(),
                _ => used_app(call),
            },
        },
        "read_window" => Wording {
            live: "Reading",
            done: "Read",
            target: used_app(call),
        },
        "screenshot_window" => Wording {
            live: "Looking at",
            done: "Looked at",
            target: used_app(call),
        },
        "use_window" => {
            let (live, done) = use_verbs(call);
            Wording {
                live,
                done,
                target: used_app(call),
            }
        }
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

/// Whether it made a page: a finished `render_html` call.
pub(crate) fn is_page(item: &Item) -> bool {
    matches!(&item.kind, ItemKind::ToolCall(call)
        if item.status == ItemStatus::Completed
            && call.name.strip_prefix(KUNE_TOOLS) == Some("render_html")
            && str_field(call, "title").is_some()
            && str_field(call, "html").is_some())
}

pub(crate) fn shown_page(item: &Item) -> Option<Page> {
    let ItemKind::ToolCall(call) = &item.kind else {
        return None;
    };
    if !is_page(item) {
        return None;
    }
    Some(Page {
        key: item.id.to_string().into(),
        title: str_field(call, "title")?.trim().to_owned().into(),
        html: str_field(call, "html")?.to_owned().into(),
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

// Claude Code's `WebSearch`, or Codex's `webSearch` when it isn't opening or searching a page.
// By name, since older threads have Claude's as `ToolKind::Other`.
fn web_query(call: &ToolCall) -> Option<&str> {
    match call.name.as_str() {
        "WebSearch" => str_field(call, "query"),
        "webSearch" if call.tool == ToolKind::Search && call.input.get("path").is_none() => {
            str_field(call, "pattern")
        }
        _ => None,
    }
    .filter(|query| !query.trim().is_empty())
}

pub(crate) fn web_search(call: &ToolCall) -> Option<Wording> {
    web_query(call).map(|query| Wording {
        live: "Searching the web for",
        done: "Searched the web for",
        target: one_line(query),
    })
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
        Some(id) if id == HarnessId::GROK => Some("Grok".to_owned()),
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
        "grok" => Some(HarnessId::GROK),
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
    let first = without_cd(full.lines().next().unwrap_or_default());
    let more = full.trim().lines().count().saturating_sub(1);
    match more {
        0 => first.to_owned(),
        _ => format!("{first} +{more} lines"),
    }
}

fn without_cd(line: &str) -> &str {
    let line = line.trim();
    match (line.strip_prefix("cd ")).and_then(|rest| rest.split_once("&&")) {
        Some((_, rest)) if !rest.trim().is_empty() => rest.trim(),
        _ => line,
    }
}

/// The whole command, for its card.
pub(crate) fn whole_command(call: &ToolCall) -> &str {
    str_field(call, "command").unwrap_or(&call.title).trim()
}

/// What a command is for, in the agent's words. Claude Code sends that with most.
pub(crate) fn purpose(call: &ToolCall) -> Option<String> {
    (str_field(call, "description").filter(|_| call.tool == ToolKind::Shell))
        .map(one_line)
        .filter(|purpose| !purpose.is_empty())
}

// Programs that say what they do in their next word.
const WITH_SUBCOMMANDS: [&str; 17] = [
    "bun",
    "cargo",
    "deno",
    "docker",
    "dotnet",
    "gh",
    "git",
    "go",
    "kubectl",
    "npm",
    "npx",
    "pip",
    "pnpm",
    "rustup",
    "terraform",
    "uv",
    "yarn",
];

/// A command in a word or two: "cargo test", "rg".
pub(crate) fn program(call: &ToolCall) -> Option<String> {
    let line = (whole_command(call).lines().map(without_cd))
        .find(|line| !line.is_empty() && !line.starts_with('#'))?;
    let is_setting = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let mut words = line
        .split_whitespace()
        .skip_while(|word| *word == "&" || is_setting(word));
    let first = words.next()?.trim_matches(['"', '\'', '(', ';']);
    let name = first.rsplit(['/', '\\']).next()?;
    let mut program = name.strip_suffix(".exe").unwrap_or(name).to_owned();
    if WITH_SUBCOMMANDS.contains(&program.as_str()) {
        let is_plain = |word: &&str| {
            let word_like = |c: char| c.is_ascii_alphanumeric() || "-_:".contains(c);
            !word.starts_with('-') && word.chars().all(word_like)
        };
        let mut plain = words.take_while(is_plain);
        let subcommand = plain.next();
        let script = plain.next().filter(|_| subcommand == Some("run"));
        for word in subcommand.into_iter().chain(script) {
            program.push(' ');
            program.push_str(word);
        }
    }
    (!program.is_empty()).then_some(program)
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

pub(crate) fn is_mcp(name: &str) -> bool {
    name.starts_with("mcp__")
}

// The server and tool of `mcp__server__tool`.
pub(crate) fn mcp_name(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("mcp__")?.split_once("__")
}

/// `mcp__server__tool` as "server · tool"; other names as they are.
fn tool_name(name: &str) -> String {
    match mcp_name(name) {
        Some((server, tool)) => format!("{server} · {tool}"),
        None => name.to_owned(),
    }
}

// Input fields that say what a call was about, the most telling first.
const TELLING: [&str; 20] = [
    "query",
    "url",
    "uri",
    "path",
    "file_path",
    "filename",
    "title",
    "name",
    "summary",
    "description",
    "element",
    "command",
    "text",
    "message",
    "prompt",
    "code",
    "function",
    "script",
    "skill",
    "key",
];

/// What a call that's shown by its tool's name was about, from its input. An MCP call without
/// a telling field gives all its plain ones.
pub(crate) fn detail(call: &ToolCall) -> Option<String> {
    if call.tool != ToolKind::Other {
        return None;
    }
    let telling = telling(call);
    if telling.is_some() || !is_mcp(&call.name) {
        return telling;
    }
    let fields: Vec<String> = (call.input.as_object()?.iter())
        .filter_map(|(field, value)| match value {
            Value::String(text) if !text.trim().is_empty() => Some(format!("{field}: {text}")),
            Value::Number(_) | Value::Bool(_) => Some(format!("{field}: {value}")),
            _ => None,
        })
        .collect();
    (!fields.is_empty()).then(|| one_line(&fields.join(", ")))
}

pub(crate) fn telling(call: &ToolCall) -> Option<String> {
    (TELLING.into_iter())
        .filter_map(|field| str_field(call, field))
        .map(one_line)
        .find(|text| !text.is_empty())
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

/// The words of a call that doesn't read by its kind.
pub(crate) fn own_wording(call: &ToolCall) -> Option<Wording> {
    kune_tool(call)
        .or_else(|| codex_step(call))
        .or_else(|| web_search(call))
}

/// What a running item does, in a few words, for the row under its turn.
pub(crate) fn doing(item: &Item, root: Option<&str>) -> Option<String> {
    match &item.kind {
        ItemKind::Reasoning { .. } => Some("Thinking".to_owned()),
        ItemKind::ToolCall(call) if !is_plumbing(call) => Some(match program(call) {
            Some(program) if call.tool == ToolKind::Shell && purpose(call).is_none() => {
                format!("Running {program}")
            }
            _ => step(call, item.status, root),
        }),
        _ => None,
    }
}

// A call as its row words it, like "Reading main.rs".
fn step(call: &ToolCall, status: ItemStatus, root: Option<&str>) -> String {
    if let Some(purpose) = purpose(call) {
        return plain(&purpose);
    }
    if let Some(mcp) = mcp::mcp_call(call).filter(|_| own_wording(call).is_none()) {
        let verb = match status {
            ItemStatus::InProgress => mcp.live,
            _ => mcp.done,
        };
        let detail = mcp.detail.unwrap_or_default();
        return plain(&format!("{verb} {} {detail}", mcp.target));
    }
    let (live, done, target) = match own_wording(call) {
        Some(wording) => (wording.live, wording.done, wording.target),
        None => {
            let (live, done) = verbs(call.tool);
            let target = match (call.tool, path_of(call)) {
                (ToolKind::Read | ToolKind::Edit | ToolKind::Write, Some(path)) => {
                    split_path(&path, root).1
                }
                _ => match detail(call) {
                    Some(detail) => format!("{} {detail}", title(call)),
                    None => title(call),
                },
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
    one_line(&start.replace("**", "").replace('`', ""))
}

pub(crate) fn one_line(text: &str) -> String {
    let start: String = text.chars().take(PREVIEW).collect();
    (start.split_whitespace().collect::<Vec<_>>()).join(" ")
}

/// What a row's copy button copies, with its tooltip.
pub(crate) fn copy_text(call: &ToolCall) -> Option<(&'static str, String)> {
    if let Some(query) = web_query(call) {
        return Some(("Copy query", query.to_owned()));
    }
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
    if let Some(query) = web_query(call) {
        return Some(query.to_owned());
    }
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
        && (output::has_read_lines(call)
            || (edits(call).into_iter()).any(|(old, new)| diff::differs(old, new)))
}

/// What an edit or write changed, or the lines a read gave the agent.
pub(crate) fn diff(call: &ToolCall) -> Diff {
    let path = path_of(call).unwrap_or_default();
    if let Some((first, lines)) = output::read_lines(call) {
        return Diff::excerpt(&path, &lines, first);
    }
    match call.tool {
        ToolKind::Write => Diff::created(&path, str_field(call, "content").unwrap_or_default()),
        _ => Diff::snippets(&path, edits(call)),
    }
}

/// "3 files", "no matches": what a search found, from its output.
pub(crate) fn search_hits(call: &ToolCall) -> Option<String> {
    let output = call.output.as_deref()?;
    if web_query(call).is_some() {
        return web_answer(call).map(|found| plural(found.pages.len(), "result", "results"));
    }
    if call.tool != ToolKind::Search {
        return None;
    }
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

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct WebPage {
    pub title: String,
    pub url: String,
    pub site: String,
    // The site's own page. Its icon is loaded from here, so a site isn't told what was found.
    pub home: String,
}

/// What a web search found; `None` until it has answered readably.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct WebAnswer {
    pub pages: Vec<WebPage>,
    // Markdown.
    pub summary: Option<String>,
}

// Claude Code answers with the query, the pages as JSON on a line starting "Links: ", a summary,
// and a reminder to the agent to name its sources.
pub(crate) fn web_answer(call: &ToolCall) -> Option<WebAnswer> {
    web_query(call)?;
    let output = call.output.as_deref()?;
    let output = output
        .rsplit_once("\nREMINDER: ")
        .map_or(output, |(answer, _)| answer);
    let mut lists = 0;
    let mut pages = Vec::new();
    let mut summary = Vec::new();
    for line in output.lines() {
        let list = (line.strip_prefix("Links: "))
            .and_then(|list| serde_json::from_str::<Vec<Value>>(list.trim()).ok());
        match list {
            Some(list) => {
                lists += 1;
                pages.extend(list.iter().filter_map(web_page));
            }
            None if lists > 0 => summary.push(line),
            None => {}
        }
    }
    let summary = summary.join("\n").trim().to_owned();
    (lists > 0).then_some(WebAnswer {
        pages,
        summary: (!summary.is_empty()).then_some(summary),
    })
}

fn web_page(page: &Value) -> Option<WebPage> {
    let url = page["url"].as_str()?;
    let rest = (url.strip_prefix("https://")).or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let site = host.strip_prefix("www.").unwrap_or(host);
    let title = page["title"].as_str().map(one_line).unwrap_or_default();
    Some(WebPage {
        title: if title.is_empty() {
            site.to_owned()
        } else {
            title
        },
        url: url.to_owned(),
        site: site.to_owned(),
        home: format!("https://{host}/"),
    })
}

pub(crate) fn uses_apps(call: &ToolCall) -> bool {
    matches!(
        call.name.strip_prefix(KUNE_TOOLS),
        Some("list_windows" | "open_app" | "read_window" | "screenshot_window" | "use_window")
    )
}

/// A `use_window` call's steps, and how many of them were done: all, unless its answer says
/// "Did 1 of 4" (`mcp`'s `computer.rs`).
fn use_steps(call: &ToolCall) -> Option<(&[Value], usize)> {
    if call.name.strip_prefix(KUNE_TOOLS) != Some("use_window") {
        return None;
    }
    let steps = call.input["actions"].as_array()?;
    let done = (call.output.as_deref())
        .and_then(|output| {
            let told = output
                .lines()
                .take(2)
                .find_map(|l| l.strip_prefix("Did "))?;
            told.split_once(" of ")?.0.parse().ok()
        })
        .unwrap_or(steps.len());
    Some((steps, done.min(steps.len())))
}

/// By what the steps were for: the clicks before typing are only the way there.
fn use_verbs(call: &ToolCall) -> (&'static str, &'static str) {
    let (steps, done) = use_steps(call).unwrap_or_default();
    let steps = &steps[..done];
    let any = |kinds: &[&str]| {
        (steps.iter()).any(|step| {
            step["do"]
                .as_str()
                .is_some_and(|kind| kinds.contains(&kind))
        })
    };
    let drags = any(&["drag"]);
    let types = any(&["type", "set_text"]);
    if drags && types {
        ("Using", "Used")
    } else if drags && steps.iter().any(|step| step["points"].is_array()) {
        ("Drawing in", "Drew in")
    } else if drags {
        ("Dragging in", "Dragged in")
    } else if types {
        ("Typing in", "Typed in")
    } else if any(&["press"]) {
        ("Pressing keys in", "Pressed keys in")
    } else if any(&["click", "double_click", "right_click"]) {
        ("Clicking in", "Clicked in")
    } else if any(&["scroll"]) {
        ("Scrolling in", "Scrolled in")
    } else {
        ("Using", "Used")
    }
}

pub(crate) fn steps_note(call: &ToolCall) -> Option<String> {
    let (steps, done) = use_steps(call)?;
    match steps.len() {
        count if done < count => Some(format!("{done} of {count} done")),
        count if count > 1 => Some(plural(count, "step", "steps")),
        _ => None,
    }
}

// Answers about an app start with a line naming it (`mcp`'s `computer.rs`).
fn used_app(call: &ToolCall) -> String {
    let name = (call.output.as_deref())
        .and_then(|output| output.lines().next()?.strip_prefix("App: "))
        .unwrap_or("an app");
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if name != "an app" => first.to_uppercase().chain(chars).collect(),
        _ => name.to_owned(),
    }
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

// Without the seconds once it's been a minute, for one that stands beside something running.
pub(crate) fn rough_duration(ms: i64) -> String {
    match ms / 60_000 {
        minutes @ 1..60 => format!("{minutes}m"),
        _ => duration(ms),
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
    fn the_status_says_what_a_running_item_does() {
        let session = protocol::SessionId::generate();
        let says = |kind| {
            let item = Item::new(session, None, ItemStatus::InProgress, kind);
            doing(&item, Some("/repo"))
        };
        let shell = |input| ItemKind::ToolCall(call(ToolKind::Shell, "Bash", input));
        assert_eq!(
            says(ItemKind::Reasoning { text: "Hm".into() }).as_deref(),
            Some("Thinking")
        );
        assert_eq!(
            says(shell(json!({ "command": "cargo test -p links --all" }))).as_deref(),
            Some("Running cargo test")
        );
        assert_eq!(
            says(shell(
                json!({ "command": "cargo test", "description": "Run the tests" })
            ))
            .as_deref(),
            Some("Run the tests")
        );
        assert_eq!(
            says(ItemKind::ToolCall(call(
                ToolKind::Read,
                "Read",
                json!({ "file_path": "/repo/src/main.rs" }),
            )))
            .as_deref(),
            Some("Reading main.rs")
        );
        assert_eq!(says(ItemKind::AssistantMessage { text: "Hi".into() }), None);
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
    fn web_searches_read_by_their_query() {
        let output = "Web search results for query: \"gpui\"\n\n\
            Links: [{\"title\":\"A\",\"url\":\"https://a\"},{\"title\":\"B\",\"url\":\"https://b\"}]\n\n\
            Both are about **it**.\nIn two lines.\n\n\n\
            REMINDER: You MUST include the sources above in your response.";
        for kind in [ToolKind::Search, ToolKind::Other] {
            let mut search = call(kind, "WebSearch", json!({ "query": "gpui list" }));
            assert_eq!(search_hits(&search), None);
            search.output = Some(output.into());
            assert_eq!(search_hits(&search).as_deref(), Some("2 results"));
            let found = web_answer(&search).unwrap();
            assert_eq!(
                found.summary.as_deref(),
                Some("Both are about **it**.\nIn two lines.")
            );
            assert_eq!(found.pages[1].title, "B");
            assert_eq!(invocation(&search).as_deref(), Some("gpui list"));
            assert_eq!(
                step(&search, ItemStatus::Completed, None),
                "Searched the web for gpui list"
            );
        }
        let codex = json!({ "pattern": "gpui list" });
        assert!(web_search(&call(ToolKind::Search, "webSearch", codex)).is_some());
        let in_page = json!({ "pattern": "list", "path": "https://a" });
        assert!(web_search(&call(ToolKind::Search, "webSearch", in_page)).is_none());
        let grep = json!({ "pattern": "list" });
        assert!(web_search(&call(ToolKind::Search, "Grep", grep)).is_none());
    }

    #[test]
    fn found_pages_name_their_site_and_only_lead_to_the_web() {
        let site = |url: &str| web_page(&json!({ "title": " ", "url": url })).map(|p| p.site);
        assert_eq!(
            site("https://www.kune.codes/docs?a=b").as_deref(),
            Some("kune.codes")
        );
        assert_eq!(
            site("https://kune.codes@evil.test/").as_deref(),
            Some("evil.test")
        );
        assert_eq!(site("file:///C:/Windows/System32/calc.exe"), None);
        let mut search = call(ToolKind::Search, "WebSearch", json!({ "query": "gpui" }));
        search.output = Some("Something else".into());
        assert_eq!(web_answer(&search), None);
    }

    #[test]
    fn calls_shown_by_name_say_what_they_were_about() {
        let about = |name: &str, input| detail(&call(ToolKind::Other, name, input));
        assert_eq!(
            about(
                "mcp__playwright__browser_navigate",
                json!({ "url": "https://kune.codes" })
            )
            .as_deref(),
            Some("https://kune.codes")
        );
        assert_eq!(
            about(
                "mcp__playwright__browser_evaluate",
                json!({ "function": "() => {\n  return 1\n}" })
            )
            .as_deref(),
            Some("() => { return 1 }")
        );
        assert_eq!(
            about(
                "mcp__github__issue_read",
                json!({ "issue_number": 5, "labels": [], "repo": "kune" })
            )
            .as_deref(),
            Some("issue_number: 5, repo: kune")
        );
        assert_eq!(about("mcp__github__get_me", json!({})), None);
        assert_eq!(about("mcp__github__get_me", Value::Null), None);
        assert_eq!(about("TaskStop", json!({ "task_id": "b1" })), None);
    }

    #[test]
    fn commands_in_a_word_or_two() {
        let shell = |command: &str| call(ToolKind::Shell, "Bash", json!({ "command": command }));
        for (command, expected) in [
            ("cd /w && cargo test -p a", "cargo test"),
            (
                "# Look\nRUST_LOG=debug ./target/debug/kune.exe --help",
                "kune",
            ),
            ("bun run build", "bun run build"),
            ("git -C /w status", "git"),
            ("rg pattern src", "rg"),
            ("cargo --version", "cargo"),
        ] {
            assert_eq!(
                program(&shell(command)).as_deref(),
                Some(expected),
                "{command}"
            );
        }
        assert_eq!(program(&shell("")), None);
        let mut test = shell("cargo test");
        assert_eq!(purpose(&test), None);
        test.input["description"] = json!("Run the\ntests");
        assert_eq!(purpose(&test).as_deref(), Some("Run the tests"));
        assert_eq!(step(&test, ItemStatus::InProgress, None), "Run the tests");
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
        let mut used = call(ToolKind::Other, "mcp__kune__use_window", json!({}));
        assert_eq!(kune_tool(&used).unwrap().target, "an app");
        used.output = Some("App: notepad\nDone.".into());
        let used = kune_tool(&used).unwrap();
        assert_eq!((used.done, used.target.as_str()), ("Used", "Notepad"));
        let used = |steps: Value, output: Option<&str>| {
            let input = json!({ "actions": steps });
            let mut used = call(ToolKind::Other, "mcp__kune__use_window", input);
            used.output = output.map(str::to_owned);
            (kune_tool(&used).unwrap().done, steps_note(&used))
        };
        let click = json!({ "do": "click", "element": "e1" });
        let write = json!({ "do": "set_text", "element": "e2", "text": "Hi" });
        let draw = json!({ "do": "drag", "window": 1, "points": [[1, 1], [2, 2]] });
        assert_eq!(used(json!([click]), None), ("Clicked in", None));
        assert_eq!(used(json!([draw]), None), ("Drew in", None));
        let both = json!([click, write]);
        assert_eq!(
            used(both.clone(), Some("App: Notepad\nDone.")),
            ("Typed in", Some("2 steps".into()))
        );
        let stopped = "App: Notepad\nDid 1 of 2. Action 2 failed: there's no e2.";
        assert_eq!(
            used(both, Some(stopped)),
            ("Clicked in", Some("1 of 2 done".into()))
        );
        let nothing = "Did 0 of 1. Action 1 failed: it shows another page.";
        assert_eq!(
            used(json!([click]), Some(nothing)),
            ("Used", Some("0 of 1 done".into()))
        );
        let mut opened = call(
            ToolKind::Other,
            "mcp__kune__open_app",
            json!({ "app": "helium" }),
        );
        assert_eq!(kune_tool(&opened).unwrap().target, "helium");
        opened.output = Some("App: Helium\nIt was open already:".into());
        assert_eq!(kune_tool(&opened).unwrap().target, "Helium");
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
}
