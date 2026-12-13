//! The `Workspace` against a real `Host` running a `FakeHarness`, over an in-process transport
//! like the app's.

use std::{path::Path, process, sync::Arc};

use client::{Client, ClientInfo, Connection, ConnectionStatus, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::{Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{ProjectId, ThreadId};
use settings::{DeviceSettings, SavedTab, Settings, SyncedSettings, TabsState};
use tempfile::TempDir;
use theme::Theme;
use workspace::{TabId, Workspace};

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct TestHost {
    host: Arc<Host>,
    project: ProjectId,
    _dir: TempDir,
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

/// A connected client with one project, whose new threads use the fake harness without a
/// worktree.
async fn start(cx: &mut TestAppContext) -> TestHost {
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
        harnesses: vec![Arc::new(FakeHarness::new())],
        ..HostConfig::new(identity)
    };
    let host = Arc::new(Host::start(config).unwrap());
    cx.update(|cx| {
        let synced = SyncedSettings {
            default_harness: FakeHarness::id().to_string(),
            default_worktree: false,
            ..SyncedSettings::default()
        };
        settings::init_in_memory(synced, DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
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
    let host_store = cx.update(|cx| Client::global(cx).host_store());
    cx.condition(&host_store, |store, _| store.project(project.id).is_some())
        .await;
    TestHost {
        host,
        project: project.id,
        _dir: dir,
    }
}

async fn create_thread(project: ProjectId, cx: &mut TestAppContext) -> ThreadId {
    let thread = cx
        .update(|cx| Client::global(cx).create_thread(project, FakeHarness::id(), None, false, cx))
        .await
        .unwrap();
    let host_store = cx.update(|cx| Client::global(cx).host_store());
    cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
        .await;
    thread.id
}

/// The main window's root, as in the app: it sets up the global workspace and renders it.
struct Root(Entity<Workspace>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

fn open_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let (_, cx) = cx.add_window_view(|window, cx| Root(Workspace::init(window, cx)));
    let workspace = cx.update(|_, cx| Workspace::global(cx));
    (workspace, cx)
}

fn tabs(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<ThreadId> {
    workspace.read_with(cx, |workspace, cx| {
        workspace
            .tabs()
            .iter()
            .map(|tab| match tab.id(cx) {
                TabId::Thread(id) => id,
            })
            .collect()
    })
}

fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<ThreadId> {
    workspace.read_with(cx, |workspace, cx| workspace.active_thread_id(cx))
}

fn saved(thread: ThreadId) -> SavedTab {
    SavedTab::Thread {
        thread_id: thread.to_string(),
    }
}

#[gpui::test]
async fn tabs_history_and_saving(cx: &mut TestAppContext) {
    let host = start(cx).await;
    let t1 = create_thread(host.project, cx).await;
    let t2 = create_thread(host.project, cx).await;
    let t3 = create_thread(host.project, cx).await;
    let (workspace, cx) = open_window(cx);

    for id in [t1, t2, t3, t1] {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_thread(id, window, cx);
        });
    }
    assert_eq!(tabs(&workspace, cx), [t1, t2, t3], "one tab per thread");
    assert_eq!(active(&workspace, cx), Some(t1));

    workspace.update_in(cx, |workspace, window, cx| workspace.go_back(window, cx));
    assert_eq!(active(&workspace, cx), Some(t3));
    workspace.update_in(cx, |workspace, window, cx| workspace.go_back(window, cx));
    assert_eq!(active(&workspace, cx), Some(t2));
    workspace.update_in(cx, |workspace, window, cx| workspace.go_forward(window, cx));
    assert_eq!(active(&workspace, cx), Some(t3));

    workspace.update_in(cx, |workspace, window, cx| workspace.next_tab(window, cx));
    assert_eq!(active(&workspace, cx), Some(t1), "wraps around");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.previous_tab(window, cx)
    });
    assert_eq!(active(&workspace, cx), Some(t3));
    assert!(!workspace.read_with(cx, |workspace, _| workspace.can_go_forward()));

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_active(window, cx);
        workspace.close_active_tab(window, cx);
    });
    assert_eq!(tabs(&workspace, cx), [t1, t2]);
    assert_eq!(
        active(&workspace, cx),
        Some(t1),
        "closing goes back to the tab before"
    );
    let focused = cx.update(|window, cx| {
        let tab = workspace.read(cx).active_tab().unwrap();
        let workspace::Tab::Thread(view) = tab;
        gpui::Focusable::focus_handle(view.read(cx), cx).contains_focused(window, cx)
    });
    assert!(focused, "focus follows to the next tab");

    workspace.update_in(cx, |workspace, window, cx| workspace.go_back(window, cx));
    assert_eq!(active(&workspace, cx), Some(t2));

    let state = cx.update(|_, cx| cx.device_settings().tabs.clone());
    assert_eq!(
        state,
        TabsState {
            open: vec![saved(t1), saved(t2)],
            active: Some(1),
        }
    );

    host.host.shutdown().await;
}

#[gpui::test]
async fn restores_saved_tabs_skipping_missing_ones(cx: &mut TestAppContext) {
    let host = start(cx).await;
    let t1 = create_thread(host.project, cx).await;
    let t2 = create_thread(host.project, cx).await;
    let state = TabsState {
        open: vec![
            saved(t1),
            saved(ThreadId::generate()),
            SavedTab::Unknown,
            SavedTab::Thread {
                thread_id: "not an id".into(),
            },
            saved(t2),
            saved(t1),
        ],
        active: Some(4),
    };
    cx.update(|cx| cx.update_device_settings(|settings| settings.tabs = state));

    let (workspace, cx) = open_window(cx);
    assert_eq!(tabs(&workspace, cx), [t1, t2]);
    assert_eq!(active(&workspace, cx), Some(t2));
    let state = cx.update(|_, cx| cx.device_settings().tabs.clone());
    assert_eq!(state.open, [saved(t1), saved(t2)], "saved back cleaned up");

    host.host.shutdown().await;
}

#[gpui::test]
async fn new_threads_open_and_removed_ones_close(cx: &mut TestAppContext) {
    let host = start(cx).await;
    let project = host.project;
    let (workspace, cx) = open_window(cx);

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_thread(project, window, cx)
    });
    cx.condition(&workspace, |workspace, _| workspace.tabs().len() == 1)
        .await;
    let thread_id = active(&workspace, cx).unwrap();
    let thread = cx.update(|_, cx| {
        Client::global(cx)
            .host_store()
            .read(cx)
            .thread(thread_id)
            .cloned()
    });
    let thread = thread.unwrap();
    assert_eq!(thread.harness, FakeHarness::id(), "default_harness");
    assert_eq!(thread.worktree, None, "default_worktree");

    cx.update(|_, cx| Client::global(cx).remove_project(project, cx))
        .await
        .unwrap();
    cx.condition(&workspace, |workspace, _| workspace.tabs().is_empty())
        .await;
    assert_eq!(active(&workspace, cx), None);

    host.host.shutdown().await;
}
