use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, Transport, TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{ClipboardItem, Image, ImageFormat, TestAppContext, VisualTestContext, px, size};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{
    Access, AttachmentKind, ClientMessage, Command, ContentBlock, DEFAULT_THREAD_TITLE, Effort,
    ForkedFrom, HarnessId, HostMessage, ItemKind, ItemStatus, Project, RunConfig, Skill,
    SkillScope, Timestamp, ToolCall, ToolKind, UsageLimit,
};
use settings::{DeviceSettings, FollowUp, IdleCompact, Settings, SyncedSettings};
use tempfile::TempDir;
use theme::Theme;
use thread_view::{
    AllowApproval, AllowApprovalForSession, CycleAccess, DenyApproval, ThreadView, ThreadViewEvent,
    Titling,
};

struct InProcessTransport {
    host: Arc<Host>,
    // Set, connections go through `lossy`.
    cut: Option<Cut>,
}

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let connection = match &self.cut {
            Some(cut) => lossy(&self.host, cut.clone()),
            None => {
                let host::Connection { tx, rx } = self.host.connect();
                Connection { tx, rx }
            }
        };
        futures::future::ready(Ok(connection)).boxed()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Loss {
    // The next `SendMessage` never reaches the host.
    Request,
    // It does, but its reply never comes back.
    Reply,
}

type Cut = Arc<Mutex<Option<Loss>>>;

// The host's connection, passed through two threads that drop it at the next `SendMessage`
// while a `Loss` is set.
fn lossy(host: &Host, cut: Cut) -> Connection {
    let host::Connection {
        tx: host_tx,
        rx: mut host_rx,
    } = host.connect();
    let (tx, mut from_client) = tokio::sync::mpsc::channel::<ClientMessage>(256);
    let (to_client, rx) = tokio::sync::mpsc::channel::<HostMessage>(256);
    let closed = Arc::new(AtomicBool::new(false));
    let closing = closed.clone();
    std::thread::spawn(move || {
        while let Some(message) = from_client.blocking_recv() {
            let loss = match &message {
                ClientMessage::Request {
                    command: Command::SendMessage { .. },
                    ..
                } => cut.lock().unwrap().take(),
                _ => None,
            };
            if loss.is_some() {
                closing.store(true, Ordering::SeqCst);
            }
            if loss != Some(Loss::Request) && host_tx.blocking_send(message).is_err() {
                break;
            }
            if loss.is_some() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        while let Some(message) = host_rx.blocking_recv() {
            if closed.load(Ordering::SeqCst) || to_client.blocking_send(message).is_err() {
                break;
            }
        }
    });
    Connection { tx, rx }
}

struct Setup {
    _dir: TempDir,
    host: Arc<Host>,
    project: Project,
}

async fn setup(harness: FakeHarness, cx: &mut TestAppContext) -> Setup {
    setup_with(harness, None, cx).await
}

async fn setup_with(harness: FakeHarness, cut: Option<Cut>, cx: &mut TestAppContext) -> Setup {
    setup_in(tempfile::tempdir().unwrap(), [harness], cut, cx).await
}

async fn setup_in(
    dir: TempDir,
    harnesses: impl IntoIterator<Item = FakeHarness>,
    cut: Option<Cut>,
    cx: &mut TestAppContext,
) -> Setup {
    // The host answers from its own threads.
    cx.executor().allow_parking();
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
    let config = (harnesses.into_iter()).fold(config, HostConfig::harness);
    let host = Arc::new(Host::start(config).unwrap());
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(Theme::dark());
        ui::init(cx);
        let transport = InProcessTransport {
            host: host.clone(),
            cut,
        };
        client::init(host_info, transport, info, cx);
    });
    let status = cx.update(|cx| Client::local(cx).status());
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let project = cx
        .update(|cx| Client::local(cx).create_project(root.as_path().into(), None, cx))
        .await
        .unwrap();
    Setup {
        _dir: dir,
        host,
        project,
    }
}

// The mention menu's files come from the host, which answers from its own threads.
fn settle(cx: &mut VisualTestContext) {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
}

#[cfg(debug_assertions)]
fn wait_for_bounds(
    selector: &'static str,
    cx: &mut VisualTestContext,
) -> gpui::Bounds<gpui::Pixels> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if let Some(bounds) = cx.debug_bounds(selector) {
            return bounds;
        }
        assert!(std::time::Instant::now() < deadline, "no {selector}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// For what waits on git: `condition` gives up too soon for that on a busy machine.
fn wait_for_store<T: 'static>(
    store: &gpui::Entity<T>,
    cx: &mut VisualTestContext,
    ready: impl Fn(&T) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if store.read_with(cx, |store, _| ready(store)) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn assistant(text: &str) -> ItemKind {
    ItemKind::AssistantMessage { text: text.into() }
}

#[gpui::test]
async fn sending_a_message_streams_the_reply_and_titles_the_thread(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("On it"), cx).await;
    let thread = cx
        .update(|cx| {
            Client::local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                None,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
        .await;

    let (view, cx) =
        cx.add_window_view(|window, cx| ThreadView::new(Client::local(cx), thread.id, window, cx));
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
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
        assert_eq!(store.items()[1].kind, assistant("On it"));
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

    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn clicking_a_file_inserts_that_row_and_refocuses_the_draft(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    std::fs::create_dir(setup._dir.path().join("project/src")).unwrap();
    for name in ["a.rs", "src/b file.rs"] {
        std::fs::write(setup._dir.path().join("project").join(name), "").unwrap();
    }
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Review ");
    cx.simulate_input("@");
    let row = wait_for_bounds("composer-menu-entry-1", cx);
    cx.simulate_click(row.center(), Default::default());
    let pill = cx.debug_bounds("input-pill-7").unwrap();
    assert!(pill.size.width > pill.size.height);
    cx.simulate_input("today");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, cx| {
        view.store()
            .is_some_and(|store| !store.read(cx).items().is_empty())
    })
    .await;
    view.read_with(cx, |view, cx| {
        let items = view.store().unwrap().read(cx).items();
        let ItemKind::UserMessage { content } = &items[0].kind else {
            panic!("expected a user message");
        };
        assert_eq!(
            content,
            &[
                ContentBlock::Text {
                    text: "Review ".into()
                },
                ContentBlock::FileRef {
                    path: "src/b file.rs".into(),
                    lines: None,
                },
                ContentBlock::Text {
                    text: " today".into()
                }
            ]
        );
    });
    // The reply still moves the message while it comes in.
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    cx.run_until_parked();
    let sent = cx.debug_bounds("input-pill-7").unwrap();
    assert_eq!(sent.size.width, pill.size.width);
    let left = gpui::point(sent.left() + gpui::px(1.), sent.center().y);
    let right = gpui::point(sent.right() - gpui::px(1.), sent.center().y);
    cx.simulate_mouse_down(left, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_move(right, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(right, gpui::MouseButton::Left, Default::default());
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().unwrap(),
        "@src/b file.rs"
    );
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn file_pills_move_wrap_and_undo_as_one_unit(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
    });
    let name = "long filename with spaces and unicode é.rs";
    std::fs::write(setup._dir.path().join("project").join(name), "").unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("@");
    cx.simulate_keystrokes("enter");
    let first = wait_for_bounds("input-pill-0", cx);
    assert!(first.size.width <= gpui::px(220.));
    cx.simulate_keystrokes("left left");
    cx.simulate_input("See ");
    assert!(cx.debug_bounds("input-pill-4").is_some());
    cx.simulate_keystrokes("delete");
    assert!(cx.debug_bounds("input-pill-4").is_none());
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    });
    assert!(cx.debug_bounds("input-pill-4").is_some());
    cx.simulate_keystrokes("right right");
    for pill in [
        "input-pill-49",
        "input-pill-94",
        "input-pill-139",
        "input-pill-184",
        "input-pill-229",
    ] {
        cx.simulate_input("@");
        cx.simulate_keystrokes("enter");
        wait_for_bounds(pill, cx);
    }
    let last = cx.debug_bounds("input-pill-229").unwrap();
    assert!(last.top() > cx.debug_bounds("input-pill-4").unwrap().top());
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn arrows_and_enter_insert_a_mention_at_the_caret(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
    });
    let src = setup._dir.path().join("project/src");
    std::fs::create_dir(&src).unwrap();
    for name in ["a.rs", "b.rs", "c.rs"] {
        std::fs::write(src.join(name), "").unwrap();
    }
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Review now");
    cx.simulate_keystrokes("left left left");
    cx.simulate_input("@");
    cx.simulate_keystrokes("up down down enter");
    wait_for_bounds("input-pill-7", cx);
    assert!(view.read_with(cx, |view, _| view.thread_id().is_none()));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    });
    assert!(cx.debug_bounds("input-pill-7").is_none());
    // Back to what was typed for it.
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("@");
    cx.simulate_input("c.rs");
    cx.simulate_keystrokes("enter");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    wait_for_bounds("input-pill-7", cx);
    cx.simulate_input("@");
    cx.simulate_keystrokes("up down down enter");
    wait_for_bounds("input-pill-17", cx);
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, cx| {
        view.store()
            .is_some_and(|store| !store.read(cx).items().is_empty())
    })
    .await;
    view.read_with(cx, |view, cx| {
        let items = view.store().unwrap().read(cx).items();
        let ItemKind::UserMessage { content } = &items[0].kind else {
            panic!("expected a user message");
        };
        assert_eq!(
            content,
            &[
                ContentBlock::Text {
                    text: "Review ".into()
                },
                ContentBlock::FileRef {
                    path: "src/c.rs".into(),
                    lines: None,
                },
                ContentBlock::Text { text: " ".into() },
                ContentBlock::FileRef {
                    path: "src/b.rs".into(),
                    lines: None,
                },
                ContentBlock::Text {
                    text: " now".into()
                }
            ]
        );
    });
}

#[gpui::test]
async fn a_dismissed_mention_stays_as_text(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Email dev");
    cx.simulate_input("@");
    cx.simulate_input("example.com ");
    cx.simulate_input("@");
    cx.simulate_input("search only");
    cx.simulate_keystrokes("escape");
    cx.simulate_input(" today");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, cx| {
        view.store()
            .is_some_and(|store| !store.read(cx).items().is_empty())
    })
    .await;
    view.read_with(cx, |view, cx| {
        let items = view.store().unwrap().read(cx).items();
        let ItemKind::UserMessage { content } = &items[0].kind else {
            panic!("expected a user message");
        };
        assert_eq!(
            content,
            &[ContentBlock::Text {
                text: "Email dev@example.com @search only today".into()
            }]
        );
    });
}

#[gpui::test]
async fn a_slash_types_as_is_for_a_harness_without_commands(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("/");
    cx.simulate_input("tmp and a");
    cx.simulate_input("/");
    cx.simulate_input("b");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, cx| {
        view.store()
            .is_some_and(|store| !store.read(cx).items().is_empty())
    })
    .await;
    view.read_with(cx, |view, cx| {
        let items = view.store().unwrap().read(cx).items();
        let ItemKind::UserMessage { content } = &items[0].kind else {
            panic!("expected a user message");
        };
        assert_eq!(
            content,
            &[ContentBlock::Text {
                text: "/tmp and a/b".into()
            }]
        );
    });
}

fn deploy_skill() -> FakeHarness {
    FakeHarness::with_reply("Sure").with_skills(vec![Skill {
        name: "deploy".into(),
        description: Some("Ships it".into()),
        scope: SkillScope::Project,
    }])
}

