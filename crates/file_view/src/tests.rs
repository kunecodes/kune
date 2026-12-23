use std::{cell::RefCell, fs, path::Path, rc::Rc, sync::Arc, time::Duration};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, Transport, TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{
    App, Entity, Focusable, Modifiers, MouseButton, Subscription, TestAppContext,
    VisualTestContext, point, px, size,
};
use host::{Host, HostConfig};
use identity::Identity;
use protocol::FileRoot;
use settings::{DeviceSettings, SyncedSettings};
use tempfile::TempDir;
use theme::Theme;

use crate::{FileView, FileViewEvent, view::Content};

struct InProcess(Arc<Host>);

impl Transport for InProcess {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct Setup {
    _dir: TempDir,
    folder: TempDir,
    root: FileRoot,
    _host: Arc<Host>,
}

impl Setup {
    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.folder.path().join(path);
        fs::create_dir_all(path.parent().unwrap_or(Path::new(""))).unwrap();
        fs::write(path, content).unwrap();
    }
}

async fn setup(cx: &mut TestAppContext) -> Setup {
    // The host answers from its own threads.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let info = ClientInfo {
        device_id: identity.id(),
        name: "test".into(),
        version: "0.0.0".into(),
    };
    let host_info = HostInfo {
        id: identity.id(),
        name: "test host".into(),
        local: true,
    };
    let config = HostConfig::new(identity, dir.path().join("host.db"));
    let host = Arc::new(Host::start(config).unwrap());
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
        ui::init(cx);
        keymap::init(cx);
        crate::init(cx);
        client::init(host_info, InProcess(host.clone()), info, cx);
    });
    let client = cx.update(|cx| Client::local(cx));
    cx.condition(&client.status(), |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    let path = folder.path().to_str().unwrap().into();
    let project = cx.update(|cx| client.create_project(path, None, cx));
    let project = project.await.unwrap();
    Setup {
        _dir: dir,
        folder,
        root: FileRoot {
            project_id: project.id,
            thread_id: None,
        },
        _host: host,
    }
}

fn open<'a>(
    setup: &Setup,
    path: &str,
    line: Option<u32>,
    cx: &'a mut TestAppContext,
) -> (Entity<FileView>, &'a mut VisualTestContext) {
    let (root, path) = (setup.root, path.to_owned());
    let (view, cx) = cx.add_window_view(|window, cx| {
        FileView::new(Client::local(cx), root, path, line, window, cx)
    });
    cx.simulate_resize(size(px(600.), px(400.)));
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&view.focus_handle(cx), cx);
    });
    (view, cx)
}

async fn wait(
    view: &Entity<FileView>,
    cx: &mut VisualTestContext,
    done: impl Fn(&FileView, &App) -> bool,
) {
    for _ in 0..500 {
        cx.run_until_parked();
        if view.read_with(cx, |view, cx| done(view, cx)) {
            return;
        }
        cx.background_executor
            .timer(Duration::from_millis(50))
            .await;
        std::thread::sleep(Duration::from_millis(10));
    }
    let shown = view.read_with(cx, shown);
    panic!("never got there, still at {shown:?}");
}

async fn shows(wanted: &str, view: &Entity<FileView>, cx: &mut VisualTestContext) {
    wait(view, cx, |view, cx| shown(view, cx) == wanted).await;
}

// The text or the message.
fn shown(view: &FileView, cx: &App) -> String {
    match &view.content {
        Content::Loading => String::new(),
        Content::Text => view.editor.read(cx).text().to_string(),
        Content::Image(image) => format!("{}x{}", image.width, image.height),
        Content::NotText(size) => crate::view::not_text(*size).to_string(),
        Content::Failed(text) => text.to_string(),
    }
}

fn selected(view: &FileView, cx: &App) -> String {
    view.editor.read(cx).selected_text().to_string()
}

// The rows in view, from 0.
fn rows(view: &FileView, cx: &App) -> std::ops::Range<usize> {
    view.editor.read(cx).visible_row_range().unwrap_or_default()
}

fn found(view: &FileView, cx: &App) -> Option<String> {
    let label = || view.editor.read(cx).search_session().matcher.label();
    view.searching.then(label)
}

fn numbered(rows: std::ops::RangeInclusive<usize>) -> String {
    rows.map(|row| format!("let row_{row} = {row};\n"))
        .collect()
}

const SECONDARY: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

type Events = Rc<RefCell<Vec<String>>>;

