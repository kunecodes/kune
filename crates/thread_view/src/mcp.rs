use protocol::ToolCall;
use serde_json::Value;

use crate::tools::{self, is_mcp};

/// How an MCP call reads: "Searched issues for | goal clear codex".
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct McpCall {
    pub live: String,
    pub done: String,
    // Empty when the verb says it all.
    pub target: String,
    pub detail: Option<String>,
    pub server: String,
}

// A tool's verb, by a word in its name: what it's like while running and once done.
const VERBS: [(&[&str], &str, &str); 34] = [
    (&["get", "read", "fetch"], "Reading", "Read"),
    (&["search", "find", "query"], "Searching", "Searched"),
    (&["list"], "Listing", "Listed"),
    (&["create"], "Creating", "Created"),
    (&["add"], "Adding", "Added"),
    (&["update", "edit"], "Updating", "Updated"),
    (&["write"], "Writing", "Wrote"),
    (&["delete"], "Deleting", "Deleted"),
    (&["remove"], "Removing", "Removed"),
    (&["merge"], "Merging", "Merged"),
    (&["push"], "Pushing", "Pushed"),
    (&["fork"], "Forking", "Forked"),
    (&["send"], "Sending", "Sent"),
    (&["open", "navigate"], "Opening", "Opened"),
    (&["close"], "Closing", "Closed"),
    (&["launch"], "Launching", "Launched"),
    (&["start"], "Starting", "Started"),
    (&["stop", "end"], "Stopping", "Stopped"),
    (&["run", "execute"], "Running", "Ran"),
    (&["evaluate"], "Evaluating", "Evaluated"),
    (&["click"], "Clicking", "Clicked"),
    (&["type"], "Typing", "Typed"),
    (&["press"], "Pressing", "Pressed"),
    (&["select"], "Selecting", "Selected"),
    (&["set"], "Setting", "Set"),
    (&["take"], "Taking", "Took"),
    (&["save"], "Saving", "Saved"),
    (&["upload"], "Uploading", "Uploaded"),
    (&["download"], "Downloading", "Downloaded"),
    (&["generate"], "Generating", "Generated"),
    (&["check"], "Checking", "Checked"),
    (&["resolve"], "Resolving", "Resolved"),
    (&["request"], "Requesting", "Requested"),
    (&["analyze"], "Analyzing", "Analyzed"),
];

// Tools whose names don't read well by the rules: server, tool, live, done, target.
const OWN: [(&str, &str, &str, &str, &str); 19] = [
    (
        "github",
        "get_me",
        "Looking up",
        "Looked up",
        "your account",
    ),
    ("github", "get_file_contents", "Reading", "Read", ""),
    (
        "playwright",
        "browser_navigate_back",
        "Going back",
        "Went back",
        "",
    ),
    (
        "playwright",
        "browser_snapshot",
        "Reading",
        "Read",
        "the page",
    ),
    (
        "playwright",
        "browser_take_screenshot",
        "Taking",
        "Took",
        "a screenshot",
    ),
    (
        "playwright",
        "browser_run_code_unsafe",
        "Running",
        "Ran",
        "code in the page",
    ),
    (
        "playwright",
        "browser_evaluate",
        "Running",
        "Ran",
        "code in the page",
    ),
    (
        "playwright",
        "browser_console_messages",
        "Reading",
        "Read",
        "the console",
    ),
    (
        "playwright",
        "browser_network_requests",
        "Reading",
        "Read",
        "network requests",
    ),
    (
        "playwright",
        "browser_network_request",
        "Reading",
        "Read",
        "a network request",
    ),
    (
        "playwright",
        "browser_fill_form",
        "Filling in",
        "Filled in",
        "a form",
    ),
    ("playwright", "browser_press_key", "Pressing", "Pressed", ""),
    (
        "playwright",
        "browser_hover",
        "Pointing at",
        "Pointed at",
        "",
    ),
    ("playwright", "browser_drag", "Dragging", "Dragged", ""),
    (
        "playwright",
        "browser_resize",
        "Resizing",
        "Resized",
        "the page",
    ),
    (
        "playwright",
        "browser_close",
        "Closing",
        "Closed",
        "the page",
    ),
    (
        "playwright",
        "browser_tabs",
        "Looking at",
        "Looked at",
        "the tabs",
    ),
    (
        "playwright",
        "browser_wait_for",
        "Waiting for",
        "Waited for",
        "the page",
    ),
    (
        "playwright",
        "browser_emulate_media",
        "Changing",
        "Changed",
        "the page's media",
    ),
];

