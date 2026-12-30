use protocol::{ItemStatus, ToolCall, ToolKind};
use serde_json::{Map, Value, json};

// Kune's tools as other agents name them, which the host and the timeline go by.
const MCP_PREFIX: &str = "mcp__";

// What Grok has said of a call so far. Its updates only carry what changed, and the last ones
// can lack the tool's name.
#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct Called {
    pub(super) name: String,
    pub(super) input: Value,
    title: String,
}

impl Called {
    pub(super) fn update(&mut self, update: &Value) {
        let named = update["_meta"]["x.ai/tool"]["name"].as_str();
        if let Some(name) = named.filter(|name| !name.is_empty()) {
            self.name = name.to_owned();
        }
        if let Some(input) = update["rawInput"].as_object().filter(|i| !i.is_empty()) {
            self.input = Value::Object(input.clone());
        }
        if let Some(title) = update["title"].as_str() {
            self.title = title.replace('`', "");
        }
    }

    // In the shape Claude Code's tools have, which the timeline reads.
    pub(super) fn call(&self) -> ToolCall {
        let text = |key: &str| self.input[key].as_str().unwrap_or_default();
        let (title, tool, input) = match self.name.as_str() {
            "run_terminal_command" => (
                text("command"),
                ToolKind::Shell,
                self.pick(&[("command", "command"), ("description", "description")]),
            ),
            "read_file" => (
                text("target_file"),
                ToolKind::Read,
                self.pick(&[
                    ("target_file", "file_path"),
                    ("offset", "offset"),
                    ("limit", "limit"),
                ]),
            ),
            "write" => (
                text("file_path"),
                ToolKind::Write,
                self.pick(&[("file_path", "file_path"), ("content", "content")]),
            ),
            "search_replace" => (
                text("file_path"),
                ToolKind::Edit,
                self.pick(&[
                    ("file_path", "file_path"),
                    ("old_string", "old_string"),
                    ("new_string", "new_string"),
                    ("replace_all", "replace_all"),
                ]),
            ),
            "grep" => (text("pattern"), ToolKind::Search, self.search()),
            "glob" => (self.pattern(), ToolKind::Search, self.search()),
            "web_search" => (
                self.query(),
                ToolKind::Search,
                json!({ "pattern": self.query() }),
            ),
            "web_fetch" => (text("url"), ToolKind::Fetch, self.pick(&[("url", "url")])),
            "spawn_subagent" => (
                text("description"),
                ToolKind::Task,
                self.pick(&[
                    ("description", "description"),
                    ("prompt", "prompt"),
                    ("subagent_type", "subagent_type"),
                ]),
            ),
            "ask_user_question" => (
                self.input["questions"][0]["question"]
                    .as_str()
                    .unwrap_or_default(),
                ToolKind::Question,
                self.pick(&[("questions", "questions")]),
            ),
            "use_tool" => {
                let name = mcp_name(text("tool_name"));
                return ToolCall {
                    title: name.clone(),
                    name,
                    tool: ToolKind::Other,
                    input: self.input["tool_input"].clone(),
                    output: None,
                };
            }
            // Named as Claude Code's, since the timeline leaves that out: it only loads tools.
            "search_tool" => {
                return ToolCall {
                    name: "ToolSearch".into(),
                    title: self.query().to_owned(),
                    tool: ToolKind::Other,
                    input: json!({ "query": self.query() }),
                    output: None,
                };
            }
            _ => ("", ToolKind::Other, self.pick_all()),
        };
        let title = [title, &self.title, &self.name]
            .into_iter()
            .filter_map(|title| title.lines().next())
            .map(str::trim)
            .find(|title| !title.is_empty())
            .unwrap_or("Tool");
        ToolCall {
            name: self.name.clone(),
            title: title.to_owned(),
            tool,
            input,
            output: None,
        }
    }

    fn pattern(&self) -> &str {
        ["glob_pattern", "pattern"]
            .into_iter()
            .find_map(|key| self.input[key].as_str())
            .unwrap_or_default()
    }

    fn query(&self) -> &str {
        ["search_term", "query"]
            .into_iter()
            .find_map(|key| self.input[key].as_str())
            .unwrap_or_default()
    }

    fn search(&self) -> Value {
        let mut input = json!({ "pattern": self.pattern() });
        let path = ["path", "target_directory"]
            .into_iter()
            .find_map(|key| self.input[key].as_str());
        if let Some(path) = path {
            input["path"] = json!(path);
        }
        input
    }

    // Grok's fields under the names Claude Code has for them.
    fn pick(&self, fields: &[(&str, &str)]) -> Value {
        let picked: Map<String, Value> = (fields.iter())
            .filter_map(|(theirs, ours)| {
                let value = self.input.get(*theirs).filter(|value| !value.is_null())?;
                Some(((*ours).to_owned(), value.clone()))
            })
            .collect();
        Value::Object(picked)
    }

