use std::{sync::Arc, time::Instant};

use client::{ClientInfo, Connection, HostInfo as Device, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::{Bounds, Modifiers, TestAppContext, VisualTestContext, size};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use settings::DeviceSettings;
use tempfile::TempDir;
use theme::Theme;

use super::*;

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct Root(Entity<Sidebar>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().w(px(260.)).h(px(700.)).child(self.0.clone()))
            .child(ui::toast_layer(cx))
    }
}

struct Fixture {
    _dir: TempDir,
    host: Arc<Host>,
    sidebar: Entity<Sidebar>,
    projects: Vec<ProjectRef>,
    // In the first project.
    threads: Vec<ThreadRef>,
}

// A host with two projects, the first with three threads.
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
        let device = Device {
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

    let mut projects = Vec::new();
    for name in ["alpha", "beta"] {
        let root = dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let project = cx.update(|cx| client.create_project(root.as_path().into(), None, cx));
        projects.push(client.project_ref(project.await.unwrap().id));
    }
    let mut threads = Vec::new();
    for _ in 0..3 {
        let thread = cx.update(|cx| {
            let harness = FakeHarness::id();
            let config = Default::default();
            client.create_thread(projects[0].project, harness, None, None, config, cx)
        });
        threads.push(client.thread_ref(thread.await.unwrap().id));
    }
    cx.condition(&client.host_store(), |store, _| {
        store.all_threads().len() == 3 && store.projects().len() == 2
    })
    .await;

    let (root, cx) = cx.add_window_view(|window, cx| {
        Workspace::init(window, cx);
        Root(cx.new(|cx| Sidebar::new(Vec::new(), cx)))
    });
    cx.simulate_resize(size(px(800.), px(700.)));
    let sidebar = root.read_with(cx, |root, _| root.0.clone());
    cx.run_until_parked();
    let fixture = Fixture {
        _dir: dir,
        host,
        sidebar,
        projects,
        threads,
    };
    (fixture, cx)
}

impl Fixture {
    // Each group's threads, in order.
    fn groups(&self, cx: &mut VisualTestContext) -> Vec<(Group, Vec<ThreadRef>)> {
        let rows = self.sidebar.read_with(cx, |sidebar, cx| sidebar.rows(cx));
        let mut groups: Vec<(Group, Vec<ThreadRef>)> = Vec::new();
        for item in rows.items {
            match item.row {
                Row::Group(group) => groups.push((group, Vec::new())),
                Row::Thread(id) => groups.last_mut().unwrap().1.push(id),
                _ => {}
            }
        }
        groups
    }

    fn group(&self, group: Group, cx: &mut VisualTestContext) -> Vec<ThreadRef> {
        (self.groups(cx).into_iter())
            .find(|(of, _)| *of == group)
            .map(|(_, threads)| threads)
            .unwrap_or_default()
    }

    fn update(
        &self,
        cx: &mut VisualTestContext,
        f: impl FnOnce(&mut Sidebar, &mut Window, &mut Context<Sidebar>),
    ) {
        self.sidebar
            .update_in(cx, |sidebar, window, cx| f(sidebar, window, cx));
        cx.run_until_parked();
    }

    async fn until(&self, cx: &mut VisualTestContext, done: impl Fn(&Thread) -> bool, ix: usize) {
        let store = cx.update(|_, cx| Client::local(cx).host_store());
        let id = self.threads[ix].thread;
        cx.condition(&store, |store, _| store.thread(id).is_some_and(&done))
            .await;
        cx.run_until_parked();
    }

    fn active(&self, cx: &mut VisualTestContext) -> Option<Row> {
        cx.update(|_, cx| active_row(&Workspace::global(cx), cx))
    }
}

fn bounds(row: Row, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    let selector: &'static str = format!("{row:?}").leak();
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{row:?} isn't shown"))
}

// One of the buttons a thread shows while it's hovered.
fn click_button(label: &str, id: ThreadRef, cx: &mut VisualTestContext) {
    let row = bounds(Row::Thread(id), cx).center();
    cx.simulate_mouse_move(row, None, Modifiers::default());
    cx.run_until_parked();
    let selector: &'static str = format!("{label} {id:?}").leak();
    let button = (cx.debug_bounds(selector)).unwrap_or_else(|| panic!("no {selector}"));
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
}

