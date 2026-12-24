use std::{path::Path, sync::Arc};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, Hosts, ProjectRef, ThreadRef,
    Transport, TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{
    Bounds, ClipboardItem, Entity, Image, ImageFormat, InteractiveElement, IntoElement, Modifiers,
    MouseButton, ParentElement, Pixels, Render, ScrollDelta, ScrollEvent, Styled, TestAppContext,
    VisualTestContext, Window, div, point, px, size,
};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{ContentBlock, DeviceId, FileRoot, ItemKind, LineRange, ProjectId};
use settings::{DeviceSettings, SavedTab, Settings, SyncedSettings, TabsState};
use tempfile::TempDir;
use theme::Theme;
use thread_view::{DraftId, DraftKey, Drafts};
use workspace::{Location, Mention, TabBar, Workspace};

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct Root(Entity<Workspace>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(self.0.clone())
            .child(ui::toast_layer(cx))
    }
}

// This device's host and another, each with a project.
struct Setup {
    _dir: TempDir,
    hosts: [Arc<Host>; 2],
    local: ProjectRef,
    other: ProjectRef,
}

impl Setup {
    async fn shutdown(self) {
        for host in self.hosts {
            host.shutdown().await;
        }
    }
}

fn start_host(dir: &Path, harness: FakeHarness) -> (DeviceId, Arc<Host>) {
    std::fs::create_dir_all(dir).unwrap();
    let identity = Identity::load_or_create_in(dir).unwrap();
    let id = identity.id();
    let config = HostConfig::new(identity, dir.join("host.db")).harness(harness);
    (id, Arc::new(Host::start(config).unwrap()))
}

async fn setup(tabs: TabsState, cx: &mut TestAppContext) -> Setup {
    setup_with(tabs, || FakeHarness::with_reply("Done"), cx).await
}

async fn setup_with(
    tabs: TabsState,
    harness: impl Fn() -> FakeHarness,
    cx: &mut TestAppContext,
) -> Setup {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let (local_id, local) = start_host(&dir.path().join("local"), harness());
    let (other_id, other) = start_host(&dir.path().join("other"), harness());
    let info = ClientInfo {
        device_id: local_id,
        name: "test".into(),
        version: "0.0.0".into(),
    };
    cx.update(|cx| {
        let device = DeviceSettings {
            tabs,
            ..DeviceSettings::default()
        };
        let synced = SyncedSettings {
            default_harness: FakeHarness::id().to_string(),
            ..SyncedSettings::default()
        };
        settings::init_in_memory(synced, device, cx);
        cx.set_global(Theme::dark());
        ui::init(cx);
        let host = HostInfo {
            id: local_id,
            name: "This device".into(),
            local: true,
        };
        client::init(host, InProcessTransport(local.clone()), info, cx);
        let host = HostInfo {
            id: other_id,
            name: "Other".into(),
            local: false,
        };
        Hosts::global(cx).update(cx, |hosts, cx| {
            hosts.add(host, InProcessTransport(other.clone()), cx);
        });
    });

    let mut projects = Vec::new();
    for (host, name) in [(local_id, "local"), (other_id, "other")] {
        let client = cx.update(|cx| Client::for_host(host, cx).unwrap());
        let status = client.status();
        cx.condition(&status, |status, _| {
            matches!(status, ConnectionStatus::Connected { .. })
        })
        .await;
        let root = dir.path().join(format!("{name}-project"));
        std::fs::create_dir_all(&root).unwrap();
        let project = cx
            .update(|cx| client.create_project(root.as_path().into(), None, cx))
            .await
            .unwrap();
        let store = client.host_store();
        cx.condition(&store, |store, _| store.project(project.id).is_some())
            .await;
        projects.push(client.project_ref(project.id));
    }
    Setup {
        _dir: dir,
        hosts: [local, other],
        local: projects[0],
        other: projects[1],
    }
}

fn open_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let (root, cx) = cx.add_window_view(|window, cx| Root(Workspace::init(window, cx)));
    let workspace = root.read_with(cx, |root, _| root.0.clone());
    cx.run_until_parked();
    (workspace, cx)
}

