//! The `ThreadView` against a real `Host` running a `FakeHarness`, over an in-process transport
//! like the app's.

use std::{path::Path, process, sync::Arc};

use client::{Client, ClientInfo, Connection, ConnectionStatus, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::TestAppContext;
use host::{FakeHarness, FakeStep, Host, HostConfig};
use identity::Identity;
use protocol::{ItemKind, ItemStatus};
use settings::{DeviceSettings, SyncedSettings};
use theme::Theme;
use thread_view::ThreadView;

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

#[gpui::test]
async fn sending_a_message_streams_the_reply_and_titles_the_thread(cx: &mut TestAppContext) {
    // The host answers from its own threads.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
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
    let fake = Arc::new(FakeHarness::new());
    fake.push_turn([FakeStep::Text("On it".into())]);
    fake.push_turn([FakeStep::Text("Done".into())]);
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
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
        ui::init(cx);
        client::init(InProcessTransport(host.clone()), info, cx);
    });
    let status = cx.update(|cx| Client::global(cx).status());
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    let project = cx
        .update(|cx| Client::global(cx).create_project(repo.as_path().into(), None, cx))
        .await
        .unwrap();
    let thread = cx
        .update(|cx| {
            Client::global(cx).create_thread(project.id, FakeHarness::id(), None, false, cx)
        })
        .await
        .unwrap();
    let host_store = cx.update(|cx| Client::global(cx).host_store());
    cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
        .await;

    let (view, cx) = cx.add_window_view(|window, cx| ThreadView::new(thread.id, window, cx));
    let store = view.read_with(cx, |view, _| view.store().clone());
    cx.condition(&store, |store, _| !store.is_loading()).await;

    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Fix the flaky reconnect test\nIt fails about once in ten runs");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 2
            && store.active_turn().is_none()
            && store.items()[1].status == ItemStatus::Completed
    })
    .await;
    store.read_with(cx, |store, _| {
        assert!(matches!(
            store.items()[0].kind,
            ItemKind::UserMessage { .. }
        ));
        assert_eq!(
            store.items()[1].kind,
            ItemKind::AssistantMessage {
                text: "On it".into()
            }
        );
    });
    cx.condition(&host_store, |store, _| {
        store.thread(thread.id).unwrap().title == "Fix the flaky reconnect test"
    })
    .await;

    cx.simulate_input("Thanks");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 4 && store.active_turn().is_none()
    })
    .await;
    let title = host_store.read_with(cx, |store, _| {
        store.thread(thread.id).unwrap().title.clone()
    });
    assert_eq!(
        title, "Fix the flaky reconnect test",
        "only the first message titles it"
    );

    host.shutdown().await;
}