async fn first_message(
    view: &gpui::Entity<ThreadView>,
    cx: &mut gpui::VisualTestContext,
) -> Vec<ContentBlock> {
    cx.condition(view, |view, cx| {
        view.store()
            .is_some_and(|store| !store.read(cx).items().is_empty())
    })
    .await;
    view.read_with(cx, |view, cx| {
        let items = view.store().unwrap().read(cx).items();
        let ItemKind::UserMessage { content } = &items[0].kind else {
            panic!("expected a user message");
        };
        content.clone()
    })
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_picked_skill_goes_with_the_message(cx: &mut TestAppContext) {
    let setup = setup(deploy_skill(), cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("$");
    // The host answers from its own thread.
    let row = (0..500)
        .find_map(|_| {
            cx.run_until_parked();
            let row = cx.debug_bounds("composer-menu-entry-0");
            if row.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            row
        })
        .expect("the skills load");
    cx.simulate_click(row.center(), Default::default());
    cx.simulate_input("to staging");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        first_message(&view, cx).await,
        [
            ContentBlock::Skill {
                name: "deploy".into()
            },
            ContentBlock::Text {
                text: " to staging".into()
            }
        ]
    );
}

#[gpui::test]
async fn a_dismissed_skill_menu_leaves_a_dollar_sign(cx: &mut TestAppContext) {
    let setup = setup(deploy_skill(), cx).await;
    cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("costs ");
    cx.simulate_input("$");
    cx.run_until_parked();
    cx.simulate_input("5");
    cx.simulate_keystrokes("escape");
    cx.simulate_input(" total");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        first_message(&view, cx).await,
        [ContentBlock::Text {
            text: "costs $5 total".into()
        }]
    );
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn an_approval_comes_before_the_menu(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().holding();
    let sessions = harness.sessions();
    let (setup, _view, store, _, cx) = running_thread(harness, 2, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_input("See ");
    cx.simulate_input("@");
    assert!(cx.debug_bounds("composer-menu").is_some());

    let call = std::thread::spawn(move || {
        let ask = serde_json::json!({ "label": "Stripe API key", "reason": "For the tests." });
        sessions.call_tool("request_secret", ask)
    });
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-menu").is_none());

    cx.dispatch_action(DenyApproval);
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-menu").is_some());
    call.join().unwrap();
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_drafts_first_message_creates_the_thread(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| Client::local(cx).host_store());

    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            project_id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    let created = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let created = created.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            created.borrow_mut().push(event.clone())
        })
    });
    let thread_view::ThreadTarget::Draft(_, draft) = view.read_with(cx, |view, _| view.target())
    else {
        panic!("not a draft");
    };
    cx.update(|_, cx| {
        assert!(host_store.read(cx).threads(project_id).active.is_empty());
    });

    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Add a dark theme");
    cx.simulate_keystrokes("enter");
    cx.condition(&host_store, |store, _| {
        store.threads(project_id).active.len() == 1
    })
    .await;
    let thread = host_store.read_with(cx, |store, _| store.threads(project_id).active[0].clone());
    let thread_host = cx.update(|_, cx| Client::local(cx).host_id());
    assert_eq!(thread.title, DEFAULT_THREAD_TITLE);
    assert_eq!(thread.harness, FakeHarness::id());
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    assert_eq!(
        view.read_with(cx, |view, _| view.thread_id()),
        Some(thread.id)
    );
    assert_eq!(
        *created.borrow(),
        [ThreadViewEvent::Created {
            draft,
            project: client::ProjectRef {
                host: thread_host,
                project: project_id,
            },
            thread: client::ThreadRef {
                host: thread_host,
                thread: thread.id,
            },
        }]
    );

    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    store.read_with(cx, |store, _| {
        assert_eq!(store.items()[1].kind, assistant("Sure"));
    });
    // No text generation model here, so it's titled from the message.
    cx.condition(&host_store, |store, _| {
        store.thread(thread.id).unwrap().title == "Add a dark theme"
    })
    .await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn writing_starts_the_agent_the_message_then_goes_to(cx: &mut TestAppContext) {
    let harness = FakeHarness::with_reply("Sure");
    let sessions = harness.sessions();
    let setup = setup(harness, cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project_id, FakeHarness::id(), false, window, cx)
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    settle(cx);
    assert_eq!(sessions.started(), 0, "opening a draft starts nothing");

    cx.simulate_input("Add a dark theme");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while sessions.started() == 0 && std::time::Instant::now() < deadline {
        settle(cx);
    }
    assert_eq!(sessions.started(), 1);
    host_store.read_with(cx, |store, _| {
        assert!(store.threads(project_id).active.is_empty());
    });

    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    assert_eq!(sessions.started(), 1, "the message went to the same agent");
    setup.host.shutdown().await;
}

#[gpui::test]
async fn the_text_generation_model_titles_a_new_thread(cx: &mut TestAppContext) {
    let harness = FakeHarness::with_reply("Sure").generating("\"Dark theme support.\"");
    let setup = setup(harness, cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| {
        cx.update_settings(|settings| settings.default_harness = FakeHarness::id().to_string());
        Client::local(cx).host_store()
    });
    cx.condition(&host_store, |store, _| {
        store.harness(&FakeHarness::id()).is_some()
    })
    .await;

    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            project_id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    let titling = std::rc::Rc::new(std::cell::Cell::new(0));
    let changes = titling.clone();
    let _observed =
        cx.update(|_, cx| cx.observe_global::<Titling>(move |_| changes.set(changes.get() + 1)));
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Add a dark theme");
    cx.simulate_keystrokes("enter");
    cx.condition(&host_store, |store, _| {
        store.threads(project_id).active.len() == 1
    })
    .await;
    let thread = host_store.read_with(cx, |store, _| store.threads(project_id).active[0].clone());
    assert_eq!(thread.title, DEFAULT_THREAD_TITLE);
    cx.condition(&host_store, |store, _| {
        store.thread(thread.id).unwrap().title == "Dark theme support"
    })
    .await;
    // Waiting for the title was said once, and taken back.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while titling.get() < 2 {
        assert!(std::time::Instant::now() < deadline, "still titling");
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
    cx.update(|_, cx| {
        let thread = Client::local(cx).thread_ref(thread.id);
        assert!(!Titling::contains(thread, cx));
    });
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_draft_offers_updates_without_moving_the_composer(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::new(), cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project_id, FakeHarness::id(), false, window, cx)
    });
    let toggle = wait_for_bounds("updates", cx);
    let composer = wait_for_bounds("start-composer", cx);
    assert!(toggle.top() > composer.bottom());
    assert!(cx.debug_bounds("update-fake").is_none(), "closed at first");

    cx.simulate_click(toggle.center(), Default::default());
    let button = wait_for_bounds("update-fake", cx);
    assert_eq!(wait_for_bounds("updates", cx), toggle);
    assert_eq!(wait_for_bounds("start-composer", cx), composer);

    cx.simulate_click(button.center(), Default::default());
    cx.condition(&host_store, |store, _| {
        let version = &store.harness(&FakeHarness::id()).unwrap().version;
        version.as_deref() == Some(FakeHarness::LATEST_VERSION)
    })
    .await;
    wait_until_gone("updates", cx);
    assert_eq!(wait_for_bounds("start-composer", cx), composer);
    drop(view);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_narrow_start_screen_wraps(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::new(), cx).await;
    let project_id = setup.project.id;
    let (_view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project_id, FakeHarness::id(), false, window, cx)
    });
    cx.simulate_resize(size(px(900.), px(700.)));
    let heading = wait_for_bounds("start-heading", cx);
    let footer = wait_for_bounds("composer-footer", cx);

    cx.simulate_resize(size(px(240.), px(700.)));
    let narrow = wait_for_bounds("start-heading", cx);
    assert!(narrow.left() >= px(0.) && narrow.right() <= px(240.));
    assert!(narrow.size.height > heading.size.height);
    let narrow = wait_for_bounds("composer-footer", cx);
    assert!(narrow.size.height > footer.size.height);
    let picker = wait_for_bounds("project-picker-trigger", cx);
    assert!(picker.right() <= narrow.right());
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_draft_on_a_missing_harness_uses_an_installed_one(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| {
        store.harness(&FakeHarness::id()).is_some()
    })
    .await;

    let missing = HarnessId::new("gone");
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(Client::local(cx), project_id, missing, false, window, cx)
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Hello");
    cx.simulate_keystrokes("enter");
    cx.condition(&host_store, |store, _| {
        store.threads(project_id).active.len() == 1
    })
    .await;
    let thread = host_store.read_with(cx, |store, _| store.threads(project_id).active[0].clone());
    assert_eq!(thread.harness, FakeHarness::id());
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_picked_model_and_access_carry_into_the_next_draft(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| {
        store.harness(&FakeHarness::id()).is_some()
    })
    .await;

    // On a harness that isn't installed, so the fake stands in for it.
    let missing = HarnessId::new("gone");
    let (first, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(Client::local(cx), project_id, missing, false, window, cx)
    });
    let picked = RunConfig {
        model: Some("big".into()),
        effort: Some(Effort::XHigh),
        fast_mode: true,
        access: None,
    };
    first.update(cx, |view, cx| {
        view.pick_model(FakeHarness::id(), picked.clone(), cx);
        assert!(view.cycle_access(cx));
    });

    // Through JSON, as a restart would read it.
    let saved = cx.update(|_, cx| serde_json::to_string(cx.settings()).unwrap());
    let restored: SyncedSettings = serde_json::from_str(&saved).unwrap();
    let harness = HarnessId::new(restored.default_harness.clone());
    assert_eq!(harness, FakeHarness::id());
    cx.update(|_, cx| cx.set_global(restored));

    let (second, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(Client::local(cx), project_id, harness, false, window, cx)
    });
    second.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Hello");
    cx.simulate_keystrokes("enter");
    cx.condition(&host_store, |store, _| {
        store.threads(project_id).active.len() == 1
    })
    .await;
    let thread = host_store.read_with(cx, |store, _| store.threads(project_id).active[0].clone());
    assert_eq!(
        thread.config,
        RunConfig {
            access: Some(Access::FullAccess),
            ..picked
        }
    );
    setup.host.shutdown().await;
}

