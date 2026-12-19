use super::*;

fn one(item: Value) -> Call {
    let mut calls = calls(&item).unwrap();
    assert_eq!(calls.len(), 1);
    calls.remove(0)
}

fn exec(command: &str, actions: Value) -> Value {
    json!({
        "type": "commandExecution",
        "id": "e1",
        "command": command,
        "commandActions": actions,
        "status": "completed",
        "aggregatedOutput": "out",
        "exitCode": 0,
    })
}

#[test]
fn shells_are_unwrapped() {
    let pwsh = r#""C:\\Program Files\\PowerShell\\7\\pwsh.exe" -Command 'git status --short'"#;
    assert_eq!(unwrap_shell(pwsh), "git status --short");
    assert_eq!(
        unwrap_shell(r#"pwsh.exe -NoProfile -Command "Set-Content x -Value 'it''s'""#),
        "Set-Content x -Value 'it''s'"
    );
    assert_eq!(unwrap_shell("pwsh -Command 'it''s'"), "it's");
    assert_eq!(unwrap_shell("/bin/bash -lc 'ls -la'"), "ls -la");
    assert_eq!(
        unwrap_shell(r#"/bin/zsh -lc "echo \"hi\" \$HOME""#),
        r#"echo "hi" $HOME"#
    );
    assert_eq!(unwrap_shell(r#"bash -lc 'a '"'"'b'"#), "a 'b");
    assert_eq!(unwrap_shell("bash -l -c 'x'"), "x");
    assert_eq!(unwrap_shell("cargo test"), "cargo test");
    assert_eq!(unwrap_shell("bash script.sh"), "bash script.sh");
}

#[test]
fn a_command_is_a_shell_call() {
    let call = one(exec(
        "bash -lc 'cargo test'",
        json!([{ "type": "unknown", "command": "cargo test" }]),
    ));
    assert_eq!(call.status, ItemStatus::Completed);
    assert_eq!(call.call.tool, ToolKind::Shell);
    assert_eq!(call.call.title, "cargo test");
    assert_eq!(call.call.input, json!({ "command": "cargo test" }));
    assert_eq!(call.call.output.as_deref(), Some("out"));
}

#[test]
fn a_lone_read_or_search_is_one() {
    let read = one(exec(
        "bash -lc 'cat src/a.rs'",
        json!([{ "type": "read", "command": "cat src/a.rs", "name": "a.rs", "path": "/w/src/a.rs" }]),
    ));
    assert_eq!(read.call.tool, ToolKind::Read);
    assert_eq!(read.call.input["file_path"], "/w/src/a.rs");

    let search = one(exec(
        "bash -lc 'rg foo src'",
        json!([{ "type": "search", "command": "rg foo src", "query": "foo", "path": "src" }]),
    ));
    assert_eq!(search.call.tool, ToolKind::Search);
    assert_eq!(search.call.input["pattern"], "foo");
    assert_eq!(search.call.input["path"], "src");

    let both = one(exec(
        "bash -lc 'cat a && cat b'",
        json!([
            { "type": "read", "command": "cat a", "name": "a", "path": "/w/a" },
            { "type": "read", "command": "cat b", "name": "b", "path": "/w/b" },
        ]),
    ));
    assert_eq!(both.call.tool, ToolKind::Shell);
    assert_eq!(both.call.input["command"], "cat a && cat b");
}

#[test]
fn a_failed_command_names_its_exit_code() {
    let mut item = exec("bash -lc 'false'", json!([]));
    item["status"] = json!("failed");
    item["exitCode"] = json!(2);
    let call = one(item);
    assert_eq!(call.status, ItemStatus::Failed);
    assert_eq!(call.call.output.as_deref(), Some("Exit code 2\nout"));

    let mut item = exec("bash -lc 'rm -rf x'", json!([]));
    item["status"] = json!("declined");
    item["aggregatedOutput"] = Value::Null;
    item["exitCode"] = Value::Null;
    let call = one(item);
    assert_eq!(call.status, ItemStatus::Failed);
    assert_eq!(call.call.output.as_deref(), Some(DENIED));
}

#[test]
fn a_file_change_is_a_call_per_file() {
    let diff = "@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -10,2 +10,3 @@\n x\n+y\n z\n\\ No newline at end of file\n";
    let item = json!({
        "type": "fileChange",
        "id": "f1",
        "status": "completed",
        "changes": [
            { "path": "/w/new.txt", "kind": { "type": "add" }, "diff": "one\ntwo\n" },
            { "path": "/w/a.txt", "kind": { "type": "update", "move_path": null }, "diff": diff },
            { "path": "/w/old.txt", "kind": { "type": "delete" }, "diff": "gone\n" },
            { "path": "/w/c.txt", "kind": { "type": "update", "move_path": "/w/d.txt" }, "diff": "" },
        ],
    });
    let calls = calls(&item).unwrap();
    let summary: Vec<(usize, ToolKind, &str)> = (calls.iter())
        .map(|c| (c.index, c.call.tool, c.call.title.as_str()))
        .collect();
    assert_eq!(
        summary,
        [
            (0, ToolKind::Write, "/w/new.txt"),
            (1, ToolKind::Edit, "/w/a.txt"),
            (2, ToolKind::Edit, "/w/old.txt"),
            (3, ToolKind::Edit, "/w/d.txt"),
        ]
    );
    assert_eq!(calls[0].call.input["content"], "one\ntwo\n");
    assert_eq!(
        calls[1].call.input["edits"],
        json!([
            { "old_string": "a\nb\nc\n", "new_string": "a\nB\nc\n" },
            { "old_string": "x\nz\n", "new_string": "x\ny\nz\n" },
        ])
    );
    assert_eq!(
        calls[2].call.input["edits"],
        json!([{ "old_string": "gone\n", "new_string": "" }])
    );
}

#[test]
fn mcp_and_web_calls() {
    let mcp = one(json!({
        "type": "mcpToolCall",
        "id": "m1",
        "server": "github",
        "tool": "get_issue",
        "arguments": { "number": 1 },
        "status": "completed",
        "result": { "content": [{ "type": "text", "text": "Issue 1" }] },
    }));
    assert_eq!(mcp.call.tool, ToolKind::Other);
    assert_eq!(mcp.call.name, "mcp__github__get_issue");
    assert_eq!(mcp.call.input, json!({ "number": 1 }));
    assert_eq!(mcp.call.output.as_deref(), Some("Issue 1"));

    let failed = one(json!({
        "type": "mcpToolCall",
        "id": "m2",
        "server": "s",
        "tool": "t",
        "arguments": {},
        "status": "failed",
        "error": { "message": "nope" },
    }));
    assert_eq!(failed.status, ItemStatus::Failed);
    assert_eq!(failed.call.output.as_deref(), Some("nope"));

    let search = one(json!({
        "type": "webSearch",
        "id": "w1",
        "query": "gpui list",
        "action": { "type": "search", "query": "gpui list" },
    }));
    assert_eq!(search.call.tool, ToolKind::Search);
    assert_eq!(search.call.input["pattern"], "gpui list");

    let page = one(json!({
        "type": "webSearch",
        "id": "w2",
        "query": "",
        "action": { "type": "openPage", "url": "https://kune.codes" },
    }));
    assert_eq!(page.call.tool, ToolKind::Fetch);
    assert_eq!(page.call.input["url"], "https://kune.codes");
}

#[test]
fn agents_and_images() {
    let agent = one(json!({
        "type": "collabAgentToolCall",
        "id": "c1",
        "tool": "spawnAgent",
        "prompt": "Find the bug",
        "status": "completed",
        "senderThreadId": "t1",
        "receiverThreadIds": [],
        "agentsStates": {},
    }));
    assert_eq!(agent.call.tool, ToolKind::Task);
    assert_eq!(agent.call.input["prompt"], "Find the bug");

    let image = one(json!({ "type": "imageView", "id": "i1", "path": "/w/a.png" }));
    assert_eq!(image.call.tool, ToolKind::Read);
    assert_eq!(image.call.input["file_path"], "/w/a.png");

    assert!(calls(&json!({ "type": "agentMessage", "id": "a1", "text": "" })).is_none());
}

#[test]
fn sleeps() {
    let sleep = one(json!({ "type": "sleep", "id": "s1", "durationMs": 10_000 }));
    assert_eq!(sleep.call.name, "sleep");
    assert_eq!(sleep.call.tool, ToolKind::Other);
    assert_eq!(sleep.call.input["duration_ms"], 10_000);
    assert_eq!(sleep.status, ItemStatus::Completed);
}

#[test]
fn generated_images_go_beside_the_call() {
    let item = |status: &str, result: &str| {
        json!({
            "type": "imageGeneration",
            "id": "g1",
            "status": status,
            "revisedPrompt": "A red fox",
            "failure": null,
            "savedPath": "/w/fox.png",
            "result": result,
        })
    };
    let image = one(item("completed", "aGVsbG8="));
    let data = GeneratedImage::Base64("aGVsbG8=".into());
    assert_eq!(image.image, Some(data));
    let saved = one(item("completed", "")).image;
    assert_eq!(saved, Some(GeneratedImage::File("/w/fox.png".into())));
    assert_eq!(one(item("failed", "aGVsbG8=")).image, None);
    assert_eq!(image.call.name, "imageGeneration");
    assert_eq!(image.call.title, "A red fox");
    assert_eq!(image.call.input, json!({ "prompt": "A red fox" }));
    assert_eq!(image.call.output.as_deref(), Some("/w/fox.png"));
    assert_eq!(image.status, ItemStatus::Completed);

    let refused = one(json!({
        "type": "imageGeneration",
        "id": "g2",
        "status": "completed",
        "revisedPrompt": null,
        "failure": { "type": "usageLimitExceeded", "limitId": "images", "resetsAt": null },
    }));
    assert_eq!(refused.status, ItemStatus::Failed);
    assert_eq!(refused.image, None);
    assert_eq!(refused.call.input, json!({}));
    assert!(refused.call.output.unwrap().contains("limit"));
}
