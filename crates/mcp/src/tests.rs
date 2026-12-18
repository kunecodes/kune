use protocol::{
    ContentBlock, HarnessId, HostState, Item, ItemKind, ItemStatus, Project, ProjectId, RunConfig,
    Thread, ThreadStatus, Timestamp, ToolCall, ToolKind, Worktree,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::*;

struct Fake {
    state: HostState,
    threads: Vec<ThreadState>,
    device: Device,
}

impl Backend for Fake {
    fn device(&self) -> Device {
        self.device.clone()
    }

    fn state(&self) -> McpFuture<Option<HostState>> {
        let state = self.state.clone();
        Box::pin(async move { Some(state) })
    }

    fn thread(&self, thread_id: ThreadId) -> McpFuture<Option<ThreadState>> {
        let thread = (self.threads.iter()).find(|thread| thread.thread_id == thread_id);
        let thread = thread.cloned();
        Box::pin(async move { thread })
    }
}

fn fake() -> (Fake, Origin) {
    let project = Project {
        id: ProjectId::generate(),
        name: "kune".into(),
        root: "/src/kune".to_owned().into(),
        created_at: Timestamp::now(),
    };
    let thread = Thread {
        id: ThreadId::generate(),
        project_id: project.id,
        title: "Add an MCP server".into(),
        harness: HarnessId::CLAUDE_CODE,
        worktree: None,
        status: ThreadStatus::Running,
        archived: false,
        pinned_at: None,
        config: RunConfig {
            model: Some("haiku".into()),
            ..RunConfig::default()
        },
        created_at: Timestamp::now(),
        updated_at: Timestamp::now(),
    };
    let origin = Origin {
        thread_id: thread.id,
        session_id: SessionId::generate(),
    };
    let fake = Fake {
        state: HostState {
            projects: vec![project],
            threads: vec![thread],
            harnesses: Vec::new(),
        },
        threads: Vec::new(),
        device: Device {
            id: DeviceId::generate(),
            name: "Studio".into(),
        },
    };
    (fake, origin)
}

struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

async fn post(url: &str, headers: &[(&str, &str)], body: &Value) -> Reply {
    let address = url.trim_start_matches("http://").trim_end_matches("/mcp");
    let mut stream = TcpStream::connect(address).await.unwrap();
    let body = body.to_string();
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&body);
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    Reply {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        body: body.to_owned(),
    }
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

#[tokio::test]
async fn whoami_over_http() {
    let (fake, origin) = fake();
    let thread = fake.state.threads[0].clone();
    let device = fake.device.clone();
    let (server, listener) = bind().unwrap();
    tokio::spawn(listener.serve(fake));
    let grant = server.grant(origin);
    let endpoint = grant.endpoint().clone();
    let authorization = endpoint.authorization();
    let auth = [("Authorization", authorization.as_str())];

    let init = post(
        &endpoint.url,
        &auth,
        &request(1, "initialize", json!({ "protocolVersion": "2025-06-18" })),
    )
    .await;
    assert_eq!(init.status, 200);
    let init = init.json();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], NAME);

    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(post(&endpoint.url, &auth, &initialized).await.status, 202);

    let list = post(&endpoint.url, &auth, &request(2, "tools/list", json!({}))).await;
    let names: Vec<Value> = (list.json()["result"]["tools"].as_array().unwrap().iter())
        .map(|tool| tool["name"].clone())
        .collect();
    assert_eq!(
        names,
        vec![json!("whoami"), json!("list_threads"), json!("read_thread")]
    );

    let call = request(
        3,
        "tools/call",
        json!({ "name": "whoami", "arguments": {} }),
    );
    let whoami = post(&endpoint.url, &auth, &call).await.json();
    let result = &whoami["result"];
    assert_eq!(result["isError"], false);
    let me = &result["structuredContent"];
    assert_eq!(me["thread"]["id"], json!(thread.id));
    assert_eq!(me["thread"]["title"], "Add an MCP server");
    assert_eq!(me["thread"]["harness"], "claude_code");
    assert_eq!(me["thread"]["model"], "haiku");
    assert_eq!(me["sessionId"], json!(origin.session_id));
    assert_eq!(me["project"]["name"], "kune");
    assert_eq!(me["cwd"], "/src/kune");
    assert_eq!(me["worktree"], Value::Null);
    assert_eq!(me["device"]["id"], json!(device.id));
    assert_eq!(me["device"]["name"], "Studio");

    let unknown = request(4, "tools/call", json!({ "name": "nope" }));
    let unknown = post(&endpoint.url, &auth, &unknown).await.json();
    assert_eq!(unknown["error"]["code"], -32602);
    let unknown = post(&endpoint.url, &auth, &request(5, "nope", json!({})))
        .await
        .json();
    assert_eq!(unknown["error"]["code"], -32601);

    drop(grant);
    let revoked = post(&endpoint.url, &auth, &request(6, "ping", json!({}))).await;
    assert_eq!(revoked.status, 401);
}

