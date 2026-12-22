use std::path::Path;

use protocol::{Access, ApprovalDecision, ToolCall};
use serde_json::{Map, Value, json};

use super::tools;

// How a request is answered.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Kind {
    // Commands and file changes: `{ decision }`.
    Decision,
    // `{ permissions, scope }`, granting what was asked.
    Permissions(Value),
    // An MCP server's tool: `{ action }`.
    Elicitation,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Request {
    pub kind: Kind,
    pub title: String,
    pub detail: Option<String>,
    // Allowed without asking, at this access.
    pub allowed: bool,
}

// What an approval request asks, as the user sees it; `None` for requests that aren't
// approvals. `calls` are the item's calls, its parts in order.
pub(super) fn request(
    method: &str,
    params: &Value,
    access: Access,
    calls: &[ToolCall],
    cwd: &Path,
) -> Option<Request> {
    let full = access == Access::FullAccess;
    let reason = (params["reason"].as_str())
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(str::to_owned);
    match method {
        "item/commandExecution/requestApproval" => {
            let command = match calls.first() {
                Some(call) => call.input["command"]
                    .as_str()
                    .unwrap_or(&call.title)
                    .to_owned(),
                None => tools::unwrap_shell(params["command"].as_str().unwrap_or_default()),
            };
            let command = command.lines().next().unwrap_or_default().trim().to_owned();
            let title = match params["kind"].as_str() {
                Some("writeStdin") => format!("Send input to {command}"),
                _ => format!("Run {command}"),
            };
            // A sandboxed command that wants the network names the host.
            let network = &params["networkApprovalContext"];
            let host = network["host"].as_str().filter(|host| !host.is_empty());
            let amendments = (params["proposedNetworkPolicyAmendments"].as_array())
                .is_some_and(|amendments| !amendments.is_empty());
            let wants = host.map(|host| {
                let protocol = network["protocol"].as_str().unwrap_or("network");
                format!("Wants network access to {host} ({protocol}).")
            });
            Some(Request {
                kind: Kind::Decision,
                title,
                detail: lines([wants, reason]),
                // Reaching past the network policy is the user's call even in full access.
                allowed: full && host.is_none() && !amendments,
            })
        }
        "item/fileChange/requestApproval" => {
            let paths: Vec<String> = (calls.iter())
                .filter_map(|call| call.input["file_path"].as_str())
                .map(|path| relative(path, cwd))
                .collect();
            let title = match paths.as_slice() {
                [path] => format!("Edit {path}"),
                [] => "Edit files".to_owned(),
                paths => format!("Edit {} files", paths.len()),
            };
            // Accepting also opens writes under this root for the session.
            let root = params["grantRoot"].as_str().filter(|root| !root.is_empty());
            let grant = root.map(|root| {
                format!("Also allows writing anywhere under {root} for the rest of the session.")
            });
            Some(Request {
                kind: Kind::Decision,
                title,
                detail: lines([reason, grant]),
                // Accepting edits isn't widening where they may go.
                allowed: full || (access == Access::AcceptEdits && root.is_none()),
            })
        }
        "item/permissions/requestApproval" => {
            let asked = &params["permissions"];
            Some(Request {
                kind: Kind::Permissions(asked.clone()),
                title: "Grant extra permissions".to_owned(),
                detail: lines([describe_permissions(asked), reason]),
                allowed: full,
            })
        }
        // Also how a server asks the user something itself, which isn't an approval.
        "mcpServer/elicitation/request"
            if params["_meta"]["codex_approval_kind"] == "mcp_tool_call" =>
        {
            let server = params["serverName"].as_str().unwrap_or_default();
            let title = match params["_meta"]["tool_name"].as_str() {
                Some(tool) => format!("Use {tool} from {server}"),
                None => format!("Use {server}"),
            };
            Some(Request {
                kind: Kind::Elicitation,
                title,
                detail: describe_arguments(&params["_meta"]["tool_params"]),
                allowed: full,
            })
        }
        _ => None,
    }
}

// Codex takes decisions its request didn't list: recorded, `decline` and `acceptForSession`
// went through without being offered.
pub(super) fn response(kind: &Kind, decision: ApprovalDecision) -> Value {
    match kind {
        Kind::Decision => json!({
            "decision": match decision {
                ApprovalDecision::Allow => "accept",
                ApprovalDecision::AllowForSession => "acceptForSession",
                ApprovalDecision::Deny | ApprovalDecision::Unknown => "decline",
            }
        }),
        Kind::Permissions(asked) => {
            let mut granted = Map::new();
            if matches!(
                decision,
                ApprovalDecision::Allow | ApprovalDecision::AllowForSession
            ) {
                for key in ["network", "fileSystem"] {
                    if let Some(value) = asked.get(key).filter(|value| !value.is_null()) {
                        granted.insert(key.to_owned(), value.clone());
                    }
                }
            }
            let scope = match decision {
                ApprovalDecision::AllowForSession => "session",
                _ => "turn",
            };
            json!({ "permissions": granted, "scope": scope })
        }
        Kind::Elicitation => match decision {
            ApprovalDecision::Allow => json!({ "action": "accept", "content": {} }),
            ApprovalDecision::AllowForSession => json!({
                "action": "accept",
                "content": {},
                "_meta": { "persist": "session" },
            }),
            ApprovalDecision::Deny | ApprovalDecision::Unknown => json!({ "action": "decline" }),
        },
    }
}

// The answer that withdraws a request as the turn stops: declining would have it carry on.
pub(super) fn cancel(kind: &Kind) -> Value {
    match kind {
        Kind::Decision => json!({ "decision": "cancel" }),
        Kind::Permissions(_) => response(kind, ApprovalDecision::Deny),
        Kind::Elicitation => json!({ "action": "cancel" }),
    }
}

fn lines<const N: usize>(parts: [Option<String>; N]) -> Option<String> {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn relative(path: &str, cwd: &Path) -> String {
    let path = Path::new(path);
    path.strip_prefix(cwd)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn describe_arguments(arguments: &Value) -> Option<String> {
    let lines: Vec<String> = (arguments.as_object().into_iter().flatten())
        .map(|(name, value)| match value.as_str() {
            Some(text) => format!("{name}: {text}"),
            None => format!("{name}: {value}"),
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

// What a permissions request asks for, a line each.
fn describe_permissions(asked: &Value) -> Option<String> {
    let mut lines = Vec::new();
    if asked["network"]["enabled"].as_bool() == Some(true) {
        lines.push("Network access".to_owned());
    }
    let file_system = &asked["fileSystem"];
    for (key, verb) in [("read", "Read"), ("write", "Write")] {
        let paths = (file_system[key].as_array().into_iter().flatten()).filter_map(Value::as_str);
        lines.extend(paths.map(|path| format!("{verb} {path}")));
    }
    for entry in (file_system["entries"].as_array().into_iter()).flatten() {
        let access = match entry["access"].as_str() {
            Some("read") => "Read",
            Some("write") => "Write",
            Some("deny") => "No access to",
            _ => continue,
        };
        let path = &entry["path"];
        let shown = (path.as_str().map(str::to_owned))
            .or_else(|| {
                let object = path.as_object()?;
                object.values().find_map(|v| v.as_str().map(str::to_owned))
            })
            .unwrap_or_else(|| path.to_string());
        lines.push(format!("{access} {shown}"));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests;
