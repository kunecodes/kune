use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, ProjectRef, ThreadRef, Transport,
    TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, actions, div, px, size,
};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use keymap::Command;
use protocol::FileRoot;
use settings::{DeviceSettings, SavedFile, Settings, SyncedSettings};
use tempfile::TempDir;
use theme::Theme;
use thread_view::Drafts;
use workspace::{Location, Workspace, WorkspaceEvent};

use crate::{
    CommandPalette, NEW_TAB_KEYS,
    entries::{self, Section},
};

actions!(palette_test, [OpenSettings, Unhandled]);

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct Root {
    open: bool,
    project: ProjectRef,
    ran: Rc<Cell<usize>>,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let ran = self.ran.clone();
        div()
            .size_full()
            .on_action(move |_: &OpenSettings, _, _| ran.set(ran.get() + 1))
            .child(Workspace::global(cx))
            .child(
                CommandPalette::new("palette")
                    .open(self.open)
                    .project(Some(self.project))
                    .on_dismiss(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.open = false;
                            cx.notify();
                        })
                        .ok();
                    }),
            )
    }
}

struct Fixture {
    _dir: TempDir,
    _host: Arc<Host>,
    root: Entity<Root>,
    project: ProjectRef,
    // The oldest first; the last is archived.
    threads: Vec<ThreadRef>,
    ran: Rc<Cell<usize>>,
}

async fn setup(cx: &mut TestAppContext) -> (Fixture, &mut VisualTestContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let id = identity.id();
    let config = HostConfig::new(identity, dir.path().join("host.db"))
        .harness(FakeHarness::with_reply("Done"));
    let host = Arc::new(Host::start(config).unwrap());
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
        cx.set_reduce_motion(true);
        ui::init(cx);
        crate::init(cx);
        keymap::init(cx);
        keymap::register(
            cx,
            [
                Command::new("Settings", OpenSettings).keywords("preferences"),
                Command::new("Not here", Unhandled),
            ],
        );
        let device = HostInfo {
            id,
            name: "This device".into(),
            local: true,
        };
        let info = ClientInfo {
            device_id: id,
            name: "test".into(),
            version: "0.0.0".into(),
        };
        client::init(device, InProcessTransport(host.clone()), info, cx);
    });
    let client = cx.update(|cx| Client::local(cx));
    cx.condition(&client.status(), |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;

    let root = dir.path().join("alpha");
    std::fs::create_dir_all(&root).unwrap();
    let project = cx.update(|cx| client.create_project(root.as_path().into(), None, cx));
    let project = client.project_ref(project.await.unwrap().id);
    let mut threads = Vec::new();
    for title in ["Fix the login page", "Faster startup", "Old experiment"] {
        let thread = cx.update(|cx| {
            let harness = FakeHarness::id();
            let config = Default::default();
            client.create_thread(project.project, harness, None, None, config, cx)
        });
        let id = thread.await.unwrap().id;
        let renamed = cx.update(|cx| client.rename_thread(id, title.into(), cx));
        renamed.await.unwrap();
        threads.push(client.thread_ref(id));
        // `updated_at` counts milliseconds.
        std::thread::sleep(Duration::from_millis(3));
    }
    let last = threads[2].thread;
    let archived = cx.update(|cx| client.archive_thread(last, true, false, cx));
    archived.await.unwrap();
    cx.condition(&client.host_store(), move |store, _| {
        store.thread(last).is_some_and(|thread| thread.archived)
    })
    .await;

    let ran = Rc::new(Cell::new(0));
    let (root, cx) = cx.add_window_view(|window, cx| {
        Workspace::init(window, cx);
        Root {
            open: false,
            project,
            ran: ran.clone(),
        }
    });
    cx.simulate_resize(size(px(900.), px(700.)));
    cx.run_until_parked();
    let fixture = Fixture {
        _dir: dir,
        _host: host,
        root,
        project,
        threads,
        ran,
    };
    (fixture, cx)
}

impl Fixture {
    fn open(&self, cx: &mut VisualTestContext) {
        self.root.update_in(cx, |root, window, cx| {
            let workspace = Workspace::global(cx);
            workspace.update(cx, |workspace, cx| workspace.focus_active(window, cx));
            root.open = true;
            cx.notify();
        });
        cx.run_until_parked();
        // The query takes focus a frame after the modal.
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }

