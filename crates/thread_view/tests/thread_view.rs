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
use gpui::{
    ClipboardItem, ExternalPaths, FileDropEvent, Image, ImageFormat, TestAppContext,
    VisualTestContext, point, px,
};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{
    Access, AttachmentKind, ClientMessage, Command, ContentBlock, DEFAULT_THREAD_TITLE, Effort,
    ForkedFrom, HarnessId, HostMessage, ItemKind, ItemStatus, MAX_ATTACHMENT, Project, RunConfig,
    Skill, SkillScope, ToolCall, ToolKind,
};
use settings::{DeviceSettings, FollowUp, Settings, SyncedSettings};
use tempfile::TempDir;
use theme::Theme;
use thread_view::{
    AllowApproval, AllowApprovalForSession, CycleAccess, DenyApproval, ThreadView, ThreadViewEvent,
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
    #[cfg(debug_assertions)]
    assert!(cx.debug_bounds("start-composer").is_none());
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

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_new_thread_lists_the_projects_newest_threads(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Sure"), cx).await;
    let project_id = setup.project.id;
    let mut threads = Vec::new();
    for _ in 0..4 {
        let thread = cx
            .update(|cx| {
                Client::local(cx).create_thread(
                    project_id,
                    FakeHarness::id(),
                    None,
                    None,
                    Default::default(),
                    cx,
                )
            })
            .await
            .unwrap();
        threads.push(thread.id);
        std::thread::sleep(Duration::from_millis(5));
    }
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
    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            events.borrow_mut().push(event.clone())
        })
    });
    let row = |ix: usize| -> &'static str { format!("recent-{}", threads[ix]).leak() };
    let newest = wait_for_bounds(row(3), cx);
    let oldest_shown = wait_for_bounds(row(1), cx);
    assert!(newest.top() < oldest_shown.top());
    assert!(cx.debug_bounds(row(0)).is_none(), "only the newest");

    cx.simulate_click(newest.center(), Default::default());
    cx.run_until_parked();
    let host = cx.update(|_, cx| Client::local(cx).host_id());
    assert_eq!(
        *events.borrow(),
        [ThreadViewEvent::OpenThread(client::ThreadRef {
            host,
            thread: threads[3],
        })]
    );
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