#[gpui::test]
async fn approvals_are_answered_from_the_view(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::new().asking(), cx).await;
    let thread = cx
        .update(|cx| {
            Client::local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                None,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
        .await;
    let (view, cx) =
        cx.add_window_view(|window, cx| ThreadView::new(Client::local(cx), thread.id, window, cx));
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| !store.is_loading()).await;
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));

    let mut decisions = Vec::new();
    for (deny, items) in [(true, 3), (false, 6)] {
        cx.simulate_input("Make the file");
        cx.simulate_keystrokes("enter");
        cx.condition(&store, |store, _| !store.pending_approvals().is_empty())
            .await;
        if deny {
            cx.dispatch_action(DenyApproval);
        } else {
            cx.dispatch_action(AllowApprovalForSession);
        }
        cx.condition(&store, move |store, _| {
            store.pending_approvals().is_empty()
                && store.active_turn().is_none()
                && store.items().len() == items
        })
        .await;
        let statuses: Vec<ItemStatus> = store.read_with(cx, |store, _| {
            (store.items().iter())
                .filter(|item| matches!(item.kind, ItemKind::ToolCall(_)))
                .map(|item| item.status)
                .collect()
        });
        decisions.push(*statuses.last().unwrap());
    }
    assert_eq!(decisions, [ItemStatus::Failed, ItemStatus::Completed]);

    // Allowed for the session: no more asking.
    cx.simulate_input("Again");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 8 && store.active_turn().is_none()
    })
    .await;
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_secret_is_typed_into_its_card(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().holding();
    let sessions = harness.sessions();
    let (setup, _view, store, _, cx) = running_thread(harness, 2, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let request = || {
        let sessions = sessions.clone();
        std::thread::spawn(move || {
            let ask = serde_json::json!({ "label": "Stripe API key", "reason": "For the tests." });
            sessions.call_tool("request_secret", ask)
        })
    };

    let call = request();
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    settle(cx);
    let field = cx.debug_bounds("secret-field").unwrap();
    cx.simulate_click(field.center(), Default::default());
    cx.simulate_keystrokes("enter");
    cx.dispatch_action(AllowApproval);
    settle(cx);
    let pending = store.read_with(cx, |store, _| store.pending_approvals().len());
    assert_eq!(pending, 1, "nothing to save yet");
    cx.write_to_clipboard(ClipboardItem::new_string("sk_test_1\n".into()));
    cx.simulate_keystrokes("secondary-v enter");
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    let result = call.join().unwrap();
    let path = result["structuredContent"]["path"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "sk_test_1");

    // The field was focused; with it gone the thread's own shortcuts still work.
    let call = request();
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    settle(cx);
    cx.dispatch_action(DenyApproval);
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    let result = call.join().unwrap();
    assert_eq!(result["content"][0]["text"], "The user declined.");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn cards_change_over_buttons_that_hold_still(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().holding();
    let sessions = harness.sessions();
    let (setup, _view, store, _, cx) = running_thread(harness, 2, cx).await;
    let ask = |reason: String| {
        let sessions = sessions.clone();
        let ask = serde_json::json!({ "title": "Go on?", "reason": reason, "action": "Go on" });
        std::thread::spawn(move || sessions.call_tool("request_approval", ask))
    };
    let first = ask("Short.".into());
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    let second = ask("Much longer. ".repeat(22));
    cx.condition(&store, |store, _| store.pending_approvals().len() == 2)
        .await;
    let settled = *tops_until_still("approval-allow", cx).last().unwrap();
    let height = cx.debug_bounds("composer-shelf").unwrap().size.height;

    let allow = cx.debug_bounds("approval-allow").unwrap();
    cx.simulate_click(allow.center(), Default::default());
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    assert_eq!(tops_until_still("approval-allow", cx), [settled]);
    let grown = cx.debug_bounds("composer-shelf").unwrap().size.height;
    assert!(grown > height + px(20.), "{height} {grown}");

    cx.simulate_click(allow.center(), Default::default());
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    let leaving = tops_until_still("composer-shelf", cx);
    assert!(leaving.len() > 4, "{leaving:?}");
    assert!(leaving.is_sorted_by(|a, b| a < b), "{leaving:?}");
    assert!(cx.debug_bounds("approval-allow").is_none());
    first.join().unwrap();
    second.join().unwrap();
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn an_approval_that_cant_last_says_why_and_is_allowed_once(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().insisting("Can't tell what it would remove");
    let setup = setup(harness, cx).await;
    let config = RunConfig {
        access: Some(Access::FullAccess),
        ..RunConfig::default()
    };
    let thread = cx
        .update(|cx| {
            Client::local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                None,
                config,
                cx,
            )
        })
        .await
        .unwrap();
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
        .await;
    let (view, cx) =
        cx.add_window_view(|window, cx| ThreadView::new(Client::local(cx), thread.id, window, cx));
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| !store.is_loading()).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Clear the sheets");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    settle(cx);
    assert!(cx.debug_bounds("approval-reason").is_some());
    assert!(cx.debug_bounds("approval-allow-session").is_none());
    cx.dispatch_action(AllowApprovalForSession);
    settle(cx);
    let pending = store.read_with(cx, |store, _| store.pending_approvals().len());
    assert_eq!(pending, 1, "only once at a time");

    let allow = cx.debug_bounds("approval-allow").unwrap();
    cx.simulate_click(allow.center(), Default::default());
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn an_agents_own_request_is_allowed_once(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().holding();
    let sessions = harness.sessions();
    let (setup, _view, store, _, cx) = running_thread(harness, 2, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let call = std::thread::spawn(move || {
        let ask = serde_json::json!({
            "title": "Drop the sessions table?",
            "reason": "Nothing reads it.",
            "details": [
                { "label": "Rows", "value": "12,408" },
                { "label": "Command", "value": "bun migrate.ts ".repeat(18), "code": true },
            ],
            "warning": "It can't be recovered.",
            "action": "Drop table",
        });
        sessions.call_tool("request_approval", ask)
    });
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    settle(cx);
    let details = cx.debug_bounds("approval-details").unwrap();
    let warning = cx.debug_bounds("approval-warning").unwrap();
    assert!(details.size.height > px(60.), "a long value wraps");
    assert!(warning.top() >= details.bottom());
    assert!(cx.debug_bounds("approval-allow-session").is_none());
    cx.dispatch_action(AllowApprovalForSession);
    settle(cx);
    let pending = store.read_with(cx, |store, _| store.pending_approvals().len());
    assert_eq!(pending, 1, "only once at a time");

    let allow = cx.debug_bounds("approval-allow").unwrap();
    cx.simulate_click(allow.center(), Default::default());
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    let result = call.join().unwrap();
    assert_eq!(result["structuredContent"]["approved"], true, "{result}");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
fn saved_file(setup: &Setup, name: &str) -> std::path::PathBuf {
    (setup._dir.path().join("project-secrets"))
        .join(setup.project.id.to_string())
        .join(format!("secret-{name}"))
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_requested_secret_is_saved_to_the_project(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().holding();
    let sessions = harness.sessions();
    let (setup, _view, store, _, cx) = running_thread(harness, 2, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let call = std::thread::spawn(move || {
        let ask = serde_json::json!({ "label": "Stripe API key", "reason": "For the tests." });
        sessions.call_tool("request_secret", ask)
    });
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    settle(cx);
    let field = cx.debug_bounds("secret-field").unwrap();
    cx.simulate_click(field.center(), Default::default());
    cx.simulate_input("sk_test_1");
    assert!(cx.debug_bounds("secret-name").is_none());
    let keep = cx.debug_bounds("secret-keep").unwrap();
    cx.simulate_click(keep.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("secret-name").is_some());
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    let result = call.join().unwrap();
    let path = result["structuredContent"]["path"].as_str().unwrap();
    assert_eq!(
        std::path::Path::new(path),
        saved_file(&setup, "STRIPE_API_KEY")
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "sk_test_1");
    let host_store = cx.update(|_, cx| Client::local(cx).host_store());
    let names = host_store.read_with(cx, |store, _| {
        store.project(setup.project.id).unwrap().secrets.clone()
    });
    assert_eq!(names, ["STRIPE_API_KEY"]);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_pasted_key_becomes_a_mention(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        keymap::init(cx);
        thread_view::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    let written =
        |cx: &mut VisualTestContext| view.read_with(cx, |view, cx| view.composer_text(cx));
    let key = ["sk_", "live_", "51Hx9fKq2mNp8RtVw3Yz"].concat();
    let text = format!("Charge with {key} please");
    let paste = |cx: &mut VisualTestContext, text: &str| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        cx.simulate_keystrokes("secondary-v");
        cx.run_until_parked();
    };

    paste(cx, "nothing to hide ");
    assert_eq!(written(cx), "nothing to hide ");
    cx.simulate_keystrokes("secondary-a backspace");
    paste(cx, &text);
    assert!(cx.debug_bounds("secret-paste").is_some());
    assert_eq!(written(cx), "");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(written(cx), "");

    paste(cx, &text);
    // The test window has no next frame, which is when the name takes the focus.
    let dialog = cx.debug_bounds("secret-paste").unwrap();
    let name = dialog.origin + gpui::point(px(20.), px(10.));
    cx.simulate_click(name, Default::default());
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("Billing key");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, cx| !view.composer_text(cx).is_empty())
        .await;
    cx.run_until_parked();
    assert_eq!(written(cx), "Charge with @BILLING_KEY please");
    let file = saved_file(&setup, "BILLING_KEY");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), key);

    let host_store = cx.update(|_, cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| {
        !(store.project(setup.project.id).unwrap())
            .secrets
            .is_empty()
    })
    .await;

    // The focus is back in the composer.
    cx.simulate_input(" and ");
    cx.simulate_input("@");
    cx.simulate_input("bil");
    cx.simulate_keystrokes("enter");
    cx.executor().advance_clock(Duration::from_millis(150));
    settle(cx);
    assert_eq!(
        written(cx),
        "Charge with @BILLING_KEY please and @BILLING_KEY "
    );
    cx.simulate_keystrokes("enter");
    let secret = || ContentBlock::Secret {
        name: "BILLING_KEY".into(),
        path: Some(file.as_path().into()),
    };
    let text = |text: &str| ContentBlock::Text { text: text.into() };
    assert_eq!(
        first_message(&view, cx).await,
        [
            text("Charge with "),
            secret(),
            text(" please and "),
            secret()
        ]
    );
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn edits_and_writes_open_onto_their_diffs(cx: &mut TestAppContext) {
    let call = |name: &str, tool, input| ToolCall {
        name: name.into(),
        title: String::new(),
        tool,
        input,
        output: None,
    };
    let content: String = (1..=30).map(|n| format!("line {n}\n")).collect();
    let calls = vec![
        call(
            "Edit",
            ToolKind::Edit,
            serde_json::json!({
                "file_path": "/w/retry.rs",
                "old_string": "let wait = 5;",
                "new_string": "let wait = 8;",
            }),
        ),
        call(
            "Write",
            ToolKind::Write,
            serde_json::json!({ "file_path": "/w/lines.txt", "content": content }),
        ),
    ];
    let harness = FakeHarness::with_reply("Working").calling(calls).holding();
    let (setup, _view, store, thread_id, cx) = running_thread(harness, 4, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let ids: Vec<_> = store.read_with(cx, |store, _| {
        store.items().iter().map(|item| item.id).collect()
    });
    let (edit, write) = (ids[1], ids[2]);

    for row in [
        format!("run-{edit}"),
        format!("tool-{edit}"),
        format!("tool-{write}"),
    ] {
        let row = cx.debug_bounds(row.leak()).unwrap();
        cx.simulate_click(row.center(), Default::default());
        cx.run_until_parked();
    }

    // Only the long one is cut short.
    assert!(
        cx.debug_bounds(format!("diff-{edit}-show-all").leak())
            .is_none()
    );
    let show_all: &str = format!("diff-{write}-show-all").leak();
    let bar = cx.debug_bounds(show_all).unwrap();

    let copy = |cx: &mut VisualTestContext| {
        let code = cx.debug_bounds(format!("tool-{write}").leak()).unwrap();
        let below = gpui::point(code.center().x, code.bottom() + gpui::px(40.));
        cx.simulate_click(below, Default::default());
        cx.simulate_keystrokes(match cfg!(target_os = "macos") {
            true => "cmd-a cmd-c",
            false => "ctrl-a ctrl-c",
        });
        cx.read_from_clipboard().unwrap().text().unwrap()
    };
    let cut = copy(cx);
    assert!(
        cut.contains("let wait = 5;\nlet wait = 8;\nline 1\nline 2\n"),
        "{cut}"
    );
    assert!(cut.contains("line 24") && !cut.contains("line 25"), "{cut}");

    cx.simulate_click(bar.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds(show_all).is_none());
    assert!(copy(cx).contains("line 29\nline 30"));

    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn an_opened_call_shows_all_it_was_given_behind_show_more(cx: &mut TestAppContext) {
    let call = |name: &str, tool, input| ToolCall {
        name: name.into(),
        title: String::new(),
        tool,
        input,
        output: Some("done".into()),
    };
    let long: String = (1..=30).map(|n| format!("echo {n}\n")).collect();
    let calls = vec![
        call(
            "Bash",
            ToolKind::Shell,
            serde_json::json!({ "command": "echo 1\necho 2" }),
        ),
        call(
            "mcp__github__create_issue",
            ToolKind::Other,
            serde_json::json!({ "body": long, "title": "Rows" }),
        ),
        call(
            "Bash",
            ToolKind::Shell,
            serde_json::json!({ "command": long }),
        ),
    ];
    let harness = FakeHarness::with_reply("Working").calling(calls).holding();
    let (setup, _view, store, thread_id, cx) = running_thread(harness, 5, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let ids: Vec<_> = store.read_with(cx, |store, _| {
        store.items().iter().map(|item| item.id).collect()
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(2400.)));
    for id in &ids[1..4] {
        let row = cx.debug_bounds(format!("tool-{id}").leak()).unwrap();
        cx.simulate_click(row.center(), Default::default());
        cx.run_until_parked();
        // It's known to be long a frame after it's measured.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }

    let more = |ix: usize| -> &'static str { format!("card-{}-more", ids[ix]).leak() };
    let row: &str = format!("tool-{}", ids[3]).leak();
    assert!(cx.debug_bounds(more(1)).is_none());
    assert!(cx.debug_bounds(more(2)).is_some());
    let toggle = cx.debug_bounds(more(3)).unwrap();
    let cut = toggle.top() - cx.debug_bounds(row).unwrap().bottom();
    assert!(cut > gpui::px(190.) && cut < gpui::px(230.), "{cut:?}");

    cx.simulate_click(toggle.center(), Default::default());
    cx.run_until_parked();
    let whole = cx.debug_bounds(more(3)).unwrap().top() - cx.debug_bounds(row).unwrap().bottom();
    assert!(whole > gpui::px(18. * 30.), "{whole:?}");

    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_long_answer_from_another_thread_is_cut_until_show_more(cx: &mut TestAppContext) {
    let wait = |answer: String| ToolCall {
        name: "mcp__kune__wait_thread".into(),
        title: String::new(),
        tool: ToolKind::Other,
        input: serde_json::json!({ "id": "x" }),
        output: Some(
            serde_json::json!({
                "thread": { "title": "Review", "harness": "Codex", "status": "idle" },
                "answer": answer,
            })
            .to_string(),
        ),
    };
    let long: String = (1..=40).map(|n| format!("- **point {n}**\n")).collect();
    let calls = vec![wait("**Fine.**".into()), wait(long)];
    let harness = FakeHarness::with_reply("Working").calling(calls).holding();
    let (setup, _view, store, thread_id, cx) = running_thread(harness, 4, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let ids: Vec<_> = store.read_with(cx, |store, _| {
        store.items().iter().map(|item| item.id).collect()
    });
    let (short, long) = (ids[1], ids[2]);
    // Tall enough for the whole answer, so both its ends are drawn.
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(2400.)));
    let open = |id, cx: &mut VisualTestContext| {
        let row = cx.debug_bounds(format!("tool-{id}").leak()).unwrap();
        cx.simulate_click(row.center(), Default::default());
        cx.run_until_parked();
        // It's known to be long a frame after it's measured; test windows draw none by themselves.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    open(short, cx);
    assert!(
        cx.debug_bounds(format!("card-{short}-more").leak())
            .is_none()
    );
    open(short, cx);
    open(long, cx);

    let more: &str = format!("card-{long}-more").leak();
    let row: &str = format!("tool-{long}").leak();
    let toggle = cx.debug_bounds(more).unwrap();
    let cut = toggle.top() - cx.debug_bounds(row).unwrap().bottom();
    assert!(cut > gpui::px(190.) && cut < gpui::px(230.), "{cut:?}");

    let copy = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(match cfg!(target_os = "macos") {
            true => "cmd-a cmd-c",
            false => "ctrl-a ctrl-c",
        });
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        copied.unwrap_or_default()
    };
    let text = gpui::point(toggle.left() + gpui::px(40.), toggle.top() - gpui::px(100.));
    cx.simulate_click(text, Default::default());
    let copied = copy(cx);
    assert!(
        copied.contains("point 40") && !copied.contains("**"),
        "{copied}"
    );

    cx.simulate_click(toggle.center(), Default::default());
    cx.run_until_parked();
    let whole = cx.debug_bounds(more).unwrap().top() - cx.debug_bounds(row).unwrap().bottom();
    assert!(whole > gpui::px(600.), "{whole:?}");

    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

// A thread on a harness that holds each turn open until it's interrupted, with "First" sent
// and its turn running.
async fn busy_thread(
    follow_up: FollowUp,
    cx: &mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    protocol::ThreadId,
    &mut VisualTestContext,
) {
    let harness = FakeHarness::with_reply("Working").holding();
    let busy = running_thread(harness, 2, cx).await;
    (busy.4).update(|_, cx| cx.update_settings(|settings| settings.follow_up = follow_up));
    busy
}

// A thread with "First" sent and its turn running, once it has `items` items and the reply's
// text: its item starts empty, and the timeline would still move as the text comes in.
async fn running_thread(
    harness: FakeHarness,
    items: usize,
    cx: &mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    protocol::ThreadId,
    &mut VisualTestContext,
) {
    let setup = setup(harness, cx).await;
    run_thread(setup, items, cx).await
}

async fn run_thread(
    setup: Setup,
    items: usize,
    cx: &mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    protocol::ThreadId,
    &mut VisualTestContext,
) {
    let thread = cx
        .update(|cx| {
            Client::local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                None,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
        .await;
    let (view, cx) =
        cx.add_window_view(|window, cx| ThreadView::new(Client::local(cx), thread.id, window, cx));
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| !store.is_loading()).await;
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("First");
    cx.simulate_keystrokes("enter");
    wait_for_store(&store, cx, |store| {
        let replied = match store.items().last().map(|item| &item.kind) {
            Some(ItemKind::AssistantMessage { text }) => !text.is_empty(),
            _ => false,
        };
        store.items().len() == items && store.active_turn().is_some() && replied
    });
    cx.run_until_parked();
    (setup, view, store, thread.id, cx)
}

fn user_texts(
    store: &gpui::Entity<client::ThreadStore>,
    cx: &mut VisualTestContext,
) -> Vec<String> {
    store.read_with(cx, |store, _| {
        (store.items().iter())
            .filter_map(|item| match &item.kind {
                ItemKind::UserMessage { content } => Some(
                    (content.iter())
                        .filter_map(|block| match block {
                            ContentBlock::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    })
}

async fn interrupt(thread_id: protocol::ThreadId, cx: &mut VisualTestContext) {
    cx.update(|_, cx| Client::local(cx).interrupt(thread_id, false, cx))
        .await
        .unwrap();
}

async fn send_and_wait(
    text: &str,
    store: &gpui::Entity<client::ThreadStore>,
    cx: &mut VisualTestContext,
) {
    let before = store.read_with(cx, |store, _| store.items().len());
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    cx.condition(store, move |store, _| {
        store.items().len() == before + 1 && store.active_turn().is_some()
    })
    .await;
    settle(cx);
}

fn composer_text(view: &gpui::Entity<ThreadView>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |view, cx| view.composer_text(cx))
}

#[gpui::test]
async fn a_message_stopped_before_an_answer_comes_back(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::new().silent(), cx).await;
    let thread = cx
        .update(|cx| {
            Client::local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                None,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let (view, cx) =
        cx.add_window_view(|window, cx| ThreadView::new(Client::local(cx), thread.id, window, cx));
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| !store.is_loading()).await;
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    let idle = |store: &client::ThreadStore| store.active_turn().is_none();

    send_and_wait("First", &store, cx).await;
    assert_eq!(composer_text(&view, cx), "");
    cx.dispatch_action(thread_view::Interrupt);
    cx.condition(&store, move |store, _| idle(store)).await;
    settle(cx);
    assert!(user_texts(&store, cx).is_empty());
    assert_eq!(composer_text(&view, cx), "First");

    // Edited and sent again, it's an ordinary message.
    send_and_wait(" again", &store, cx).await;
    assert_eq!(user_texts(&store, cx), ["First again"]);

    // Opened elsewhere, the view only has what the thread says.
    let (other, cx) =
        cx.add_window_view(|window, cx| ThreadView::new(Client::local(cx), thread.id, window, cx));
    settle(cx);
    other.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.dispatch_action(thread_view::Interrupt);
    cx.condition(&store, move |store, _| idle(store)).await;
    settle(cx);
    assert_eq!(composer_text(&other, cx), "First again");
    assert_eq!(composer_text(&view, cx), "", "only where it was stopped");

    // With another message being written, it stays in the thread.
    send_and_wait("", &store, cx).await;
    cx.simulate_input("Next");
    cx.dispatch_action(thread_view::Interrupt);
    cx.condition(&store, move |store, _| idle(store)).await;
    settle(cx);
    assert_eq!(user_texts(&store, cx), ["First again"]);
    assert_eq!(composer_text(&other, cx), "Next");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_menu_opens_under_queued_messages(cx: &mut TestAppContext) {
    let (setup, _view, _store, _, cx) = busy_thread(FollowUp::Queue, cx).await;
    cx.update(|_, cx| {
        keymap::init(cx);
        thread_view::init(cx);
        cx.set_reduce_motion(true);
    });
    cx.simulate_input("Second");
    cx.simulate_keystrokes("enter");
    let before = wait_for_bounds("queued-0", cx);

    cx.simulate_input("@");
    cx.run_until_parked();
    let menu = cx.debug_bounds("composer-menu").unwrap();
    let raised = cx.debug_bounds("queued-0").unwrap();
    assert!(raised.bottom() <= menu.top(), "{raised:?} {menu:?}");
    assert_eq!(before.top() - raised.top(), menu.size.height);

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-menu").is_none());
    assert_eq!(cx.debug_bounds("queued-0"), Some(before));
    setup.host.shutdown().await;
}

// Draws frames until nothing on the shelf moves; the tops `selector` had on the way.
#[cfg(debug_assertions)]
fn tops_until_still(selector: &'static str, cx: &mut VisualTestContext) -> Vec<gpui::Pixels> {
    let mut tops = Vec::new();
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(5));
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        let top = cx.debug_bounds(selector).map(|bounds| bounds.top());
        if let Some(top) = top.filter(|top| tops.last() != Some(top)) {
            tops.push(top);
        }
    }
    tops
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn queued_messages_slide_in_and_out(cx: &mut TestAppContext) {
    let (setup, view, _store, _, cx) = busy_thread(FollowUp::Queue, cx).await;
    cx.simulate_input("Second");
    cx.simulate_keystrokes("enter");
    let alone = *tops_until_still("queued-0", cx).last().unwrap();

    cx.simulate_input("Third");
    cx.simulate_keystrokes("enter");
    let rising = tops_until_still("queued-0", cx);
    assert!(rising.len() > 4, "{rising:?}");
    assert!(rising.is_sorted_by(|a, b| a > b), "{rising:?}");
    let last = cx.debug_bounds("queued-1").unwrap();
    assert_eq!(last.top(), alone);

    let remove = gpui::point(last.right() - gpui::px(8.), last.center().y);
    cx.simulate_click(remove, Default::default());
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 1);
    let sinking = tops_until_still("queued-0", cx);
    assert!(sinking.len() > 4, "{sinking:?}");
    assert!(sinking.is_sorted_by(|a, b| a < b), "{sinking:?}");
    assert_eq!(sinking.last(), Some(&alone));
    assert!(cx.debug_bounds("queued-1").is_none());
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_steered_message_keeps_its_row_until_the_agent_has_it(cx: &mut TestAppContext) {
    let (setup, view, store, _, cx) = busy_thread(FollowUp::Queue, cx).await;
    for text in ["Second", "Third"] {
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
    }
    let above = *tops_until_still("queued-0", cx).last().unwrap();
    let below = wait_for_bounds("queued-1", cx);

    let steer = gpui::point(below.left() + gpui::px(8.), below.center().y);
    cx.simulate_click(steer, Default::default());
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 1);
    cx.condition(&store, |store, _| store.items().len() == 3)
        .await;
    let sinking = tops_until_still("queued-0", cx);
    assert!(sinking.iter().all(|top| *top >= above), "{sinking:?}");
    assert_eq!(sinking.last(), Some(&below.top()));
    assert_eq!(user_texts(&store, cx), ["First", "Third"]);
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_message_sent_during_a_turn_waits_for_it_to_end(cx: &mut TestAppContext) {
    let (setup, view, store, thread_id, cx) = busy_thread(FollowUp::Queue, cx).await;

    cx.simulate_input("Second");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("Third");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 2);
    assert_eq!(user_texts(&store, cx), ["First"]);

    interrupt(thread_id, cx).await;
    cx.condition(&store, |store, _| {
        store.items().len() == 4 && store.active_turn().is_some()
    })
    .await;
    assert_eq!(user_texts(&store, cx), ["First", "Second"]);
    // It may go out before the thread shows as running; the host refuses it and it's back.
    cx.condition(&view, |view, _| view.queued() == 1).await;

    interrupt(thread_id, cx).await;
    cx.condition(&store, |store, _| {
        store.items().len() == 6 && store.active_turn().is_some()
    })
    .await;
    assert_eq!(user_texts(&store, cx), ["First", "Second", "Third"]);
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 0);
    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_steered_message_goes_into_the_running_turn(cx: &mut TestAppContext) {
    let (setup, view, store, thread_id, cx) = busy_thread(FollowUp::Steer, cx).await;

    cx.simulate_input("Also this");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| store.items().len() == 3)
        .await;
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 0);
    store.read_with(cx, |store, _| {
        let turn = store.active_turn().expect("still running").turn_id;
        assert_eq!(store.items()[2].turn_id, Some(turn));
        assert_eq!(store.items()[0].turn_id, Some(turn));
    });
    assert_eq!(user_texts(&store, cx), ["First", "Also this"]);
    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn an_interrupting_message_stops_the_turn_and_goes_next(cx: &mut TestAppContext) {
    let (setup, _view, store, thread_id, cx) = busy_thread(FollowUp::Interrupt, cx).await;

    cx.simulate_input("Do this instead");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 4 && store.active_turn().is_some()
    })
    .await;
    store.read_with(cx, |store, _| {
        assert_eq!(store.items()[1].status, ItemStatus::Interrupted);
    });
    assert_eq!(user_texts(&store, cx), ["First", "Do this instead"]);
    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn cycling_access_carries_into_the_thread_and_its_session(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::new().asking(), cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&host_store, |store, _| {
        store.harness(&FakeHarness::id()).is_some()
    })
    .await;
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            project_id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));

    // The fake offers supervised, then full access, which doesn't ask.
    cx.dispatch_action(CycleAccess);
    cx.simulate_input("Make the file");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    let thread_id = view.read_with(cx, |view, _| view.thread_id().unwrap());
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    let access = host_store.read_with(cx, |store, _| {
        store.thread(thread_id).unwrap().config.access
    });
    assert_eq!(access, Some(Access::FullAccess));

    cx.dispatch_action(CycleAccess);
    cx.condition(&host_store, move |store, _| {
        store.thread(thread_id).unwrap().config.access == Some(Access::Supervised)
    })
    .await;
    cx.simulate_input("Again");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| !store.pending_approvals().is_empty())
        .await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn sent_images_open_in_the_viewer_and_page_with_the_arrow_keys(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Two squares"), cx).await;
    let project_id = setup.project.id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            project_id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });

    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(2, 2, image::Rgba(color))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                ImageFormat::Png,
                png,
            )))
        });
        cx.dispatch_action(ui::Paste);
    }
    cx.condition(&view, |view, cx| view.can_send(cx)).await;
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    let paths: Vec<_> = store.read_with(cx, |store, _| match &store.items()[0].kind {
        ItemKind::UserMessage { content } => (content.iter())
            .filter_map(|block| match block {
                ContentBlock::Attachment(attachment) => Some(attachment.path.clone()),
                _ => None,
            })
            .collect(),
        other => panic!("unexpected {other:?}"),
    });
    assert_eq!(paths.len(), 2);

    view.update(cx, |view, cx| view.view_image(paths[0].clone(), cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), Some(0));
    cx.simulate_keystrokes("right");
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), Some(1));
    cx.simulate_keystrokes("right");
    assert_eq!(
        view.read_with(cx, |view, _| view.viewed_image()),
        Some(1),
        "the last image stays"
    );
    cx.simulate_keystrokes("left");
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), Some(0));
    cx.simulate_keystrokes("escape");
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), None);
    setup.host.shutdown().await;
}

