use std::sync::Arc;

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostId, HostSpec, Hosts, Transport,
    TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{TestAppContext, VisualTestContext};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{ProjectId, ThreadId};
use settings::{DeviceSettings, SavedTab, Settings, SyncedSettings, TabsState};
use tempfile::TempDir;
use theme::Theme;
use workspace::{Location, Workspace};

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct TestHost {
    _dir: TempDir,
    host: Arc<Host>,
    spec: HostSpec,
    project: ProjectId,
    thread: ThreadId,
}

impl TestHost {
    fn id(&self) -> HostId {
        self.spec.id
    }

    fn add(&self, cx: &mut gpui::App) -> Client {
        let info = ClientInfo {
            device_id: self.spec.id,
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let transport = InProcessTransport(self.host.clone());
        Hosts::global(cx).update(cx, |hosts, cx| {
            hosts.add(self.spec.clone(), transport, info, cx)
        })
    }
}

async fn connected(client: &Client, cx: &mut TestAppContext) {
    cx.condition(&client.status(), |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    cx.condition(&client.host_store(), |store, _| store.is_loaded())
        .await;
}

async fn start_host(name: &str, local: bool, cx: &mut TestAppContext) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let spec = HostSpec {
        id: identity.id(),
        name: name.into(),
        local,
    };
    let config = HostConfig::new(identity, dir.path().join("host.db")).harness(FakeHarness::new());
    let host = Arc::new(Host::start(config).unwrap());
    let mut test_host = TestHost {
        _dir: dir,
        host,
        spec,
        project: ProjectId::generate(),
        thread: ThreadId::generate(),
    };
    let client = cx.update(|cx| test_host.add(cx));
    connected(&client, cx).await;
    let root = test_host._dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let project = cx
        .update(|cx| client.create_project(root.as_path().into(), None, cx))
        .await
        .unwrap();
    let thread = cx
        .update(|cx| {
            client.create_thread(
                project.id,
                FakeHarness::id(),
                None,
                false,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    cx.condition(&client.host_store(), |store, _| {
        store.thread(thread.id).is_some()
    })
    .await;
    test_host.project = project.id;
    test_host.thread = thread.id;
    test_host
}

fn init(cx: &mut TestAppContext) {
    // The hosts answer from their own threads.
    cx.executor().allow_parking();
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
        ui::init(cx);
        client::init(cx);
    });
}

fn thread_tab(host: &TestHost) -> SavedTab {
    SavedTab::Thread {
        host_id: Some(host.id().to_string()),
        thread_id: host.thread.to_string(),
    }
}

fn draft_tab(host: &TestHost) -> SavedTab {
    SavedTab::Draft {
        host_id: Some(host.id().to_string()),
        project_id: host.project.to_string(),
    }
}

fn locations(cx: &mut VisualTestContext) -> Vec<Location> {
    cx.update(|_, cx| {
        let workspace = Workspace::global(cx).read(cx);
        workspace
            .tabs()
            .iter()
            .map(|tab| tab.location(cx))
            .collect()
    })
}

fn saved(cx: &mut VisualTestContext) -> TabsState {
    cx.update(|_, cx| cx.device_settings().tabs.clone())
}

#[gpui::test]
async fn tabs_restore_per_host_as_each_one_loads(cx: &mut TestAppContext) {
    init(cx);
    let a = start_host("a", true, cx).await;
    let b = start_host("b", false, cx).await;
    cx.update(|cx| Hosts::global(cx).update(cx, |hosts, cx| hosts.remove(b.id(), cx)));
    let tabs = TabsState {
        open: vec![thread_tab(&a), thread_tab(&b), draft_tab(&a)],
        active: Some(0),
    };
    cx.update(|cx| cx.update_device_settings(|settings| settings.tabs = tabs.clone()));

    let cx = cx.add_empty_window();
    cx.update(|window, cx| {
        Workspace::init(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        locations(cx),
        [
            Location::Thread(a.id(), a.thread),
            Location::Draft(a.id(), a.project)
        ]
    );
    // B's tab keeps its place while B is away.
    assert_eq!(saved(cx), tabs);

    let client = cx.update(|_, cx| b.add(cx));
    connected(&client, cx).await;
    cx.run_until_parked();
    assert_eq!(
        locations(cx),
        [
            Location::Thread(a.id(), a.thread),
            Location::Thread(b.id(), b.thread),
            Location::Draft(a.id(), a.project)
        ]
    );
    let active = cx.update(|_, cx| Workspace::global(cx).read(cx).active_index());
    assert_eq!(active, Some(0));
    assert_eq!(saved(cx), tabs);

    cx.update(|_, cx| Hosts::global(cx).update(cx, |hosts, cx| hosts.remove(b.id(), cx)));
    cx.run_until_parked();
    assert_eq!(
        locations(cx),
        [
            Location::Thread(a.id(), a.thread),
            Location::Draft(a.id(), a.project)
        ]
    );
    assert_eq!(saved(cx).open, [thread_tab(&a), draft_tab(&a)]);
}

#[gpui::test]
async fn tabs_saved_without_a_host_belong_to_the_local_one(cx: &mut TestAppContext) {
    init(cx);
    let a = start_host("a", true, cx).await;
    let tabs = TabsState {
        open: vec![SavedTab::Thread {
            host_id: None,
            thread_id: a.thread.to_string(),
        }],
        active: Some(0),
    };
    cx.update(|cx| cx.update_device_settings(|settings| settings.tabs = tabs));

    let cx = cx.add_empty_window();
    cx.update(|window, cx| {
        Workspace::init(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(locations(cx), [Location::Thread(a.id(), a.thread)]);
    assert_eq!(saved(cx).open, [thread_tab(&a)]);
}

#[gpui::test]
async fn opening_a_thread_on_another_host_uses_that_hosts_client(cx: &mut TestAppContext) {
    init(cx);
    let a = start_host("a", true, cx).await;
    let b = start_host("b", false, cx).await;
    let cx = cx.add_empty_window();
    cx.update(|window, cx| {
        Workspace::init(window, cx);
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.open_thread(b.id(), b.thread, true, window, cx)
        })
    });
    let host = cx.update(|_, cx| {
        let workspace = Workspace::global(cx).read(cx);
        let tab = workspace.active_tab().unwrap();
        tab.view().read(cx).client().host_id()
    });
    assert_eq!(host, b.id());
    assert_eq!(
        cx.update(|_, cx| Workspace::global(cx).read(cx).active_location(cx)),
        Some(Location::Thread(b.id(), b.thread))
    );
    assert!(locations(cx).contains(&Location::Draft(a.id(), a.project)));
}