// Only lists what's open, which needs a system computer use works on.
#[cfg(windows)]
#[gpui::test]
async fn using_apps_is_asked_on_a_card_of_its_own(cx: &mut TestAppContext) {
    let harness = FakeHarness::new().holding();
    let sessions = harness.sessions();
    let (setup, _view, store, _, cx) = running_thread(harness, 2, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    setup
        .host
        .set_computer_use(Some(host::CursorLook::DARK.into()));
    let call =
        std::thread::spawn(move || sessions.call_tool("list_windows", serde_json::json!({})));
    cx.condition(&store, |store, _| store.pending_approvals().len() == 1)
        .await;
    settle(cx);
    assert!(cx.debug_bounds("approval-allow").is_none());
    let deny = cx.debug_bounds("apps-deny").unwrap();
    let allow = cx.debug_bounds("apps-allow").unwrap();
    let shelf = cx.debug_bounds("composer-shelf").unwrap();
    assert!(allow.left() >= deny.right());
    assert!(allow.right() < shelf.right() && allow.top() > shelf.top());

    cx.simulate_click(allow.center(), Default::default());
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    let result = call.join().unwrap();
    assert_ne!(result["isError"], true, "{result}");
    settle(cx);
    assert!(cx.debug_bounds("apps-allow").is_none());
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
async fn a_secret_is_saved_to_the_project_from_its_card(cx: &mut TestAppContext) {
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
    cx.write_to_clipboard(ClipboardItem::new_string("sk_test_1".into()));
    cx.simulate_keystrokes("secondary-v");
    assert!(cx.debug_bounds("secret-name").is_none());

    click("secret-keep", cx);
    settle(cx);
    let (keep, name) = (
        cx.debug_bounds("secret-keep").unwrap(),
        cx.debug_bounds("secret-name").unwrap(),
    );
    assert!(name.left() >= keep.right(), "on the same line");
    click("secret-use", cx);
    cx.condition(&store, |store, _| store.pending_approvals().is_empty())
        .await;
    let result = call.join().unwrap();
    assert_ne!(result["isError"], true, "{result}");
    let saved = std::fs::read_to_string(saved_file(&setup, "STRIPE_API_KEY")).unwrap();
    assert_eq!(saved, "sk_test_1");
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
    let name = cx.debug_bounds("secret-paste-name-0").unwrap();
    cx.simulate_click(name.center(), Default::default());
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
async fn reads_searches_and_commands_open_onto_their_cards(cx: &mut TestAppContext) {
    let call = |name: &str, tool, input, output: String| ToolCall {
        name: name.into(),
        title: String::new(),
        tool,
        input,
        output: Some(output),
    };
    let passes: String = (0..30).map(|n| format!("test a{n} ... ok\n")).collect();
    let calls = vec![
        call(
            "Read",
            ToolKind::Read,
            serde_json::json!({ "file_path": "src/a.rs" }),
            "    41\tfn a() {\n    42\t}\n".into(),
        ),
        call(
            "Grep",
            ToolKind::Search,
            serde_json::json!({ "pattern": "b" }),
            "src/a.rs:7:a(b)\nsrc/c.rs:9:b\n".into(),
        ),
        call(
            "Bash",
            ToolKind::Shell,
            serde_json::json!({ "command": "cargo test", "description": "Run the tests" }),
            format!("running 30 tests\n{passes}\ntest result: ok. 30 passed\n"),
        ),
    ];
    let harness = FakeHarness::with_reply("Working").calling(calls).holding();
    let (setup, view, store, thread_id, cx) = running_thread(harness, 5, cx).await;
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
    let click = |selector: String, cx: &mut VisualTestContext| {
        let bounds = wait_for_bounds(selector.leak(), cx);
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
    };
    let copy = |below: String, cx: &mut VisualTestContext| {
        let row = wait_for_bounds(below.leak(), cx);
        let code = gpui::point(row.center().x, row.bottom() + gpui::px(24.));
        cx.simulate_click(code, Default::default());
        cx.simulate_keystrokes(match cfg!(target_os = "macos") {
            true => "cmd-a cmd-c",
            false => "ctrl-a ctrl-c",
        });
        cx.read_from_clipboard().unwrap().text().unwrap()
    };

    click(format!("run-{}", ids[1]), cx);
    click(format!("tool-{}", ids[1]), cx);
    let copied = copy(format!("tool-{}", ids[1]), cx);
    assert!(copied.contains("fn a() {\n}"), "{copied}");
    click(format!("tool-{}", ids[1]), cx);

    // A row for the file and one per line found.
    click(format!("tool-{}", ids[2]), cx);
    click(format!("found-{}-3", ids[2]), cx);
    let place = ThreadViewEvent::OpenFile {
        path: "src/c.rs".into(),
        line: Some(9),
    };
    assert_eq!(events.take(), [place]);
    click(format!("tool-{}", ids[2]), cx);

    click(format!("tool-{}", ids[3]), cx);
    let folded: &str = format!("more-{}-1", ids[3]).leak();
    click(folded.to_owned(), cx);
    wait_for_bounds(format!("more-{}-0", ids[3]).leak(), cx);
    assert!(cx.debug_bounds(folded).is_none(), "the tests show");

    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

#[cfg(all(debug_assertions, windows))]
#[gpui::test]
async fn a_page_the_agent_made_opens_from_its_card(cx: &mut TestAppContext) {
    let call = |html: &str| ToolCall {
        name: "mcp__kune__render_html".into(),
        title: String::new(),
        tool: ToolKind::Other,
        input: serde_json::json!({ "title": " Build times ", "html": html }),
        output: None,
    };
    let harness = FakeHarness::with_reply("Working").calling(vec![call("<p>1")]);
    let setup = setup(harness, cx).await;
    let (setup, view, store, _, cx) = run_thread_until(setup, cx, |store| {
        store.active_turn().is_none() && store.items().len() >= 3
    })
    .await;
    let id = store.read_with(cx, |store, _| store.items()[1].id);
    let events = Rc::new(RefCell::new(Vec::new()));
    let _events = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&view, move |_, event: &ThreadViewEvent, _| {
            events.borrow_mut().push(event.clone())
        })
    });

    let card = wait_for_bounds(format!("shown-page-{id}").leak(), cx);
    cx.simulate_click(card.center(), Default::default());
    cx.run_until_parked();
    let page = html_page::Page {
        key: id.to_string().into(),
        title: "Build times".into(),
        html: "<p>1".into(),
    };
    assert_eq!(*events.borrow(), [ThreadViewEvent::OpenPage(page)]);
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_web_search_opens_onto_the_pages_it_found(cx: &mut TestAppContext) {
    let search = |site: &str| ToolCall {
        name: "WebSearch".into(),
        title: site.into(),
        tool: ToolKind::Search,
        input: serde_json::json!({ "query": site }),
        output: Some(format!(
            "Web search results for query: \"{site}\"\n\n\
            Links: [{{\"title\":\"A page\",\"url\":\"https://{site}/a\"}}]\n\n\
            It's about **{site}**.\n\n\nREMINDER: You MUST include the sources above."
        )),
    };
    let harness = FakeHarness::with_reply("Working")
        .holding()
        .calling(vec![search("one.test"), search("two.test")]);
    let (setup, _view, store, thread_id, cx) = running_thread(harness, 4, cx).await;
    let (first, second) =
        store.read_with(cx, |store, _| (store.items()[1].id, store.items()[2].id));
    cx.update(|_, cx| cx.set_reduce_motion(true));

    // Two searches in a row are one line.
    for row in [format!("run-{first}"), format!("tool-{second}")] {
        let row = wait_for_bounds(row.leak(), cx);
        cx.simulate_click(row.center(), Default::default());
        cx.run_until_parked();
    }
    let page = wait_for_bounds(format!("web-{second}-0").leak(), cx);
    let summary = gpui::point(page.center().x, page.bottom() + gpui::px(24.));
    cx.simulate_click(summary, Default::default());
    cx.simulate_keystrokes(match cfg!(target_os = "macos") {
        true => "cmd-a cmd-c",
        false => "ctrl-a ctrl-c",
    });
    let copied = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.contains("It's about two.test."), "{copied}");
    assert!(!copied.contains("REMINDER"), "{copied}");

    cx.simulate_click(page.center(), Default::default());
    assert_eq!(cx.opened_url().as_deref(), Some("https://two.test/a"));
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
    run_thread_until(setup, cx, |store| {
        let replied = match store.items().last().map(|item| &item.kind) {
            Some(ItemKind::AssistantMessage { text }) => !text.is_empty(),
            _ => false,
        };
        store.items().len() == items && store.active_turn().is_some() && replied
    })
    .await
}

async fn run_thread_until(
    setup: Setup,
    cx: &mut TestAppContext,
    ready: impl Fn(&client::ThreadStore) -> bool,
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
    wait_for_store(&store, cx, ready);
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

#[cfg(debug_assertions)]
fn click(selector: &'static str, cx: &mut VisualTestContext) {
    wait_for_bounds(selector, cx);
    settle(cx);
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, gpui::Modifiers::default());
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn an_unread_steered_message_can_be_removed_or_sent_at_once(cx: &mut TestAppContext) {
    let harness = FakeHarness::with_reply("Working").holding().reading_late();
    let (setup, _view, store, thread_id, cx) = running_thread(harness, 2, cx).await;
    cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        cx.update_settings(|settings| settings.follow_up = FollowUp::Steer);
    });
    for text in ["Second", "Third"] {
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        settle(cx);
    }
    wait_for_bounds("message-interrupt-1", cx);

    click("message-remove-0", cx);
    settle(cx);
    assert_eq!(user_texts(&store, cx), ["First"]);
    click("message-interrupt-1", cx);
    wait_for_store(&store, cx, |store| {
        store.items().len() == 4 && store.active_turn().is_some()
    });
    store.read_with(cx, |store, _| {
        assert_eq!(store.items()[1].status, ItemStatus::Interrupted);
    });
    assert_eq!(user_texts(&store, cx), ["First", "Third"]);

    interrupt(thread_id, cx).await;
    wait_for_store(&store, cx, |store| store.active_turn().is_none());
    settle(cx);
    assert_eq!(user_texts(&store, cx), ["First", "Third"]);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_queued_message_can_stop_the_turn_and_go_first(cx: &mut TestAppContext) {
    let (setup, view, store, thread_id, cx) = busy_thread(FollowUp::Queue, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    for text in ["Second", "Third"] {
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
    }
    let second = wait_for_bounds("message-waiting-0", cx);
    let third = wait_for_bounds("message-waiting-1", cx);
    let shelf = cx.debug_bounds("composer-shelf").unwrap();
    assert!(third.top() >= second.bottom() && third.bottom() < shelf.top());
    assert_eq!(shelf.size.height, px(0.), "they aren't on it");
    click("message-interrupt-1", cx);
    wait_for_store(&store, cx, |store| {
        store.items().len() == 4 && store.active_turn().is_some()
    });
    assert_eq!(user_texts(&store, cx), ["First", "Third"]);
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 1);
    wait_until_gone("message-waiting-1", cx);
    wait_for_bounds("message-waiting-0", cx);
    interrupt(thread_id, cx).await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn shortcuts_steer_or_send_the_first_queued_message(cx: &mut TestAppContext) {
    let (setup, view, store, thread_id, cx) = busy_thread(FollowUp::Queue, cx).await;
    cx.update(|_, cx| {
        keymap::init(cx);
        thread_view::init(cx);
    });
    for text in ["Second", "Third", "Fourth"] {
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
    }

    cx.simulate_keystrokes("secondary-shift-enter");
    cx.condition(&store, |store, _| store.items().len() == 3)
        .await;
    assert_eq!(user_texts(&store, cx), ["First", "Second"]);
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 2);
    settle(cx);

    cx.simulate_keystrokes("secondary-alt-enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 5 && store.active_turn().is_some()
    })
    .await;
    assert_eq!(user_texts(&store, cx), ["First", "Second", "Third"]);
    assert_eq!(view.read_with(cx, |view, _| view.queued()), 1);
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
async fn a_dropped_file_too_large_to_upload_goes_as_its_path(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("A video"), cx).await;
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
    let file = setup._dir.path().join("my clip.mp4");
    let created = std::fs::File::create(&file).unwrap();
    created.set_len(MAX_ATTACHMENT + 1).unwrap();

    view.update_in(cx, |view, window, cx| view.focus_composer(window, cx));
    cx.simulate_input("Look at");
    let size = cx.update(|window, _| window.viewport_size());
    let position = point(size.width / 2., size.height / 2.);
    // GPUI takes nothing as hovered after a key press until the mouse moves.
    cx.simulate_mouse_move(position, None, Default::default());
    let paths = ExternalPaths([file.clone()].into_iter().collect());
    cx.simulate_event(FileDropEvent::Entered { position, paths });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.condition(&view, |view, cx| view.can_send(cx)).await;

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
    assert_eq!(
        content,
        [
            ContentBlock::Text {
                text: "Look at ".into()
            },
            ContentBlock::FileRef {
                path: file.as_path().into(),
                lines: None
            },
        ]
    );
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
    // Its callers click on what the composer glides away from.
    cx.update(|cx| cx.set_reduce_motion(true));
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
    #[cfg(debug_assertions)]
    assert!(cx.debug_bounds("message-echo").is_some());

    let retry = cx.debug_bounds("unconfirmed-retry").unwrap();
    cx.simulate_click(retry.center(), Default::default());
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    cx.run_until_parked();
    assert!(cx.debug_bounds("unconfirmed-retry").is_none());
    assert!(cx.debug_bounds("message-echo").is_none());
    assert_eq!(user_messages(&store, cx), 1);
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn a_message_shows_before_the_thread_has_it_until_its_taken_back(cx: &mut TestAppContext) {
    let (setup, view, store, cx) = lossy_thread(Loss::Request, cx).await;
    assert_eq!(user_messages(&store, cx), 0);
    assert!(cx.debug_bounds("message-echo").is_some());

    let edit = cx.debug_bounds("unconfirmed-take-back").unwrap();
    cx.simulate_click(edit.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("message-echo").is_none());
    assert_eq!(composer_text(&view, cx), "Ship it");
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
    assert!(body.size.height > px(20.), "why the last check failed");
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

// A turn that left the server running, with the composer focused.
#[cfg(debug_assertions)]
async fn serving_thread(
    servers: usize,
    cx: &mut TestAppContext,
) -> (
    Setup,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    &mut VisualTestContext,
) {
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
    let (setup, view, store, thread_id, cx) = running_thread(harness, 3, cx).await;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    for started in 2..=servers {
        interrupt(thread_id, cx).await;
        cx.condition(&store, |store, _| store.active_turn().is_none())
            .await;
        cx.simulate_input("Again");
        cx.simulate_keystrokes("enter");
        cx.condition(&store, move |store, _| {
            store.background().len() == started && store.active_turn().is_some()
        })
        .await;
    }
    (setup, view, store, cx)
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn one_background_task_has_its_own_row_on_the_shelf(cx: &mut TestAppContext) {
    let (setup, view, store, cx) = serving_thread(1, cx).await;
    wait_for_bounds("background-task", cx);
    assert!(
        cx.debug_bounds("background-tasks").is_none(),
        "nothing to open"
    );
    cx.simulate_input("Next");
    let stop = wait_for_bounds("background-stop", cx);
    cx.simulate_click(stop.center(), Default::default());
    cx.condition(&store, |store, _| store.background().is_empty())
        .await;
    wait_until_gone("background-task", cx);
    wait_for_bounds("background-ended", cx);
    assert_eq!(composer_text(&view, cx), "Next");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_shelf_lists_background_work_once_opened(cx: &mut TestAppContext) {
    let (setup, view, store, cx) = serving_thread(2, cx).await;
    let row = wait_for_bounds("background-tasks", cx);
    assert!(cx.debug_bounds("background-row").is_none(), "starts closed");

    cx.simulate_input("Next");
    cx.simulate_click(row.center(), Default::default());
    let stop = wait_for_bounds("background-stop", cx);
    let raised = wait_for_bounds("background-tasks", cx);
    cx.simulate_click(raised.center(), Default::default());
    wait_until_gone("background-row", cx);
    cx.simulate_click(row.center(), Default::default());
    assert_eq!(wait_for_bounds("background-stop", cx), stop);

    cx.simulate_input(" one");
    assert_eq!(composer_text(&view, cx), "Next one", "it keeps the focus");
    cx.simulate_click(stop.center(), Default::default());
    cx.condition(&store, |store, _| store.background().len() == 1)
        .await;
    wait_until_gone("background-tasks", cx);
    wait_for_bounds("background-task", cx);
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

// Working on "First", with "Second" steered once it's sent.
async fn dictating_thread(
    model: voice::Model,
    cx: &mut TestAppContext,
) -> (
    Setup,
    voice::Fake,
    gpui::Entity<ThreadView>,
    gpui::Entity<client::ThreadStore>,
    &mut VisualTestContext,
) {
    let setup = setup(FakeHarness::with_reply("Working").holding(), cx).await;
    let fake = cx.update(|cx| {
        keymap::init(cx);
        thread_view::init(cx);
        cx.set_reduce_motion(true);
        voice::init_fake(model, cx)
    });
    let (setup, view, store, _, cx) = run_thread(setup, 2, cx).await;
    (setup, fake, view, store, cx)
}

#[cfg(debug_assertions)]
fn click_mic(cx: &mut VisualTestContext) {
    let mic = wait_for_bounds("composer-mic", cx);
    cx.simulate_click(mic.center(), Default::default());
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn dictation_goes_in_at_the_caret_as_one_step(cx: &mut TestAppContext) {
    let (setup, fake, view, _, cx) = dictating_thread(voice::Model::Ready, cx).await;
    let text = |view: &gpui::Entity<ThreadView>, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.read_with(cx, |view, cx| view.composer_text(cx))
    };
    let hear = |text: &str| fake.hear(voice::Heard::Text(text.into()));

    cx.simulate_input("Please now");
    cx.simulate_keystrokes("left left left left");
    let idle = wait_for_bounds("composer-mic", cx);
    click_mic(cx);
    assert!(fake.is_listening());
    let taken = wait_for_bounds("composer-mic", cx);
    assert_eq!(taken.right() - idle.left(), taken.size.width);
    assert_eq!(taken.size.width, px(62.));

    hear("Fixed");
    assert_eq!(text(&view, cx), "Please Fixed now");
    hear("Fix the");
    assert_eq!(text(&view, cx), "Please Fix the now");
    click_mic(cx);
    assert!(!fake.is_listening());
    fake.hear(voice::Heard::Done("Fix the test".into()));
    assert_eq!(text(&view, cx), "Please Fix the test now");
    assert_eq!(wait_for_bounds("composer-mic", cx), idle);

    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    });
    assert_eq!(text(&view, cx), "Please now");
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn enter_sends_once_the_last_words_are_there(cx: &mut TestAppContext) {
    let (setup, fake, view, store, cx) = dictating_thread(voice::Model::Ready, cx).await;
    let first = store.read_with(cx, |store, _| store.active_turn().unwrap().turn_id);
    click_mic(cx);
    fake.hear(voice::Heard::Text("And the".into()));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert!(!fake.is_listening());
    assert_eq!(user_texts(&store, cx), ["First"]);
    fake.hear(voice::Heard::Done("And the other one".into()));
    wait_for_store(&store, cx, |store| store.items().len() > 2);
    assert_eq!(user_texts(&store, cx), ["First", "And the other one"]);
    // Whatever `follow_up` says, which is to queue.
    store.read_with(cx, |store, _| {
        assert!(store.interrupted_turns().contains(&first))
    });
    view.read_with(cx, |view, cx| assert_eq!(view.composer_text(cx), ""));
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn typing_takes_over_and_escape_only_ends_dictation(cx: &mut TestAppContext) {
    let (setup, fake, view, store, cx) = dictating_thread(voice::Model::Ready, cx).await;
    click_mic(cx);
    fake.hear(voice::Heard::Text("Look at".into()));
    cx.run_until_parked();
    cx.simulate_input("!");
    assert!(!fake.is_listening());
    let text = view.read_with(cx, |view, cx| view.composer_text(cx));
    assert_eq!(text, "Look at!");

    click_mic(cx);
    assert!(fake.is_listening());
    cx.simulate_keystrokes("escape");
    assert!(!fake.is_listening());
    fake.hear(voice::Heard::Done(String::new()));
    cx.run_until_parked();
    store.read_with(cx, |store, _| assert!(store.active_turn().is_some()));
    view.read_with(cx, |view, _| assert!(!view.is_dictating()));

    click_mic(cx);
    fake.hear(voice::Heard::Failed(voice::VoiceError::NoMicrophone));
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert!(!view.is_dictating()));
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn without_a_speech_model_the_mic_opens_its_setting(cx: &mut TestAppContext) {
    let (setup, _, view, _, cx) = dictating_thread(voice::Model::Missing, cx).await;
    let asked = Rc::new(std::cell::Cell::new(0));
    cx.update(|_, cx| {
        let asked = asked.clone();
        cx.on_action(move |_: &thread_view::SetUpDictation, _| asked.set(asked.get() + 1));
    });
    click_mic(cx);
    assert_eq!(asked.get(), 1);
    view.read_with(cx, |view, _| assert!(!view.is_dictating()));
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
fn hold_mic(cx: &mut VisualTestContext) {
    let mic = wait_for_bounds("composer-mic", cx).center();
    cx.simulate_mouse_down(mic, gpui::MouseButton::Left, Default::default());
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    cx.simulate_mouse_up(mic, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn holding_the_mic_sends_at_each_pause(cx: &mut TestAppContext) {
    let (setup, fake, view, store, cx) = dictating_thread(voice::Model::Ready, cx).await;
    let said = |text: &str| voice::Heard::Said(voice::Said::Message(text.into()));

    click_mic(cx);
    assert!(fake.is_listening() && !fake.splits());
    hold_mic(cx);
    assert!(fake.is_listening() && fake.splits());
    // Stop stays in reach while the agent works.
    let mic = wait_for_bounds("composer-mic", cx);
    assert_eq!(mic.size.width, px(28.));
    wait_for_bounds("composer-voice", cx);

    fake.hear(voice::Heard::Text("And the".into()));
    cx.run_until_parked();
    let text = view.read_with(cx, |view, cx| view.composer_text(cx));
    assert_eq!(text, "And the");
    fake.hear(said("And the other one"));
    fake.hear(voice::Heard::Text("um".into()));
    fake.hear(voice::Heard::Said(voice::Said::Nothing));
    // Right after it: it interrupts that one too, rather than wait for it.
    fake.hear(said("Then this"));
    for _ in 0..500 {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if user_texts(&store, cx).len() == 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    store.read_with(cx, |store, _| {
        assert_eq!(store.interrupted_turns().len(), 2)
    });
    let sent = ["First", "And the other one", "Then this"];
    assert_eq!(user_texts(&store, cx), sent);
    view.read_with(cx, |view, cx| {
        assert!(view.is_in_voice_mode());
        assert_eq!(view.composer_text(cx), "");
    });

    fake.hear(voice::Heard::Text("One more".into()));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(fake.cuts(), 1);
    cx.simulate_keystrokes("escape");
    assert!(!fake.is_listening());
    fake.hear(voice::Heard::Done("One more thing".into()));
    cx.run_until_parked();
    let text = view.read_with(cx, |view, cx| view.composer_text(cx));
    assert_eq!(text, "One more thing");
    store.read_with(cx, |store, _| assert!(store.active_turn().is_some()));
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn saying_stop_stops_the_agent_and_sends_nothing(cx: &mut TestAppContext) {
    let (setup, fake, view, store, cx) = dictating_thread(voice::Model::Ready, cx).await;
    hold_mic(cx);
    fake.hear(voice::Heard::Text("Stop".into()));
    fake.hear(voice::Heard::Said(voice::Said::Stop));
    wait_for_store(&store, cx, |store| store.active_turn().is_none());
    assert_eq!(user_texts(&store, cx), ["First"]);
    view.read_with(cx, |view, cx| {
        assert!(view.is_in_voice_mode());
        assert_eq!(view.composer_text(cx), "");
    });

    // With nothing to stop, a word of it isn't a message either.
    fake.hear(voice::Heard::Said(voice::Said::Stop));
    cx.run_until_parked();
    assert_eq!(user_texts(&store, cx), ["First"]);

    let wide = wait_for_bounds("composer-mic", cx);
    assert_eq!(wide.size.width, px(62.));
    click_mic(cx);
    assert!(!fake.is_listening());
    setup.host.shutdown().await;
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn the_mic_button_can_be_turned_off(cx: &mut TestAppContext) {
    let (setup, _, _, _, cx) = dictating_thread(voice::Model::Ready, cx).await;
    wait_for_bounds("composer-mic", cx);
    cx.update(|_, cx| {
        cx.update_device_settings(|settings| settings.dictation = false);
        cx.refresh_windows();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-mic").is_none());
    setup.host.shutdown().await;
}