fn events(view: &Entity<FileView>, cx: &mut VisualTestContext) -> (Events, Subscription) {
    let events = Events::default();
    let subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(view, move |_, event, _| {
            events.borrow_mut().push(match event {
                FileViewEvent::AddToChat(None) => "add all".into(),
                FileViewEvent::AddToChat(Some(lines)) => format!("add {lines}"),
                FileViewEvent::Open(place) => format!("open {} {:?}", place.path, place.line),
            })
        })
    });
    (events, subscription)
}

// The first line of what's at the top of the preview, `None` for the source.
fn preview_top(view: &FileView, cx: &App) -> Option<usize> {
    Some(view.shown_preview()?.read(cx).top_line())
}

fn preview_text(view: &FileView, cx: &App) -> Option<String> {
    view.shown_preview()?.read(cx).selection.selected_text(cx)
}

fn sections(numbers: std::ops::RangeInclusive<usize>) -> String {
    numbers
        .map(|n| format!("## Part {n}\n\nText {n}\n\n"))
        .collect()
}

async fn previewed<'a>(
    setup: &Setup,
    path: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<FileView>, &'a mut VisualTestContext) {
    let (view, cx) = open(setup, path, None, cx);
    wait(&view, cx, |view, cx| {
        (view.shown_preview()).is_some_and(|preview| preview.read(cx).row_count() > 0)
    })
    .await;
    (view, cx)
}

#[gpui::test]
async fn markdown_opens_as_a_preview(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.md", "# Title\n\nSome *text*.\n");
    setup.write("a.rs", "// *a*\n");
    let (view, cx) = previewed(&setup, "a.md", cx).await;
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
    cx.simulate_keystrokes(&format!("{SECONDARY}-a {SECONDARY}-c"));
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("Title\n\nSome text."));

    cx.simulate_keystrokes(&format!("{SECONDARY}-shift-v"));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, preview_top), None);
    cx.simulate_keystrokes("shift-end");
    assert_eq!(view.read_with(cx, selected), "# Title");
    cx.simulate_keystrokes(&format!("{SECONDARY}-shift-v"));
    assert_eq!(view.read_with(cx, preview_top), Some(0));
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));

    // A line is one of the source.
    view.update(cx, |view, cx| view.go_to_line(3, cx));
    assert_eq!(view.read_with(cx, preview_top), None);
    let (view, cx) = open(&setup, "a.md", Some(3), cx);
    shows("# Title\n\nSome *text*.\n", &view, cx).await;
    assert_eq!(view.read_with(cx, preview_top), None);

    let (view, cx) = open(&setup, "a.rs", None, cx);
    shows("// *a*\n", &view, cx).await;
    cx.simulate_keystrokes(&format!("{SECONDARY}-shift-v"));
    assert_eq!(view.read_with(cx, preview_top), None);
}

#[gpui::test]
async fn preview_and_source_show_the_same_part(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.md", sections(1..=100));
    let (view, cx) = previewed(&setup, "a.md", cx).await;
    let toggle = |cx: &mut VisualTestContext| {
        view.update_in(cx, |view, window, cx| view.toggle_preview(window, cx));
        cx.run_until_parked();
    };
    let (events, _subscription) = events(&view, cx);
    let link = |link: &str, cx: &mut VisualTestContext| {
        let preview = view.read_with(cx, |view, _| view.shown_preview()).unwrap();
        preview.update(cx, |preview, cx| preview.open_link(link, cx));
        cx.run_until_parked();
    };
    link("#part-50", cx);
    assert_eq!(view.read_with(cx, preview_top), Some(49 * 4));
    toggle(cx);
    assert_eq!(view.read_with(cx, rows).start, 49 * 4);
    view.update(cx, |view, cx| view.go_to_line(81, cx));
    cx.run_until_parked();
    let top = view.read_with(cx, rows).start;
    toggle(cx);
    let shown = view.read_with(cx, preview_top).unwrap();
    assert!((top - 3..=top).contains(&shown), "{top}: {shown}");
    link("#nowhere", cx);
    assert_eq!(view.read_with(cx, preview_top), Some(shown));

    cx.simulate_keystrokes("home");
    assert_eq!(view.read_with(cx, preview_top), Some(0));
    cx.simulate_keystrokes("pagedown");
    cx.run_until_parked();
    let page = view.read_with(cx, preview_top).unwrap();
    assert!((4..40).contains(&page), "{page}");
    assert!(events.borrow().is_empty());
}