#[gpui::test]
async fn shown_images_sit_in_the_timeline_and_open_in_the_viewer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let show = |name: &str, width: u32, height: u32| {
        let path = dir.path().join("attachments").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"/>"#
        );
        std::fs::write(&path, svg).unwrap();
        let image = serde_json::json!({
            "name": name, "path": path.to_string_lossy(), "width": width, "height": height,
        });
        ToolCall {
            name: "mcp__kune__show_image".into(),
            title: String::new(),
            tool: ToolKind::Other,
            input: serde_json::json!({ "path": name }),
            output: Some(serde_json::json!({ "image": image, "caption": "A plot" }).to_string()),
        }
    };
    let calls = vec![show("wide.svg", 1200, 400), show("tall.svg", 400, 1440)];
    let harness = FakeHarness::with_reply("Working").calling(calls).holding();
    let setup = setup_in(dir, [harness], None, cx).await;
    let (setup, view, store, thread_id, cx) = run_thread(setup, 4, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let tiles: Vec<&str> = store.read_with(cx, |store, _| {
        (store.items()[1..3].iter())
            .map(|item| &*format!("shown-image-{}", item.id).leak())
            .collect()
    });
    let near = |a: gpui::Pixels, b: f32| (a - gpui::px(b)).abs() < gpui::px(1.5);

    cx.simulate_resize(gpui::size(gpui::px(500.), gpui::px(1200.)));
    cx.run_until_parked();
    let wide = cx.debug_bounds(tiles[0]).unwrap().size;
    assert!(wide.width < gpui::px(500.), "fits the column: {wide:?}");
    assert!(near(wide.height * 3., f32::from(wide.width)), "{wide:?}");
    let tall = cx.debug_bounds(tiles[1]).unwrap();
    assert!(
        near(tall.size.width, 100.) && near(tall.size.height, 360.),
        "{tall:?}"
    );

    // They load from the host, which answers from its own threads.
    settle(cx);
    cx.simulate_click(tall.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), Some(1));
    cx.simulate_keystrokes("left");
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), Some(0));
    cx.simulate_keystrokes("escape");
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), None);

    interrupt(thread_id, cx).await;
    cx.condition(&store, |store, _| store.active_turn().is_none())
        .await;
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(tiles[0]).is_some(),
        "still there once the turn is over"
    );
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn images_in_a_message_show_where_they_are(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("assets")).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"/>"#;
    std::fs::write(project.join("assets/logo.svg"), svg).unwrap();
    std::fs::write(dir.path().join("secret.svg"), svg).unwrap();
    let absolute = project.join("assets").join("logo.svg");
    let reply = format!(
        "Here it is:\n\n![Kune logo](assets/logo.svg)\n\nAgain: ![]({}) and \
         ![gone](gone.svg) ![secret](../secret.svg)",
        absolute.display()
    );
    let harness = FakeHarness::with_reply(reply).holding();
    let setup = setup_in(dir, [harness], None, cx).await;
    let (setup, view, store, _, cx) = run_thread(setup, 2, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.condition(&store, |store, _| match &store.items()[1].kind {
        ItemKind::AssistantMessage { text } => text.ends_with("secret.svg)"),
        _ => false,
    })
    .await;
    let item = store.read_with(cx, |store, _| store.items()[1].id);
    let tile = |number: usize| &*format!("shown-image-{item}-{number}").leak();
    for number in [0, 1] {
        let size = wait_for_bounds(tile(number), cx).size;
        assert_eq!(size, gpui::size(gpui::px(200.), gpui::px(100.)));
    }
    settle(cx);
    for number in [2, 3] {
        assert!(cx.debug_bounds(tile(number)).is_none(), "{number}");
    }
    let second = cx.debug_bounds(tile(1)).unwrap().center();
    cx.simulate_click(second, Default::default());
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), Some(1));
    cx.simulate_keystrokes("right");
    assert_eq!(
        view.read_with(cx, |view, _| view.viewed_image()),
        Some(1),
        "ones that can't load aren't in the viewer"
    );
    setup.host.shutdown().await;
}