    fn search(&self, query: &str, cx: &mut VisualTestContext) -> Vec<(String, Vec<String>)> {
        cx.update(|window, cx| {
            let threads = entries::by_recency(cx);
            let files = entries::recent_files(cx);
            let sections =
                entries::sections(query, &threads, &files, Some(self.project), window, cx);
            let labels = |section: &Section| {
                (section.entries.iter())
                    .map(|entry| entry.label.to_string())
                    .collect()
            };
            (sections.iter())
                .map(|section| (section.title.to_string(), labels(section)))
                .collect()
        })
    }

    fn location(&self, cx: &mut VisualTestContext) -> Option<Location> {
        cx.update(|_, cx| Workspace::global(cx).read(cx).active_location(cx))
    }
}

fn section(title: &str, labels: &[&str]) -> (String, Vec<String>) {
    (title.into(), labels.iter().map(|l| l.to_string()).collect())
}

#[gpui::test]
async fn lists_recent_chats_then_searches_everything(cx: &mut TestAppContext) {
    let (fixture, cx) = setup(cx).await;
    fixture.open(cx);
    assert_eq!(
        fixture.search("", cx),
        [
            section("Recent chats", &["Faster startup", "Fix the login page"]),
            section("Recent files", &[]),
            section("Commands", &["Settings"]),
        ]
    );
    assert_eq!(
        fixture.search("login", cx),
        [
            section("Chats", &["Fix the login page"]),
            section("Or just ask an agent", &["Ask “login”"]),
        ]
    );
    let first = |query: &str, cx: &mut VisualTestContext| fixture.search(query, cx).remove(0);
    assert_eq!(
        first("experiment", cx),
        section("Chats", &["Old experiment"])
    );
    assert_eq!(first("preferences", cx), section("Commands", &["Settings"]));
    assert_eq!(
        first("alpha", cx),
        section("Projects", &["New chat in alpha"])
    );
    assert_eq!(
        fixture.search("> setngs", cx),
        [section("Commands", &["Settings"])]
    );
    assert!(fixture.search("> login", cx).is_empty());
}

#[gpui::test]
async fn recent_files_open_again(cx: &mut TestAppContext) {
    let (fixture, cx) = setup(cx).await;
    let file = |project_id: String, path: &str| SavedFile {
        project_id,
        path: path.into(),
        ..SavedFile::default()
    };
    let project = fixture.project.project;
    cx.update(|_, cx| {
        cx.update_device_settings(|settings| {
            settings.workbench.recent_files = vec![
                file(protocol::ProjectId::generate().to_string(), "gone.rs"),
                file(project.to_string(), "src/main.rs"),
                file(project.to_string(), "README.md"),
            ];
        })
    });
    let opened = Rc::new(RefCell::new(Vec::new()));
    let _events = cx.update(|_, cx| {
        let opened = opened.clone();
        cx.subscribe(&Workspace::global(cx), move |_, event, _| {
            if let WorkspaceEvent::OpenFile(file) = event {
                opened.borrow_mut().push((file.root, file.path.clone()));
            }
        })
    });

    fixture.open(cx);
    assert_eq!(
        fixture.search("", cx)[1],
        section("Recent files", &["main.rs", "README.md"])
    );
    // Past the two chats.
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    let root = FileRoot {
        project_id: project,
        thread_id: None,
    };
    assert_eq!(*opened.borrow(), [(root, "src/main.rs".to_owned())]);
    assert!(!fixture.root.read_with(cx, |root, _| root.open));
}

#[gpui::test]
async fn enter_opens_runs_or_asks(cx: &mut TestAppContext) {
    let (fixture, cx) = setup(cx).await;

    fixture.open(cx);
    cx.simulate_input("login");
    cx.simulate_keystrokes("enter");
    let login = Some(Location::Thread(fixture.threads[0]));
    assert_eq!(fixture.location(cx), login);
    assert!(!fixture.root.read_with(cx, |root, _| root.open));

    let tabs =
        |cx: &mut VisualTestContext| cx.update(|_, cx| Workspace::global(cx).read(cx).tabs().len());
    let before = tabs(cx);
    fixture.open(cx);
    cx.simulate_keystrokes(NEW_TAB_KEYS);
    let faster = Some(Location::Thread(fixture.threads[1]));
    assert_eq!(fixture.location(cx), faster);
    assert_eq!(tabs(cx), before + 1);

    fixture.open(cx);
    cx.simulate_input("prefer");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(fixture.ran.get(), 1);

    fixture.open(cx);
    cx.simulate_input("Why is the sky blue?");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let draft = cx.update(|_, cx| Drafts::global(cx).read(cx).new_threads().next());
    let draft = draft.unwrap();
    assert_eq!(draft.title, "Why is the sky blue?");
    assert_eq!(
        fixture.location(cx),
        Some(Location::Draft(fixture.project, draft.id))
    );
}