/// `None` for anything but an MCP call.
pub(crate) fn mcp_call(call: &ToolCall) -> Option<McpCall> {
    let (server, tool) = parts(&call.name)?;
    let telling = tools::telling(call);
    let own = OWN
        .iter()
        .find(|(of, name, ..)| (*of, *name) == (server, tool));
    if let Some((_, _, live, done, target)) = own {
        let (target, detail) = match target.is_empty() {
            true => (telling.unwrap_or_default(), None),
            false => ((*target).to_owned(), telling),
        };
        return Some(McpCall {
            live: (*live).to_owned(),
            done: (*done).to_owned(),
            target,
            detail,
            server: server_name(server),
        });
    }

    let mut words = words(tool);
    // What the server is about is in its name already.
    if words.len() > 1 && ["browser", "desktop"].contains(&words[0].as_str()) {
        words.remove(0);
    }
    let verb = |word: &String| {
        VERBS
            .iter()
            .find(|(words, ..)| words.contains(&word.as_str()))
    };
    let (verb, rest) = match (words.first().and_then(verb), words.last().and_then(verb)) {
        (Some(verb), _) => (Some(verb), &words[1..]),
        (None, Some(verb)) => (Some(verb), &words[..words.len() - 1]),
        (None, None) => (None, &words[..]),
    };
    let (_, live, done) = verb.unwrap_or(&(&[], "Calling", "Called"));
    let what = rest.join(" ");
    let detail = tools::detail(call);
    let searches = *done == "Searched";
    let (live, done, target, detail) = match detail {
        Some(detail) if searches => {
            let what = if what.is_empty() {
                what
            } else {
                format!(" {what}")
            };
            (
                format!("{live}{what} for"),
                format!("{done}{what} for"),
                detail,
                None,
            )
        }
        Some(detail) if what.is_empty() => (live.to_string(), done.to_string(), detail, None),
        detail => (live.to_string(), done.to_string(), what, detail),
    };
    Some(McpCall {
        live,
        done,
        target,
        detail,
        server: server_name(server),
    })
}

pub(crate) fn is_github(call: &ToolCall) -> bool {
    parts(&call.name).is_some_and(|(server, _)| server == "github")
}

fn parts(name: &str) -> Option<(&str, &str)> {
    is_mcp(name).then(|| name.strip_prefix("mcp__")?.split_once("__"))?
}

// Claude's connectors are "claude_ai_Name", plugins' servers "plugin_name_server".
fn server_name(server: &str) -> String {
    let plugin = (server.strip_prefix("plugin_")).and_then(|rest| Some(rest.split_once('_')?.1));
    (plugin
        .or(server.strip_prefix("claude_ai_"))
        .unwrap_or(server))
    .replace('_', " ")
}

