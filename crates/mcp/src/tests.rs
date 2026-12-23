use std::{sync::Mutex, time::Duration};

use protocol::{
    ContentBlock, Effort, HarnessId, HostState, Item, ItemId, ItemKind, ItemStatus, Project,
    ProjectId, RunConfig, Thread, ThreadStatus, Timestamp, ToolCall, ToolKind, Worktree,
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
    started: Mutex<Vec<NewThread>>,
    sent: Mutex<Vec<(ThreadId, String)>>,
    settled: Mutex<Vec<(ThreadId, Duration)>>,
    stopped: Mutex<Vec<ThreadId>>,
    secrets: Mutex<Vec<SecretAsk>>,
    approvals: Mutex<Vec<ApprovalAsk>>,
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

    fn start_thread(&self, origin: Origin, new: NewThread) -> McpFuture<Result<Thread, String>> {
        let caller = self.state.threads[0].clone();
        assert_eq!(origin.thread_id, caller.id);
        let thread = Thread {
            id: ThreadId::generate(),
            title: new.title.clone().unwrap_or_else(|| new.prompt.clone()),
            harness: new.harness.clone(),
            status: ThreadStatus::Running,
            parent: Some(caller.id),
            config: RunConfig {
                model: new.model.clone(),
                effort: new.effort,
                ..RunConfig::default()
            },
            ..caller
        };
        self.started.lock().unwrap().push(new);
        Box::pin(async move { Ok(thread) })
    }

    fn send_message(
        &self,
        _: Origin,
        thread_id: ThreadId,
        text: String,
    ) -> McpFuture<Result<(), String>> {
        self.sent.lock().unwrap().push((thread_id, text));
        Box::pin(async { Ok(()) })
    }

    // As if each thread took its request in, but hasn't stopped yet when it's `Running`.
    fn stop_thread(&self, _: Origin, thread_id: ThreadId) -> McpFuture<Result<bool, String>> {
        self.stopped.lock().unwrap().push(thread_id);
        let working = (self.state.threads.iter())
            .any(|thread| thread.id == thread_id && thread.status != ThreadStatus::Idle);
        Box::pin(async move { Ok(working) })
    }

    fn show_image(&self, _: Origin, path: String) -> McpFuture<Result<ShownImage, String>> {
        let shown = match path.strip_prefix("shots/") {
            Some(name) => Ok(ShownImage {
                attachment: protocol::Attachment {
                    kind: protocol::AttachmentKind::Image,
                    name: name.into(),
                    path: format!("/kept/{name}").into(),
                    media_type: "image/png".into(),
                    size: 1234,
                },
                width: 640,
                height: 480,
            }),
            None => Err(format!("{path} is outside /src/kune.")),
        };
        Box::pin(async move { shown })
    }

    fn request_secret(&self, _: Origin, secret: SecretAsk) -> McpFuture<Result<PathBuf, String>> {
        let answer = match secret.label.as_str() {
            "Declined" => Err("The user declined.".into()),
            _ => Ok("/private/1".into()),
        };
        self.secrets.lock().unwrap().push(secret);
        Box::pin(async move { answer })
    }

    fn request_approval(&self, _: Origin, ask: ApprovalAsk) -> McpFuture<Result<(), String>> {
        let answer = match ask.title.as_str() {
            "Declined?" => Err("The user declined.".into()),
            _ => Ok(()),
        };
        self.approvals.lock().unwrap().push(ask);
        Box::pin(async move { answer })
    }

    fn settle(&self, thread_id: ThreadId, timeout: Duration) -> McpFuture<()> {
        self.settled.lock().unwrap().push((thread_id, timeout));
        Box::pin(async {})
    }
}