async fn create_thread(project: ProjectRef, cx: &mut VisualTestContext) -> ThreadRef {
    let client = cx.update(|_, cx| Client::for_host(project.host, cx).unwrap());
    let thread = cx
        .update(|_, cx| {
            client.create_thread(
                project.project,
                FakeHarness::id(),
                None,
                None,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let store = client.host_store();
    cx.condition(&store, |store, _| store.thread(thread.id).is_some())
        .await;
    client.thread_ref(thread.id)
}

fn tab_hosts(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<DeviceId> {
    workspace.read_with(cx, |workspace, cx| {
        (workspace.tabs().iter())
            .map(|tab| tab.view().read(cx).client().host_id())
            .collect()
    })
}

// Any draft in the project, as `locations` gives it.
fn draft(project: ProjectRef) -> Location {
    let any = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    Location::Draft(project, any)
}

fn locations(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<Location> {
    workspace.read_with(cx, |workspace, cx| {
        (workspace.tabs().iter())
            .map(|tab| match tab.location(cx) {
                Location::Draft(project, _) => draft(project),
                location => location,
            })
            .collect()
    })
}

fn active_text(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_tab().unwrap().view().read(cx);
        view.composer_text(cx)
    })
}

#[gpui::test]
async fn drafts_stay_until_theyre_sent_or_discarded(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let (workspace, cx) = open_workspace(cx);
    let drafts = cx.update(|_, cx| Drafts::global(cx));
    let titles = |cx: &mut VisualTestContext| -> Vec<String> {
        drafts.read_with(cx, |drafts, _| {
            (drafts.new_threads().map(|draft| draft.title.to_string())).collect()
        })
    };
    let new_thread = |project: ProjectRef, cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.new_thread(project, window, cx)
        });
        cx.run_until_parked();
    };
    new_thread(setup.local, cx);
    assert_eq!(titles(cx), [""; 0], "a blank one isn't kept");
    cx.simulate_input("First idea");
    new_thread(setup.local, cx);
    assert_eq!(active_text(&workspace, cx), "");
    cx.simulate_input("Second idea");
    new_thread(setup.other, cx);
    assert_eq!(locations(&workspace, cx), [draft(setup.other)]);
    assert_eq!(titles(cx), ["Second idea", "First idea"]);

    let ids: Vec<DraftId> =
        drafts.read_with(cx, |drafts, _| drafts.new_threads().map(|d| d.id).collect());
    let open = |id: DraftId, new_tab: bool, cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_draft(id, new_tab, window, cx);
            workspace.focus_active(window, cx);
        });
        cx.run_until_parked();
    };
    open(ids[1], false, cx);
    assert_eq!(active_text(&workspace, cx), "First idea");
    open(ids[0], true, cx);
    cx.simulate_input(", longer");
    assert_eq!(titles(cx), ["Second idea, longer", "First idea"]);

    // As after a restart: new views, from the saved tabs.
    let (restored, cx) = open_workspace(cx);
    assert_eq!(
        locations(&restored, cx),
        [draft(setup.local), draft(setup.local)]
    );
    assert_eq!(active_text(&restored, cx), "Second idea, longer");

    let discard = |cx: &mut VisualTestContext| {
        restored.update_in(cx, |workspace, _, cx| workspace.discard_draft(ids[0], cx));
        draw_frames(cx);
        assert_eq!(active_text(&restored, cx), "");
        assert_eq!(titles(cx), ["First idea"]);
    };
    discard(cx);
    let undo = bounds("toast-action-0-0", cx).center();
    cx.simulate_click(undo, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(titles(cx), ["Second idea, longer", "First idea"]);
    assert_eq!(active_text(&restored, cx), "Second idea, longer");
    discard(cx);

    restored.update_in(cx, |workspace, window, cx| {
        workspace.open_draft(ids[1], false, window, cx);
        workspace.focus_active(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    let store = cx.update(|_, cx| Client::local(cx).host_store());
    cx.condition(&store, |store, _| store.all_threads().len() == 1)
        .await;
    cx.run_until_parked();
    assert_eq!(titles(cx), [""; 0], "sent");
    setup.shutdown().await;
}

#[gpui::test]
async fn without_projects_a_draft_waits_for_the_first(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    for project in [setup.local, setup.other] {
        let client = cx.update(|cx| Client::for_host(project.host, cx).unwrap());
        cx.update(|cx| client.remove_project(project.project, cx))
            .await
            .unwrap();
        cx.condition(&client.host_store(), |store, _| store.projects().is_empty())
            .await;
    }
    let (workspace, cx) = open_workspace(cx);
    let tab = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let tab = workspace.active_tab().unwrap();
            (tab.id(), tab.location(cx), tab.view().clone())
        })
    };
    let (id, location, view) = tab(cx);
    assert!(matches!(location, Location::NoProject(host, _) if host == setup.local.host));
    workspace.read_with(cx, |workspace, cx| assert!(!workspace.can_close(id, cx)));
    draw_frames(cx);
    bounds("composer-add-project", cx);

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_active(window, cx)
    });
    cx.simulate_input("First idea");
    assert!(!view.read_with(cx, |view, cx| view.can_send(cx)));
    cx.simulate_keystrokes("enter");
    assert_eq!(active_text(&workspace, cx), "First idea");
    let saved = cx.update(|_, cx| cx.device_settings().tabs.clone());
    assert_eq!(saved, TabsState::default());

    let client = cx.update(|_, cx| Client::for_host(setup.other.host, cx).unwrap());
    let root = setup._dir.path().join("other-project");
    let project = cx
        .update(|_, cx| client.create_project(root.as_path().into(), None, cx))
        .await
        .unwrap();
    let project = client.project_ref(project.id);
    cx.condition(&view, |view, cx| view.can_send(cx)).await;
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx), [draft(project)]);
    assert_eq!(tab(cx).2, view);
    assert_eq!(active_text(&workspace, cx), "First idea");
    workspace.read_with(cx, |workspace, cx| {
        assert!(!workspace.can_go_back(cx));
        assert!(workspace.active_draft(cx).is_some(), "it's kept now");
    });
    setup.shutdown().await;
}