#[tokio::test]
async fn refuses_strangers() {
    let (fake, origin) = fake();
    let (server, listener) = bind().unwrap();
    tokio::spawn(listener.serve(fake));
    let grant = server.grant(origin);
    let url = &grant.endpoint().url;
    let authorization = grant.endpoint().authorization();
    let ping = request(1, "ping", json!({}));

    assert_eq!(post(url, &[], &ping).await.status, 401);
    let wrong = [("Authorization", "Bearer 00")];
    assert_eq!(post(url, &wrong, &ping).await.status, 401);
    let browser = [
        ("Authorization", authorization.as_str()),
        ("Origin", "https://example.com"),
    ];
    assert_eq!(post(url, &browser, &ping).await.status, 403);
    let ok = [("Authorization", authorization.as_str())];
    assert_eq!(post(url, &ok, &ping).await.status, 200);
}

#[tokio::test]
async fn the_versions_it_speaks() {
    let (fake, origin) = fake();
    let initialize =
        |version: &str| request(1, "initialize", json!({ "protocolVersion": version }));
    let reply = jsonrpc::handle(&fake, origin, initialize("2024-11-05"))
        .await
        .unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2024-11-05");
    let reply = jsonrpc::handle(&fake, origin, initialize("2099-01-01"))
        .await
        .unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-11-25");
}

#[tokio::test]
async fn arguments_that_arent_an_object_are_a_tool_error() {
    let (fake, origin) = fake();
    let call = request(
        1,
        "tools/call",
        json!({ "name": "whoami", "arguments": [1] }),
    );
    let reply = jsonrpc::handle(&fake, origin, call).await.unwrap();
    assert_eq!(reply["result"]["isError"], true);
    assert_eq!(
        reply["result"]["content"][0]["text"],
        "invalid arguments: expected an object"
    );
}

async fn call_tool(fake: &Fake, origin: Origin, name: &str, arguments: Value) -> Value {
    let call = request(
        1,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    );
    let reply = jsonrpc::handle(fake, origin, call).await.unwrap();
    reply["result"].clone()
}

fn other_thread(project_id: ProjectId, title: &str, updated_at: i64) -> Thread {
    Thread {
        id: ThreadId::generate(),
        project_id,
        title: title.into(),
        harness: HarnessId::CODEX,
        worktree: None,
        status: ThreadStatus::Idle,
        archived: false,
        pinned_at: None,
        config: RunConfig::default(),
        created_at: Timestamp(updated_at),
        updated_at: Timestamp(updated_at),
    }
}

#[tokio::test]
async fn listing_the_other_threads() {
    let (mut fake, origin) = fake();
    let project_id = fake.state.projects[0].id;
    let elsewhere = Project {
        id: ProjectId::generate(),
        name: "site".into(),
        root: "/src/site".to_owned().into(),
        created_at: Timestamp::now(),
    };
    let mut running = other_thread(project_id, "Fix the relay", 1_800_000_000_000);
    running.status = ThreadStatus::AwaitingApproval;
    running.worktree = Some(Worktree {
        path: "/src/kune-relay".to_owned().into(),
        branch: "relay".into(),
    });
    let older = other_thread(project_id, "Older", 1_700_000_000_000);
    let mut archived = other_thread(project_id, "Archived", 1_900_000_000_000);
    archived.archived = true;
    let other_project = other_thread(elsewhere.id, "Landing page", 1_750_000_000_000);
    fake.state.projects.push(elsewhere);
    (fake.state.threads).extend([older, running.clone(), archived, other_project]);

    let result = call_tool(&fake, origin, "list_threads", json!({})).await;
    assert_eq!(result["isError"], false);
    let threads = result["structuredContent"]["threads"].as_array().unwrap();
    let titles: Vec<&str> = threads
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Fix the relay", "Older"]);
    let first = &threads[0];
    assert_eq!(first["id"], json!(running.id));
    assert_eq!(first["harness"], "codex");
    assert_eq!(first["model"], Value::Null);
    assert_eq!(first["status"], "waiting");
    assert_eq!(first["worktree"]["branch"], "relay");
    assert_eq!(first["updatedAt"], "2027-01-15T08:00:00Z");
    assert!(first.get("project").is_none());

    let result = call_tool(&fake, origin, "list_threads", json!({ "all": true })).await;
    let threads = result["structuredContent"]["threads"].as_array().unwrap();
    let titles: Vec<&str> = threads
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Fix the relay", "Landing page", "Older"]);
    assert_eq!(threads[1]["project"], "site");
}