fn fake() -> (Fake, Origin) {
    let project = Project {
        id: ProjectId::generate(),
        name: "kune".into(),
        root: "/src/kune".to_owned().into(),
        created_at: Timestamp::now(),
        custom_icon: false,
        secrets: Vec::new(),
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
        parent: None,
        unread: false,
        muted: false,
        forked_from: None,
        hidden: None,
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
        started: Mutex::default(),
        sent: Mutex::default(),
        settled: Mutex::default(),
        stopped: Mutex::default(),
        secrets: Mutex::default(),
        approvals: Mutex::default(),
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
        [
            "whoami",
            "list_threads",
            "read_thread",
            "list_agents",
            "start_thread",
            "send_message",
            "wait_thread",
            "stop_thread",
            "show_image",
            "request_secret",
            "request_approval"
        ]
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
        parent: None,
        unread: false,
        muted: false,
        forked_from: None,
        hidden: None,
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
        custom_icon: false,
        secrets: Vec::new(),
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
                        lines: None,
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
    let ids: Vec<ItemId> = events.items.iter().map(|item| item.id).collect();
    if let ItemKind::ToolCall(call) = &mut events.items[4].kind {
        call.output = Some("running 3 tests".into());
    }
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
        json!({ "type": "user", "text": "look at @src/relay.rs", "id": ids[0] })
    );
    assert_eq!(
        entries[1],
        json!({ "type": "assistant", "text": "On it.", "id": ids[2] })
    );
    assert_eq!(
        entries[2],
        json!({ "type": "edit", "file": "src/relay.rs", "id": ids[3] })
    );
    assert_eq!(
        entries[3],
        json!({
            "type": "tool",
            "kind": "shell",
            "name": "Bash",
            "title": "cargo test",
            "status": "in_progress",
            "id": ids[4],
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

    let from = json!({ "id": id, "from": ids[2], "limit": 2 });
    let result = call_tool(&fake, origin, "read_thread", from).await;
    let read = &result["structuredContent"];
    assert_eq!(read["earlier"], 1);
    assert_eq!(read["later"], 2);
    let got: Vec<&Value> = (read["entries"].as_array().unwrap().iter())
        .map(|entry| &entry["id"])
        .collect();
    assert_eq!(got, [&json!(ids[2]), &json!(ids[3])]);

    let whole = |item| json!({ "id": id, "item": item });
    let result = call_tool(&fake, origin, "read_thread", whole(ids[5])).await;
    let read = &result["structuredContent"];
    assert_eq!(read["entries"].as_array().unwrap().len(), 1);
    assert_eq!(read["entries"][0]["text"].as_str().unwrap().len(), 5000);
    let result = call_tool(&fake, origin, "read_thread", whole(ids[4])).await;
    let call = &result["structuredContent"]["entries"][0];
    assert_eq!(call["input"], r#"{"command":"cargo test"}"#);
    assert_eq!(call["output"], "running 3 tests");
    let result = call_tool(&fake, origin, "read_thread", whole(ids[1])).await;
    assert_eq!(result["isError"], true, "reasoning isn't an entry");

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

fn harnesses() -> Vec<protocol::HarnessInfo> {
    serde_json::from_value(json!([
        {
            "id": "claude_code", "name": "Claude Code", "available": true, "version": null,
            "default_model": "claude-haiku-5-5",
            "models": [
                { "id": "claude-sonnet-5-5", "label": "Sonnet 5.5" },
                {
                    "id": "claude-haiku-5-5", "label": "Haiku 5.5", "description": "Fastest",
                    "efforts": ["low", "high"],
                },
            ],
        },
        { "id": "codex", "name": "Codex", "available": true, "version": null, "models": [] },
        { "id": "fake", "name": "Fake", "available": false, "version": null },
    ]))
    .unwrap()
}

#[tokio::test]
async fn starting_a_thread() {
    let (mut fake, origin) = fake();
    fake.state.harnesses = harnesses();
    let start = json!({ "harness": "Codex", "prompt": "Review my diff", "title": "Review" });
    let result = call_tool(&fake, origin, "start_thread", start).await;
    assert_eq!(result["isError"], false, "{result}");
    let started = &result["structuredContent"]["thread"];
    assert_eq!(started["title"], "Review");
    assert_eq!(started["harness"], "Codex");
    assert_eq!(started["status"], "running");
    let new = fake.started.lock().unwrap().pop().unwrap();
    assert_eq!(
        new,
        NewThread {
            harness: HarnessId::CODEX,
            model: None,
            effort: None,
            title: Some("Review".into()),
            prompt: "Review my diff".into(),
            worktree: false,
        }
    );

    let refused = [
        (
            json!({ "harness": "claude_code", "prompt": "hi", "model": "gpt-6-luna" }),
            "Claude Code has no model gpt-6-luna; it has: claude-sonnet-5-5, claude-haiku-5-5.",
        ),
        (
            json!({ "harness": "claude_code", "prompt": "hi", "effort": "max" }),
            "claude-haiku-5-5 has no effort level max; it has: low, high.",
        ),
        (
            json!({ "harness": "claude_code", "prompt": "hi", "model": "claude-sonnet-5-5", "effort": "low" }),
            "claude-sonnet-5-5 has no effort levels: leave out `effort`.",
        ),
        (
            json!({ "harness": "codex", "prompt": "hi", "effort": "turbo" }),
            "No effort level turbo.",
        ),
        (
            json!({ "harness": "gemini", "prompt": "hi" }),
            "No harness gemini; this device has: claude_code (Claude Code), codex (Codex).",
        ),
        (
            json!({ "harness": "fake", "prompt": "hi" }),
            "Fake isn't installed on this device.",
        ),
        (
            json!({ "harness": "codex", "prompt": " " }),
            "invalid argument prompt: it's empty",
        ),
    ];
    for (arguments, message) in refused {
        let result = call_tool(&fake, origin, "start_thread", arguments).await;
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], message);
    }
    let model = json!({
        "harness": "claude_code", "prompt": "hi", "model": "claude-haiku-5-5", "effort": "High",
    });
    let result = call_tool(&fake, origin, "start_thread", model).await;
    assert_eq!(result["isError"], false, "{result}");
    let started = fake.started.lock().unwrap();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].effort, Some(Effort::High));
}

#[tokio::test]
async fn showing_an_image() {
    let (fake, origin) = fake();
    let show = json!({ "path": "shots/home.png", "caption": " The new home page\n" });
    let result = call_tool(&fake, origin, "show_image", show).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        result["structuredContent"],
        json!({
            "image": {
                "name": "home.png",
                "path": "/kept/home.png",
                "mediaType": "image/png",
                "size": 1234,
                "width": 640,
                "height": 480,
            },
            "caption": "The new home page",
        })
    );
    let blank = json!({ "path": "shots/home.png", "caption": " " });
    let result = call_tool(&fake, origin, "show_image", blank).await;
    assert_eq!(result["structuredContent"]["caption"], Value::Null);

    for (arguments, message) in [
        (json!({}), "missing argument: path"),
        (json!({ "path": " " }), "invalid argument path: it's empty"),
        (json!({ "path": "/a.png" }), "/a.png is outside /src/kune."),
    ] {
        let result = call_tool(&fake, origin, "show_image", arguments).await;
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], message);
    }
}