#[gpui::test]
async fn a_threads_unsent_message_outlives_its_tab(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let thread = create_thread(setup.local, cx).await;
    let open = |cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_thread(thread, true, window, cx);
            workspace.focus_active(window, cx);
        });
        cx.run_until_parked();
    };
    let has = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| Drafts::global(cx).read(cx).has(DraftKey::Thread(thread)))
    };
    open(cx);
    cx.simulate_input("And then");
    assert!(has(cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.close_active_tab(window, cx)
    });
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx), [draft(setup.local)]);
    open(cx);
    assert_eq!(active_text(&workspace, cx), "And then");
    cx.simulate_keystrokes("enter");
    assert!(!has(cx));
    assert_eq!(active_text(&workspace, cx), "");
    setup.shutdown().await;
}

#[gpui::test]
async fn a_tab_talks_to_its_own_host(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    assert_eq!(locations(&workspace, cx), [draft(setup.local)]);

    let local_thread = create_thread(setup.local, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_thread(setup.other, window, cx);
        workspace.focus_active(window, cx);
    });
    assert_eq!(tab_hosts(&workspace, cx), [setup.other.host]);

    // Sent from the other host's draft, then the tab loses focus before the reply.
    cx.simulate_input("Hello other host");
    cx.simulate_keystrokes("enter");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(local_thread, true, window, cx)
    });

    let other = cx.update(|_, cx| Client::for_host(setup.other.host, cx).unwrap());
    let other_store = other.host_store();
    cx.condition(&other_store, |store, _| {
        store.threads(setup.other.project).active.len() == 1
    })
    .await;
    let local = cx.update(|_, cx| Client::local(cx));
    local.host_store().read_with(cx, |store, _| {
        let threads = store.threads(setup.local.project).active;
        assert_eq!(threads.len(), 1, "nothing went to this device's host");
        assert_eq!(threads[0].id, local_thread.thread);
    });
    let created = other_store.read_with(cx, |store, _| {
        other.thread_ref(store.threads(setup.other.project).active[0].id)
    });
    cx.run_until_parked();
    assert_eq!(
        locations(&workspace, cx),
        [Location::Thread(created), Location::Thread(local_thread)]
    );
    assert_eq!(
        tab_hosts(&workspace, cx),
        [setup.other.host, setup.local.host]
    );

    let saved = cx.update(|_, cx| cx.device_settings().tabs.open.clone());
    assert_eq!(
        saved,
        [
            SavedTab::Thread {
                thread_id: created.thread.to_string(),
                host_id: Some(setup.other.host.to_string()),
            },
            SavedTab::Thread {
                thread_id: local_thread.thread.to_string(),
                host_id: None,
            },
        ]
    );
    setup.shutdown().await;
}

#[gpui::test]
async fn a_host_closes_only_its_own_tabs(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let local_thread = create_thread(setup.local, cx).await;
    let other_thread = create_thread(setup.other, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(other_thread, true, window, cx);
        workspace.open_thread(local_thread, true, window, cx);
    });
    assert_eq!(
        locations(&workspace, cx),
        [
            draft(setup.local),
            Location::Thread(other_thread),
            Location::Thread(local_thread),
        ]
    );

    let other = cx.update(|_, cx| Client::for_host(setup.other.host, cx).unwrap());
    cx.update(|_, cx| other.remove_project(setup.other.project, cx))
        .await
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        locations(&workspace, cx),
        [draft(setup.local), Location::Thread(local_thread)]
    );
    setup.shutdown().await;
}

#[gpui::test]
async fn removing_a_host_closes_its_tabs(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let other_thread = create_thread(setup.other, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(other_thread, true, window, cx)
    });
    assert_eq!(
        tab_hosts(&workspace, cx),
        [setup.local.host, setup.other.host]
    );

    cx.update(|_, cx| {
        Hosts::global(cx).update(cx, |hosts, cx| hosts.remove(setup.other.host, cx));
    });
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx), [draft(setup.local)]);
    setup.shutdown().await;
}

#[gpui::test]
async fn restoring_keeps_known_hosts_tabs(cx: &mut TestAppContext) {
    // The hosts' IDs aren't known before they start, so the saved tabs go in afterwards.
    let setup = setup(TabsState::default(), cx).await;
    let unknown = DeviceId::generate();
    let tabs = TabsState {
        open: vec![
            SavedTab::Draft {
                project_id: setup.other.project.to_string(),
                draft_id: None,
                host_id: Some(setup.other.host.to_string()),
            },
            SavedTab::Draft {
                project_id: ProjectId::generate().to_string(),
                draft_id: None,
                host_id: Some(unknown.to_string()),
            },
            SavedTab::Draft {
                project_id: setup.local.project.to_string(),
                draft_id: None,
                host_id: None,
            },
        ],
        active: Some(0),
    };
    cx.update(|cx| cx.update_device_settings(|settings| settings.tabs = tabs));
    let (workspace, cx) = open_workspace(cx);
    assert_eq!(
        locations(&workspace, cx),
        [draft(setup.other), draft(setup.local)]
    );
    let active = workspace.read_with(cx, |workspace, _| workspace.active_index());
    assert_eq!(active, Some(0));
    setup.shutdown().await;
}

