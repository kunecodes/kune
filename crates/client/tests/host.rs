//! The `Client` against a real `Host` running a `FakeHarness`, over an in-process transport
//! like the app's.

use std::{path::Path, process, sync::Arc};

use client::{Client, ClientInfo, Connection, ConnectionStatus, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::TestAppContext;
use host::{FakeHarness, FakeStep, Host, HostConfig};
use identity::Identity;
use protocol::{ContentBlock, ItemKind, ItemStatus};

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdout(process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

/// A git repository at `<dir>/repo` with one commit.
fn repo(dir: &Path) -> std::path::PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Kune",
            "-c",
            "user.email=kune@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    repo
}

#[gpui::test]
async fn a_message_reaches_the_thread_store(cx: &mut TestAppContext) {
    // The host answers from its own threads.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let repo = repo(dir.path());
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([FakeStep::Text("Hello there".into())]);
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let info = ClientInfo {
        device_id: identity.id(),
        name: "test".into(),
        version: "0.0.0".into(),
    };
    let config = HostConfig {
        db_file: dir.path().join("host.db"),
        worktrees_dir: dir.path().join("worktrees"),
        claude_path: Some("/nonexistent/claude".into()),
        harnesses: vec![fake],
        ..HostConfig::new(identity)
    };
    let host = Arc::new(Host::start(config).unwrap());
    cx.update(|cx| client::init(InProcessTransport(host.clone()), info, cx));

    let status = cx.update(|cx| Client::global(cx).status());
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;

    let project = cx
        .update(|cx| Client::global(cx).create_project(repo.as_path().into(), None, cx))
        .await
        .unwrap();
    let host_store = cx.update(|cx| Client::global(cx).host_store());
    cx.condition(&host_store, |store, _| store.project(project.id).is_some())
        .await;

    let thread = cx
        .update(|cx| {
            Client::global(cx).create_thread(project.id, FakeHarness::id(), None, false, cx)
        })
        .await
        .unwrap();
    cx.condition(&host_store, |store, _| {
        store
            .threads(project.id)
            .active
            .iter()
            .any(|t| t.id == thread.id)
    })
    .await;

    let store = cx.update(|cx| Client::global(cx).open_thread(thread.id, cx));
    cx.condition(&store, |store, _| !store.is_loading()).await;

    let content = vec![ContentBlock::Text { text: "hi".into() }];
    cx.update(|cx| Client::global(cx).send_message(thread.id, content, cx))
        .await
        .unwrap();
    cx.condition(&store, |store, _| {
        store.usage().input_tokens > 0 && store.active_turn().is_none()
    })
    .await;

    store.read_with(cx, |store, _| {
        let items = store.items();
        assert_eq!(items.len(), 2, "{items:#?}");
        assert!(matches!(items[0].kind, ItemKind::UserMessage { .. }));
        assert_eq!(
            items[1].kind,
            ItemKind::AssistantMessage {
                text: "Hello there".into()
            }
        );
        assert!(
            items
                .iter()
                .all(|item| item.status == ItemStatus::Completed)
        );
        assert_eq!(store.sessions().len(), 1);
    });

    host.shutdown().await;
}