#[gpui::test]
async fn links_show_as_titles_and_copy_as_addresses(cx: &mut TestAppContext) {
    let reply = "Look at https://a.dev/page and [this](https://b.dev).";
    let setup = setup(FakeHarness::with_reply(reply), cx).await;
    cx.update(|cx| {
        let preview = |title: &'static str| link_preview::LinkPreview {
            title: Some(title.into()),
            icon: None,
        };
        link_preview::preload("https://a.dev/page", preview("The page"), cx);
        link_preview::preload("https://b.dev", preview("Never shown"), cx);
    });
    let (view, store, cx) = {
        let thread = cx
            .update(|cx| {
                let (project, harness) = (setup.project.id, FakeHarness::id());
                let config = Default::default();
                Client::local(cx).create_thread(project, harness, None, None, config, cx)
            })
            .await
            .unwrap();
        let host_store = cx.update(|cx| Client::local(cx).host_store());
        cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
            .await;
        let (view, cx) = cx.add_window_view(|window, cx| {
            ThreadView::new(Client::local(cx), thread.id, window, cx)
        });
        let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
        (view, store, cx)
    };
    cx.condition(&store, |store, _| !store.is_loading()).await;
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("First");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    settle(cx);

    cx.update(|_, cx| cx.set_reduce_motion(true));
    let answer = store.read_with(cx, |store, _| store.items()[1].id);
    let answer: &str = format!("answer-{answer}").leak();
    let copy = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(match cfg!(target_os = "macos") {
            true => "cmd-c",
            false => "ctrl-c",
        });
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        copied.unwrap_or_default()
    };
    // What presses along the reply's line select.
    let press = |clicks: usize, cx: &mut VisualTestContext| {
        let answer = cx.debug_bounds(answer).unwrap();
        let mut found = Vec::new();
        for step in 0..40 {
            let x = answer.left() + gpui::px(4. + 8. * step as f32);
            let position = gpui::point(x, answer.center().y);
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            cx.simulate_event(gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: clicks,
                ..Default::default()
            });
            cx.simulate_mouse_up(position, gpui::MouseButton::Left, Default::default());
            let copied = copy(cx);
            if !found.contains(&copied) {
                found.push(copied);
            }
        }
        found
    };
    let words = press(2, cx);
    assert!(words.contains(&"The".into()), "{words:?}");
    assert!(
        !words.iter().any(|word| word.contains("https")),
        "{words:?}"
    );
    let written = "Look at https://a.dev/page and this.";
    assert_eq!(press(3, cx), [written]);

    cx.update(|_, cx| cx.update_settings(|settings| settings.link_previews = false));
    settle(cx);
    assert!(!press(2, cx).contains(&"The".into()));
    assert_eq!(press(3, cx), [written]);
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_pasted_image_is_uploaded_and_sent_with_the_message(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("A red square"), cx).await;
    let project_id = setup.project.id;
    let host_store = cx.update(|cx| Client::local(cx).host_store());
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            project_id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });

    let mut png = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    cx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png,
            png.clone(),
        )))
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    // The upload can be done before `dispatch_action` returns, so look at each step.
    let sendable = Rc::<RefCell<Vec<bool>>>::default();
    let watching = cx.update(|_, cx| {
        let sendable = sendable.clone();
        cx.observe(&view, move |view, cx| {
            sendable.borrow_mut().push(view.read(cx).can_send(cx));
        })
    });
    cx.dispatch_action(ui::Paste);
    cx.condition(&view, |view, cx| view.can_send(cx)).await;
    assert_eq!(sendable.borrow().first(), Some(&false), "it uploads first");
    drop(watching);

    cx.simulate_input("What's this?");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    let content = store.read_with(cx, |store, _| match &store.items()[0].kind {
        ItemKind::UserMessage { content } => content.clone(),
        other => panic!("unexpected {other:?}"),
    });
    let [
        ContentBlock::Text { text },
        ContentBlock::Attachment(attachment),
    ] = &content[..]
    else {
        panic!("unexpected {content:?}");
    };
    assert_eq!(text, "What's this?");
    assert_eq!(attachment.kind, AttachmentKind::Image);
    assert_eq!(attachment.name, "Pasted image.png");
    assert_eq!(std::fs::read(attachment.path.as_path()).unwrap(), png);
    cx.condition(&host_store, |store, _| {
        store.threads(project_id).active[0].title == "What's this?"
    })
    .await;
    assert!(
        !view.read_with(cx, |view, cx| view.can_send(cx)),
        "the composer is empty again"
    );
    setup.host.shutdown().await;
}

async fn lossy_thread(
    loss: Loss,
    cx: &mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    &mut gpui::VisualTestContext,
) {
    let cut: Cut = Arc::default();
    let setup = setup_with(FakeHarness::with_reply("Done"), Some(cut.clone()), cx).await;
    let thread = cx
        .update(|cx| {
            Client::local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                None,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let (view, cx) =
        cx.add_window_view(|window, cx| ThreadView::new(Client::local(cx), thread.id, window, cx));
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| !store.is_loading()).await;
    *cut.lock().unwrap() = Some(loss);
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Ship it");
    cx.simulate_keystrokes("enter");
    let status = cx.update(|_, cx| Client::local(cx).status());
    cx.condition(&status, |status, _| {
        !matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    cx.run_until_parked();
    (setup, view, store, cx)
}

fn user_messages(
    store: &gpui::Entity<client::ThreadStore>,
    cx: &mut gpui::VisualTestContext,
) -> usize {
    store.read_with(cx, |store, _| {
        (store.items().iter())
            .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
            .count()
    })
}

async fn reconnect(cx: &mut gpui::VisualTestContext) {
    let status = cx.update(|_, cx| Client::local(cx).status());
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    cx.run_until_parked();
}

#[gpui::test]
async fn a_message_whose_reply_was_lost_shows_as_sent_once_the_thread_has_it(
    cx: &mut TestAppContext,
) {
    let (setup, view, store, cx) = lossy_thread(Loss::Reply, cx).await;
    assert!(
        cx.debug_bounds("unconfirmed-retry").is_some(),
        "the outcome isn't known yet"
    );

    reconnect(cx).await;
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    cx.run_until_parked();
    assert!(cx.debug_bounds("unconfirmed-retry").is_none());
    assert_eq!(user_messages(&store, cx), 1);
    cx.simulate_input("Thanks");
    assert!(view.read_with(cx, |view, cx| view.can_send(cx)));
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_message_that_never_arrived_is_sent_once_on_retry(cx: &mut TestAppContext) {
    let (setup, _view, store, cx) = lossy_thread(Loss::Request, cx).await;
    reconnect(cx).await;
    assert_eq!(user_messages(&store, cx), 0);

    let retry = cx.debug_bounds("unconfirmed-retry").unwrap();
    cx.simulate_click(retry.center(), Default::default());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    cx.run_until_parked();
    assert!(cx.debug_bounds("unconfirmed-retry").is_none());
    assert_eq!(user_messages(&store, cx), 1);
    setup.host.shutdown().await;
}

// A thread whose first turn is done and left a suggestion, the composer focused.
async fn suggested_thread<'a>(
    text: &str,
    cx: &'a mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    &'a mut VisualTestContext,
) {
    let harness = FakeHarness::with_reply("Done").suggesting(text);
    let setup = setup(harness, cx).await;
    cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
    });
    let project_id = setup.project.id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project_id, FakeHarness::id(), false, window, cx)
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("First");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| store.suggestion().is_some())
        .await;
    settle(cx);
    (setup, view, store, cx)
}

#[cfg(debug_assertions)]
fn offered(cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds("input-hint").is_some()
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn tab_takes_the_suggested_prompt(cx: &mut TestAppContext) {
    let (setup, view, store, cx) = suggested_thread("Run the tests", cx).await;
    assert!(offered(cx));
    cx.simulate_keystrokes("tab");
    assert!(!offered(cx));
    cx.simulate_input(" again");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 4 && store.suggestion().is_some()
    })
    .await;
    assert_eq!(user_texts(&store, cx), ["First", "Run the tests again"]);
    settle(cx);
    assert!(offered(cx), "the next turn left its own");

    let hint = cx.debug_bounds("input-hint").unwrap().center();
    cx.simulate_click(hint, Default::default());
    assert!(!offered(cx));
    assert!(view.read_with(cx, |view, cx| view.can_send(cx)));
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 6 && store.active_turn().is_none()
    })
    .await;
    assert_eq!(user_texts(&store, cx)[2], "Run the tests");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_suggestion_gives_way_to_typing_and_to_escape(cx: &mut TestAppContext) {
    let (setup, view, _store, cx) = suggested_thread("Run the tests", cx).await;
    cx.simulate_input("x");
    assert!(!offered(cx));
    cx.simulate_keystrokes("backspace");
    assert!(offered(cx), "back once the composer is empty again");

    cx.simulate_keystrokes("escape");
    assert!(!offered(cx));
    cx.simulate_input("x");
    cx.simulate_keystrokes("backspace");
    assert!(!offered(cx), "dismissed for good");

    cx.simulate_keystrokes("tab");
    assert!(!view.read_with(cx, |view, cx| view.can_send(cx)));
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_message_sent_takes_the_suggestion_with_it(cx: &mut TestAppContext) {
    let (setup, _view, store, cx) = suggested_thread("Run the tests", cx).await;
    let first = store.read_with(cx, |store, _| store.suggestion().unwrap().turn_id);
    cx.simulate_input("Something else");
    cx.simulate_keystrokes("enter");
    loop {
        let shown = offered(cx);
        let current = store.read_with(cx, |store, _| store.suggestion().map(|s| s.turn_id));
        if current.is_some_and(|turn_id| turn_id != first) {
            break;
        }
        assert!(!shown, "the old one came back");
        std::thread::sleep(Duration::from_millis(1));
    }
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn suggestions_can_be_turned_off(cx: &mut TestAppContext) {
    let (setup, _view, store, cx) = suggested_thread("Run the tests", cx).await;
    let set = |on: bool, cx: &mut VisualTestContext| {
        cx.update(|_, cx| cx.update_settings(|settings| settings.suggest_prompts = on));
    };
    set(false, cx);
    assert!(!offered(cx));
    set(true, cx);
    assert!(offered(cx));

    set(false, cx);
    cx.simulate_input("Again");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 4 && store.active_turn().is_none()
    })
    .await;
    settle(cx);
    store.read_with(cx, |store, _| {
        assert_eq!(store.suggestion(), None, "it isn't asked for either");
    });
    setup.host.shutdown().await;
}

// One that answered its first message, its 300k tokens no longer cached.
#[cfg(debug_assertions)]
async fn stale_thread(
    cx: &mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    &mut VisualTestContext,
) {
    let harness = FakeHarness::with_reply("Done").with_context(300_000, Duration::ZERO);
    let setup = setup(harness, cx).await;
    let project_id = setup.project.id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project_id, FakeHarness::id(), false, window, cx)
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("First");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    wait_for_bounds("idle-compact", cx);
    (setup, view, store, cx)
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn background_work_says_when_it_ends(cx: &mut TestAppContext) {
    let ended = protocol::BackgroundEnded {
        label: "Run the workspace tests".into(),
        tool: ToolKind::Shell,
        exit_code: Some(3),
        duration_ms: Some(14_000),
    };
    let harness = FakeHarness::with_reply("Started")
        .holding()
        .leaving(ItemStatus::Failed, ended);
    let (setup, _view, store, thread_id, cx) = running_thread(harness, 2, cx).await;
    interrupt(thread_id, cx).await;
    let marker = wait_for_bounds("background-ended", cx);
    assert!(marker.size.height > gpui::px(0.));
    cx.condition(&store, |store, _| store.active_turn().is_none())
        .await;
    setup.host.shutdown().await;
}