fn shown(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> (usize, Location) {
    workspace.read_with(cx, |workspace, cx| {
        let location = match workspace.active_location(cx).unwrap() {
            Location::Draft(project, _) => draft(project),
            location => location,
        };
        (workspace.active_index().unwrap(), location)
    })
}

fn go(back: bool, workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> (usize, Location) {
    workspace.update_in(cx, |workspace, window, cx| match back {
        true => {
            assert!(workspace.can_go_back(cx));
            workspace.go_back(window, cx)
        }
        false => {
            assert!(workspace.can_go_forward(cx));
            workspace.go_forward(window, cx)
        }
    });
    cx.run_until_parked();
    shown(workspace, cx)
}

#[gpui::test]
async fn back_and_forward_go_across_tabs(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let first = create_thread(setup.local, cx).await;
    let second = create_thread(setup.local, cx).await;
    let gone = create_thread(setup.other, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(first, false, window, cx);
        workspace.open_thread(second, true, window, cx);
        workspace.open_thread(gone, false, window, cx);
        // Open already, so this switches tabs.
        workspace.open_thread(first, false, window, cx);
        assert!(!workspace.can_go_forward(cx));
    });
    let seen = [
        (0, draft(setup.local)),
        (0, Location::Thread(first)),
        (1, Location::Thread(second)),
        (1, Location::Thread(gone)),
        (0, Location::Thread(first)),
    ];
    for before in seen[..4].iter().rev() {
        assert_eq!(go(true, &workspace, cx), *before);
    }
    workspace.read_with(cx, |workspace, cx| assert!(!workspace.can_go_back(cx)));
    for after in &seen[1..] {
        assert_eq!(go(false, &workspace, cx), *after);
    }
    workspace.read_with(cx, |workspace, cx| {
        assert!(!workspace.can_go_forward(cx));
        assert_eq!(workspace.tabs().len(), 2);
    });

    let other = cx.update(|_, cx| Client::for_host(setup.other.host, cx).unwrap());
    cx.update(|_, cx| other.remove_project(setup.other.project, cx))
        .await
        .unwrap();
    cx.run_until_parked();
    assert_eq!(shown(&workspace, cx), seen[4]);
    assert_eq!(locations(&workspace, cx), [seen[4].1], "its tab went too");
    assert_eq!(go(true, &workspace, cx), seen[0], "past what's gone");
    workspace.read_with(cx, |workspace, cx| assert!(!workspace.can_go_back(cx)));
    setup.shutdown().await;
}

#[gpui::test]
async fn back_skips_closed_tabs_until_they_reopen(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let first = create_thread(setup.local, cx).await;
    let second = create_thread(setup.local, cx).await;
    let third = create_thread(setup.local, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(first, false, window, cx);
        workspace.open_thread(second, true, window, cx);
        workspace.open_thread(third, false, window, cx);
        workspace.close_active_tab(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(shown(&workspace, cx), (0, Location::Thread(first)));
    assert_eq!(go(true, &workspace, cx), (0, draft(setup.local)));
    assert_eq!(go(false, &workspace, cx), (0, Location::Thread(first)));

    workspace.update_in(cx, |workspace, window, cx| workspace.reopen_tab(window, cx));
    cx.run_until_parked();
    assert_eq!(shown(&workspace, cx), (1, Location::Thread(third)));
    assert_eq!(go(true, &workspace, cx), (0, Location::Thread(first)));
    assert_eq!(go(false, &workspace, cx), (1, Location::Thread(third)));
    setup.shutdown().await;
}

#[gpui::test]
async fn back_leads_to_the_thread_a_draft_became(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let first = create_thread(setup.local, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_active(window, cx)
    });
    cx.simulate_input("Hello");
    cx.simulate_keystrokes("enter");
    // Left before the host has answered.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(first, false, window, cx)
    });
    let store = cx.update(|_, cx| Client::local(cx).host_store());
    cx.condition(&store, |store, _| store.all_threads().len() == 2)
        .await;
    cx.run_until_parked();
    let created = cx.update(|_, cx| {
        let client = Client::local(cx);
        let store = store.read(cx);
        let threads = store.threads(setup.local.project).active;
        let thread = threads.iter().find(|t| t.id != first.thread).unwrap();
        client.thread_ref(thread.id)
    });
    assert_eq!(go(true, &workspace, cx), (0, Location::Thread(created)));
    assert_eq!(go(false, &workspace, cx), (0, Location::Thread(first)));
    setup.shutdown().await;
}