    fn pick_all(&self) -> Value {
        let mut input = self.input.as_object().cloned().unwrap_or_default();
        input.remove("variant");
        Value::Object(input)
    }
}

// `kune__whoami` → `mcp__kune__whoami`.
pub(super) fn mcp_name(name: &str) -> String {
    match name.starts_with(MCP_PREFIX) {
        true => name.to_owned(),
        false => format!("{MCP_PREFIX}{name}"),
    }
}

// How a finished call ended, `None` while it runs.
pub(super) fn status(update: &Value) -> Option<ItemStatus> {
    match update["status"].as_str()? {
        "completed" if exit_code(update).is_some_and(|code| code != 0) => Some(ItemStatus::Failed),
        "completed" => Some(ItemStatus::Completed),
        "failed" => Some(ItemStatus::Failed),
        "cancelled" => Some(ItemStatus::Interrupted),
        _ => None,
    }
}

fn exit_code(update: &Value) -> Option<i64> {
    update["rawOutput"]["exit_code"].as_i64()
}

// What a command has printed so far, sent again whole as it runs.
pub(super) fn printed(update: &Value) -> Option<&str> {
    let output = &update["rawOutput"];
    (output["type"] == "Bash")
        .then(|| output["output_for_prompt"].as_str())
        .flatten()
}

// A finished call's output. An edit's is only that it worked, which its diff shows.
pub(super) fn output(call: &ToolCall, status: ItemStatus, update: &Value) -> Option<String> {
    let raw = &update["rawOutput"];
    let text = match raw["type"].as_str() {
        Some("Bash") => match exit_code(update) {
            Some(code) if code != 0 => {
                let printed = printed(update).unwrap_or_default();
                Some(format!("Exit code {code}\n{printed}"))
            }
            _ => printed(update).map(str::to_owned),
        },
        // It's told again once the command ends.
        Some("BackgroundTaskStarted") => None,
        Some("SubagentCompleted") => raw["output"].as_str().map(str::to_owned),
        Some("MCP") => mcp_output(&raw["output"]),
        _ => content_text(&update["content"]),
    };
    let edit = matches!(call.tool, ToolKind::Edit | ToolKind::Write);
    text.filter(|_| !edit || status != ItemStatus::Completed)
}

fn mcp_output(output: &Value) -> Option<String> {
    let result = (output.as_object())
        .and_then(|output| output.values().next())
        .unwrap_or(output);
    match result {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => content_text(&other["content"]).or_else(|| Some(other.to_string())),
    }
}

// The text of ACP content, which wraps it once more in calls than in MCP results.
fn content_text(content: &Value) -> Option<String> {
    let parts: Vec<&str> = (content.as_array().into_iter().flatten())
        .filter_map(|part| part["content"]["text"].as_str().or(part["text"].as_str()))
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn called(name: &str, input: Value) -> ToolCall {
        let mut called = Called::default();
        called.update(&json!({
            "title": "Do `it`",
            "rawInput": input,
            "_meta": { "x.ai/tool": { "name": name } },
        }));
        called.call()
    }

    #[test]
    fn calls_take_the_shape_the_timeline_reads() {
        let read = called(
            "read_file",
            json!({ "variant": "ReadFile", "target_file": "a.rs", "limit": 5, "offset": null }),
        );
        assert_eq!(read.tool, ToolKind::Read);
        assert_eq!(read.title, "a.rs");
        assert_eq!(read.input, json!({ "file_path": "a.rs", "limit": 5 }));

        let glob = called(
            "glob",
            json!({ "glob_pattern": "*.rs", "target_directory": "src" }),
        );
        assert_eq!(glob.input, json!({ "pattern": "*.rs", "path": "src" }));

        let mcp = called(
            "use_tool",
            json!({ "variant": "MCPTool", "tool_name": "kune__show_image", "tool_input": { "path": "a.png" } }),
        );
        assert_eq!(mcp.name, "mcp__kune__show_image");
        assert_eq!(mcp.input, json!({ "path": "a.png" }));

        let other = called("todo_write", json!({ "variant": "TodoWrite", "todos": [] }));
        assert_eq!(
            (other.title.as_str(), other.tool),
            ("Do it", ToolKind::Other)
        );
        assert_eq!(other.input, json!({ "todos": [] }));
    }

    #[test]
    fn a_failed_command_says_its_exit_code() {
        let call = called("run_terminal_command", json!({ "command": "cat x" }));
        let update = json!({
            "status": "completed",
            "rawOutput": { "type": "Bash", "output_for_prompt": "no such file\n", "exit_code": 1 },
        });
        let status = status(&update).unwrap();
        assert_eq!(status, ItemStatus::Failed);
        assert_eq!(
            output(&call, status, &update).as_deref(),
            Some("Exit code 1\nno such file\n")
        );
    }
}
