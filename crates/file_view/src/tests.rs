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

use crate::{FileView, FileViewEvent, Unsaved, edit::Trouble, view::Content};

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
    let (shown, preview) = view.read_with(cx, |view, cx| {
        let preview = view.shown_preview().map(|preview| {
            let preview = preview.read(cx);
            (preview.shown_pictures(), preview.shown_diagrams())
        });
        (shown(view, cx), preview)
    });
    panic!("never got there, still at {shown:?}, with pictures and diagrams {preview:?}");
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
                FileViewEvent::Saved => "saved".into(),
                FileViewEvent::SaveFailed => "not saved".into(),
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

fn git(setup: &Setup, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(setup.folder.path())
        .status()
        .unwrap();
    assert!(done.success(), "{args:?}");
}

fn commit(setup: &Setup) {
    git(setup, &["init", "-q", "-b", "main"]);
    git(setup, &["add", "."]);
    git(setup, &["commit", "-q", "-m", "a"]);
}

// Lines from 0, the old and the new ones.
fn marked(view: &FileView, cx: &App) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let changes = view.marks.read(cx).changes().iter();
    changes
        .map(|change| (change.old.clone(), change.new.clone()))
        .collect()
}

#[gpui::test]
async fn lines_that_differ_from_the_last_commit_are_marked(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    // Line endings aren't a difference.
    setup.write("src/a.rs", numbered(1..=20).replace('\n', "\r\n"));
    commit(&setup);
    let edited = numbered(1..=20)
        .replace("let row_3 = 3;\n", "let row_3 = 4;\nlet x = 1;\n")
        .replace("let row_10 = 10;\n", "");
    setup.write("src/a.rs", format!("{edited}// end\n"));
    setup.write("src/new.rs", "new\n");

    let (view, cx) = open(&setup, "src/a.rs", None, cx);
    let all = [(2..3, 2..4), (9..10, 10..10), (20..20, 20..21)];
    wait(&view, cx, |view, cx| marked(view, cx) == all).await;
    setup.write("src/a.rs", &edited);
    wait(&view, cx, |view, cx| marked(view, cx) == all[..2]).await;
    git(&setup, &["commit", "-q", "-a", "-m", "b"]);
    wait(&view, cx, |view, cx| marked(view, cx).is_empty()).await;
    setup.write("src/a.rs", format!("// 1\n{edited}"));
    wait(&view, cx, |view, cx| marked(view, cx) == [(0..0, 0..1)]).await;

    let (view, cx) = open(&setup, "src/new.rs", None, cx);
    shows("new\n", &view, cx).await;
    cx.run_until_parked();
    assert!(view.read_with(cx, marked).is_empty());
}

#[gpui::test]
async fn a_mark_shows_what_was_there(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    setup.write("a.rs", numbered(1..=500));
    commit(&setup);
    let edited = numbered(1..=500)
        .replace("let row_2 = 2;\n", "let new = 0;\nlet row_2 = 2;\n")
        .replace(
            "let row_300 = 300;\nlet row_301 = 301;\n",
            "let both = 1;\n",
        )
        .replace("let row_490 = 490;\n", "")
        .replace("let row_499 = 499;\n", "let last = 1;\n");
    setup.write("a.rs", &edited);
    let (view, cx) = open(&setup, "a.rs", None, cx);
    wait(&view, cx, |view, cx| marked(view, cx).len() == 4).await;
    let peeked = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.read_with(cx, |view, cx| view.marks.read(cx).peeked())
    };
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("file-change-0"), None, "it's only new");

    // The last two are where the scroll position gets clamped.
    for (ix, selector, line, lines) in [
        (
            1,
            "file-change-1",
            301,
            &["let row_300 = 300;", "let row_301 = 301;", "let both = 1;"][..],
        ),
        (2, "file-change-2", 490, &["let row_490 = 490;"]),
        (
            3,
            "file-change-3",
            498,
            &["let row_499 = 499;", "let last = 1;"],
        ),
    ] {
        view.update(cx, |view, cx| view.go_to_line(line, cx));
        cx.run_until_parked();
        let strip = cx.debug_bounds(selector).unwrap();
        let row = view.read_with(cx, |view, cx| {
            let change = &view.marks.read(cx).changes()[ix];
            view.editor.read(cx).row_bounds(change.new.start).unwrap()
        });
        let boundary = lines.len() == 1;
        assert!(match boundary {
            true => (strip.center().y - row.top()).abs() < px(0.5),
            false => (strip.top() - row.top()).abs() < px(0.5) && strip.size.height == px(20.),
        });
        cx.simulate_click(strip.center(), Modifiers::default());
        let expected: Vec<_> = lines.iter().map(|line| (*line).to_owned()).collect();
        assert_eq!(peeked(cx), Some(expected));
        cx.simulate_keystrokes("escape");
        assert_eq!(peeked(cx), None);
        assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
    }

    // Gone with the change it was about.
    let strip = cx.debug_bounds("file-change-3").unwrap();
    cx.simulate_click(strip.center(), Modifiers::default());
    assert!(peeked(cx).is_some());
    setup.write("a.rs", numbered(1..=500));
    wait(&view, cx, |view, cx| marked(view, cx).is_empty()).await;
    assert_eq!(peeked(cx), None);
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

