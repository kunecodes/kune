use protocol::{ItemStatus, ToolCall, ToolKind};
use serde_json::{Value, json};

use crate::harness::GeneratedImage;

// What Claude Code says of a call the user denied; the timeline shows it as denied.
const DENIED: &str = "The user denied this.";

pub(super) struct Call {
    // Which part of the Codex item this is: a file change has one call per file.
    pub index: usize,
    pub call: ToolCall,
    pub status: ItemStatus,
    pub image: Option<GeneratedImage>,
}

// A Codex item as the tool calls the timeline shows, in the shape Claude Code's tools have.
// `None` for items that aren't tool calls.
pub(super) fn calls(item: &Value) -> Option<Vec<Call>> {
    let status = status(item);
    let one = |call: ToolCall| {
        Some(vec![Call {
            index: 0,
            call,
            status,
            image: None,
        }])
    };
    match item["type"].as_str()? {
        "commandExecution" => one(command(item, status)),
        "fileChange" => Some(file_changes(item, status)),
        "mcpToolCall" => one(mcp(item)),
        "dynamicToolCall" => one(dynamic(item)),
        "collabAgentToolCall" => one(collab(item)),
        "subAgentActivity" if item["kind"] == "started" => one(subagent(item)),
        "webSearch" => one(web_search(item)),
        "imageView" => {
            let path = str(item, "path");
            one(tool_call(
                "imageView",
                path,
                ToolKind::Read,
                json!({ "file_path": path }),
            ))
        }
        "sleep" => {
            let input = json!({ "duration_ms": item["durationMs"] });
            one(tool_call("sleep", "", ToolKind::Other, input))
        }
        "imageGeneration" => Some(vec![image_generation(item)]),
        _ => None,
    }
}

// Its `result` is the whole picture as base64, so it never goes in the call. `savedPath` is in
// Codex's own folder, which clients can't read.
fn image_generation(item: &Value) -> Call {
    let prompt = str(item, "revisedPrompt");
    let input = match prompt {
        "" => json!({}),
        prompt => json!({ "prompt": prompt }),
    };
    let mut call = tool_call("imageGeneration", prompt, ToolKind::Other, input);
    let failure = &item["failure"];
    let status = match failure.is_null() {
        true => status(item),
        false => ItemStatus::Failed,
    };
    call.output = match failure["type"].as_str() {
        Some("usageLimitExceeded") => Some("The image generation limit is reached.".to_owned()),
        Some(other) => Some(other.to_owned()),
        None => item["savedPath"].as_str().map(str::to_owned),
    };
    let image = match (str(item, "result"), str(item, "savedPath")) {
        _ if status != ItemStatus::Completed => None,
        ("", "") => None,
        ("", path) => Some(GeneratedImage::File(path.into())),
        (data, _) => Some(GeneratedImage::Base64(data.to_owned())),
    };
    Call {
        index: 0,
        call,
        status,
        image,
    }
}

fn status(item: &Value) -> ItemStatus {
    match item["status"].as_str() {
        Some("failed" | "declined") => ItemStatus::Failed,
        Some("interrupted") => ItemStatus::Interrupted,
        _ => ItemStatus::Completed,
    }
}

fn str<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

fn tool_call(name: &str, title: &str, tool: ToolKind, input: Value) -> ToolCall {
    let title = title.lines().next().unwrap_or_default();
    ToolCall {
        name: name.to_owned(),
        title: match title.trim() {
            "" => name.to_owned(),
            title => title.to_owned(),
        },
        tool,
        input,
        output: None,
    }
}