#[gpui::test]
async fn a_preview_keeps_its_place_and_selection_when_the_file_changes(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.md", sections(1..=100));
    let (view, cx) = previewed(&setup, "a.md", cx).await;
    let preview = view.read_with(cx, |view, _| view.shown_preview()).unwrap();
    preview.update(cx, |preview, cx| preview.open_link("#part-50", cx));
    cx.run_until_parked();
    let at = cx.update(|window, _| window.viewport_size()).height / 2.;
    cx.simulate_mouse_down(point(px(60.), at), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point(px(60.), at), MouseButton::Left, Modifiers::default());
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: point(px(60.), at),
        modifiers: Modifiers::default(),
        click_count: 3,
        first_mouse: false,
    });
    cx.simulate_mouse_up(point(px(60.), at), MouseButton::Left, Modifiers::default());
    let selected = view.read_with(cx, preview_text).unwrap();
    let lines = view
        .read_with(cx, |view, cx| view.selected_lines(cx))
        .unwrap();
    assert!(lines.start > 49 * 4, "{lines}");

    setup.write("a.md", format!("New\n\n{}", sections(1..=100)));
    wait(&view, cx, |view, cx| {
        preview_top(view, cx) == Some(49 * 4 + 2)
    })
    .await;
    assert_eq!(view.read_with(cx, preview_text), Some(selected));
    let moved = view
        .read_with(cx, |view, cx| view.selected_lines(cx))
        .unwrap();
    assert_eq!((moved.start, moved.end), (lines.start + 2, lines.end + 2));
}

#[gpui::test]
async fn a_preview_adds_its_blocks_lines_to_the_chat(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.md", "# A\n\nOne\ntwo\n\n- b\n- c\n\n");
    let (view, cx) = previewed(&setup, "a.md", cx).await;
    let (events, _subscription) = events(&view, cx);
    cx.simulate_keystrokes(&format!("{SECONDARY}-l"));
    cx.simulate_keystrokes(&format!("{SECONDARY}-a {SECONDARY}-l"));
    assert_eq!(events.take(), ["add all", "add 1-7"]);

    // The last of the menu.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let at = point(px(60.), px(120.));
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_move(at - point(px(4.), px(20.)), None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    assert_eq!(events.take(), ["add 1-7"]);
}

#[gpui::test]
async fn finding_in_a_preview_goes_to_the_source(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.md", "One word\n");
    let (view, cx) = previewed(&setup, "a.md", cx).await;
    cx.simulate_keystrokes(&format!("{SECONDARY}-a {SECONDARY}-f"));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, preview_top), None);
    assert_eq!(view.read_with(cx, found).as_deref(), Some("1/1"));
    cx.simulate_keystrokes(&format!("{SECONDARY}-shift-v"));
    assert_eq!(view.read_with(cx, preview_top), Some(0));
    assert_eq!(view.read_with(cx, found), None);
}

#[gpui::test]
async fn links_and_pictures_start_at_the_files_folder(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    let svg = |width: u32| {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"10\"/>")
    };
    setup.write("docs/img/a.svg", svg(20));
    setup.write(
        "docs/a.md",
        "![](img/a.svg)\n\n![](gone.png)\n\n```mermaid\ngraph TD\nA-->B\n```\n",
    );
    let (view, cx) = previewed(&setup, "docs/a.md", cx).await;
    let preview = view.read_with(cx, |view, _| view.shown_preview()).unwrap();
    let shows = |cx: &App| preview.read(cx).shown_pictures();
    wait(&view, cx, |_, cx| shows(cx) == [20]).await;
    wait(&view, cx, |_, cx| preview.read(cx).shown_diagrams() == 1).await;
    setup.write("docs/img/a.svg", svg(30));
    wait(&view, cx, |_, cx| shows(cx) == [30]).await;

    let (events, _subscription) = events(&view, cx);
    for link in [
        "b.md",
        "../src/a.rs#L4",
        "/README.md",
        "../../out.md",
        "a.md#top",
        "a.md:2",
    ] {
        preview.update(cx, |preview, cx| preview.open_link(link, cx));
    }
    assert_eq!(
        events.take(),
        [
            "open docs/b.md None",
            "open src/a.rs Some(4)",
            "open README.md None",
            "open docs/a.md Some(2)",
        ]
    );
}