#[tokio::test]
async fn asking_for_a_secret() {
    let (fake, origin) = fake();
    let ask = json!({
        "label": " Stripe API key\n",
        "reason": "To run the webhook tests.",
        "placeholder": "sk_test_…",
    });
    let result = call_tool(&fake, origin, "request_secret", ask).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["structuredContent"], json!({ "path": "/private/1" }));
    let blank = json!({ "label": "Token", "reason": "To sign in.", "placeholder": " " });
    call_tool(&fake, origin, "request_secret", blank).await;
    let asked = fake.secrets.lock().unwrap().clone();
    assert_eq!(asked[0].label, "Stripe API key");
    assert_eq!(asked[0].placeholder.as_deref(), Some("sk_test_…"));
    assert_eq!(asked[1].placeholder, None);

    for (arguments, message) in [
        (json!({ "reason": "r" }), "missing argument: label"),
        (json!({ "label": "l" }), "missing argument: reason"),
        (
            json!({ "label": " ", "reason": "r" }),
            "invalid argument label: it's empty",
        ),
        (
            json!({ "label": "l", "reason": "" }),
            "invalid argument reason: it's empty",
        ),
        (
            json!({ "label": "Declined", "reason": "r" }),
            "The user declined.",
        ),
    ] {
        let result = call_tool(&fake, origin, "request_secret", arguments).await;
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], message);
    }
}