// A command a single read or search is that call; anything else is a shell command.
fn command(item: &Value, status: ItemStatus) -> ToolCall {
    let command = unwrap_shell(str(item, "command"));
    let actions = item["commandActions"].as_array().map(Vec::as_slice);
    let mut call = match actions.unwrap_or_default() {
        [action] if action["type"] == "read" && !str(action, "path").is_empty() => {
            let path = str(action, "path");
            let input = json!({ "file_path": path, "command": command });
            tool_call("commandExecution", path, ToolKind::Read, input)
        }
        [action] if action["type"] == "search" && !str(action, "query").is_empty() => {
            let query = str(action, "query");
            let mut input = json!({ "pattern": query, "command": command });
            if let Some(path) = action["path"].as_str() {
                input["path"] = json!(path);
            }
            tool_call("commandExecution", query, ToolKind::Search, input)
        }
        _ => tool_call(
            "commandExecution",
            &command,
            ToolKind::Shell,
            json!({ "command": command }),
        ),
    };
    let output = item["aggregatedOutput"].as_str();
    call.output = match (item["status"].as_str(), item["exitCode"].as_i64()) {
        (Some("declined"), _) => Some(DENIED.to_owned()),
        (_, Some(code)) if status == ItemStatus::Failed && code != 0 => {
            Some(format!("Exit code {code}\n{}", output.unwrap_or_default()))
        }
        _ => output.map(str::to_owned),
    };
    call
}

// One edit or write per file, rebuilt from its diff.
fn file_changes(item: &Value, status: ItemStatus) -> Vec<Call> {
    let changes = item["changes"].as_array().map(Vec::as_slice);
    let declined = item["status"] == "declined";
    (changes.unwrap_or_default().iter().enumerate())
        .map(|(index, change)| {
            let path =
                (change["kind"]["move_path"].as_str()).unwrap_or_else(|| str(change, "path"));
            let diff = str(change, "diff");
            let mut call = match change["kind"]["type"].as_str() {
                Some("add") => {
                    let input = json!({ "file_path": path, "content": diff });
                    tool_call("fileChange", path, ToolKind::Write, input)
                }
                Some("delete") => {
                    let edit = json!({ "old_string": diff, "new_string": "" });
                    let input = json!({ "file_path": path, "edits": [edit] });
                    tool_call("fileChange", path, ToolKind::Edit, input)
                }
                _ => {
                    let input = json!({ "file_path": path, "edits": hunks(diff) });
                    tool_call("fileChange", path, ToolKind::Edit, input)
                }
            };
            call.output = declined.then(|| DENIED.to_owned());
            Call {
                index,
                call,
                status,
                image: None,
            }
        })
        .collect()
}

// A unified diff's hunks as `old_string` / `new_string` pairs.
fn hunks(diff: &str) -> Vec<Value> {
    let mut edits = Vec::new();
    let mut hunk: Option<(String, String)> = None;
    let mut flush = |hunk: &mut Option<(String, String)>| {
        if let Some((old, new)) = hunk.take() {
            edits.push(json!({ "old_string": old, "new_string": new }));
        }
    };
    for line in diff.lines() {
        if line.starts_with("@@") {
            flush(&mut hunk);
            hunk = Some(Default::default());
            continue;
        }
        let Some((old, new)) = &mut hunk else {
            continue;
        };
        let (sides, text) = match line.split_at_checked(1) {
            Some(("+", text)) => ((false, true), text),
            Some(("-", text)) => ((true, false), text),
            Some((" ", text)) => ((true, true), text),
            None => ((true, true), ""),
            _ => continue,
        };
        for (side, text_of) in [(sides.0, &mut *old), (sides.1, &mut *new)] {
            if side {
                text_of.push_str(text);
                text_of.push('\n');
            }
        }
    }
    flush(&mut hunk);
    edits
}

fn mcp(item: &Value) -> ToolCall {
    let name = format!("mcp__{}__{}", str(item, "server"), str(item, "tool"));
    let mut call = tool_call(&name, &name, ToolKind::Other, item["arguments"].clone());
    let result = &item["result"];
    call.output = match item["error"]["message"].as_str() {
        Some(error) => Some(error.to_owned()),
        None => text_parts(&result["content"]).or_else(|| {
            let structured = &result["structuredContent"];
            (!structured.is_null()).then(|| structured.to_string())
        }),
    };
    call
}

fn dynamic(item: &Value) -> ToolCall {
    let name = match item["namespace"].as_str() {
        Some(namespace) => format!("{namespace}.{}", str(item, "tool")),
        None => str(item, "tool").to_owned(),
    };
    let mut call = tool_call(&name, &name, ToolKind::Other, item["arguments"].clone());
    call.output = text_parts(&item["contentItems"]);
    call
}