// A new thread whose first message set a goal, and whose agent works on it.
#[cfg(debug_assertions)]
async fn pursuing_thread(
    cx: &mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    &mut VisualTestContext,
) {
    let setup = setup(FakeHarness::new().holding(), cx).await;
    let project_id = setup.project.id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project_id, FakeHarness::id(), false, window, cx)
    });
    cx.update(|_, cx| cx.set_reduce_motion(true));
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("/goal The tests pass");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.goal().is_some() && store.active_turn().is_some()
    })
    .await;
    (setup, view, store, cx)
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_shelf_shows_the_goal_until_its_cleared(cx: &mut TestAppContext) {
    let (setup, view, store, cx) = pursuing_thread(cx).await;
    let row = wait_for_bounds("goal", cx);
    wait_for_bounds("goal-checked", cx);
    assert!(cx.debug_bounds("goal-body").is_none(), "starts closed");

    cx.simulate_input("Next");
    cx.simulate_click(row.center(), Default::default());
    let body = wait_for_bounds("goal-body", cx);
    assert!(
        body.size.height > px(30.),
        "the condition and the last check"
    );
    let raised = wait_for_bounds("goal", cx);
    cx.simulate_click(raised.center(), Default::default());
    wait_until_gone("goal-body", cx);

    let clear = wait_for_bounds("goal-clear", cx);
    cx.simulate_click(clear.center(), Default::default());
    cx.condition(&store, |store, _| {
        store.goal().is_none() && store.active_turn().is_none()
    })
    .await;
    wait_until_gone("goal", cx);
    assert!(
        cx.debug_bounds("goal-body").is_none(),
        "the button doesn't open it"
    );
    assert_eq!(composer_text(&view, cx), "Next");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_goal_is_cleared_from_the_composer_without_waiting_for_the_turn(cx: &mut TestAppContext) {
    let (setup, view, store, cx) = pursuing_thread(cx).await;
    cx.simulate_input("/goal clear");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.goal().is_none() && store.active_turn().is_none()
    })
    .await;
    assert_eq!(composer_text(&view, cx), "");
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 0);
    store.read_with(cx, |store, _| {
        let messages =
            (store.items().iter()).filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
        assert_eq!(messages.count(), 1, "it isn't a message");
    });
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_shelf_lists_background_work_once_opened(cx: &mut TestAppContext) {
    let call = protocol::ToolCall {
        name: "Bash".into(),
        title: "bun dev".into(),
        tool: ToolKind::Shell,
        input: serde_json::json!({ "command": "bun dev" }),
        output: None,
    };
    let harness = FakeHarness::with_reply("Started")
        .holding()
        .backgrounding("Run the server", call);
    let (setup, view, store, _, cx) = running_thread(harness, 3, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let row = wait_for_bounds("background-tasks", cx);
    assert!(
        cx.debug_bounds("background-task").is_none(),
        "starts closed"
    );

    cx.simulate_input("Next");
    cx.simulate_click(row.center(), Default::default());
    let stop = wait_for_bounds("background-stop", cx);
    let raised = wait_for_bounds("background-tasks", cx);
    cx.simulate_click(raised.center(), Default::default());
    wait_until_gone("background-task", cx);
    cx.simulate_click(row.center(), Default::default());
    assert_eq!(wait_for_bounds("background-stop", cx), stop);

    cx.simulate_input(" one");
    assert_eq!(composer_text(&view, cx), "Next one", "it keeps the focus");
    cx.simulate_click(stop.center(), Default::default());
    cx.condition(&store, |store, _| store.background().is_empty())
        .await;
    wait_until_gone("background-tasks", cx);
    wait_for_bounds("background-ended", cx);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_background_subagents_row_opens_it_but_its_stop_button_doesnt(cx: &mut TestAppContext) {
    let call = protocol::ToolCall {
        name: "Agent".into(),
        title: "Look around".into(),
        tool: ToolKind::Task,
        input: serde_json::json!({ "description": "Look around" }),
        output: None,
    };
    let harness = FakeHarness::with_reply("Started")
        .holding()
        .backgrounding("Look around", call);
    let (setup, view, store, _, cx) = running_thread(harness, 3, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let call = store.read_with(cx, |store, _| store.background()[0].call);
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let opened = opened.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            if let ThreadViewEvent::OpenSubagent(_, call) = event {
                opened.borrow_mut().push(*call);
            }
        })
    });
    let header = wait_for_bounds("background-tasks", cx);
    cx.simulate_click(header.center(), Default::default());
    let row = wait_for_bounds("background-task", cx);
    cx.simulate_click(row.center(), Default::default());
    assert_eq!(*opened.borrow(), [call]);

    let stop = wait_for_bounds("background-stop", cx);
    cx.simulate_click(stop.center(), Default::default());
    cx.condition(&store, |store, _| store.background().is_empty())
        .await;
    assert_eq!(opened.borrow().len(), 1);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn an_idle_thread_is_compacted_from_the_shelf(cx: &mut TestAppContext) {
    let (setup, view, store, cx) = stale_thread(cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_input("Next");
    let button = wait_for_bounds("idle-compact", cx);
    cx.simulate_click(button.center(), Default::default());
    cx.condition(&store, |store, _| {
        (store.items().last()).is_some_and(|item| matches!(item.kind, ItemKind::Compaction(_)))
            && store.active_turn().is_none()
    })
    .await;
    wait_until_gone("idle-compact", cx);
    assert_eq!(composer_text(&view, cx), "Next", "the draft stays");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_offer_to_compact_can_be_put_off_or_turned_off(cx: &mut TestAppContext) {
    let (setup, _view, store, cx) = stale_thread(cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let set = |idle_compact, cx: &mut VisualTestContext| {
        cx.update(|_, cx| cx.update_settings(|settings| settings.idle_compact = idle_compact));
        cx.run_until_parked();
    };
    for other in [IdleCompact::Never, IdleCompact::BeforeCacheExpires] {
        set(other, cx);
        assert!(cx.debug_bounds("idle-compact").is_none());
    }
    set(IdleCompact::OnReturn, cx);
    let button = wait_for_bounds("idle-compact-dismiss", cx);
    cx.simulate_click(button.center(), Default::default());
    wait_until_gone("idle-compact", cx);

    cx.simulate_input("Again");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| store.items().len() == 4)
        .await;
    wait_for_bounds("idle-compact", cx);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_nearly_used_up_limit_shows_on_the_shelf_until_dismissed(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().with_usage(vec![UsageLimit {
        id: "weekly".into(),
        used: 920,
        window_minutes: Some(10_080),
        scope: None,
        resets_at: Some(Timestamp(Timestamp::now().0 + 60 * 60 * 1000)),
        forecast: None,
    }]);
    let setup = setup(harness, cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let project_id = setup.project.id;
    // Opening a draft checks the harnesses.
    let (_view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project_id, FakeHarness::id(), false, window, cx)
    });
    let button = wait_for_bounds("usage-dismiss", cx);
    cx.simulate_click(button.center(), Default::default());
    wait_until_gone("usage-dismiss", cx);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
fn wait_until_gone(selector: &'static str, cx: &mut VisualTestContext) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        if cx.debug_bounds(selector).is_none() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{selector} still shows"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(debug_assertions)]
fn git(folder: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(folder)
        .status()
        .unwrap();
    assert!(status.success(), "{args:?}");
}

// On `main`, with one commit.
#[cfg(debug_assertions)]
fn init_repo(folder: &std::path::Path) {
    git(folder, &["init", "-q", "-b", "main"]);
    git(folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_finished_turn_lists_the_files_it_changed(cx: &mut TestAppContext) {
    let harness = FakeHarness::with_reply("Done").holding();
    let setup = setup(harness, cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    // The project is a folder in the repository.
    let top = setup._dir.path().to_owned();
    let folder = top.join("project");
    init_repo(&top);
    // The host keeps its own files there.
    std::fs::write(top.join(".gitignore"), "/*\n!/project\n!/above.txt\n").unwrap();
    std::fs::write(folder.join("a.rs"), "let a = 1;\n").unwrap();
    let (setup, view, store, thread_id, cx) = run_thread(setup, 2, cx).await;
    let turn = store.read_with(cx, |store, _| store.active_turn().unwrap().turn_id);
    let start = format!("refs/kune/checkpoints/{thread_id}/{turn}/start");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let kept = || {
        let found = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "--quiet", &start])
            .current_dir(&top)
            .output();
        found.unwrap().status.success()
    };
    while !kept() {
        assert!(std::time::Instant::now() < deadline, "no checkpoint");
        std::thread::sleep(Duration::from_millis(20));
    }

    let lines: String = (1..=30).map(|n| format!("line {n}\n")).collect();
    std::fs::write(folder.join("a.rs"), "let a = 2;\n").unwrap();
    std::fs::write(folder.join("b.txt"), lines).unwrap();
    std::fs::write(top.join("above.txt"), "x\n").unwrap();
    let row = |name: String| -> &'static str { format!("{name}-{turn}").leak() };
    let part = |rest: &str| -> &'static str { format!("changed-{turn}-{rest}").leak() };
    assert!(cx.debug_bounds(row("changes".into())).is_none());
    interrupt(thread_id, cx).await;
    wait_for_store(&store, cx, |store| store.active_turn().is_none());
    let changes = store.read_with(cx, |store, _| store.changes()[&turn]);
    assert_eq!((changes.files, changes.added, changes.removed), (3, 32, 1));

    wait_for_bounds(row("changes".into()), cx);
    settle(cx);
    assert!(cx.debug_bounds(part("0")).is_none(), "closed at first");
    let line = cx.debug_bounds(row("changes".into())).unwrap();
    cx.simulate_click(line.center(), Default::default());
    wait_for_bounds(part("0"), cx);

    let found = cx
        .update(|_, cx| Client::local(cx).turn_changes(thread_id, turn, cx))
        .await
        .unwrap();
    assert_eq!(found.prefix, "project/");
    let place = |path: &str| {
        let is_it = |file: &protocol::GitCommitFile| file.path == path;
        found.files.iter().position(is_it).unwrap()
    };
    let (a, b, above) = (
        place("project/a.rs"),
        place("project/b.txt"),
        place("above.txt"),
    );
    let opened = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let opened = opened.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            if let ThreadViewEvent::OpenFile { path, .. } = event {
                opened.borrow_mut().push(path.clone());
            }
        })
        .detach();
    });
    let button = wait_for_bounds(part(&format!("{a}-open")), cx);
    cx.simulate_click(button.center(), Default::default());
    assert_eq!(*opened.borrow(), ["a.rs"]);
    assert!(cx.debug_bounds(part(&format!("{above}-open"))).is_none());

    // One after the other: a diff that comes during a click could move the rows.
    let click = |ix: usize, cx: &mut VisualTestContext| {
        let file = cx.debug_bounds(part(&ix.to_string())).unwrap();
        cx.simulate_click(file.center(), Default::default());
    };
    let show_all: &'static str = format!("changed-diff-{turn}-{b}-show-all").leak();
    click(b, cx);
    wait_for_bounds(show_all, cx);
    settle(cx);
    click(a, cx);
    let copy = |cx: &mut VisualTestContext| {
        let file = cx.debug_bounds(part(&b.to_string())).unwrap();
        let below = gpui::point(file.center().x, file.bottom() + gpui::px(40.));
        cx.simulate_click(below, Default::default());
        cx.simulate_keystrokes(match cfg!(target_os = "macos") {
            true => "cmd-a cmd-c",
            false => "ctrl-a ctrl-c",
        });
        cx.read_from_clipboard().unwrap().text().unwrap()
    };
    let mut cut = copy(cx);
    while !cut.contains("let a = 1;\nlet a = 2;\nline 1\n") {
        assert!(std::time::Instant::now() < deadline, "{cut}");
        settle(cx);
        cut = copy(cx);
    }
    assert!(cut.contains("line 24") && !cut.contains("line 25"), "{cut}");
    let bar = cx.debug_bounds(show_all).unwrap();
    cx.simulate_click(bar.center(), Default::default());
    cx.run_until_parked();
    assert!(copy(cx).contains("line 29\nline 30"));

    let line = cx.debug_bounds(row("changes".into())).unwrap();
    cx.simulate_click(line.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds(part("0")).is_none());
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_draft_starts_in_a_worktree_named_after_its_title(cx: &mut TestAppContext) {
    let harness = FakeHarness::with_reply("Sure").generating("Fix the login");
    let setup = setup(harness, cx).await;
    let folder = setup._dir.path().join("project");
    init_repo(&folder);
    git(&folder, &["branch", "topic"]);
    let host_store = cx.update(|cx| {
        cx.update_settings(|settings| {
            settings.branch_prefix = "max/".into();
            settings.text_generation_model = Some(settings::ModelRef {
                harness: FakeHarness::id().to_string(),
                model: "any".into(),
            });
        });
        keymap::init(cx);
        thread_view::init(cx);
        cx.set_reduce_motion(true);
        Client::local(cx).host_store()
    });
    let project = setup.project.id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            project,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    let root = protocol::FileRoot {
        project_id: project,
        thread_id: None,
    };
    let git = cx.update(|_, cx| Client::local(cx).watch_git(root, cx));
    wait_for_store(&git, cx, |git| git.has_commit() == Some(true));
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("hey the login is broken");

    let chip = wait_for_bounds("project-picker-trigger", cx);
    cx.simulate_click(chip.center(), Default::default());
    wait_for_bounds("project-picker-branch-1", cx);
    let checkout = wait_for_bounds("project-picker-place-checkout", cx);
    cx.simulate_click(checkout.center(), Default::default());
    cx.run_until_parked();
    // Picking what it starts from leaves the project's folder alone.
    cx.simulate_input("topic");
    cx.simulate_keystrokes("enter");
    wait_until_gone("project-picker-card", cx);
    git.read_with(cx, |git, _| {
        assert_eq!(git.head().unwrap().branch.as_deref(), Some("main"));
    });

    cx.simulate_keystrokes("enter");
    wait_for_store(&host_store, cx, |store| {
        let threads = store.threads(project).active;
        threads.first().is_some_and(|thread| {
            thread.title == "Fix the login"
                && (thread.worktree.as_ref()).is_some_and(|tree| tree.branch == "max/fix-the-login")
        })
    });
    let path = host_store.read_with(cx, |store, _| {
        let thread = store.threads(project).active[0].clone();
        thread.worktree.unwrap().path
    });
    assert!(path.as_path().ends_with("hey-the-login-is-broken"));
    assert!(path.as_path().join(".git").exists());
    setup.host.shutdown().await;
}

// Making a worktree runs `script` before it's done.
#[cfg(debug_assertions)]
fn on_worktree(folder: &std::path::Path, script: &str) {
    let hook = folder.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

// A worktree that isn't done until the file this returns exists.
#[cfg(debug_assertions)]
fn hold_worktrees(setup: &Setup) -> std::path::PathBuf {
    let gate = setup._dir.path().join("gate");
    let path = gate.to_string_lossy().replace('\\', "/");
    let wait =
        format!("n=0; while [ ! -e '{path}' ] && [ $n -lt 400 ]; do sleep 0.05; n=$((n+1)); done");
    on_worktree(&setup._dir.path().join("project"), &wait);
    gate
}

// A draft that gets a worktree, with "Hi" just sent.
#[cfg(debug_assertions)]
async fn sent_to_a_worktree<'a>(
    setup: &Setup,
    cx: &'a mut TestAppContext,
) -> (gpui::Entity<ThreadView>, &'a mut VisualTestContext) {
    let project = setup.project.id;
    cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
        cx.set_reduce_motion(true);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project, FakeHarness::id(), true, window, cx)
    });
    let root = protocol::FileRoot {
        project_id: project,
        thread_id: None,
    };
    let git = cx.update(|_, cx| Client::local(cx).watch_git(root, cx));
    wait_for_store(&git, cx, |git| git.has_commit() == Some(true));
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Hi");
    wait_for_bounds("start-composer", cx);
    cx.simulate_keystrokes("enter");
    (view, cx)
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_thread_shows_while_its_worktree_is_made(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    init_repo(&setup._dir.path().join("project"));
    let gate = hold_worktrees(&setup);
    let (view, cx) = sent_to_a_worktree(&setup, cx).await;
    wait_for_bounds("worktree-setup", cx);
    assert!(cx.debug_bounds("start-composer").is_none());
    assert!(view.read_with(cx, |view, _| view.thread_id().is_none()));
    cx.simulate_input("And then");

    std::fs::write(gate, "").unwrap();
    wait_for_store(&view, cx, |view| view.thread_id().is_some());
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    loop {
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("start-composer").is_none(),
            "the start screen came back"
        );
        if store.read_with(cx, |store, _| {
            store.items().len() == 2 && store.active_turn().is_none()
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(cx.debug_bounds("worktree-setup").is_none());
    assert!(cx.debug_bounds("worktree-created").is_some());
    assert_eq!(user_texts(&store, cx), ["Hi"]);
    assert_eq!(composer_text(&view, cx), "And then");

    // It's there when the thread is opened again, too.
    let thread = view.read_with(cx, |view, _| view.thread_id().unwrap());
    cx.update(|window, cx| {
        window.replace_root(cx, |window, cx| {
            ThreadView::new(Client::local(cx), thread, window, cx)
        })
    });
    wait_for_bounds("worktree-created", cx);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_worktree_that_fails_gives_the_message_back(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let folder = setup._dir.path().join("project");
    init_repo(&folder);
    on_worktree(&folder, "exit 1");
    let (view, cx) = sent_to_a_worktree(&setup, cx).await;
    wait_for_bounds("worktree-setup", cx);
    wait_for_bounds("start-composer", cx);
    assert!(cx.debug_bounds("worktree-setup").is_none());
    assert_eq!(composer_text(&view, cx), "Hi");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_composer_glides_down_and_back_up(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let folder = setup._dir.path().join("project");
    init_repo(&folder);
    let gate = setup._dir.path().join("gate");
    let wait = format!(
        "while [ ! -f '{}' ]; do sleep 0.05; done; exit 1",
        gate.display().to_string().replace('\\', "/")
    );
    on_worktree(&folder, &wait);
    let (_view, cx) = sent_to_a_worktree(&setup, cx).await;
    // It was sent with reduce motion on: at the bottom at once.
    wait_for_bounds("worktree-setup", cx);
    let bottom = wait_for_bounds("composer-footer", cx).top();
    cx.update(|_, cx| cx.set_reduce_motion(false));

    std::fs::write(&gate, "").unwrap();
    wait_for_bounds("start-composer", cx);
    let rising = tops_until_still("composer-footer", cx);
    let middle = *rising.last().unwrap();
    assert!(rising.len() > 4, "{rising:?}");
    assert!(rising[0] > middle && rising[0] <= bottom, "{rising:?}");
    assert!(rising.is_sorted_by(|a, b| a > b), "{rising:?}");

    std::fs::remove_file(&gate).unwrap();
    cx.simulate_keystrokes("enter");
    wait_for_bounds("worktree-setup", cx);
    let sinking = tops_until_still("composer-footer", cx);
    assert!(sinking.len() > 4, "{sinking:?}");
    assert!(sinking[0] < bottom, "{sinking:?}");
    assert!(sinking.is_sorted_by(|a, b| a < b), "{sinking:?}");
    std::fs::write(&gate, "").unwrap();
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_tab_closed_while_its_worktree_is_made_still_sends(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    init_repo(&setup._dir.path().join("project"));
    let gate = hold_worktrees(&setup);
    let project = setup.project.id;
    let (view, cx) = sent_to_a_worktree(&setup, cx).await;
    wait_for_bounds("worktree-setup", cx);
    let closed = view.downgrade();
    drop(view);
    cx.update(|window, cx| window.replace_root(cx, |_, _| gpui::Empty));
    cx.run_until_parked();
    assert!(closed.upgrade().is_none());

    std::fs::write(gate, "").unwrap();
    let host_store = cx.update(|_, cx| Client::local(cx).host_store());
    wait_for_store(&host_store, cx, |store| {
        (store.threads(project).active.first()).is_some_and(|thread| thread.title == "Hi")
    });
    let thread = host_store.read_with(cx, |store, _| store.threads(project).active[0].id);
    let store = cx.update(|_, cx| Client::local(cx).open_thread(thread, cx));
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    assert_eq!(user_texts(&store, cx), ["Hi"]);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn worktrees_by_default_leave_other_folders_alone(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let project = setup.project.id;
    let host_store = cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
        Client::local(cx).host_store()
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            project,
            FakeHarness::id(),
            true,
            window,
            cx,
        )
    });
    let root = protocol::FileRoot {
        project_id: project,
        thread_id: None,
    };
    let git = cx.update(|_, cx| Client::local(cx).watch_git(root, cx));
    cx.condition(&git, |git, _| git.has_commit() == Some(false))
        .await;
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Hi");
    cx.simulate_keystrokes("enter");
    cx.condition(&host_store, |store, _| {
        !store.threads(project).active.is_empty()
    })
    .await;
    host_store.read_with(cx, |store, _| {
        assert_eq!(store.threads(project).active[0].worktree, None);
    });
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_project_picker_switches_branches_and_moves_the_draft(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    init_repo(&setup._dir.path().join("project"));
    let other = setup._dir.path().join("second");
    std::fs::create_dir_all(&other).unwrap();
    let other = cx
        .update(|cx| Client::local(cx).create_project(other.as_path().into(), None, cx))
        .await
        .unwrap();
    let host_store = cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
        cx.set_reduce_motion(true);
        Client::local(cx).host_store()
    });
    cx.condition(&host_store, |store, _| store.projects().len() == 2)
        .await;

    let (view, cx) = cx.add_window_view(|window, cx| {
        ThreadView::draft(
            Client::local(cx),
            setup.project.id,
            FakeHarness::id(),
            false,
            window,
            cx,
        )
    });
    let root = protocol::FileRoot {
        project_id: setup.project.id,
        thread_id: None,
    };
    let git = cx.update(|_, cx| Client::local(cx).watch_git(root, cx));
    let on = |branch: &'static str| {
        move |git: &mut client::GitWatch, _: &mut gpui::Context<client::GitWatch>| {
            git.head().and_then(|head| head.branch.as_deref()) == Some(branch)
        }
    };
    cx.condition(&git, on("main")).await;
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Fix it");

    let chip = wait_for_bounds("project-picker-trigger", cx);
    cx.simulate_click(chip.center(), Default::default());
    wait_for_bounds("project-picker-branch-0", cx);
    cx.simulate_input("new topic");
    cx.simulate_keystrokes("enter");
    cx.condition(&git, on("new-topic")).await;
    wait_until_gone("project-picker-card", cx);
    let wider = wait_for_bounds("project-picker-trigger", cx);
    assert!(wider.size.width > chip.size.width, "the chip names it");

    cx.simulate_click(wider.center(), Default::default());
    wait_for_bounds("project-picker-branch-1", cx);
    cx.simulate_keystrokes("down enter");
    cx.condition(&git, on("main")).await;
    wait_until_gone("project-picker-card", cx);

    let chip = wait_for_bounds("project-picker-trigger", cx);
    cx.simulate_click(chip.center(), Default::default());
    wait_for_bounds("project-picker-branch-1", cx);
    let card = cx.debug_bounds("project-picker-card").unwrap();
    let checkout = wait_for_bounds("project-picker-place-checkout", cx);
    for _ in 0..2 {
        cx.simulate_click(checkout.center(), Default::default());
        wait_for_bounds("project-picker-branch-1", cx);
        assert_eq!(cx.debug_bounds("project-picker-card"), Some(card));
    }
    let target = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| match view.target() {
            thread_view::ThreadTarget::Draft(project, _) => project.project,
            _ => panic!("still a draft"),
        })
    };
    assert_eq!(target(cx), setup.project.id);
    let at = host_store.read_with(cx, |store, _| {
        (store.projects().iter())
            .position(|project| project.id == other.id)
            .unwrap()
    });
    let device = wait_for_bounds("project-picker-place-device", cx);
    cx.simulate_click(device.center(), Default::default());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("project-picker-side").is_none(),
        "there's only this device"
    );
    let row = wait_for_bounds("project-picker-place-project", cx);
    cx.simulate_mouse_move(row.center(), None, Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-picker-side").is_none());
    cx.executor().advance_clock(Duration::from_millis(200));
    wait_for_bounds("project-picker-project-1", cx);
    assert!(cx.debug_bounds("project-picker-branch-1").is_some());
    let side = cx.debug_bounds("project-picker-side").unwrap();
    assert!(side.left() >= card.right(), "{side:?} covers {card:?}");
    assert_eq!(cx.debug_bounds("project-picker-card"), Some(card));
    cx.simulate_click(row.center(), Default::default());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("project-picker-side").is_some(),
        "a click right after the hover opened it keeps it"
    );
    cx.simulate_click(row.center(), Default::default());
    wait_until_gone("project-picker-side", cx);
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-picker-side").is_none());
    cx.simulate_click(row.center(), Default::default());
    wait_for_bounds("project-picker-side", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-picker-project-1").is_none());
    cx.simulate_keystrokes("tab");
    wait_for_bounds("project-picker-project-1", cx);
    cx.simulate_keystrokes(if at == 0 { "up enter" } else { "down enter" });
    cx.run_until_parked();
    assert_eq!(target(cx), other.id);
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("project-picker-card"), Some(card));
    cx.simulate_keystrokes("escape");
    wait_until_gone("project-picker-card", cx);

    // The composer has the focus back.
    cx.simulate_keystrokes("enter");
    cx.condition(&host_store, |store, _| {
        store.threads(other.id).active.len() == 1
    })
    .await;
    host_store.read_with(cx, |store, _| {
        assert!(store.threads(setup.project.id).active.is_empty());
    });
    cx.condition(&view, |view, _| {
        matches!(view.target(), thread_view::ThreadTarget::Thread(_))
    })
    .await;
    let chip = wait_for_bounds("project-picker-trigger", cx);
    cx.simulate_click(chip.center(), Default::default());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("project-picker-card").is_none(),
        "a thread stays where it was started"
    );
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_subagents_row_opens_its_own_timeline(cx: &mut TestAppContext) {
    let grep = ItemKind::ToolCall(ToolCall {
        name: "Grep".into(),
        title: "TODO".into(),
        tool: ToolKind::Search,
        input: serde_json::json!({ "pattern": "TODO" }),
        output: Some("src/main.rs:1".into()),
    });
    let harness = FakeHarness::with_reply("Working")
        .holding()
        .delegating(vec![grep, assistant("Found one")]);
    let (setup, view, store, thread_id, cx) = running_thread(harness, 3, cx).await;
    let thread = cx.update(|_, cx| Client::local(cx).thread_ref(thread_id));
    let (call, answer) = store.read_with(cx, |store, _| {
        let state = &store.subagents()[0];
        assert!(state.subagent.is_running());
        (state.subagent.call, state.items[1].id)
    });

    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            events.borrow_mut().push(event.clone())
        })
    });
    let row = wait_for_bounds(format!("subagent-{call}").leak(), cx);
    let answer: &'static str = format!("answer-{answer}").leak();
    assert!(
        cx.debug_bounds(answer).is_none(),
        "what a subagent says isn't the thread's"
    );
    assert!(cx.debug_bounds("project-picker-trigger").is_some());
    cx.simulate_click(row.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(
        *events.borrow(),
        [ThreadViewEvent::OpenSubagent(thread, call)]
    );

    let (subagent, cx) = cx.add_window_view(|window, cx| {
        ThreadView::subagent(Client::local(cx), thread_id, call, window, cx)
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&subagent, move |_, event: &ThreadViewEvent, _| {
            events.borrow_mut().push(event.clone())
        })
    });
    wait_for_bounds(answer, cx);
    assert!(
        cx.debug_bounds("project-picker-trigger").is_none(),
        "a subagent takes no messages"
    );
    subagent.read_with(cx, |view, cx| {
        assert_eq!(
            view.target(),
            thread_view::ThreadTarget::Subagent(thread, call)
        );
        assert_eq!(
            view.subagent_title(cx).as_deref(),
            Some(FakeHarness::SUBAGENT)
        );
        assert_eq!(view.subagent_status(cx), protocol::ThreadStatus::Running);
    });
    let breadcrumb = wait_for_bounds("breadcrumb-thread", cx);
    cx.simulate_click(breadcrumb.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(*events.borrow(), [ThreadViewEvent::OpenThread(thread)]);

    subagent.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Hello");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(user_texts(&store, cx), ["First"]);

    interrupt(thread_id, cx).await;
    cx.condition(&subagent, |view, cx| {
        view.subagent_status(cx) == protocol::ThreadStatus::Idle
    })
    .await;
    setup.host.shutdown().await;
}