#[tokio::test]
async fn asking_for_approval() {
    let (fake, origin) = fake();
    let ask = json!({
        "title": " Drop the sessions table?\n",
        "reason": "Nothing reads it.",
        "details": [
            { "label": "Rows", "value": "12,408" },
            { "label": "Command", "value": "bun migrate.ts", "code": true },
        ],
        "warning": " ",
        "action": "Drop table",
    });
    let result = call_tool(&fake, origin, "request_approval", ask).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["structuredContent"], json!({ "approved": true }));
    let asked = fake.approvals.lock().unwrap()[0].clone();
    assert_eq!(asked.title, "Drop the sessions table?");
    assert_eq!(asked.action.label, "Drop table");
    assert_eq!(asked.action.warning, None);
    let details: Vec<_> = (asked.action.details.iter())
        .map(|detail| (detail.label.as_str(), detail.value.as_str(), detail.code))
        .collect();
    assert_eq!(
        details,
        [
            ("Rows", "12,408", false),
            ("Command", "bun migrate.ts", true)
        ]
    );

    let detail = json!({ "label": "l", "value": "v" });
    for (change, message) in [
        (json!({ "action": null }), "missing argument: action"),
        (
            json!({ "action": "Drop the whole sessions table" }),
            "invalid argument action: \"Drop the whole sessions table\" is longer than 24 characters",
        ),
        (
            json!({ "details": [{ "label": "Command", "value": "ls\nrm -rf /" }] }),
            "invalid argument details: \"ls\\nrm -rf /\" must be one line",
        ),
        (
            json!({ "details": vec![detail; 6] }),
            "invalid argument details: at most 5, so keep what matters most",
        ),
        (json!({ "title": "Declined?" }), "The user declined."),
    ] {
        let mut ask = json!({ "title": "t", "reason": "r", "action": "a" });
        (ask.as_object_mut().unwrap()).extend(change.as_object().unwrap().clone());
        let result = call_tool(&fake, origin, "request_approval", ask).await;
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], message);
    }
    assert_eq!(fake.approvals.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn listing_the_agents() {
    let (mut fake, origin) = fake();
    fake.state.harnesses = harnesses();
    let result = call_tool(&fake, origin, "list_agents", json!({})).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        result["structuredContent"],
        json!({ "agents": [
            {
                "id": "claude_code", "name": "Claude Code", "installed": true,
                "defaultModel": "claude-haiku-5-5",
                "models": [
                    {
                        "id": "claude-sonnet-5-5", "name": "Sonnet 5.5", "description": null,
                        "efforts": [], "defaultEffort": null,
                    },
                    {
                        "id": "claude-haiku-5-5", "name": "Haiku 5.5", "description": "Fastest",
                        "efforts": ["low", "high"], "defaultEffort": "high",
                    },
                ],
            },
            {
                "id": "codex", "name": "Codex", "installed": true,
                "defaultModel": null, "models": [],
            },
            {
                "id": "fake", "name": "Fake", "installed": false,
                "defaultModel": null, "models": [],
            },
        ]})
    );
}