// Saving would lose the byte that couldn't be read.
#[gpui::test]
async fn what_isnt_all_text_is_read_only(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", b"caf\xe9;\n");
    let (view, cx) = open(&setup, "a.rs", None, cx);
    shows("caf\u{fffd};\n", &view, cx).await;
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted".into()));
    cx.simulate_keystrokes("x enter backspace delete tab ctrl-v ctrl-x ctrl-z");
    assert_eq!(view.read_with(cx, shown), "caf\u{fffd};\n");
    assert!(!view.read_with(cx, |view, _| view.is_unsaved()));
}

fn on_disk(setup: &Setup, path: &str) -> String {
    String::from_utf8(fs::read(setup.folder.path().join(path)).unwrap()).unwrap()
}

fn save(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(&format!("{SECONDARY}-s"));
}

async fn saved(view: &Entity<FileView>, cx: &mut VisualTestContext) {
    wait(view, cx, |view, _| !view.is_unsaved() && !view.is_saving()).await;
}

fn unsaved(view: &Entity<FileView>, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.update(|_, cx| {
        let unsaved = view.read(cx).is_unsaved();
        let key = view.read(cx).key.clone();
        assert_eq!(Unsaved::global(cx).read(cx).has(&key), unsaved);
        unsaved
    })
}

#[gpui::test]
async fn edits_are_saved(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", "fn a() {\r\n    b();\r\n}\r\n");
    commit(&setup);
    let (view, cx) = open(&setup, "a.rs", Some(2), cx);
    let (events, _subscription) = events(&view, cx);
    shows("fn a() {\n    b();\n}\n", &view, cx).await;
    cx.simulate_keystrokes("end enter");
    cx.simulate_input("c('x', \"");
    // Brackets and quotes close by themselves, but not one that may be a lifetime.
    let text = "fn a() {\n    b();\n    c('x', \"\")\n}\n";
    assert_eq!(view.read_with(cx, shown), text);
    assert!(unsaved(&view, cx));
    assert!(!on_disk(&setup, "a.rs").contains('c'));
    wait(&view, cx, |view, cx| marked(view, cx) == [(2..2, 2..3)]).await;

    save(cx);
    saved(&view, cx).await;
    assert!(!unsaved(&view, cx));
    assert_eq!(events.take(), ["saved"]);
    assert_eq!(on_disk(&setup, "a.rs"), text.replace('\n', "\r\n"));

    // Back to what's saved isn't a change. Saving that does nothing.
    cx.simulate_keystrokes("x");
    assert!(unsaved(&view, cx));
    cx.simulate_keystrokes(&format!("{SECONDARY}-z"));
    assert!(!unsaved(&view, cx));
    save(cx);
    assert_eq!(events.take(), ["saved"]);
    // It can still be undone after that.
    cx.simulate_keystrokes(&format!("{SECONDARY}-z"));
    assert!(unsaved(&view, cx));
    let redo = if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-shift-z"
    };
    cx.simulate_keystrokes(redo);
    assert!(!unsaved(&view, cx));

    // Saved again while it's being saved.
    cx.simulate_keystrokes("1");
    save(cx);
    cx.simulate_keystrokes("2");
    save(cx);
    saved(&view, cx).await;
    assert_eq!(
        on_disk(&setup, "a.rs"),
        view.read_with(cx, shown).replace('\n', "\r\n")
    );
    assert!(on_disk(&setup, "a.rs").contains("12"));
}