// A thread titled "Fix the tests" whose one message the fake agent answered, with another agent
// to go to.
async fn answered_thread(
    cx: &mut TestAppContext,
) -> (
    Setup,
    Arc<host::FakeSessions>,
    gpui::Entity<ThreadView>,
    &mut VisualTestContext,
) {
    let other = FakeHarness::with_reply("Mine now").with_id("other");
    let sessions = other.sessions();
    let harnesses = [FakeHarness::with_reply("On it"), other];
    let setup = setup_in(tempfile::tempdir().unwrap(), harnesses, None, cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let project = setup.project.id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project, FakeHarness::id(), false, window, cx)
    });
    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Fix the tests");
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    answered(&view, 2, cx).await;
    let host_store = cx.update(|_, cx| Client::local(cx).host_store());
    let thread = view.read_with(cx, |view, _| view.thread_id().unwrap());
    cx.condition(&host_store, |store, _| {
        store.thread(thread).unwrap().title == "Fix the tests"
    })
    .await;
    (setup, sessions, view, cx)
}

async fn answered(view: &gpui::Entity<ThreadView>, items: usize, cx: &mut VisualTestContext) {
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    cx.condition(&store, |store, _| {
        store.items().len() == items && store.active_turn().is_none()
    })
    .await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_thread_goes_on_with_another_agent(cx: &mut TestAppContext) {
    let (setup, sessions, view, cx) = answered_thread(cx).await;
    let host_store = cx.update(|_, cx| Client::local(cx).host_store());
    let thread = view.read_with(cx, |view, _| view.thread_id().unwrap());
    let default = cx.update(|_, cx| cx.settings().default_harness.clone());

    let other = HarnessId::new("other");
    view.update(cx, |view, cx| {
        view.pick_model(other.clone(), RunConfig::default(), cx)
    });
    cx.condition(&host_store, |store, _| {
        store.thread(thread).unwrap().harness == other
    })
    .await;
    let now = cx.update(|_, cx| cx.settings().default_harness.clone());
    assert_eq!(now, default, "only drafts pick the default agent");
    assert!(cx.debug_bounds("handoff").is_none());

    cx.simulate_input("And now?");
    cx.simulate_keystrokes("enter");
    answered(&view, 5, cx).await;
    wait_for_bounds("handoff", cx);
    let told = sessions.histories()[0].clone().unwrap();
    assert!(told.contains("Fix the tests") && told.contains("On it"));
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn an_answer_goes_on_in_a_new_thread(cx: &mut TestAppContext) {
    let (setup, sessions, view, cx) = answered_thread(cx).await;
    let store = view.read_with(cx, |view, _| view.store().unwrap().clone());
    let from = ForkedFrom {
        thread_id: view.read_with(cx, |view, _| view.thread_id().unwrap()),
        turn_id: store.read_with(cx, |store, _| store.last_finished_turn().unwrap()),
    };
    let source = cx.update(|_, cx| Client::local(cx).thread_ref(from.thread_id));
    let events = Rc::new(RefCell::new(Vec::new()));
    let listen = |view: &gpui::Entity<ThreadView>, cx: &mut VisualTestContext| {
        let events = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(view, move |_, event: &ThreadViewEvent, _| {
                events.borrow_mut().push(event.clone())
            })
        })
    };
    let _first = listen(&view, cx);
    let button = format!("continue-{}", from.turn_id).leak();
    let button = wait_for_bounds(button, cx);
    cx.simulate_click(button.center(), Default::default());
    assert_eq!(
        events.take(),
        [ThreadViewEvent::Continue(source, from.turn_id)]
    );

    let project = setup.project.id;
    let (draft, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project, HarnessId::new("none"), true, window, cx)
    });
    draft.update_in(cx, |view, window, cx| {
        view.continue_from(from, cx);
        assert!(!view.is_blank(cx));
        view.focus_composer(window, cx);
    });
    let remove = wait_for_bounds("source-remove", cx);
    cx.simulate_click(remove.center(), Default::default());
    wait_until_gone("source-remove", cx);
    draft.update(cx, |view, cx| {
        assert!(view.is_blank(cx));
        view.continue_from(from, cx);
        view.pick_model(HarnessId::new("other"), RunConfig::default(), cx);
    });
    cx.simulate_input("Now the docs");
    cx.simulate_keystrokes("enter");
    cx.condition(&draft, |view, _| view.thread_id().is_some())
        .await;
    answered(&draft, 3, cx).await;
    let host_store = cx.update(|_, cx| Client::local(cx).host_store());
    let forked = draft.read_with(cx, |view, _| view.thread_id().unwrap());
    host_store.read_with(cx, |store, _| {
        let thread = store.thread(forked).unwrap();
        assert_eq!(thread.forked_from, Some(from));
        assert_eq!(thread.title, "Fix the tests");
        assert_eq!(thread.harness, HarnessId::new("other"));
    });
    let told = sessions.histories()[0].clone().unwrap();
    assert!(told.contains("On it"));

    let _second = listen(&draft, cx);
    let row = wait_for_bounds("source-thread", cx);
    cx.simulate_click(row.center(), Default::default());
    assert_eq!(events.take(), [ThreadViewEvent::OpenThread(source)]);
    setup.host.shutdown().await;
}