fn drag(from: Row, to: Point<Pixels>, cx: &mut VisualTestContext) {
    let start = bounds(from, cx).center();
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    for step in 1..=4 {
        let at = start + (to - start) * (step as f32 / 4.);
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
async fn dragging_pins_orders_and_unpins(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let [a, b, c] = f.threads[..] else {
        unreachable!()
    };
    let recent = Row::Group(Group::Recent);
    assert_eq!(f.groups(cx).len(), 1);

    for (ix, id) in [(0, a), (1, b)] {
        let top = f
            .sidebar
            .read_with(cx, |this, _| this.scroll.bounds().origin);
        drag(Row::Thread(id), top + point(px(40.), px(4.)), cx);
        assert_eq!(f.group(Group::Pinned, cx)[0], id, "at once");
        f.until(cx, |thread| thread.pinned_at.is_some(), ix).await;
    }
    assert_eq!(f.group(Group::Pinned, cx), [b, a]);
    assert_eq!(f.group(Group::Recent, cx), [c]);

    let below = bounds(Row::Thread(a), cx).center() + point(px(0.), px(2.));
    drag(Row::Thread(b), below, cx);
    assert_eq!(f.group(Group::Pinned, cx), [a, b]);
    let saved = cx.update(|_, cx| cx.settings().sidebar_pins.clone());
    assert_eq!(saved, [a.to_string(), b.to_string()]);

    let home = bounds(recent, cx).center() + point(px(0.), px(30.));
    drag(Row::Thread(a), home, cx);
    assert_eq!(f.group(Group::Pinned, cx), [b]);
    f.until(cx, |thread| thread.pinned_at.is_none(), 0).await;
    assert_eq!(f.group(Group::Pinned, cx), [b]);
    f.host.shutdown().await;
}

#[gpui::test]
async fn an_unsteady_click_opens_the_thread(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let row = Row::Thread(f.threads[1]);
    let at = bounds(row, cx).center();
    drag(row, at + point(px(1.), px(3.)), cx);
    assert_eq!(f.active(cx), Some(row));
    f.host.shutdown().await;
}

#[gpui::test]
async fn a_rows_buttons_dont_press_the_row(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let before = f.active(cx);
    let end = |row: Row, cx: &mut VisualTestContext| {
        let bounds = bounds(row, cx);
        point(bounds.right() - px(16.), bounds.center().y)
    };
    click_button("Pin", f.threads[1], cx);
    f.until(cx, |thread| thread.pinned_at.is_some(), 1).await;
    assert_eq!(f.group(Group::Pinned, cx), [f.threads[1]]);

    let menu = end(Row::Group(Group::Recent), cx);
    cx.simulate_click(menu, Modifiers::default());
    assert_eq!(f.group(Group::Recent, cx).len(), 2, "still open");
    assert_eq!(f.active(cx), before);
    f.host.shutdown().await;
}

#[gpui::test]
async fn projects_drag_with_their_threads(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    cx.update(|_, cx| cx.update_settings(|s| s.sidebar_group_by = SidebarGroupBy::Project));
    cx.run_until_parked();
    let order = |cx: &mut VisualTestContext| -> Vec<ProjectRef> {
        let rows = f.sidebar.read_with(cx, |sidebar, cx| sidebar.rows(cx));
        (rows.items.iter())
            .filter_map(|item| match item.row {
                Row::Project(id) => Some(id),
                _ => None,
            })
            .collect()
    };
    let before = order(cx);
    assert_eq!(before.len(), 2);
    let last = bounds(Row::Project(before[1]), cx).center();
    drag(Row::Project(before[0]), last + point(px(0.), px(200.)), cx);
    assert_eq!(order(cx), [before[1], before[0]]);
    let thread = bounds(Row::Thread(f.threads[0]), cx);
    assert!(thread.top() > bounds(Row::Project(f.projects[0]), cx).top());
    f.host.shutdown().await;
}

#[gpui::test]
async fn a_section_is_saved_once_its_named(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let id = f.threads[2];
    let sections =
        |cx: &mut VisualTestContext| cx.update(|_, cx| cx.settings().sidebar_sections.clone());
    f.update(cx, |this, window, cx| {
        this.start_section(Some(id), window, cx)
    });
    assert!(matches!(f.groups(cx)[0], (Group::Section(_), ref threads) if *threads == [id]));
    cx.simulate_keystrokes("escape");
    assert_eq!(f.groups(cx).len(), 1);
    assert_eq!(sections(cx), []);

    f.update(cx, |this, window, cx| {
        this.start_section(Some(id), window, cx)
    });
    cx.simulate_input("Release");
    cx.simulate_keystrokes("enter");
    let saved = sections(cx);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "Release");
    assert_eq!(saved[0].threads, [id.to_string()]);
    assert_eq!(f.group(Group::Section(saved[0].id), cx), [id]);

    f.update(cx, |this, _, cx| this.move_thread(id, Target::Home, cx));
    assert_eq!(f.group(Group::Recent, cx).len(), 3);
    f.host.shutdown().await;
}

#[gpui::test]
async fn an_opened_unread_thread_keeps_its_place_until_another_is(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let id = f.threads[0];
    f.update(cx, |this, _, cx| this.mark(id, true, cx));
    f.until(cx, |thread| thread.unread, 0).await;
    assert_eq!(f.group(Group::Unread, cx), [id]);

    f.update(cx, |this, window, cx| {
        this.click(Row::Thread(id), window, cx)
    });
    f.update(cx, |this, _, cx| this.mark(id, false, cx));
    f.until(cx, |thread| !thread.unread, 0).await;
    assert_eq!(f.group(Group::Unread, cx), [id]);

    let other = Row::Thread(f.threads[1]);
    f.update(cx, |this, window, cx| this.click(other, window, cx));
    assert_eq!(f.group(Group::Unread, cx), []);
    f.host.shutdown().await;
}

#[gpui::test]
async fn opening_a_hidden_thread_shows_it_again(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let id = f.threads[0];
    f.update(cx, |this, _, cx| {
        this.hide(id, Some(Hidden::UntilReply), cx)
    });
    f.until(cx, |thread| thread.hidden.is_some(), 0).await;
    let hidden = Row::Group(Group::Hidden);
    assert_eq!(f.groups(cx).last().unwrap(), &(Group::Hidden, vec![]));

    let header = bounds(hidden, cx).center();
    cx.simulate_click(header, Modifiers::default());
    assert_eq!(f.group(Group::Hidden, cx), [id]);
    f.update(cx, |this, window, cx| {
        this.click(Row::Thread(id), window, cx)
    });
    f.until(cx, |thread| thread.hidden.is_none(), 0).await;
    assert_eq!(f.group(Group::Recent, cx).len(), 3);
    assert_eq!(f.active(cx), Some(Row::Thread(id)));
    f.host.shutdown().await;
}

#[gpui::test]
async fn pinning_a_hidden_thread_shows_it_again(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let id = f.threads[0];
    f.update(cx, |this, _, cx| {
        this.move_thread(id, Target::Pinned(0), cx)
    });
    f.until(cx, |thread| thread.pinned_at.is_some(), 0).await;
    // Hidden with or without its pin, the button pins it.
    for pinned in [true, false] {
        f.update(cx, |this, _, cx| {
            if !pinned {
                this.move_thread(id, Target::Home, cx);
            }
            this.hide(id, Some(Hidden::UntilReply), cx);
        });
        f.until(
            cx,
            |thread| thread.hidden.is_some() && thread.pinned_at.is_some() == pinned,
            0,
        )
        .await;
        assert_eq!(f.group(Group::Pinned, cx), []);
        cx.update(|_, cx| {
            f.sidebar.update(cx, |this, cx| {
                this.set_open(Row::Group(Group::Hidden), true, cx)
            })
        });
        cx.run_until_parked();
        click_button("Pin", id, cx);
        f.until(
            cx,
            |thread| thread.hidden.is_none() && thread.pinned_at.is_some(),
            0,
        )
        .await;
        assert_eq!(f.group(Group::Pinned, cx), [id]);
    }
    f.host.shutdown().await;
}

#[gpui::test]
async fn marking_a_thread_as_done_can_be_undone(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let id = f.threads[1];
    let before = f.active(cx);
    click_button("Mark as done", id, cx);
    f.until(cx, |thread| thread.archived, 1).await;
    assert_eq!(f.group(Group::Recent, cx).len(), 2);
    assert_eq!(f.active(cx), before);

    // The toast comes with the host's answer and slides in on real time, not the test clock.
    let deadline = Instant::now() + Duration::from_secs(10);
    while f.group(Group::Recent, cx).len() < 3 {
        assert!(Instant::now() < deadline, "undo didn't bring it back");
        std::thread::sleep(Duration::from_millis(5));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if let Some(undo) = cx.debug_bounds("toast-action-0-0") {
            cx.simulate_click(undo.center(), Modifiers::default());
            cx.run_until_parked();
        }
    }
    f.host.shutdown().await;
}

#[gpui::test]
async fn done_threads_can_be_read_and_reopened(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let id = f.threads[1];
    click_button("Mark as done", id, cx);
    f.until(cx, |thread| thread.archived, 1).await;
    assert_eq!(f.groups(cx).last().unwrap(), &(Group::Done, vec![]));

    let header = bounds(Row::Group(Group::Done), cx).center();
    cx.simulate_click(header, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(f.group(Group::Done, cx), [id]);
    let row = bounds(Row::Thread(id), cx).center();
    cx.simulate_click(row, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(f.active(cx), Some(Row::Thread(id)));
    assert_eq!(f.group(Group::Done, cx), [id], "reading it isn't reopening");

    click_button("Reopen", id, cx);
    f.until(cx, |thread| !thread.archived, 1).await;
    assert_eq!(f.group(Group::Recent, cx).len(), 3);
    assert_eq!(f.groups(cx).len(), 1);
    f.host.shutdown().await;
}

#[gpui::test]
async fn cleanup_archives_what_has_been_inactive(cx: &mut TestAppContext) {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let (f, cx) = setup(cx).await;
    let [kept, read, old] = f.threads[..] else {
        unreachable!()
    };
    f.update(cx, |this, _, cx| {
        this.move_thread(kept, Target::Pinned(0), cx);
        this.mark(read, true, cx);
    });
    f.until(cx, |thread| thread.pinned_at.is_some(), 0).await;
    f.until(cx, |thread| thread.unread, 1).await;

    let start = Timestamp::now().0;
    let clean_up = |days: i64, cx: &mut VisualTestContext| {
        f.update(cx, |this, _, cx| {
            this.clean_up(Timestamp(start + days * DAY), cx)
        });
    };
    // It notes what it keeps whenever it runs.
    let ran = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| !cx.device_settings().kept_threads.is_empty())
    };
    clean_up(8, cx);
    clean_up(8, cx);
    assert!(!ran(cx), "it's off");
    cx.update(|_, cx| cx.update_settings(|s| s.auto_cleanup = true));
    clean_up(8, cx);
    assert!(!ran(cx), "it was just turned on");

    clean_up(6, cx);
    assert!(ran(cx));
    assert_eq!(f.group(Group::Recent, cx), [old]);
    clean_up(8, cx);
    f.until(cx, |thread| thread.archived, 2).await;
    assert_eq!(f.group(Group::Unread, cx), [read]);

    f.update(cx, |this, _, cx| this.mark(read, false, cx));
    f.until(cx, |thread| !thread.unread, 1).await;
    clean_up(9, cx);
    let noted = cx.update(|_, cx| cx.device_settings().kept_threads[&read.to_string()]);
    assert_eq!(noted, start + 8 * DAY, "counts from when it was read");
    clean_up(16, cx);
    f.until(cx, |thread| thread.archived, 1).await;
    assert_eq!(f.group(Group::Pinned, cx), [kept]);
    f.host.shutdown().await;
}

#[gpui::test]
async fn a_draft_is_at_new_thread_in_its_project(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let other = f.projects[1];
    let thread = f.threads[0];
    f.update(cx, |this, window, cx| {
        this.click(Row::Thread(thread), window, cx)
    });
    f.sidebar.read_with(cx, |this, cx| {
        assert!(!this.on_draft(cx));
        assert_eq!(this.selected_project(cx), Some(f.projects[0]));
    });
    f.update(cx, |this, window, cx| this.new_thread(other, window, cx));
    f.sidebar.read_with(cx, |this, cx| {
        assert!(this.on_draft(cx));
        assert_eq!(this.selected, None);
        assert_eq!(this.selected_project(cx), Some(other));
    });
    f.host.shutdown().await;
}

#[gpui::test]
async fn written_drafts_get_a_row_and_threads_a_mark(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    let project = f.projects[1];
    let drafts = |cx: &mut VisualTestContext| -> Vec<DraftId> {
        let rows = f.sidebar.read_with(cx, |sidebar, cx| sidebar.rows(cx));
        (rows.items.iter())
            .filter_map(|item| match item.row {
                Row::Draft(id) => Some(id),
                _ => None,
            })
            .collect()
    };
    let marked = |cx: &mut VisualTestContext| -> Vec<ThreadRef> {
        let model = f.sidebar.read_with(cx, |sidebar, cx| sidebar.model(cx));
        (model.threads.iter().filter(|thread| thread.draft))
            .map(|thread| thread.id)
            .collect()
    };
    f.update(cx, |this, window, cx| this.new_thread(project, window, cx));
    assert_eq!(drafts(cx), []);
    let write = |text: &str, cx: &mut VisualTestContext| {
        let view = cx.update(|_, cx| {
            let workspace = Workspace::global(cx);
            workspace.read(cx).active_tab().unwrap().view().clone()
        });
        view.update_in(cx, |view, window, cx| {
            view.mention_path(text, false, window, cx)
        });
        cx.run_until_parked();
    };
    write("notes.md", cx);
    let [id] = drafts(cx)[..] else {
        panic!("one draft")
    };
    f.sidebar.read_with(cx, |this, cx| {
        assert_eq!(this.selected, Some(Row::Draft(id)));
        assert!(!this.on_draft(cx));
        assert_eq!(this.selected_project(cx), Some(project));
    });

    let thread = f.threads[0];
    f.update(cx, |this, window, cx| {
        this.click(Row::Thread(thread), window, cx)
    });
    write("todo.md", cx);
    assert_eq!(marked(cx), [], "its composer is on screen");
    let row = bounds(Row::Draft(id), cx);
    cx.simulate_click(row.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(f.active(cx), Some(Row::Draft(id)));
    assert_eq!(marked(cx), [thread]);

    let discard = point(row.right() - px(16.), row.center().y);
    cx.simulate_mouse_move(discard, None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_click(discard, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(drafts(cx), []);
    f.sidebar
        .read_with(cx, |this, cx| assert!(this.on_draft(cx), "blank again"));
    f.host.shutdown().await;
}

#[gpui::test]
async fn keys_walk_the_rows(cx: &mut TestAppContext) {
    let (f, cx) = setup(cx).await;
    cx.update(|_, cx| cx.update_settings(|s| s.sidebar_group_by = SidebarGroupBy::Project));
    let project = Row::Project(f.projects[0]);
    let thread = f.group(Group::Projects, cx)[0];
    f.update(cx, |this, window, cx| {
        this.selected = Some(Row::Thread(thread));
        this.collapse(&Collapse, window, cx);
        assert_eq!(this.selected, Some(project));
        this.collapse(&Collapse, window, cx);
        assert!(!this.is_open(project, cx));
        this.collapse(&Collapse, window, cx);
        assert_eq!(this.selected, Some(Row::Group(Group::Projects)));
        this.selected = Some(project);
        this.expand(&Expand, window, cx);
        this.select_next(&SelectNext, window, cx);
        assert_eq!(this.selected, Some(Row::Thread(thread)));
        this.confirm(&Confirm, window, cx);
    });
    assert_eq!(f.active(cx), Some(Row::Thread(thread)));
    f.host.shutdown().await;
}