#[gpui::test]
async fn changes_on_disk_come_in_around_the_edits(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=9));
    let (view, cx) = open(&setup, "a.rs", Some(5), cx);
    shows(&numbered(1..=9), &view, cx).await;
    cx.simulate_input("mine ");
    let theirs = format!(
        "// new\n{}",
        numbered(1..=9).replace("let row_9 = 9;\n", "")
    );
    setup.write("a.rs", &theirs);
    let both = theirs.replace("let row_5", "mine let row_5");
    shows(&both, &view, cx).await;
    assert!(unsaved(&view, cx));
    // The caret stays where it was.
    cx.simulate_input("too ");
    let both = both.replace("mine ", "mine too ");
    assert_eq!(view.read_with(cx, shown), both);

    // Before the change on the disk is known here.
    let theirs = theirs.replace("row_1 ", "row_one ");
    let both = both.replace("row_1 ", "row_one ");
    cx.run_until_parked();
    setup.write("a.rs", &theirs);
    save(cx);
    saved(&view, cx).await;
    assert_eq!(on_disk(&setup, "a.rs"), both);
    assert_eq!(view.read_with(cx, shown), both);
}

fn clashes(view: &FileView, _: &App) -> bool {
    matches!(view.trouble, Some(Trouble::Clash(_)))
}

#[gpui::test]
async fn a_clash_is_the_users_to_solve(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", "one\ntwo\nthree\nfour\n");
    let (view, cx) = open(&setup, "a.rs", None, cx);
    shows("one\ntwo\nthree\nfour\n", &view, cx).await;
    let (events, _subscription) = events(&view, cx);
    cx.simulate_input("my ");
    setup.write("a.rs", "their one\ntwo\nthree\ntheir four\n");
    wait(&view, cx, clashes).await;
    let mine = "my one\ntwo\nthree\nfour\n";
    assert_eq!(view.read_with(cx, shown), mine);
    save(cx);
    cx.run_until_parked();
    assert_eq!(events.take(), ["not saved"]);
    assert!(on_disk(&setup, "a.rs").starts_with("their one"));

    // Only where they clash.
    view.update_in(cx, |view, window, cx| view.keep_mine(window, cx));
    saved(&view, cx).await;
    let merged = "my one\ntwo\nthree\ntheir four\n";
    assert_eq!(on_disk(&setup, "a.rs"), merged);
    assert_eq!(view.read_with(cx, shown), merged);

    cx.simulate_input("x");
    setup.write("a.rs", "their one\n");
    wait(&view, cx, clashes).await;
    let mine = view.read_with(cx, shown);
    view.update_in(cx, |view, window, cx| view.take_theirs(window, cx));
    assert_eq!(view.read_with(cx, shown), "their one\n");
    assert!(!unsaved(&view, cx));
    cx.simulate_keystrokes(&format!("{SECONDARY}-z"));
    assert_eq!(view.read_with(cx, shown), mine);
    assert!(unsaved(&view, cx));

    // It ends by itself once the disk has what's here.
    setup.write("a.rs", "their two\n");
    wait(&view, cx, clashes).await;
    setup.write("a.rs", &mine);
    saved(&view, cx).await;
}