#[gpui::test]
async fn shows_text_and_says_why_it_cant(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("src/a.rs", "fn a() {}\r\nfn b() {}\r\n");
    setup.write("data.bin", [0, 1, 2, 3]);
    let large = fs::File::create(setup.folder.path().join("large.log")).unwrap();
    large.set_len(5 * 1024 * 1024).unwrap();
    for (path, wanted) in [
        ("src/a.rs", "fn a() {}\nfn b() {}\n"),
        ("data.bin", "Not a text file"),
        ("large.log", "Too large to show (5.0 MB)"),
        ("gone.rs", "This file doesn't exist"),
    ] {
        let (view, cx) = open(&setup, path, None, cx);
        shows(wanted, &view, cx).await;
    }
}

#[gpui::test]
async fn knows_where_its_file_is(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("src/a.rs", "fn a() {}\n");
    let (view, cx) = open(&setup, "src/a.rs", None, cx);
    shows("fn a() {}\n", &view, cx).await;
    let path = view.read_with(cx, |view, cx| view.local_path(cx)).unwrap();
    let written = setup.folder.path().join("src").join("a.rs");
    assert_eq!(
        fs::canonicalize(path).unwrap(),
        fs::canonicalize(written).unwrap()
    );
}

#[gpui::test]
async fn follows_the_file_on_disk(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("src/a.rs", "one\ntwo\nthree\n");
    let (view, cx) = open(&setup, "src/a.rs", None, cx);
    shows("one\ntwo\nthree\n", &view, cx).await;
    cx.simulate_keystrokes("down shift-end");
    assert_eq!(view.read_with(cx, selected), "two");

    setup.write("src/a.rs", "zero\none\ntwo\nfour\n");
    shows("zero\none\ntwo\nfour\n", &view, cx).await;
    assert_eq!(view.read_with(cx, selected), "two");

    fs::remove_file(setup.folder.path().join("src/a.rs")).unwrap();
    shows("This file doesn't exist", &view, cx).await;
    setup.write("src/a.rs", "back\n");
    shows("back\n", &view, cx).await;
}

#[gpui::test]
async fn keeps_its_place_when_lines_come_above_it(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=500));
    let (view, cx) = open(&setup, "a.rs", Some(300), cx);
    wait(&view, cx, |view, cx| rows(view, cx).contains(&299)).await;
    let before = view.read_with(cx, rows);

    setup.write("a.rs", format!("// 1\n// 2\n// 3\n{}", numbered(1..=500)));
    wait(&view, cx, |view, cx| shown(view, cx).starts_with("// 1")).await;
    cx.run_until_parked();
    let after = view.read_with(cx, rows);
    assert_eq!(after, before.start + 3..before.end + 3);
}

#[gpui::test]
async fn goes_to_a_line(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=500));
    let (view, cx) = open(&setup, "a.rs", Some(300), cx);
    wait(&view, cx, |view, cx| rows(view, cx).contains(&299)).await;
    for (line, row) in [(1, 0), (120, 119), (9_999, 500)] {
        view.update(cx, |view, cx| view.go_to_line(line, cx));
        cx.run_until_parked();
        let rows = view.read_with(cx, rows);
        assert!(rows.contains(&row), "{line}: {rows:?}");
    }
}

#[gpui::test]
async fn is_read_only(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", "let a = 1;\n");
    let (view, cx) = open(&setup, "a.rs", None, cx);
    shows("let a = 1;\n", &view, cx).await;
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted".into()));
    cx.simulate_keystrokes("x enter backspace delete tab ctrl-v ctrl-x ctrl-z");
    assert_eq!(view.read_with(cx, shown), "let a = 1;\n");
}

#[gpui::test]
async fn finds_text(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=500));
    let (view, cx) = open(&setup, "a.rs", None, cx);
    wait(&view, cx, |view, cx| shown(view, cx).starts_with("let")).await;
    cx.simulate_keystrokes(&format!("{SECONDARY}-f"));
    cx.simulate_input("ROW_4");
    let found = |cx: &mut VisualTestContext| view.read_with(cx, found);
    let sees = |row: usize, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let rows = view.read_with(cx, rows);
        assert!(rows.contains(&row), "{row}: {rows:?}");
    };
    // 4, 40–49 and 400–499.
    assert_eq!(found(cx).as_deref(), Some("1/111"));
    cx.simulate_keystrokes("enter");
    assert_eq!(found(cx).as_deref(), Some("2/111"));
    sees(39, cx);
    cx.simulate_keystrokes(&format!("{SECONDARY}-shift-g {SECONDARY}-shift-g"));
    assert_eq!(found(cx).as_deref(), Some("111/111"));
    sees(498, cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(found(cx), None);
    // Typing goes to the file again, which ignores it.
    cx.simulate_keystrokes("x");
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));

    cx.simulate_keystrokes(&format!("{SECONDARY}-f escape"));
    assert_eq!(found(cx), None);
}

