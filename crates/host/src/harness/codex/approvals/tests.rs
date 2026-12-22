use protocol::ToolKind;

use super::*;

const COMMAND: &str = "item/commandExecution/requestApproval";
const FILE_CHANGE: &str = "item/fileChange/requestApproval";
const PERMISSIONS: &str = "item/permissions/requestApproval";

fn call(tool: ToolKind, title: &str, input: Value) -> ToolCall {
    ToolCall {
        name: "x".into(),
        title: title.into(),
        tool,
        input,
        output: None,
    }
}

fn shell(command: &str) -> ToolCall {
    call(ToolKind::Shell, command, json!({ "command": command }))
}

fn write(path: &str) -> ToolCall {
    call(
        ToolKind::Write,
        path,
        json!({ "file_path": path, "content": "" }),
    )
}

fn cwd() -> &'static Path {
    Path::new("/w")
}

#[test]
fn a_command_is_its_script() {
    let params = json!({ "command": "bash -lc 'git push'", "reason": "Needs to push." });
    let asked = request(
        COMMAND,
        &params,
        Access::Supervised,
        &[shell("git push")],
        cwd(),
    )
    .unwrap();
    assert_eq!(asked.title, "Run git push");
    assert_eq!(asked.detail.as_deref(), Some("Needs to push."));
    assert!(!asked.allowed);

    // Without its call, from the request; input to a running command says so.
    let params = json!({ "command": "bash -lc 'cat'", "kind": "writeStdin" });
    let asked = request(COMMAND, &params, Access::Supervised, &[], cwd()).unwrap();
    assert_eq!(asked.title, "Send input to cat");
    assert_eq!(asked.detail, None);
}

#[test]
fn full_access_allows_all_but_the_network() {
    let params = json!({ "command": "ls" });
    let calls = [shell("ls")];
    assert!(
        request(COMMAND, &params, Access::FullAccess, &calls, cwd())
            .unwrap()
            .allowed
    );
    assert!(
        !request(COMMAND, &params, Access::Auto, &calls, cwd())
            .unwrap()
            .allowed
    );

    let params = json!({
        "command": "curl example.com",
        "networkApprovalContext": { "host": "example.com", "protocol": "https" },
    });
    let asked = request(COMMAND, &params, Access::FullAccess, &calls, cwd()).unwrap();
    assert!(!asked.allowed);
    assert_eq!(
        asked.detail.as_deref(),
        Some("Wants network access to example.com (https).")
    );
}

#[test]
fn accepting_edits_allows_them_in_bounds() {
    let calls = [write("/w/src/a.rs")];
    let asked = request(FILE_CHANGE, &json!({}), Access::AcceptEdits, &calls, cwd()).unwrap();
    assert_eq!(
        asked.title,
        format!("Edit {}", Path::new("src/a.rs").display())
    );
    assert!(asked.allowed);
    assert!(
        !request(FILE_CHANGE, &json!({}), Access::Supervised, &calls, cwd())
            .unwrap()
            .allowed
    );

    let wider = json!({ "grantRoot": "/etc" });
    let asked = request(FILE_CHANGE, &wider, Access::AcceptEdits, &calls, cwd()).unwrap();
    assert!(!asked.allowed);
    assert!(asked.detail.unwrap().contains("anywhere under /etc"));

    let two = [write("/w/a"), write("/w/b")];
    let asked = request(FILE_CHANGE, &json!({}), Access::Supervised, &two, cwd()).unwrap();
    assert_eq!(asked.title, "Edit 2 files");
}

#[test]
fn permissions_say_what_they_grant() {
    let asked = json!({
        "network": { "enabled": true },
        "fileSystem": { "write": ["/tmp/x"], "entries": [{ "access": "read", "path": "/etc" }] },
    });
    let params = json!({ "permissions": asked });
    let request = request(PERMISSIONS, &params, Access::Supervised, &[], cwd()).unwrap();
    assert_eq!(
        request.detail.as_deref(),
        Some("Network access\nWrite /tmp/x\nRead /etc")
    );
    let granted = response(&request.kind, ApprovalDecision::AllowForSession);
    assert_eq!(granted["scope"], "session");
    assert_eq!(granted["permissions"]["network"], asked["network"]);
    let denied = response(&request.kind, ApprovalDecision::Deny);
    assert_eq!(denied, json!({ "permissions": {}, "scope": "turn" }));
    assert_eq!(cancel(&request.kind), denied);
}

#[test]
fn an_mcp_servers_tool() {
    const ELICITATION: &str = "mcpServer/elicitation/request";
    let params = json!({
        "serverName": "issues",
        "message": "Allow the issues MCP server to run tool \"close\"?",
        "mode": "form",
        "requestedSchema": { "type": "object", "properties": {} },
        "_meta": {
            "codex_approval_kind": "mcp_tool_call",
            "persist": ["session", "always"],
            "tool_name": "close",
            "tool_params": { "id": 7, "reason": "Done" },
        },
    });
    let asked = request(ELICITATION, &params, Access::Auto, &[], cwd()).unwrap();
    assert_eq!(asked.title, "Use close from issues");
    assert_eq!(asked.detail.as_deref(), Some("id: 7\nreason: Done"));
    assert!(!asked.allowed);
    let full = request(ELICITATION, &params, Access::FullAccess, &[], cwd()).unwrap();
    assert!(full.allowed);

    let decide = |decision| response(&asked.kind, decision);
    let allowed = decide(ApprovalDecision::Allow);
    assert_eq!(allowed, json!({ "action": "accept", "content": {} }));
    let session = decide(ApprovalDecision::AllowForSession);
    assert_eq!(session["_meta"]["persist"], "session");
    let denied = decide(ApprovalDecision::Deny);
    assert_eq!(denied, json!({ "action": "decline" }));
    assert_eq!(cancel(&asked.kind), json!({ "action": "cancel" }));

    // A question of the server's own isn't for Kune to accept.
    let own = json!({ "serverName": "issues", "mode": "form", "message": "Your name?" });
    let own = request(ELICITATION, &own, Access::FullAccess, &[], cwd());
    assert_eq!(own, None);
}

#[test]
fn decisions_and_other_requests() {
    let decide = |decision| response(&Kind::Decision, decision)["decision"].clone();
    assert_eq!(decide(ApprovalDecision::Allow), "accept");
    assert_eq!(
        decide(ApprovalDecision::AllowForSession),
        "acceptForSession"
    );
    assert_eq!(decide(ApprovalDecision::Deny), "decline");
    assert_eq!(cancel(&Kind::Decision), json!({ "decision": "cancel" }));
    let other = request("item/tool/call", &json!({}), Access::FullAccess, &[], cwd());
    assert_eq!(other, None);
}