#[gpui::test]
async fn back_and_forward_go_through_a_subagent(cx: &mut TestAppContext) {
    let found = ItemKind::AssistantMessage {
        text: "Found one".into(),
    };
    // Held open: a finished turn folds its work, the subagent's row too.
    let harness = || {
        FakeHarness::with_reply("Done")
            .holding()
            .delegating(vec![found.clone()])
    };
    let setup = setup_with(TabsState::default(), harness, cx).await;
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let thread = create_thread(setup.other, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(thread, false, window, cx);
        workspace.focus_active(window, cx);
    });
    cx.simulate_input("Look for it");
    cx.simulate_keystrokes("enter");
    let store = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.tabs()[0].view().read(cx);
        view.store().unwrap().clone()
    });
    // The reply too: it moves the subagent's row, and a click would miss it.
    cx.condition(&store, |store, _| {
        let replied = store.items().iter().any(
            |item| matches!(&item.kind, ItemKind::AssistantMessage { text } if text == "Done"),
        );
        replied && (store.subagents().first()).is_some_and(|state| !state.items.is_empty())
    })
    .await;
    cx.run_until_parked();
    let call = store.read_with(cx, |store, _| store.subagents()[0].subagent.call);

    let row: &'static str = format!("subagent-{call}").leak();
    let subagent = Location::Subagent(thread, call);
    let click = |selector: &'static str, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    };
    let view = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| {
            workspace.active_tab().unwrap().view().entity_id()
        })
    };
    let ways = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            (workspace.can_go_back(cx), workspace.can_go_forward(cx))
        })
    };
    let thread_view = view(&workspace, cx);
    let started_back = ways(&workspace, cx).0;

    click(row, cx);
    assert_eq!(locations(&workspace, cx), [subagent], "in the same tab");
    assert_eq!(ways(&workspace, cx), (true, false));

    workspace.update_in(cx, |workspace, window, cx| workspace.go_back(window, cx));
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx), [Location::Thread(thread)]);
    assert_eq!(view(&workspace, cx), thread_view, "as it was left");
    workspace.update_in(cx, |workspace, window, cx| workspace.go_forward(window, cx));
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx), [subagent]);

    for back in ["subagent-back", "breadcrumb-thread"] {
        click(back, cx);
        assert_eq!(locations(&workspace, cx), [Location::Thread(thread)]);
        assert_eq!(view(&workspace, cx), thread_view);
        assert_eq!(ways(&workspace, cx), (started_back, true), "a step back");
        click(row, cx);
    }
    // As the sidebar opens it.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(thread, false, window, cx)
    });
    assert_eq!(view(&workspace, cx), thread_view);
    cx.run_until_parked();
    click(row, cx);

    let saved = cx.update(|_, cx| cx.device_settings().tabs.clone());
    assert_eq!(
        saved.open,
        [SavedTab::Subagent {
            thread_id: thread.thread.to_string(),
            call_id: call.to_string(),
            host_id: Some(setup.other.host.to_string()),
        }]
    );
    let (restored, cx) = open_workspace(cx);
    assert_eq!(locations(&restored, cx), [subagent]);
    click("subagent-back", cx);
    assert_eq!(locations(&restored, cx), [Location::Thread(thread)]);
    restored.update_in(cx, |workspace, window, cx| workspace.go_back(window, cx));
    assert_eq!(locations(&restored, cx), [subagent]);

    let other = cx.update(|_, cx| Client::for_host(setup.other.host, cx).unwrap());
    cx.update(|_, cx| other.remove_project(setup.other.project, cx))
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(
        !locations(&restored, cx).contains(&subagent),
        "it goes with its thread"
    );
    setup.shutdown().await;
}

#[gpui::test]
async fn the_bar_steps_through_a_threads_subagents(cx: &mut TestAppContext) {
    let harness = || FakeHarness::with_reply("Done").delegating(Vec::new());
    let setup = setup_with(TabsState::default(), harness, cx).await;
    let (workspace, cx) = open_workspace(cx);
    let thread = create_thread(setup.local, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(thread, false, window, cx);
        workspace.focus_active(window, cx);
    });
    let store = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_tab().unwrap().view().read(cx);
        view.store().unwrap().clone()
    });
    for sent in 1..=2 {
        cx.simulate_input("Look for it");
        cx.simulate_keystrokes("enter");
        cx.condition(&store, |store, _| {
            store.subagents().len() == sent && store.active_turn().is_none()
        })
        .await;
        cx.run_until_parked();
        if sent == 1 {
            let only = store.read_with(cx, |store, _| store.subagents()[0].subagent.call);
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.open_subagent(thread, only, window, cx)
            });
            cx.run_until_parked();
            bounds("subagent-bar", cx);
            assert!(cx.debug_bounds("subagent-next").is_none(), "nowhere to go");
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.go_back(window, cx);
                workspace.focus_active(window, cx);
            });
            cx.run_until_parked();
        }
    }
    let [first, second] = store.read_with(cx, |store, _| {
        [0, 1].map(|ix| Location::Subagent(thread, store.subagents()[ix].subagent.call))
    });
    let Location::Subagent(_, call) = first else {
        unreachable!()
    };
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_subagent(thread, call, window, cx)
    });
    cx.run_until_parked();
    for (button, shown) in [
        ("subagent-previous", first),
        ("subagent-next", second),
        ("subagent-next", second),
        ("subagent-previous", first),
    ] {
        let at = bounds(button, cx).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(locations(&workspace, cx), [shown], "{button}");
    }
    setup.shutdown().await;
}