#[tokio::test]
async fn reading_a_thread() {
    let (mut fake, origin) = fake();
    let project_id = fake.state.projects[0].id;
    let thread = other_thread(project_id, "Fix the relay", 1_800_000_000_000);
    let session_id = SessionId::generate();
    let item = |status, kind| Item::new(session_id, None, status, kind);
    let tool = |name: &str, title: &str, tool, input| {
        ItemKind::ToolCall(ToolCall {
            name: name.into(),
            title: title.into(),
            tool,
            input,
            output: None,
        })
    };
    let mut events = ThreadState::new(thread.id);
    events.items = vec![
        item(
            ItemStatus::Completed,
            ItemKind::UserMessage {
                content: vec![
                    ContentBlock::Text {
                        text: "look at ".into(),
                    },
                    ContentBlock::FileRef {
                        path: "src/relay.rs".to_owned().into(),
                    },
                ],
            },
        ),
        item(
            ItemStatus::Completed,
            ItemKind::Reasoning { text: "hmm".into() },
        ),
        item(
            ItemStatus::Completed,
            ItemKind::AssistantMessage {
                text: "On it.".into(),
            },
        ),
        item(
            ItemStatus::Completed,
            tool(
                "Edit",
                "src/relay.rs",
                ToolKind::Edit,
                json!({ "file_path": "src/relay.rs" }),
            ),
        ),
        item(
            ItemStatus::InProgress,
            tool(
                "Bash",
                "cargo test",
                ToolKind::Shell,
                json!({ "command": "cargo test" }),
            ),
        ),
        item(
            ItemStatus::Completed,
            ItemKind::AssistantMessage {
                text: "x".repeat(5000),
            },
        ),
    ];
    fake.state.threads.push(thread.clone());
    fake.threads.push(events);

    let id = json!(thread.id);
    let result = call_tool(&fake, origin, "read_thread", json!({ "id": id })).await;
    assert_eq!(result["isError"], false, "{result}");
    let read = &result["structuredContent"];
    assert_eq!(read["thread"]["title"], "Fix the relay");
    assert_eq!(read["thread"]["project"], "kune");
    assert_eq!(read["thread"]["status"], "idle");
    assert_eq!(read["earlier"], 0);
    let entries = read["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 5);
    assert_eq!(
        entries[0],
        json!({ "type": "user", "text": "look at @src/relay.rs" })
    );
    assert_eq!(entries[1], json!({ "type": "assistant", "text": "On it." }));
    assert_eq!(
        entries[2],
        json!({ "type": "edit", "file": "src/relay.rs" })
    );
    assert_eq!(
        entries[3],
        json!({
            "type": "tool",
            "kind": "shell",
            "name": "Bash",
            "title": "cargo test",
            "status": "in_progress",
        })
    );
    let long = entries[4]["text"].as_str().unwrap();
    assert_eq!(long.chars().count(), 4001);
    assert!(long.ends_with('…'));

    let result = call_tool(
        &fake,
        origin,
        "read_thread",
        json!({ "id": id, "limit": 2 }),
    )
    .await;
    let read = &result["structuredContent"];
    assert_eq!(read["earlier"], 3);
    assert_eq!(read["entries"][0]["title"], "cargo test");

    let result = call_tool(
        &fake,
        origin,
        "read_thread",
        json!({ "id": id, "limit": 0 }),
    )
    .await;
    assert_eq!(result["isError"], true);
    let unknown = json!(ThreadId::generate());
    let result = call_tool(&fake, origin, "read_thread", json!({ "id": unknown })).await;
    assert_eq!(result["isError"], true);
    let result = call_tool(&fake, origin, "read_thread", json!({})).await;
    assert_eq!(result["content"][0]["text"], "missing argument: id");
}

#[test]
fn reading_arguments() {
    let value = json!({ "path": "src/lib.rs", "limit": 5, "skipped": null });
    let args = tools::Args::new(Some(&value)).unwrap();
    assert_eq!(args.required::<String>("path").unwrap(), "src/lib.rs");
    assert_eq!(args.optional::<u32>("limit").unwrap(), Some(5));
    assert_eq!(args.optional::<u32>("skipped").unwrap(), None);
    assert_eq!(args.optional::<u32>("absent").unwrap(), None);
    assert_eq!(
        args.required::<u32>("absent").unwrap_err(),
        "missing argument: absent"
    );
    let invalid = args.required::<u32>("path").unwrap_err();
    assert!(invalid.starts_with("invalid argument path: "), "{invalid}");

    let none = tools::Args::new(None).unwrap();
    assert_eq!(none.optional::<String>("path").unwrap(), None);
    assert!(tools::Args::new(Some(&json!("path"))).is_err());
}

#[test]
fn endpoints_keep_the_token_out_of_logs() {
    let endpoint = Endpoint {
        url: "http://127.0.0.1:1/mcp".into(),
        token: "secret".into(),
    };
    assert!(!format!("{endpoint:?}").contains("secret"));
}
