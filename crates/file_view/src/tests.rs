use std::{cell::RefCell, fs, path::Path, rc::Rc, sync::Arc, time::Duration};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, Transport, TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{
    App, Entity, Focusable, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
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
    let secondary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    cx.simulate_keystrokes(&format!("{secondary}-f"));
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
    cx.simulate_keystrokes(&format!("{secondary}-shift-g {secondary}-shift-g"));
    assert_eq!(found(cx).as_deref(), Some("111/111"));
    sees(498, cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(found(cx), None);
    // Typing goes to the file again, which ignores it.
    cx.simulate_keystrokes("x");
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));

    cx.simulate_keystrokes(&format!("{secondary}-f escape"));
    assert_eq!(found(cx), None);
}

#[gpui::test]
async fn adds_the_selected_lines_to_the_chat(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    setup.write("a.rs", numbered(1..=20));
    let (view, cx) = open(&setup, "a.rs", Some(3), cx);
    wait(&view, cx, |view, cx| shown(view, cx).starts_with("let")).await;
    let added = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let added = added.clone();
        cx.subscribe(&view, move |_, event, _| match event {
            FileViewEvent::AddToChat(lines) => {
                (added.borrow_mut()).push(lines.map(|lines| lines.to_string()))
            }
        })
    });
    let add = if cfg!(target_os = "macos") {
        "cmd-l"
    } else {
        "ctrl-l"
    };
    let adds = |keys: &str, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(keys);
        cx.simulate_keystrokes(add);
        added.take()
    };
    assert_eq!(adds("home", cx), [None], "nothing's selected");
    assert_eq!(adds("shift-right", cx), [Some("3".into())]);
    // Up to the start of line 5, then into it.
    assert_eq!(adds("home shift-down shift-down", cx), [Some("3-4".into())]);
    assert_eq!(adds("shift-right", cx), [Some("3-5".into())]);
    assert_eq!(adds("left up right shift-up", cx), [Some("1-2".into())]);
}

#[gpui::test]
async fn the_menu_is_about_the_selection_its_opened_on(cx: &mut TestAppContext) {
    let setup = setup(cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    setup.write("a.rs", numbered(1..=20));
    let (view, cx) = open(&setup, "a.rs", None, cx);
    wait(&view, cx, |view, cx| shown(view, cx).starts_with("let")).await;
    let added = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let added = added.clone();
        cx.subscribe(&view, move |_, event, _| match event {
            FileViewEvent::AddToChat(lines) => {
                (added.borrow_mut()).push(lines.map(|lines| lines.to_string()))
            }
        })
    });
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
    assert_eq!(added.take(), [Some("2-3".into())]);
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
    assert_eq!(added.take(), [None]);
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