#[gpui::test]
async fn closed_tabs_reopen_where_they_were(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let first = create_thread(setup.local, cx).await;
    let second = create_thread(setup.local, cx).await;
    let gone = create_thread(setup.other, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(first, false, window, cx);
        workspace.open_thread(second, true, window, cx);
        workspace.open_thread(gone, true, window, cx);
        workspace.new_thread(setup.local, window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("Not sent yet");
    let all = locations(&workspace, cx);
    assert_eq!(all.len(), 4);
    let reopen = |cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| workspace.reopen_tab(window, cx));
        cx.run_until_parked();
    };

    workspace.update_in(cx, |workspace, window, cx| {
        let id = workspace.tabs()[0].id();
        workspace.close_tabs_to_right(id, window, cx);
        workspace.close_tab(id, window, cx);
    });
    cx.run_until_parked();
    let blank = draft(setup.local);
    assert_eq!(locations(&workspace, cx), [blank]);

    reopen(cx);
    assert_eq!(locations(&workspace, cx), [Location::Thread(first), blank]);
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.active_index(), Some(0));
        assert!(workspace.can_go_back(cx), "with its history");
    });
    reopen(cx);
    let threads = [Location::Thread(first), Location::Thread(second)];
    assert_eq!(locations(&workspace, cx), [threads[0], threads[1], blank]);

    // The next one's thread is gone, so the draft is up, beside the blank one.
    let other = cx.update(|_, cx| Client::for_host(setup.other.host, cx).unwrap());
    cx.update(|_, cx| other.remove_project(setup.other.project, cx))
        .await
        .unwrap();
    cx.run_until_parked();
    reopen(cx);
    assert_eq!(
        locations(&workspace, cx),
        [threads[0], threads[1], blank, blank]
    );
    workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_tab().unwrap().view().read(cx);
        assert_eq!(view.composer_text(cx), "Not sent yet");
        assert!(!workspace.can_reopen_tab(cx));
    });

    // A blank draft isn't worth reopening.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.close_tab(workspace.tabs()[0].id(), window, cx);
        workspace.open_thread(first, true, window, cx);
    });
    workspace.read_with(cx, |workspace, cx| {
        assert!(!workspace.can_reopen_tab(cx), "it's open again")
    });
    setup.shutdown().await;
}

#[gpui::test]
async fn the_composer_slides_between_tabs(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let thread = create_thread(setup.local, cx).await;
    let client = cx.update(|_, cx| Client::for_host(setup.local.host, cx).unwrap());
    let hello = vec![ContentBlock::Text { text: "Hi".into() }];
    cx.update(|_, cx| client.send_message(thread.thread, hello, None, false, false, cx))
        .await
        .unwrap();
    let store = cx
        .update(|_, cx| client.load_thread(thread.thread, cx))
        .await
        .unwrap();
    cx.condition(&store, |store, _| !store.items().is_empty())
        .await;

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_thread(setup.local, window, cx)
    });
    let middle = tops_until_still("composer-footer", cx);
    assert_eq!(middle.len(), 1, "the first one is just there: {middle:?}");

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(thread, true, window, cx)
    });
    let sinking = tops_until_still("composer-footer", cx);
    assert!(sinking.len() > 4, "{sinking:?}");
    assert!(sinking.is_sorted_by(|a, b| a < b), "{sinking:?}");
    assert!(sinking[0] >= middle[0], "{sinking:?}");

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.activate(0, window, cx)
    });
    let rising = tops_until_still("composer-footer", cx);
    assert!(rising.len() > 4, "{rising:?}");
    assert!(rising.is_sorted_by(|a, b| a > b), "{rising:?}");
    assert_eq!(rising.last(), middle.last());
    setup.shutdown().await;
}

// Draws frames until the motion is over; the tops `selector` had on the way.
fn tops_until_still(selector: &'static str, cx: &mut VisualTestContext) -> Vec<Pixels> {
    let mut tops = Vec::new();
    for _ in 0..80 {
        cx.run_until_parked();
        let top = cx.debug_bounds(selector).map(|bounds| bounds.top());
        if let Some(top) = top.filter(|top| tops.last() != Some(top)) {
            tops.push(top);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.update(|window, cx| window.simulate_next_frame(cx));
    }
    tops
}

struct Bar(Entity<Workspace>);

impl Render for Bar {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().w_full().h(px(40.)).flex().child(
            TabBar::new().end_slot(
                div()
                    .flex_none()
                    .size(px(28.))
                    .debug_selector(|| "end-slot".into()),
            ),
        )
    }
}

fn draw_frames(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
}

fn bounds(selector: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(selector).unwrap()
}