#[gpui::test]
async fn adds_the_selected_lines_to_the_chat(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=20));
    let (view, cx) = open(&setup, "a.rs", Some(3), cx);
    wait(&view, cx, |view, cx| shown(view, cx).starts_with("let")).await;
    let (events, _subscription) = events(&view, cx);
    let adds = |keys: &str, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(keys);
        cx.simulate_keystrokes(&format!("{SECONDARY}-l"));
        events.take()
    };
    assert_eq!(adds("home", cx), ["add all"], "nothing's selected");
    assert_eq!(adds("shift-right", cx), ["add 3"]);
    // Up to the start of line 5, then into it.
    assert_eq!(adds("home shift-down shift-down", cx), ["add 3-4"]);
    assert_eq!(adds("shift-right", cx), ["add 3-5"]);
    assert_eq!(adds("left up right shift-up", cx), ["add 1-2"]);
}

#[gpui::test]
async fn the_menu_is_about_the_selection_its_opened_on(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    setup.write("a.rs", numbered(1..=20));
    let (view, cx) = open(&setup, "a.rs", None, cx);
    wait(&view, cx, |view, cx| shown(view, cx).starts_with("let")).await;
    let (events, _subscription) = events(&view, cx);
    let right_click = |row: usize, cx: &mut VisualTestContext| {
        let at = view.read_with(cx, |view, cx| {
            let bounds = view.editor.read(cx).row_bounds(row).unwrap();
            bounds.origin + point(px(12.), bounds.size.height / 2.)
        });
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        // Not onto the menu, where it would pick an item.
        cx.simulate_mouse_move(at - point(px(4.), px(20.)), None, Modifiers::default());
        cx.run_until_parked();
    };
    let highlighted = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.read(cx)
                .editor
                .read(cx)
                .has_selection_focus(window, cx)
        })
    };

    cx.simulate_keystrokes("down shift-down shift-down");
    right_click(1, cx);
    assert!(highlighted(cx));
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    assert_eq!(events.take(), ["add 2-3"]);
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));

    right_click(2, cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("let row_2 = 2;\nlet row_3 = 3;\n"));

    // Outside of it, it's gone, and so is what there is to copy.
    right_click(9, cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(events.take(), ["add all"]);
}

// Edits go through the editor one by one; it and the file have to agree in the end.
#[gpui::test]
async fn takes_several_changes_at_once(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    let old = numbered(1..=200);
    setup.write("a.rs", &old);
    let (view, cx) = open(&setup, "a.rs", None, cx);
    shows(&old, &view, cx).await;
    let new = old
        .replace("let row_3 = 3;\n", "/* 3\n")
        .replace("let row_90 = 90;", "*/ \"é\"\nlet x = 1;")
        .replace("let row_200 = 200;\n", "end");
    setup.write("a.rs", &new);
    shows(&new, &view, cx).await;
}

#[gpui::test]
fn only_the_editors_shortcuts_are_added(cx: &mut TestAppContext) {
    let bindings = |cx: &mut TestAppContext| -> Vec<(String, String, String)> {
        cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let bindings = keymap.bindings().map(|binding| {
                let keys = binding.keystrokes().iter();
                let keys: Vec<_> = keys.map(|key| format!("{key:?}")).collect();
                let context = binding.predicate().map(|context| context.to_string());
                (
                    binding.action().name().to_owned(),
                    keys.join(" "),
                    context.unwrap_or_default(),
                )
            });
            bindings.collect()
        })
    };
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
        ui::init(cx);
        keymap::init(cx);
    });
    let before = bindings(cx);
    cx.update(crate::init);
    let after = bindings(cx);
    assert_eq!(after[..before.len()], before);
    let added = &after[before.len()..];
    for expected in ["input::Copy", "ui::SelectRight"] {
        assert!(added.iter().any(|(name, ..)| name == expected));
    }
    for (name, _, context) in added {
        assert!(["FileView", "Input"].contains(&context.as_str()), "{name}");
        assert!(!crate::DROPPED.contains(&name.as_str()), "{name}");
    }
}