#[gpui::test]
async fn a_deleted_file_keeps_its_edits(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("src/a.rs", "one\n2\n");
    let (view, cx) = open(&setup, "src/a.rs", None, cx);
    shows("one\n2\n", &view, cx).await;
    cx.simulate_input("my ");
    // Windows keeps the folder while the host's `git` runs in it.
    let folder = setup.folder.path().join("src");
    for _ in 0..100 {
        if fs::remove_dir_all(&folder).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!folder.exists());
    wait(&view, cx, |view, _| {
        matches!(view.trouble, Some(Trouble::Gone))
    })
    .await;
    assert_eq!(view.read_with(cx, shown), "my one\n2\n");
    save(cx);
    saved(&view, cx).await;
    assert_eq!(on_disk(&setup, "src/a.rs"), "my one\n2\n");

    // Something else is there by the time it's saved.
    cx.simulate_input("own ");
    fs::remove_file(setup.folder.path().join("src/a.rs")).unwrap();
    wait(&view, cx, |view, _| {
        matches!(view.trouble, Some(Trouble::Gone))
    })
    .await;
    setup.write("src/a.rs", "my one\n2\n3\n");
    save(cx);
    saved(&view, cx).await;
    assert_eq!(on_disk(&setup, "src/a.rs"), "my own one\n2\n3\n");

    // Then a picture, or something like it.
    cx.simulate_input("x");
    setup.write("src/a.rs", [0, 1, 2]);
    save(cx);
    wait(&view, cx, |view, _| {
        matches!(view.trouble, Some(Trouble::Failed(_)))
    })
    .await;
    cx.run_until_parked();
    assert!(unsaved(&view, cx));
    assert_eq!(on_disk(&setup, "src/a.rs"), "\0\u{1}\u{2}");
}

#[gpui::test]
async fn unsaved_edits_wait_for_the_next_view(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.md", "one\n\ntwo\n");
    let (view, cx) = open(&setup, "a.md", Some(1), cx);
    shows("one\n\ntwo\n", &view, cx).await;
    cx.simulate_input("my ");
    assert!(unsaved(&view, cx));
    cx.update(|window, _| window.remove_window());
    drop(view);
    setup.write("a.md", "one\n\ntheir two\n");

    let (view, cx) = open(&setup, "a.md", Some(1), cx);
    assert_eq!(
        view.read_with(cx, shown),
        "my one\n\ntwo\n",
        "before it's read"
    );
    save(cx);
    saved(&view, cx).await;
    assert_eq!(on_disk(&setup, "a.md"), "my one\n\ntheir two\n");

    // A preview has the edits too.
    cx.simulate_input("own ");
    view.update_in(cx, |view, window, cx| view.toggle_preview(window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes(&format!("{SECONDARY}-a"));
    wait(&view, cx, |view, cx| {
        preview_text(view, cx).as_deref() == Some("own my one\n\ntheir two")
    })
    .await;
}

#[gpui::test]
async fn text_is_replaced(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=300));
    let (view, cx) = open(&setup, "a.rs", Some(200), cx);
    wait(&view, cx, |view, cx| rows(view, cx).contains(&199)).await;
    let keys = if cfg!(target_os = "macos") {
        "cmd-alt-f"
    } else {
        "ctrl-h"
    };
    cx.simulate_keystrokes(keys);
    cx.simulate_input("row_20");
    cx.simulate_keystrokes(keys);
    cx.simulate_input("é");
    cx.run_until_parked();
    let first = view.read_with(cx, rows).start;
    // 20 and 200 to 209.
    assert_eq!(view.read_with(cx, found).as_deref(), Some("2/11"));
    cx.simulate_keystrokes("enter");
    let text = numbered(1..=300).replacen("row_200", "é0", 1);
    assert_eq!(view.read_with(cx, shown), text);
    assert_eq!(view.read_with(cx, found).as_deref(), Some("2/10"));
    view.update_in(cx, |view, window, cx| view.replace_matches(window, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, shown), text.replace("row_20", "é"));
    let now = view.read_with(cx, rows).start;
    assert!(now.abs_diff(first) < 15, "{first}: {now}");
    cx.simulate_keystrokes("escape");
    // All at once.
    cx.simulate_keystrokes(&format!("{SECONDARY}-z"));
    assert_eq!(view.read_with(cx, shown), text);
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
    // Typing goes to the file again.
    cx.simulate_keystrokes("x");
    assert!(view.read_with(cx, |view, _| view.is_unsaved()));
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
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    assert_eq!(events.take(), ["add 2-3"]);
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));

    right_click(2, cx);
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("let row_2 = 2;\nlet row_3 = 3;\n"));

    // Outside of it, it's gone, and so is what there is to copy.
    right_click(9, cx);
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    assert_eq!(events.take(), ["add all"]);

    cx.simulate_keystrokes("shift-up");
    right_click(8, cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, shown).lines().count(), 19, "cut");
    right_click(0, cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, shown).lines().count(), 20, "pasted");
    cx.simulate_keystrokes(&format!("{SECONDARY}-l"));
    assert_eq!(events.take(), ["add all"]);
    // What the agent will read.
    saved(&view, cx).await;
    assert_eq!(on_disk(&setup, "a.rs"), view.read_with(cx, shown));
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

