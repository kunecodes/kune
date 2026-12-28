use std::path::{Component, Path, PathBuf};

use protocol::{Access, ApprovalDecision, ToolCall, ToolKind};
use serde_json::{Value, json};

// What Claude Code says of a call the user denied; the timeline shows it as denied.
const DENIED: &str = "The user denied this.";
const KUNE_TOOLS: &str = "mcp__kune__";

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Request {
    pub(super) title: String,
    pub(super) detail: Option<String>,
    // What allowing it for the session allows. Kune remembers it: Grok would keep it for good.
    pub(super) grant: Grant,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) enum Grant {
    // Edits in the project; elsewhere, of that file.
    Edits,
    File(PathBuf),
    Command(String),
    Tool(String),
}

pub(super) fn request(call: &ToolCall, cwd: &Path, add_dirs: &[PathBuf]) -> Request {
    let field = |key: &str| call.input[key].as_str().unwrap_or_default();
    match call.tool {
        ToolKind::Shell => Request {
            title: format!("Run {}", call.title),
            detail: Some(field("description").trim().to_owned()).filter(|d| !d.is_empty()),
            grant: Grant::Command(field("command").to_owned()),
        },
        ToolKind::Edit | ToolKind::Write if !field("file_path").is_empty() => {
            let path = resolve(field("file_path"), cwd);
            let shown = path.strip_prefix(resolve("", cwd)).unwrap_or(&path);
            Request {
                title: format!("Edit {}", shown.display()),
                detail: None,
                grant: match in_project(&path, cwd, add_dirs) {
                    true => Grant::Edits,
                    false => Grant::File(path),
                },
            }
        }
        ToolKind::Fetch => Request {
            title: format!("Fetch {}", call.title),
            detail: None,
            grant: Grant::Tool(call.name.clone()),
        },
        ToolKind::Task => Request {
            title: format!("Start subagent: {}", call.title),
            detail: None,
            grant: Grant::Tool(call.name.clone()),
        },
        _ => Request {
            title: match call
                .name
                .strip_prefix("mcp__")
                .and_then(|n| n.split_once("__"))
            {
                Some((server, tool)) => format!("Use {tool} from {server}"),
                None => call.title.clone(),
            },
            detail: arguments(&call.input),
            grant: Grant::Tool(call.name.clone()),
        },
    }
}

pub(super) fn allowed(call: &ToolCall, access: Access, grant: &Grant) -> bool {
    match access {
        Access::FullAccess => true,
        // Kune's own ask where they have to.
        _ if call.name.starts_with(KUNE_TOOLS) => true,
        Access::AcceptEdits => *grant == Grant::Edits,
        _ => false,
    }
}

// Rejected with a message Grok goes on with its turn; without one that ends.
pub(super) fn response(decision: ApprovalDecision) -> Value {
    match decision {
        ApprovalDecision::Allow | ApprovalDecision::AllowForSession => json!({
            "outcome": { "outcome": "selected", "optionId": "allow-once" },
        }),
        ApprovalDecision::Deny | ApprovalDecision::Unknown => json!({
            "outcome": { "outcome": "selected", "optionId": "reject-once" },
            "_meta": { "followup_message": DENIED },
        }),
    }
}

// Withdraws a request as the turn stops.
pub(super) fn cancelled() -> Value {
    json!({ "outcome": { "outcome": "cancelled" } })
}

fn in_project(path: &Path, cwd: &Path, add_dirs: &[PathBuf]) -> bool {
    (std::iter::once(cwd).chain(add_dirs.iter().map(PathBuf::as_path)))
        .any(|dir| starts_with(path, &resolve("", dir)))
}

fn starts_with(path: &Path, dir: &Path) -> bool {
    if !cfg!(windows) {
        return path.starts_with(dir);
    }
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(dir))
}

// Absolute, without `.` and `..`, so `src/../../x` isn't in the project. The file may not exist
// yet; what does is followed through links, as one can lead out of the project.
fn resolve(path: &str, cwd: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in cwd.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    let real = plain.ancestors().find_map(|existing| {
        let real = existing.canonicalize().ok()?;
        let rest = plain.strip_prefix(existing).ok()?;
        Some(match rest.as_os_str().is_empty() {
            true => real,
            false => real.join(rest),
        })
    });
    match real {
        Some(real) => without_verbatim(real),
        None => plain,
    }
}

// Windows' canonical paths start with `\\?\`.
fn without_verbatim(path: PathBuf) -> PathBuf {
    match path.to_string_lossy().strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

fn arguments(input: &Value) -> Option<String> {
    let lines: Vec<String> = (input.as_object().into_iter().flatten())
        .map(|(name, value)| match value.as_str() {
            Some(text) => format!("{name}: {text}"),
            None => format!("{name}: {value}"),
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, tool: ToolKind, input: Value) -> ToolCall {
        ToolCall {
            name: name.into(),
            title: "title".into(),
            tool,
            input,
            output: None,
        }
    }

    #[test]
    fn accepting_edits_stays_in_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("repo");
        let attached = dir.path().join("attached");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&attached).unwrap();
        let add_dirs = [attached.clone()];
        let allows = |path: &str| {
            let edit = call("write", ToolKind::Write, json!({ "file_path": path }));
            let request = request(&edit, &cwd, &add_dirs);
            allowed(&edit, Access::AcceptEdits, &request.grant)
        };
        assert!(allows("src/new/a.rs"));
        assert!(allows(&cwd.join("a.rs").to_string_lossy()));
        assert!(allows(&attached.join("b.txt").to_string_lossy()));
        assert!(!allows("../outside.txt"));
        assert!(!allows("src/../../repository/a.rs"));
        assert!(!allows(&dir.path().join("repo2/a.rs").to_string_lossy()));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("repo");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, cwd.join("link")).unwrap();
        let edit = call(
            "write",
            ToolKind::Write,
            json!({ "file_path": "link/a.rs" }),
        );
        let asked = request(&edit, &cwd, &[]);
        assert!(!allowed(&edit, Access::AcceptEdits, &asked.grant));
    }

    #[test]
    fn only_full_access_runs_commands_unasked() {
        let shell = call(
            "run_terminal_command",
            ToolKind::Shell,
            json!({ "command": "ls" }),
        );
        let grant = request(&shell, Path::new("/repo"), &[]).grant;
        assert_eq!(grant, Grant::Command("ls".into()));
        for (access, expected) in [
            (Access::Supervised, false),
            (Access::AcceptEdits, false),
            (Access::FullAccess, true),
        ] {
            assert_eq!(allowed(&shell, access, &grant), expected, "{access:?}");
        }
        let kune = call("mcp__kune__whoami", ToolKind::Other, json!({}));
        let grant = request(&kune, Path::new("/repo"), &[]).grant;
        assert!(allowed(&kune, Access::Supervised, &grant));
    }

    #[test]
    fn says_what_it_asks() {
        let mcp = call(
            "mcp__linear__get_issue",
            ToolKind::Other,
            json!({ "id": "K-1" }),
        );
        let asked = request(&mcp, Path::new("/repo"), &[]);
        assert_eq!(asked.title, "Use get_issue from linear");
        assert_eq!(asked.detail.as_deref(), Some("id: K-1"));
    }
}