#[gpui::test]
async fn tabs_that_dont_fit_stay_reachable(cx: &mut TestAppContext) {
    const WIDTH: Pixels = px(500.);
    let setup = setup(TabsState::default(), cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let (bar, cx) = cx.add_window_view(|window, cx| {
        let workspace = Workspace::init(window, cx);
        cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
        Bar(workspace)
    });
    let workspace = bar.read_with(cx, |bar, _| bar.0.clone());
    cx.simulate_resize(size(px(2000.), px(300.)));
    cx.run_until_parked();
    for _ in 0..7 {
        let thread = create_thread(setup.local, cx).await;
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_thread(thread, true, window, cx)
        });
    }
    draw_frames(cx);
    assert!(bounds("tab-7", cx).right() <= bounds("end-slot", cx).left());
    assert!(cx.debug_bounds("tab-list").is_none(), "they all fit");

    cx.simulate_resize(size(WIDTH, px(300.)));
    draw_frames(cx);
    let end = bounds("end-slot", cx);
    let list = bounds("tab-list", cx);
    assert!(bounds("tab-7", cx).right() <= end.left(), "the active tab");
    assert!(bounds("tab-0", cx).right() < px(0.));
    assert!(end.right() <= list.left());
    assert!(WIDTH - list.right() >= px(48.), "space to drag the window");

    let mut order = locations(&workspace, cx);
    let from = bounds("tab-7", cx).center();
    let to = bounds("tab-5", cx).center() - point(px(10.), px(0.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        from - point(px(10.), px(0.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    draw_frames(cx);
    let dragged = order.remove(7);
    order.insert(5, dragged);
    assert_eq!(locations(&workspace, cx), order, "dropped while scrolled");

    let before = bounds("tab-7", cx);
    cx.simulate_event(ScrollEvent {
        position: before.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(120.))),
        ..Default::default()
    });
    draw_frames(cx);
    assert_eq!(bounds("tab-7", cx).left(), before.left() + px(120.));

    assert!(bounds("tab-0", cx).right() < px(0.));
    cx.simulate_click(list.center(), Modifiers::default());
    draw_frames(cx);
    cx.simulate_keystrokes("home enter");
    draw_frames(cx);
    let active = workspace.read_with(cx, |workspace, _| workspace.active_index());
    assert_eq!(active, Some(0), "picked from the tab list");
    assert!(bounds("tab-0", cx).left() >= px(0.));
    setup.shutdown().await;
}

fn until(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done(cx) {
        assert!(std::time::Instant::now() < deadline, "never settled");
        std::thread::sleep(std::time::Duration::from_millis(5));
        draw_frames(cx);
    }
}

#[gpui::test]
async fn the_pickers_side_card_moves_from_row_to_row(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    for name in ["second", "third", "fourth"] {
        let root = setup._dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        cx.update(|cx| Client::local(cx).create_project(root.as_path().into(), None, cx))
            .await
            .unwrap();
    }
    let store = cx.update(|cx| Client::local(cx).host_store());
    cx.condition(&store, |store, _| store.projects().len() == 4)
        .await;
    let (_workspace, cx) = open_workspace(cx);
    draw_frames(cx);
    let click = |selector, cx: &mut VisualTestContext| {
        let at = bounds(selector, cx).center();
        cx.simulate_click(at, Modifiers::default());
        draw_frames(cx);
    };
    click("project-picker-trigger", cx);
    // The motion runs on real time, so it's waited for frame by frame.
    let level = |side: &'static str, row: &'static str, cx: &mut VisualTestContext| {
        until(cx, |cx| {
            let mut top = |selector| cx.debug_bounds(selector).map(|bounds| bounds.top());
            top(side).is_some() && top(side) == top(row)
        });
    };
    until(cx, |cx| {
        cx.debug_bounds("project-picker-place-device").is_some()
    });
    click("project-picker-place-device", cx);
    level("project-picker-device-0", "project-picker-place-device", cx);
    let device = bounds("project-picker-side", cx);

    click("project-picker-place-project", cx);
    level(
        "project-picker-project-0",
        "project-picker-place-project",
        cx,
    );
    until(cx, |cx| {
        bounds("project-picker-side", cx).size.height == device.size.height + px(64.)
    });

    click("project-picker-place-project", cx);
    until(cx, |cx| cx.debug_bounds("project-picker-side").is_none());
    setup.shutdown().await;
}

#[gpui::test]
async fn a_draft_moves_to_another_host_with_what_it_holds(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let (workspace, cx) = open_workspace(cx);
    assert_eq!(locations(&workspace, cx), [draft(setup.local)]);
    let view = workspace.read_with(cx, |workspace, _| {
        workspace.active_tab().unwrap().view().clone()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_active(window, cx);
    });
    let png = b"not much of an image".to_vec();
    cx.update(|_, cx| {
        let image = Image::from_bytes(ImageFormat::Png, png.clone());
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
    });
    cx.dispatch_action(ui::Paste);
    cx.simulate_input("What's this?");
    cx.condition(&view, |view, cx| view.can_send(cx)).await;

    cx.run_until_parked();
    let chip = bounds("project-picker-trigger", cx);
    cx.simulate_click(chip.center(), Modifiers::default());
    draw_frames(cx);
    let place = bounds("project-picker-place-device", cx);
    cx.simulate_click(place.center(), Modifiers::default());
    draw_frames(cx);
    let device = bounds("project-picker-device-1", cx);
    cx.simulate_click(device.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx), [draft(setup.other)]);
    assert_eq!(tab_hosts(&workspace, cx), [setup.other.host]);
    let saved = cx.update(|_, cx| cx.device_settings().tabs.open.clone());
    let id = workspace.read_with(cx, |workspace, cx| workspace.active_draft(cx));
    assert_eq!(
        saved,
        [SavedTab::Draft {
            project_id: setup.other.project.to_string(),
            draft_id: id.map(|id| id.to_string()),
            host_id: Some(setup.other.host.to_string()),
        }]
    );

    cx.condition(&view, |view, cx| view.can_send(cx)).await;
    cx.simulate_keystrokes("escape");
    draw_frames(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_active(window, cx);
    });
    cx.simulate_keystrokes("enter");
    cx.condition(&view, |view, cx| {
        (view.store()).is_some_and(|store| !store.read(cx).items().is_empty())
    })
    .await;
    let content = view.read_with(cx, |view, cx| {
        match &view.store().unwrap().read(cx).items()[0].kind {
            ItemKind::UserMessage { content } => content.clone(),
            other => panic!("unexpected {other:?}"),
        }
    });
    let [
        ContentBlock::Text { text },
        ContentBlock::Attachment(attachment),
    ] = &content[..]
    else {
        panic!("unexpected {content:?}");
    };
    assert_eq!(text, "What's this?");
    let path = attachment.path.as_path();
    assert!(
        path.starts_with(setup._dir.path().join("other")),
        "{path:?}"
    );
    assert_eq!(std::fs::read(path).unwrap(), png);
    let local = cx.update(|_, cx| Client::local(cx));
    local.host_store().read_with(cx, |store, _| {
        assert!(store.threads(setup.local.project).active.is_empty());
    });
    setup.shutdown().await;
}