fn wheel(at: gpui::Point<gpui::Pixels>, lines: f32, cx: &mut VisualTestContext) {
    cx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Lines(point(0., lines)),
        ..Default::default()
    });
    cx.run_until_parked();
}

#[gpui::test]
async fn the_scrollbars_reach_the_ends(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let long = format!("// {}\n", "long ".repeat(100));
    setup.write("a.rs", format!("{long}{}", numbered(1..=200)));
    let (view, cx) = open(&setup, "a.rs", None, cx);
    wait(&view, cx, |view, _| matches!(view.content, Content::Text)).await;
    cx.run_until_parked();
    let offset = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| view.editor.read(cx).scroll_offset())
    };
    let editor = view.read_with(cx, |view, cx| view.editor.read(cx).input_bounds());
    let drag = |from, to, cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(from, None, Modifiers::default());
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    };
    let release = |at, cx: &mut VisualTestContext| {
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    };

    let (top, bottom) = (
        point(editor.right() - px(5.), editor.top() + px(10.)),
        point(editor.right() - px(5.), editor.bottom()),
    );
    drag(top, bottom, cx);
    release(bottom, cx);
    let down = offset(cx).y;
    assert!(down < px(-3000.), "{down:?}");
    let selected = view.read_with(cx, |view, cx| view.editor.read(cx).selected_range());
    assert!(selected.is_empty(), "dragging it doesn't select");
    drag(
        bottom - point(px(0.), px(20.)),
        top - point(px(0.), px(50.)),
        cx,
    );
    release(top, cx);
    assert_eq!(offset(cx).y, px(0.));

    let (left, right) = (
        point(editor.left() + px(100.), editor.bottom() - px(5.)),
        point(editor.right() + px(200.), editor.bottom() - px(5.)),
    );
    drag(left, right, cx);
    release(right, cx);
    let across = offset(cx).x;
    assert!(across < px(-1000.), "{across:?}");

    // As far as the engine lets it.
    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            editor.set_scroll_offset(point(px(-100_000.), px(-100_000.)), cx)
        })
    });
    cx.run_until_parked();
    let end = offset(cx);
    assert!((end.x - across).abs() < px(1.), "{end:?} {across:?}");
    assert!((end.y - down).abs() < px(1.), "{end:?} {down:?}");
}

#[gpui::test]
async fn the_wheel_scrolls_smoothly(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=200));
    let (view, cx) = open(&setup, "a.rs", None, cx);
    wait(&view, cx, |view, _| matches!(view.content, Content::Text)).await;
    cx.run_until_parked();
    let y = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| view.editor.read(cx).scroll_offset().y)
    };
    let editor = view.read_with(cx, |view, cx| view.editor.read(cx).input_bounds());
    // The first is over the line numbers.
    for x in [px(8.), px(300.)] {
        let before = y(cx);
        wheel(point(editor.left() + x, editor.center().y), -3., cx);
        let after = y(cx);
        assert!(after > before - px(60.), "not all at once");
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(2));
            cx.update(|window, cx| window.simulate_next_frame(cx));
        }
        assert_eq!(y(cx), before - px(60.));
    }
}

#[gpui::test]
async fn the_scrollbar_has_a_mark_where_a_change_is(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=99));
    commit(&setup);
    let edited = numbered(1..=99)
        .replace("let row_26 = 26;\n", "let new = 1;\n")
        .replace("let row_51 = 51;\n", "");
    setup.write("a.rs", edited);
    let (view, cx) = open(&setup, "a.rs", None, cx);
    wait(&view, cx, |view, cx| marked(view, cx).len() == 2).await;
    let marks = view.read_with(cx, |view, cx| {
        view.marks.read(cx).scroll_marks(px(2000.), cx)
    });
    let ranges: Vec<_> = marks.iter().map(|mark| mark.range.clone()).collect();
    assert_eq!(ranges, [0.25..0.26, 0.5..0.5]);
}