#[gpui::test]
async fn mermaid_code_shows_as_a_diagram_and_opens_in_the_viewer(cx: &mut TestAppContext) {
    let reply = "Before\n\n```mermaid\ngraph TD\nA[One] --> B[Two]\n```\n\n\
        ```mermaid\ngraph TD\nA[oops --> B\n```\n\nAfter";
    let setup = setup(FakeHarness::with_reply(reply).holding(), cx).await;
    let (setup, view, store, _, cx) = run_thread(setup, 2, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.condition(&store, |store, _| match &store.items()[1].kind {
        ItemKind::AssistantMessage { text } => text.ends_with("After"),
        _ => false,
    })
    .await;
    let item = store.read_with(cx, |store, _| store.items()[1].id);
    let diagram = |number: usize| &*format!("diagram-{item}-{number}").leak();
    let size = wait_for_bounds(diagram(0), cx).size;
    assert!(size.width > gpui::px(20.) && size.height > gpui::px(20.));
    settle(cx);
    assert!(cx.debug_bounds(diagram(1)).is_none(), "it isn't valid");

    let answer: &str = format!("answer-{item}").leak();
    let top = cx.debug_bounds(answer).unwrap().origin + gpui::point(gpui::px(4.), gpui::px(8.));
    cx.simulate_click(top, Default::default());
    cx.simulate_keystrokes(match cfg!(target_os = "macos") {
        true => "cmd-a cmd-c",
        false => "ctrl-a ctrl-c",
    });
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert!(copied.unwrap().contains("A[One] --> B[Two]"));

    let center = cx.debug_bounds(diagram(0)).unwrap().center();
    cx.simulate_click(center, Default::default());
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.viewed_image()), Some(0));
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn files_open_from_links_and_from_the_tools_rows(cx: &mut TestAppContext) {
    let read = protocol::ToolCall {
        name: "Read".into(),
        title: "Read".into(),
        tool: ToolKind::Read,
        input: serde_json::json!({ "file_path": "src/b.rs", "offset": 7 }),
        output: None,
    };
    let outside = protocol::ToolCall {
        input: serde_json::json!({ "file_path": "../b.rs" }),
        ..read.clone()
    };
    let harness = FakeHarness::with_reply("[the file](src/a.rs:42)")
        .calling(vec![read, outside])
        .holding();
    let (setup, view, store, _, cx) = running_thread(harness, 4, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            events.borrow_mut().push(event.clone())
        })
    });
    let ids: Vec<_> = store.read_with(cx, |store, _| {
        store.items().iter().map(|item| item.id).collect()
    });
    let file = |path: &str, line| ThreadViewEvent::OpenFile {
        path: path.into(),
        line: Some(line),
    };

    let answer = wait_for_bounds(format!("answer-{}", ids[3]).leak(), cx);
    let link = answer.origin + gpui::point(gpui::px(12.), gpui::px(8.));
    cx.simulate_click(link, Default::default());
    cx.run_until_parked();
    assert_eq!(events.take(), [file("src/a.rs", 42)]);

    let run = wait_for_bounds(format!("run-{}", ids[1]).leak(), cx);
    cx.simulate_click(run.center(), Default::default());
    cx.run_until_parked();
    let open = wait_for_bounds(format!("open-{}", ids[1]).leak(), cx);
    cx.simulate_click(open.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(events.take(), [file("src/b.rs", 7)]);
    assert!(
        cx.debug_bounds(format!("open-{}", ids[2]).leak()).is_none(),
        "it's outside of the project"
    );
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn code_is_a_link_only_once_its_file_is_there(cx: &mut TestAppContext) {
    let write = protocol::ToolCall {
        name: "Write".into(),
        title: "Write".into(),
        tool: ToolKind::Write,
        input: serde_json::json!({ "file_path": "later.rs", "content": "" }),
        output: None,
    };
    let harness = FakeHarness::with_reply("`view.rs:3`\n\n`later.rs`\n\n`lib.rs`\n\n`build`")
        .calling(vec![write]);
    let setup = setup(harness, cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let folder = setup.project.root.as_path().to_owned();
    for path in ["a/view.rs", "a/lib.rs", "b/lib.rs", "build"] {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    let project = setup.project.id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        let client = Client::local(cx);
        ThreadView::draft(client, project, FakeHarness::id(), false, window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(1400.)));
    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            if let ThreadViewEvent::OpenFile { .. } = event {
                events.borrow_mut().push(event.clone())
            }
        })
    });
    let say = |text: &str, cx: &mut VisualTestContext| {
        view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
    };
    say("First", cx);
    cx.condition(&view, |view, _| view.thread_id().is_some())
        .await;
    answered(&view, 3, cx).await;
    let answer = view.read_with(cx, |view, cx| view.store().unwrap().read(cx).items()[2].id);
    let answer: &'static str = format!("answer-{answer}").leak();
    // Each code is a paragraph of its own.
    let click = |line: usize, cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let origin = cx.debug_bounds(answer).unwrap().origin;
        let at = origin + gpui::point(gpui::px(12.), gpui::px(10. + 30. * line as f32));
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
        events.take()
    };
    let opens = |line: usize, cx: &mut VisualTestContext| {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(20) {
            let opened = click(line, cx);
            if !opened.is_empty() {
                return opened;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("line {line} never became a link");
    };
    let file = |path: &str, line| ThreadViewEvent::OpenFile {
        path: path.into(),
        line,
    };

    assert_eq!(opens(0, cx), [file("a/view.rs", Some(3))]);
    // Asked about together with the first: not there, two of them, and just a word.
    for line in 1..=3 {
        assert_eq!(click(line, cx), []);
    }

    std::fs::write(folder.join("later.rs"), "").unwrap();
    std::fs::remove_file(folder.join("a/view.rs")).unwrap();
    say("Second", cx);
    answered(&view, 6, cx).await;
    assert_eq!(opens(1, cx), [file("later.rs", None)]);
    assert_eq!(click(0, cx), [], "it's gone");
    setup.host.shutdown().await;
}