#[tokio::test]
async fn stopping_a_thread() {
    let (mut fake, origin) = fake();
    let project_id = fake.state.projects[0].id;
    let other = other_thread(project_id, "Review", 1_800_000_000_000);
    fake.state.threads.push(other.clone());
    let stop = json!({ "id": other.id });

    let result = call_tool(&fake, origin, "stop_thread", stop.clone()).await;
    assert_eq!(result["isError"], false, "{result}");
    let reply = &result["structuredContent"];
    assert_eq!(reply["thread"]["title"], "Review");
    assert_eq!(reply["result"], "not_working");
    assert!(fake.settled.lock().unwrap().is_empty());

    fake.state.threads[1].status = ThreadStatus::Running;
    let result = call_tool(&fake, origin, "stop_thread", stop).await;
    let reply = &result["structuredContent"];
    assert_eq!(reply["thread"]["status"], "running");
    assert_eq!(reply["result"], "stopping");
    assert_eq!(
        fake.settled.lock().unwrap().as_slice(),
        [(other.id, Duration::from_secs(10))]
    );
    assert_eq!(fake.stopped.lock().unwrap().as_slice(), [other.id; 2]);

    let result = call_tool(&fake, origin, "stop_thread", json!({})).await;
    assert_eq!(result["content"][0]["text"], "missing argument: id");
}

#[tokio::test]
async fn messaging_and_waiting_for_a_thread() {
    let (mut fake, origin) = fake();
    let project_id = fake.state.projects[0].id;
    let mut other = other_thread(project_id, "Review", 1_800_000_000_000);
    let session_id = SessionId::generate();
    let item = |kind| Item::new(session_id, None, ItemStatus::Completed, kind);
    let mut events = ThreadState::new(other.id);
    events.items = vec![
        item(ItemKind::UserMessage {
            content: vec![ContentBlock::Text {
                text: "Review it".into(),
            }],
        }),
        item(ItemKind::AssistantMessage {
            text: "Looks good.".into(),
        }),
        item(ItemKind::UserMessage {
            content: vec![ContentBlock::Text {
                text: "And now?".into(),
            }],
        }),
        item(ItemKind::AssistantMessage {
            text: "Still good.".into(),
        }),
        item(ItemKind::Error {
            message: "Overloaded".into(),
        }),
    ];
    other.status = ThreadStatus::Errored;
    fake.state.threads.push(other.clone());
    fake.threads.push(events);
    let id = json!(other.id);

    let send = json!({ "thread_id": id, "text": "And now?" });
    let result = call_tool(&fake, origin, "send_message", send).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        fake.sent.lock().unwrap().as_slice(),
        [(other.id, "And now?".to_owned())]
    );

    let result = call_tool(&fake, origin, "wait_thread", json!({ "id": id })).await;
    let waited = &result["structuredContent"];
    assert_eq!(waited["thread"]["status"], "errored");
    assert_eq!(waited["answer"], "Still good.");
    assert_eq!(waited["error"], "Overloaded");
    let result = call_tool(
        &fake,
        origin,
        "wait_thread",
        json!({ "id": id, "timeout": 5 }),
    )
    .await;
    assert_eq!(result["isError"], false);
    assert_eq!(
        fake.settled.lock().unwrap().as_slice(),
        [
            (other.id, Duration::from_secs(30)),
            (other.id, Duration::from_secs(5))
        ]
    );

    fake.settled.lock().unwrap().clear();
    let until_done = json!({ "id": id, "until_done": true, "timeout": 5 });
    let result = call_tool(&fake, origin, "wait_thread", until_done).await;
    assert_eq!(result["structuredContent"]["answer"], "Still good.");
    let (settled, wait) = fake.settled.lock().unwrap()[0];
    assert_eq!(settled, other.id);
    assert!(wait > Duration::from_secs(23 * 60 * 60) && wait < TOOL_TIMEOUT);

    fake.state.threads[1].status = ThreadStatus::Running;
    let result = call_tool(&fake, origin, "wait_thread", json!({ "id": id })).await;
    let waited = &result["structuredContent"];
    assert_eq!(waited["thread"]["status"], "running");
    assert!(waited.get("answer").is_none());
    assert_eq!(waited["next"], "Still working: call wait_thread again.");

    let long = json!({ "id": id, "timeout": 51 });
    let result = call_tool(&fake, origin, "wait_thread", long).await;
    assert_eq!(result["isError"], true);
    let unknown = json!({ "id": ThreadId::generate() });
    let result = call_tool(&fake, origin, "wait_thread", unknown).await;
    assert_eq!(result["isError"], true);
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
