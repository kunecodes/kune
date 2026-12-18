use protocol::{
    HarnessId, HostState, Project, ProjectId, RunConfig, Thread, ThreadStatus, Timestamp,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::*;

struct Fake {
    state: HostState,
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
    assert_eq!(names, vec![json!("whoami")]);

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