// The text parts of an MCP or dynamic tool's result.
fn text_parts(content: &Value) -> Option<String> {
    let parts: Vec<&str> = (content.as_array().into_iter().flatten())
        .filter_map(|part| part["text"].as_str())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn collab(item: &Value) -> ToolCall {
    let tool = str(item, "tool");
    match tool {
        "spawnAgent" => {
            let prompt = str(item, "prompt");
            tool_call(tool, prompt, ToolKind::Task, json!({ "prompt": prompt }))
        }
        _ => tool_call(tool, tool, ToolKind::Other, json!({})),
    }
}

// All Codex says of it is its path, like `/root/read_magic_word`.
fn subagent(item: &Value) -> ToolCall {
    let path = str(item, "agentPath");
    let name = path.rsplit('/').next().unwrap_or_default();
    let mut title = name.replace(['_', '-'], " ");
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let input = json!({ "agent_path": path });
    tool_call("spawnAgent", &title, ToolKind::Task, input)
}

fn web_search(item: &Value) -> ToolCall {
    let action = &item["action"];
    let query = Some(str(item, "query"))
        .filter(|query| !query.is_empty())
        .or_else(|| action["query"].as_str())
        .unwrap_or_default();
    match action["type"].as_str() {
        Some("openPage") => {
            let url = str(action, "url");
            tool_call("webSearch", url, ToolKind::Fetch, json!({ "url": url }))
        }
        Some("findInPage") => {
            let pattern = str(action, "pattern");
            let input = json!({ "pattern": pattern, "path": str(action, "url") });
            tool_call("webSearch", pattern, ToolKind::Search, input)
        }
        _ => tool_call(
            "webSearch",
            query,
            ToolKind::Search,
            json!({ "pattern": query }),
        ),
    }
}

// Codex runs commands through a shell (`bash -lc '…'`, `pwsh.exe -Command '…'`); the
// script is what the agent wrote.
pub(super) fn unwrap_shell(command: &str) -> String {
    let (program, rest) = first_word(command);
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let powershell = matches!(name, "pwsh" | "powershell");
    if !powershell && !matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh") {
        return command.to_owned();
    }
    let mut rest = rest.trim_start();
    loop {
        let (word, after) = first_word(rest);
        let flag = word.to_lowercase();
        let script = match powershell {
            true => matches!(flag.as_str(), "-command" | "-c"),
            false => flag.starts_with('-') && flag.ends_with('c') && !flag.starts_with("--"),
        };
        if script {
            let script = after.trim();
            return match powershell {
                true => unquote_powershell(script),
                false => unquote_posix(script),
            };
        }
        if !word.starts_with('-') || after.is_empty() {
            return command.to_owned();
        }
        rest = after.trim_start();
    }
}

// A leading word, quoted or not, without its quotes; and what follows it.
fn first_word(text: &str) -> (String, &str) {
    let text = text.trim_start();
    for quote in ['"', '\''] {
        if let Some(rest) = text.strip_prefix(quote)
            && let Some(end) = rest.find(quote)
        {
            return (rest[..end].to_owned(), &rest[end + 1..]);
        }
    }
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    (text[..end].to_owned(), &text[end..])
}

fn unquote_powershell(script: &str) -> String {
    if let Some(inner) = script.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    if let Some(inner) = script.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return inner.replace("`\"", "\"").replace("\"\"", "\"");
    }
    script.to_owned()
}

// One shell word, which may be quoted in pieces: `'a '"'"'b'` is `a 'b`.
fn unquote_posix(script: &str) -> String {
    let mut out = String::new();
    let mut chars = script.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => out.extend(chars.by_ref().take_while(|&c| c != '\'')),
            '"' => {
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some(next @ ('"' | '\\' | '$' | '`')) => out.push(next),
                            Some('\n') => {}
                            Some(next) => {
                                out.push('\\');
                                out.push(next);
                            }
                            None => out.push('\\'),
                        },
                        c => out.push(c),
                    }
                }
            }
            '\\' => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
