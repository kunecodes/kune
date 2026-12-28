use protocol::{Approval, ToolCall, ToolKind};
use ui::IconName;

use crate::{timeline::tool_icon, tools};

// What an approval's card says it's about.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Ask {
    pub icon: IconName,
    pub question: String,
    // The command, path or address, in a monospace font.
    pub subject: Option<String>,
}

impl Ask {
    // `call` is the tool call that waits for the answer.
    pub fn new(approval: &Approval, call: Option<&ToolCall>, root: Option<&str>) -> Self {
        let title = approval.title.trim();
        let call = call.filter(|_| approval.action.is_none() && !says_more(title));
        let ask = |icon, question: &str, subject| Self {
            icon,
            question: question.to_owned(),
            subject,
        };
        let Some(call) = call else {
            return ask(IconName::ShieldWarning, &question(title), None);
        };
        let icon = tool_icon(call.tool);
        let file = || {
            tools::path_of(call).map(|path| {
                let (folder, name) = tools::split_path(&path, root);
                format!("{folder}{name}")
            })
        };
        let text = |field: &str| {
            let text = call.input[field].as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let (question, subject) = match call.tool {
            ToolKind::Shell => ("Run this command?", text("command")),
            ToolKind::Edit => ("Edit this file?", file()),
            ToolKind::Write => ("Write this file?", file()),
            ToolKind::Read => ("Read this file?", file()),
            ToolKind::Fetch => ("Open this page?", text("url")),
            ToolKind::Search => ("Run this search?", text("pattern").or(text("query"))),
            ToolKind::Task | ToolKind::Question | ToolKind::Other => {
                let named = tools::mcp_name(&call.name).filter(|_| title == call.name);
                let question = match named {
                    Some((server, tool)) => format!("Use {tool} from {server}?"),
                    None => question(title),
                };
                return ask(icon, &question, None);
            }
        };
        match subject {
            Some(subject) => ask(icon, question, Some(subject)),
            None => ask(icon, &self::question(title), None),
        }
    }
}

// Codex also asks about more than the call it names: several files, wider permissions, or typing
// into a command that already runs.
fn says_more(title: &str) -> bool {
    title.starts_with("Send input to ")
        || title == "Grant extra permissions"
        || (title.starts_with("Edit ") && title.ends_with(" files"))
}

fn question(title: &str) -> String {
    match title.ends_with(['?', '.', '!']) || title.contains(": ") {
        true => title.to_owned(),
        false => format!("{title}?"),
    }
}

#[cfg(test)]
mod tests {
    use protocol::{ApprovalId, SessionId, Timestamp};
    use serde_json::{Value, json};

    use super::*;

    fn ask(title: &str, name: &str, tool: ToolKind, input: Value) -> (String, Option<String>) {
        let approval = Approval {
            id: ApprovalId::generate(),
            session_id: SessionId::generate(),
            item_id: None,
            title: title.into(),
            detail: None,
            requested_at: Timestamp::now(),
            questions: Vec::new(),
            secret: None,
            action: None,
            reason: None,
            once: false,
            computer_use: false,
        };
        let call = ToolCall {
            name: name.into(),
            title: String::new(),
            tool,
            input,
            output: None,
        };
        let ask = Ask::new(&approval, Some(&call), Some("/repo"));
        (ask.question, ask.subject)
    }

    fn asks(question: &str, subject: Option<&str>) -> (String, Option<String>) {
        (question.to_owned(), subject.map(str::to_owned))
    }

    #[test]
    fn a_call_is_asked_about_in_words() {
        let push = json!({ "command": "git push\n  --force" });
        for title in ["Bash: git push", "Bash", "Run git push"] {
            assert_eq!(
                ask(title, "Bash", ToolKind::Shell, push.clone()),
                asks("Run this command?", Some("git push\n  --force"))
            );
        }
        let edit = json!({ "file_path": "/repo/src/a.rs" });
        assert_eq!(
            ask("Edit: /repo/src/a.rs", "Edit", ToolKind::Edit, edit.clone()),
            asks("Edit this file?", Some("src/a.rs"))
        );
        assert_eq!(
            ask(
                "mcp__linear__get_issue",
                "mcp__linear__get_issue",
                ToolKind::Other,
                Value::Null
            ),
            asks("Use get_issue from linear?", None)
        );
    }

    #[test]
    fn a_title_that_says_more_than_its_call_stays() {
        let edit = json!({ "file_path": "/repo/src/a.rs" });
        assert_eq!(
            ask("Edit 3 files", "Edit", ToolKind::Edit, edit),
            asks("Edit 3 files?", None)
        );
        let command = json!({ "command": "bun repl" });
        for title in ["Send input to bun repl", "Grant extra permissions"] {
            assert_eq!(
                ask(title, "Bash", ToolKind::Shell, command.clone()),
                asks(&format!("{title}?"), None)
            );
        }
        assert_eq!(
            ask("Bash", "Bash", ToolKind::Shell, Value::Null),
            asks("Bash?", None)
        );
    }
}