#[gpui::test]
async fn a_thread_continues_in_a_draft_of_its_own(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    cx.update(|cx| cx.set_reduce_motion(true));
    let (workspace, cx) = open_workspace(cx);
    let thread = create_thread(setup.local, cx).await;
    let continue_it = |cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.continue_thread(thread, None, window, cx)
        });
    };
    let client = cx.update(|_, cx| Client::for_host(thread.host, cx).unwrap());
    let store = cx.update(|_, cx| client.open_thread(thread.thread, cx));
    cx.condition(&store, |store, _| !store.is_loading()).await;
    let tabs = locations(&workspace, cx).len();
    continue_it(cx);
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx).len(), tabs, "nothing said yet");

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(thread, true, window, cx);
        workspace.focus_active(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("Hello");
    cx.simulate_keystrokes("enter");
    cx.condition(&store, |store, _| {
        store.items().len() == 2 && store.active_turn().is_none()
    })
    .await;
    let before = locations(&workspace, cx);
    continue_it(cx);
    cx.run_until_parked();
    let after = locations(&workspace, cx);
    assert_eq!(after, [&before[..], &[draft(setup.local)]].concat());
    let continues = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            !(workspace.active_tab().unwrap().view().read(cx)).is_blank(cx)
        })
    };
    assert!(continues(cx));
    let drafts = cx.update(|_, cx| Drafts::global(cx));
    drafts.read_with(cx, |drafts, _| {
        assert_eq!(drafts.new_threads().count(), 0, "nothing written on it")
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.close_active_tab(window, cx);
        workspace.reopen_tab(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(locations(&workspace, cx), after);
    assert!(continues(cx), "it still knows what it continues");

    cx.simulate_input("Go on");
    cx.simulate_keystrokes("enter");
    let host = client.host_store();
    cx.condition(&host, |store, _| {
        let threads = store.threads(setup.local.project).active;
        (threads.iter()).any(|t| {
            t.forked_from
                .is_some_and(|from| from.thread_id == thread.thread)
        })
    })
    .await;
    setup.shutdown().await;
}

#[gpui::test]
async fn files_go_into_the_chat_by_where_they_are(cx: &mut TestAppContext) {
    let setup = setup(TabsState::default(), cx).await;
    let (workspace, cx) = open_workspace(cx);
    let client = cx.update(|_, cx| Client::local(cx));
    let elsewhere = setup._dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let elsewhere = cx
        .update(|_, cx| client.create_project(elsewhere.as_path().into(), None, cx))
        .await
        .unwrap();
    let store = client.host_store();
    cx.condition(&store, |store, _| store.project(elsewhere.id).is_some())
        .await;
    let thread = create_thread(setup.local, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_thread(thread, false, window, cx);
        workspace.focus_active(window, cx);
    });
    cx.run_until_parked();
    let mention = |project: ProjectRef, cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            let file = Mention {
                client: Client::for_host(project.host, cx).unwrap(),
                root: FileRoot {
                    project_id: project.project,
                    thread_id: None,
                },
                path: "src/a.rs".into(),
                directory: false,
                lines: Some(LineRange { start: 4, end: 9 }),
            };
            workspace.mention(&file, window, cx);
        });
        cx.run_until_parked();
    };

    cx.simulate_input("Look at");
    mention(setup.local, cx);
    assert_eq!(active_text(&workspace, cx), "Look at @src/a.rs:4-9 ");
    // The caret is after it, with no second space.
    mention(client.project_ref(elsewhere.id), cx);
    let path = elsewhere.root.join("src/a.rs");
    let text = format!("Look at @src/a.rs:4-9 @{path}:4-9 ");
    assert_eq!(active_text(&workspace, cx), text);
    mention(setup.other, cx);
    assert_eq!(active_text(&workspace, cx), text, "it's on another device");

    cx.simulate_keystrokes("enter");
    let store = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_tab().unwrap().view().read(cx);
        view.store().unwrap().clone()
    });
    cx.condition(&store, |store, _| !store.items().is_empty())
        .await;
    let sent = store.read_with(cx, |store, _| store.items()[0].kind.clone());
    let lines = Some(LineRange { start: 4, end: 9 });
    let file = |path: &str| ContentBlock::FileRef {
        path: path.into(),
        lines,
    };
    let text = |text: &str| ContentBlock::Text { text: text.into() };
    assert_eq!(
        sent,
        ItemKind::UserMessage {
            content: vec![text("Look at "), file("src/a.rs"), text(" "), file(&path)],
        }
    );
    setup.shutdown().await;
}
