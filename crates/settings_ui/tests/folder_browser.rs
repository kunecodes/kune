use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, Transport, TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{
    AppContext, DismissEvent, Entity, ExternalPaths, FileDropEvent, IntoElement, ParentElement,
    Render, Styled, TestAppContext, VisualTestContext, Window, div, point,
};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use settings::{DeviceSettings, SyncedSettings};
use settings_ui::{FolderBrowser, folder_browser_modal};
use tempfile::TempDir;
use theme::Theme;

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct Root(Entity<FolderBrowser>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().child(folder_browser_modal(
            "folders",
            self.0.clone(),
            |_, _| {},
            cx,
        ))
    }
}

async fn setup(local: bool, cx: &mut TestAppContext) -> (TempDir, Arc<Host>, Client) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let id = identity.id();
    let config = HostConfig::new(identity, dir.path().join("host.db"))
        .harness(FakeHarness::with_reply("Done"));
    let host = Arc::new(Host::start(config).unwrap());
    let client = cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
        ui::init(cx);
        let info = ClientInfo {
            device_id: id,
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let device = HostInfo {
            id,
            name: "Device".into(),
            local,
        };
        client::init(device, InProcessTransport(host.clone()), info, cx);
        Client::for_host(id, cx).unwrap()
    });
    cx.condition(&client.status(), |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    (dir, host, client)
}

struct Browser {
    entity: Entity<FolderBrowser>,
    dismissed: Rc<Cell<bool>>,
}

fn open(client: Client, cx: &mut TestAppContext) -> (Browser, &mut VisualTestContext) {
    let (root, cx) =
        cx.add_window_view(|window, cx| Root(cx.new(|cx| FolderBrowser::new(client, window, cx))));
    let entity = root.read_with(cx, |root, _| root.0.clone());
    let dismissed = Rc::new(Cell::new(false));
    cx.update(|_, cx| {
        let dismissed = dismissed.clone();
        cx.subscribe(&entity, move |_, _: &DismissEvent, _| dismissed.set(true))
            .detach();
    });
    cx.run_until_parked();
    (Browser { entity, dismissed }, cx)
}

fn folder(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir(&path).unwrap();
    path
}

// In the middle of the window, where the modal's list is.
fn drop_paths(paths: &[&Path], cx: &mut VisualTestContext) {
    let size = cx.update(|window, _| window.viewport_size());
    let position = point(size.width / 2., size.height / 2.);
    let paths = ExternalPaths(paths.iter().map(|path| path.to_path_buf()).collect());
    cx.simulate_event(FileDropEvent::Entered { position, paths });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();
}

fn project_names(client: &Client, cx: &mut VisualTestContext) -> Vec<String> {
    let store = client.host_store();
    store.read_with(cx, |store, _| {
        (store.projects().iter())
            .map(|project| project.name.clone())
            .collect()
    })
}

#[gpui::test]
async fn dropped_folders_are_added_as_projects(cx: &mut TestAppContext) {
    let (dir, host, client) = setup(true, cx).await;
    let (one, two) = (folder(dir.path(), "one"), folder(dir.path(), "two"));
    let file = dir.path().join("file.txt");
    std::fs::write(&file, "").unwrap();
    let (browser, cx) = open(client.clone(), cx);

    drop_paths(&[&file], cx);
    assert!(!browser.dismissed.get());

    drop_paths(&[&one, &file, &two], cx);
    cx.condition(&browser.entity, |_, _| browser.dismissed.get())
        .await;
    cx.condition(&client.host_store(), |store, _| store.projects().len() == 2)
        .await;
    let mut names = project_names(&client, cx);
    names.sort();
    assert_eq!(names, ["one", "two"]);
    host.shutdown().await;
}

#[gpui::test]
async fn another_devices_browser_takes_no_drops(cx: &mut TestAppContext) {
    let (dir, host, client) = setup(false, cx).await;
    let (dropped, added) = (folder(dir.path(), "dropped"), folder(dir.path(), "added"));
    let (browser, cx) = open(client.clone(), cx);

    drop_paths(&[&dropped], cx);
    // A round trip later, a project from the drop would be there too.
    cx.update(|_, cx| client.create_project(added.as_path().into(), None, cx))
        .await
        .unwrap();
    cx.condition(&client.host_store(), |store, _| {
        !store.projects().is_empty()
    })
    .await;
    assert_eq!(project_names(&client, cx), ["added"]);
    assert!(!browser.dismissed.get());
    host.shutdown().await;
}
