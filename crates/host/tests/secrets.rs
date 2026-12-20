mod common;

use std::{fs, path::PathBuf, sync::Arc};

use common::*;
use host::{FakeHarness, FakeSessions, Host};
use protocol::{
    Access, Approval, ApprovalDecision, ApprovalId, Command, ErrorCode, RunConfig, Secret,
    SecretRequest, Thread, ThreadId, ThreadState, ThreadStatus,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::task::JoinHandle;

const VALUE: &str = "sk_live_c4nt-l3ak-th1s";

struct Agent {
    dir: TempDir,
    host: Host,
    client: Client,
    sessions: Arc<FakeSessions>,
    root: TempDir,
    thread: Thread,
    state: ThreadState,
}

// A thread with its turn held open, as an agent calling a tool would be.
async fn agent(harness: FakeHarness, access: Access) -> Agent {
    let sessions = harness.sessions();
    let (dir, host) = start_with(|config| config.harness(harness));
    let mut client = Client::connect(&host).await;
    let (root, thread) = fake_thread(&mut client).await;
    let config = RunConfig {
        access: Some(access),
        ..RunConfig::default()
    };
    let set = Command::SetThreadConfig {
        thread_id: thread.id,
        config,
    };
    client.thread_request(set).await.unwrap();
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    client.send_message(thread.id, "Go").await.unwrap();
    client.follow(&mut state, |s| s.active_turn.is_some()).await;
    Agent {
        dir,
        host,
        client,
        sessions,
        root,
        thread,
        state,
    }
}

impl Agent {
    fn request(&self) -> JoinHandle<Value> {
        let sessions = self.sessions.clone();
        let ask = json!({
            "label": "Stripe API key",
            "reason": "To run the webhook tests.",
            "placeholder": "sk_test_…",
        });
        tokio::task::spawn_blocking(move || sessions.call_tool("request_secret", ask))
    }

    async fn approval(&mut self) -> Approval {
        (self.client)
            .follow(&mut self.state, |s| !s.pending_approvals.is_empty())
            .await;
        self.state.pending_approvals[0].clone()
    }

    async fn saved(&mut self) -> PathBuf {
        let call = self.request();
        let approval = self.approval().await;
        let save = provide(self.thread.id, approval.id, VALUE);
        self.client.ok(save).await.unwrap();
        (self.client)
            .follow(&mut self.state, |s| s.pending_approvals.is_empty())
            .await;
        let result = call.await.unwrap();
        assert_eq!(result["isError"], false, "{result}");
        result["structuredContent"]["path"].as_str().unwrap().into()
    }
}

fn provide(thread_id: ThreadId, approval_id: ApprovalId, value: &str) -> Command {
    Command::ProvideSecret {
        thread_id,
        approval_id,
        secret: Secret(value.into()),
    }
}

fn resolve(thread_id: ThreadId, approval_id: ApprovalId, decision: ApprovalDecision) -> Command {
    Command::ResolveApproval {
        thread_id,
        approval_id,
        decision,
        answers: Vec::new(),
    }
}

fn error_text(result: &Value) -> &str {
    assert_eq!(result["isError"], true, "{result}");
    result["content"][0]["text"].as_str().unwrap()
}

#[tokio::test]
async fn a_secret_is_asked_for_even_at_full_access_and_goes_only_to_its_file() {
    let mut agent = agent(FakeHarness::new().holding(), Access::FullAccess).await;
    let id = agent.thread.id;
    let call = agent.request();
    let approval = agent.approval().await;
    assert_eq!(approval.title, "Stripe API key");
    assert_eq!(
        approval.detail.as_deref(),
        Some("To run the webhook tests.")
    );
    let placeholder = Some("sk_test_…".to_owned());
    assert_eq!(approval.secret, Some(SecretRequest { placeholder }));
    let host = agent.client.subscribe().await;
    assert_eq!(host.threads[0].status, ThreadStatus::AwaitingApproval);

    for command in [
        resolve(id, approval.id, ApprovalDecision::Allow),
        resolve(id, approval.id, ApprovalDecision::AllowForSession),
        provide(id, approval.id, " \n"),
        provide(id, approval.id, &"x".repeat(64 * 1024 + 1)),
    ] {
        let refused = agent.client.ok(command).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidRequest);
    }
    let save = provide(id, approval.id, VALUE);
    agent.client.ok(save.clone()).await.unwrap();
    let result = call.await.unwrap();
    let path = PathBuf::from(result["structuredContent"]["path"].as_str().unwrap());
    let fields = result["structuredContent"].as_object().unwrap().len();
    assert_eq!((&result["isError"], fields), (&json!(false), 1), "{result}");
    assert!(!result.to_string().contains(VALUE));
    assert_eq!(fs::read_to_string(&path).unwrap(), VALUE);
    assert!(!path.starts_with(agent.root.path()));
    let again = agent.client.ok(save).await.unwrap_err();
    assert_eq!(again.code, ErrorCode::NotFound);

    let events = (agent.client)
        .follow(&mut agent.state, |s| s.pending_approvals.is_empty())
        .await;
    assert!(!format!("{events:?}").contains(VALUE));
    let second = agent.saved().await;
    assert_ne!(path, second, "asked again, even after a saved one");
    for entry in fs::read_dir(agent.dir.path()).unwrap() {
        let file = entry.unwrap().path();
        if file.is_file() {
            let bytes = fs::read(&file).unwrap();
            let found = (bytes.windows(VALUE.len())).any(|part| part == VALUE.as_bytes());
            assert!(!found, "{file:?} has the value");
        }
    }

    (agent.client)
        .ok(Command::StopThread { thread_id: id })
        .await
        .unwrap();
    assert!(!path.exists() && !second.exists());
    agent.host.shutdown().await;
}