// "get_me", "browser-click" and "listIssues", in lower case.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut lower = false;
    for c in name.chars() {
        let splits = !c.is_alphanumeric();
        if (splits || (lower && c.is_uppercase())) && words.last().is_some_and(|w| !w.is_empty()) {
            words.push(String::new());
        }
        lower = c.is_lowercase();
        if let Some(word) = words.last_mut().filter(|_| !splits) {
            word.extend(c.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// One of the things an MCP call answered with.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ListedThing {
    pub number: Option<String>,
    pub title: String,
    pub state: Option<String>,
    pub url: Option<String>,
}

/// An answer that's a list of things with titles; `None` for any other.
pub(crate) fn listed_things(call: &ToolCall) -> Option<Vec<ListedThing>> {
    parts(&call.name)?;
    let output = call.output.as_deref()?.trim();
    if !output.starts_with(['[', '{']) {
        return None;
    }
    let answer: Value = serde_json::from_str(output).ok()?;
    let list = match &answer {
        Value::Array(list) => list,
        Value::Object(fields) => {
            let mut lists = fields.values().filter_map(Value::as_array);
            lists.next().filter(|_| lists.next().is_none())?
        }
        _ => return None,
    };
    list.iter().map(listed_thing).collect()
}

fn listed_thing(thing: &Value) -> Option<ListedThing> {
    let text = |names: &[&str]| {
        (names.iter())
            .filter_map(|name| thing.get(name)?.as_str())
            .map(tools::one_line)
            .find(|text| !text.is_empty())
    };
    let web = |url: &String| url.starts_with("https://") || url.starts_with("http://");
    Some(ListedThing {
        number: (thing.get("number").and_then(Value::as_u64)).map(|number| format!("#{number}")),
        title: text(&["title", "full_name", "name", "subject"])?,
        state: text(&["state", "status"]).map(|state| state.to_lowercase().replace('_', " ")),
        url: text(&["html_url", "web_url"]).filter(web),
    })
}

/// An MCP call's JSON answer, spread over lines.
pub(crate) fn spread_json(output: &str) -> Option<String> {
    let output = output.trim();
    if !output.starts_with(['[', '{']) {
        return None;
    }
    let value: Value = serde_json::from_str(output).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

#[cfg(test)]
mod tests {
    use protocol::ToolKind;
    use serde_json::json;

    use super::*;

    fn call(name: &str, input: Value) -> ToolCall {
        ToolCall {
            name: name.into(),
            title: String::new(),
            tool: ToolKind::Other,
            input,
            output: None,
        }
    }

    #[test]
    fn mcp_tools_read_in_plain_words() {
        let reads = |name: &str, input: Value| {
            let call = mcp_call(&call(name, input)).unwrap();
            let detail = call.detail.map(|detail| format!(" | {detail}"));
            format!(
                "{} | {}{}",
                call.done,
                call.target,
                detail.unwrap_or_default()
            )
        };
        for (name, input, expected) in [
            (
                "mcp__github__search_issues",
                json!({ "query": "goal codex" }),
                "Searched issues for | goal codex",
            ),
            (
                "mcp__github__issue_read",
                json!({ "issue_number": 5 }),
                "Read | issue | issue_number: 5",
            ),
            ("mcp__github__get_me", json!({}), "Looked up | your account"),
            (
                "mcp__playwright__browser_navigate",
                json!({ "url": "https://kune.codes" }),
                "Opened | https://kune.codes",
            ),
            (
                "mcp__playwright__browser_take_screenshot",
                json!({ "scale": "css" }),
                "Took | a screenshot",
            ),
            (
                "mcp__linear__createIssue",
                json!({ "title": "Fix it" }),
                "Created | issue | Fix it",
            ),
            ("mcp__x__whoami", json!({}), "Called | whoami"),
        ] {
            assert_eq!(reads(name, input), expected, "{name}");
        }
        assert_eq!(mcp_call(&call("Read", json!({}))), None);
        assert_eq!(server_name("claude_ai_Google_Drive"), "Google Drive");
        assert_eq!(server_name("plugin_context7_context7"), "context7");
    }

    #[test]
    fn answers_with_titles_are_lists() {
        let listed = |output: &str| {
            let mut call = call("mcp__github__search_issues", json!({}));
            call.output = Some(output.into());
            listed_things(&call)
        };
        let issues = r#"{"total_count":1,"items":[{"number":214,"title":"A","state":"OPEN","html_url":"https://a"}]}"#;
        assert_eq!(
            listed(issues).unwrap(),
            [ListedThing {
                number: Some("#214".into()),
                title: "A".into(),
                state: Some("open".into()),
                url: Some("https://a".into()),
            }]
        );
        assert_eq!(listed(r#"{"items":[]}"#), Some(Vec::new()));
        for other in ["Done", r#"{"login":"a"}"#, r#"[{"sha":"1"}]"#, "[1, 2]"] {
            assert_eq!(listed(other), None, "{other}");
        }
    }
}
