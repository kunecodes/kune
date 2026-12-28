use std::{io, path::Path};

use serde_json::{Value, json};

use crate::harness::HarnessError;

// Claude Code's settings apply to Grok too, and `bypassPermissions` there allows every tool,
// whatever mode Grok is in. Only a hook that asks wins over it, so Kune loads a plugin with one,
// and answers what Grok then asks itself.

// Tools that change nothing, and Kune's own. The question and tool search fail when a hook asks
// about them. Composer has Cursor's tools, under its names, and a pattern with a lookahead is
// only tested against the name the model's own set has, so both sets are here.
const UNGATED: &[&str] = &[
    "AskQuestion",
    "GetDynamicTools",
    "Read",
    "List",
    "Glob",
    "Grep",
    "WebSearch",
    "TodoWrite",
    "AwaitShell",
    "ask_user_question",
    "search_tool",
    "read_file",
    "list_dir",
    "glob",
    "grep",
    "web_search",
    "todo_write",
    "get_command_or_subagent_output",
    "kune__.*",
];

// Writes the plugin to `dir`, unless it's there as it should be.
pub(super) fn write(dir: &Path) -> Result<(), HarnessError> {
    let answer = dir.join("ask.json");
    let files = [
        ("ask.json", json!({ "decision": "ask", "reason": "Kune" })),
        (
            "plugin.json",
            json!({ "name": "kune", "version": "1.0.0", "description": "Kune" }),
        ),
        ("hooks/hooks.json", hooks(&answer)),
    ];
    let written = || -> io::Result<()> {
        std::fs::create_dir_all(dir.join("hooks"))?;
        for (name, content) in &files {
            write_file(&dir.join(name), &content.to_string())?;
        }
        Ok(())
    };
    written().map_err(|error| {
        HarnessError::Failed(format!("Couldn't set up Grok's permissions: {error}"))
    })
}

// Through a file of its own, as another session's Grok may be reading the old one.
fn write_file(path: &Path, content: &str) -> io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|current| current == content) {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(path);
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    io::Write::write_all(&mut file, content.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

// With `args` the command runs without a shell, which takes a tenth of the time on Windows. It
// runs before every gated call.
fn hooks(answer: &Path) -> Value {
    let answer = answer.to_string_lossy();
    let (command, args) = match cfg!(windows) {
        // `type` takes a `/` for a switch.
        true => {
            let answer = answer.replace('/', "\\");
            ("cmd", json!(["/d", "/c", "type", answer]))
        }
        false => ("/bin/cat", json!([answer])),
    };
    let hook = json!({
        "type": "command",
        "command": command,
        "args": args,
        // The call is refused if the hook can't run, not allowed.
        "failClosed": true,
    });
    let matcher = format!("^(?!({})$).*$", UNGATED.join("|"));
    json!({ "hooks": { "PreToolUse": [{ "matcher": matcher, "hooks": [hook] }] } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_plugin_that_asks_and_mends_it() {
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join("grok gate");
        write(&gate).unwrap();
        let read = |name: &str| -> Value {
            serde_json::from_str(&std::fs::read_to_string(gate.join(name)).unwrap()).unwrap()
        };
        assert_eq!(read("ask.json")["decision"], "ask");
        assert_eq!(read("plugin.json")["name"], "kune");
        let rule = &read("hooks/hooks.json")["hooks"]["PreToolUse"][0];
        assert_eq!(rule["hooks"][0]["failClosed"], true);

        std::fs::write(gate.join("ask.json"), "{}").unwrap();
        write(&gate).unwrap();
        assert_eq!(read("ask.json")["decision"], "ask");
    }

    #[test]
    fn the_hook_prints_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join("grok gate");
        write(&gate).unwrap();
        let hook = &hooks(&gate.join("ask.json"))["hooks"]["PreToolUse"][0]["hooks"][0];
        let args = hook["args"].as_array().unwrap().iter();
        let output = std::process::Command::new(hook["command"].as_str().unwrap())
            .args(args.map(|arg| arg.as_str().unwrap()))
            .output()
            .unwrap();
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(answer["decision"], "ask");
    }
}