#[tokio::test]
async fn declining_or_ending_the_turn_fails_the_call() {
    let mut agent = agent(FakeHarness::new().holding(), Access::Supervised).await;
    let id = agent.thread.id;
    let call = agent.request();
    let approval = agent.approval().await;
    let deny = resolve(id, approval.id, ApprovalDecision::Deny);
    agent.client.ok(deny).await.unwrap();
    assert_eq!(error_text(&call.await.unwrap()), "The user declined.");
    (agent.client)
        .follow(&mut agent.state, |s| s.pending_approvals.is_empty())
        .await;

    let call = agent.request();
    let approval = agent.approval().await;
    (agent.client)
        .ok(Command::Interrupt {
            thread_id: id,
            take_back: false,
        })
        .await
        .unwrap();
    assert_eq!(error_text(&call.await.unwrap()), "The user declined.");
    let late = provide(id, approval.id, VALUE);
    let late = agent.client.ok(late).await.unwrap_err();
    assert_eq!(late.code, ErrorCode::NotFound);
    assert!(!agent.dir.path().join("secrets").exists());
    agent.host.shutdown().await;
}

#[tokio::test]
async fn files_go_with_the_host_and_leftovers_when_it_starts() {
    let mut agent = agent(FakeHarness::new().holding(), Access::Supervised).await;
    let path = agent.saved().await;
    assert!(path.exists());
    agent.host.shutdown().await;
    assert!(!path.exists());

    // As if the host had been killed.
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, VALUE).unwrap();
    let host = start_in(agent.dir.path());
    assert!(!path.exists());
    host.shutdown().await;
}

#[tokio::test]
async fn never_kept_inside_the_project() {
    let harness = FakeHarness::new().holding();
    let sessions = harness.sessions();
    let (dir, host) = start_with(|config| config.harness(harness));
    let mut client = Client::connect(&host).await;
    let project = client.create_project(dir.path()).await.unwrap();
    let thread = client
        .create_thread_with(project.id, FakeHarness::id(), None)
        .await
        .unwrap();
    client.send_message(thread.id, "Go").await.unwrap();
    let ask = json!({ "label": "Token", "reason": "To sign in." });
    let call = tokio::task::spawn_blocking(move || sessions.call_tool("request_secret", ask));
    let result = call.await.unwrap();
    assert!(error_text(&result).contains("outside the project"));
    host.shutdown().await;
}

#[tokio::test]
async fn an_ordinary_approval_takes_no_value() {
    let mut agent = agent(FakeHarness::new().asking(), Access::Supervised).await;
    let approval = agent.approval().await;
    let save = provide(agent.thread.id, approval.id, VALUE);
    let refused = agent.client.ok(save).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidRequest);
    agent.host.shutdown().await;
}
