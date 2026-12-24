mod changes;

use std::{cell::Cell, fs, path::Path, rc::Rc, sync::Arc, time::Duration};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, ProjectRef, Transport,
    TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{
    Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, WindowHandle, point, px,
    size,
};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::GitTips;
use settings::{DeviceSettings, SyncedSettings};
use tempfile::TempDir;
use workspace::Workspace;

use crate::{
    HistoryEvent, HistoryView,
    view::{Loaded, Page},
};

struct InProcess(Arc<Host>);

impl Transport for InProcess {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct Started {
    dir: TempDir,
    folder: TempDir,
    client: Client,
    project: ProjectRef,
    host: Arc<Host>,
}

struct Setup {
    _dir: TempDir,
    folder: TempDir,
    project: ProjectRef,
    view: Entity<HistoryView>,
    _host: Arc<Host>,
}

fn git(folder: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(folder)
        .status()
        .unwrap();
    assert!(done.success(), "{args:?}");
}

fn commit(folder: &Path, file: &str, text: &str, message: &str) {
    fs::write(folder.join(file), text).unwrap();
    git(folder, &["add", "."]);
    git(folder, &["commit", "-q", "-m", message]);
}

// A host with one project, whose folder is made by `make`.
async fn start(make: impl FnOnce(&Path), cx: &mut TestAppContext) -> Started {
    // The host answers from its own threads.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    make(folder.path());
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
    let config =
        HostConfig::new(identity, dir.path().join("host.db")).harness(FakeHarness::new().holding());
    let host = Arc::new(Host::start(config).unwrap());
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        cx.set_global(theme::Theme::dark());
        ui::init(cx);
        keymap::init(cx);
        client::init(host_info, InProcess(host.clone()), info, cx);
    });
    let client = cx.update(|cx| Client::local(cx));
    cx.condition(&client.status(), |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    let path = folder.path().to_str().unwrap().into();
    let project = cx.update(|cx| client.create_project(path, None, cx));
    let project = client.project_ref(project.await.unwrap().id);
    Started {
        dir,
        folder,
        client,
        project,
        host,
    }
}

// Shows the only project.
async fn setup(
    make: impl FnOnce(&Path),
    cx: &mut TestAppContext,
) -> (Setup, &mut VisualTestContext) {
    let started = start(make, cx).await;
    let project = started.project;
    let window: WindowHandle<HistoryView> = cx.add_window(|window, cx| {
        Workspace::init(window, cx);
        HistoryView::new(window, cx)
    });
    let view = window.root(cx).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.simulate_resize(size(px(420.), px(600.)));
    view.update_in(cx, |view, window, cx| {
        window.activate_window();
        view.pick(Some(project), window, cx);
    });
    let setup = Setup {
        _dir: started.dir,
        folder: started.folder,
        project,
        view,
        _host: started.host,
    };
    (setup, cx)
}

async fn wait(setup: &Setup, cx: &mut VisualTestContext, done: impl Fn(&HistoryView) -> bool) {
    for _ in 0..500 {
        cx.run_until_parked();
        if setup.view.read_with(cx, |view, _| done(view)) {
            return;
        }
        cx.background_executor
            .timer(Duration::from_millis(50))
            .await;
        std::thread::sleep(Duration::from_millis(10));
    }
    let subjects = setup.view.read_with(cx, |view, _| listed(view));
    panic!("never got there, still at {subjects:?}");
}

// What's on screen: what was found, if there's a search.
fn listed(view: &HistoryView) -> Option<Vec<String>> {
    let repository = view.repository.as_ref()?;
    let log = repository.found.as_ref().unwrap_or(&repository.log);
    let commits = log.ready()?.commits.iter();
    Some(commits.map(|commit| commit.subject.clone()).collect())
}

async fn lists(setup: &Setup, expected: &[&str], cx: &mut VisualTestContext) {
    wait(setup, cx, |view| {
        listed(view).is_some_and(|listed| listed == expected)
    })
    .await;
}

fn click(selector: &'static str, button: MouseButton, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).expect(selector);
    let at = point(bounds.left() + px(60.), bounds.center().y);
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, button, Modifiers::default());
    cx.simulate_mouse_up(at, button, Modifiers::default());
    cx.run_until_parked();
}

fn two_branches(folder: &Path) {
    git(folder, &["init", "-q", "-b", "main"]);
    commit(folder, "a.txt", "one\n", "first");
    git(folder, &["checkout", "-q", "-b", "aside"]);
    commit(folder, "b.txt", "b\n", "on the side");
    git(folder, &["checkout", "-q", "main"]);
    commit(folder, "a.txt", "two\n", "second");
}

#[gpui::test]
async fn commits_are_listed_searched_and_by_branch(cx: &mut TestAppContext) {
    let (setup, cx) = setup(two_branches, cx).await;
    lists(&setup, &["second", "first"], cx).await;

    let input = setup.view.read_with(cx, |view, _| view.input.clone());
    let search = |text: &'static str, cx: &mut VisualTestContext| {
        input.update(cx, |input, cx| input.set_text(text, cx));
        setup.view.update(cx, |view, cx| view.search(cx));
    };
    search("fir", cx);
    lists(&setup, &["first"], cx).await;
    search("", cx);
    lists(&setup, &["second", "first"], cx).await;

    let pick = |tips: GitTips, cx: &mut VisualTestContext| {
        setup.view.update(cx, |view, cx| view.pick_tips(tips, cx));
    };
    let name = "aside".to_owned();
    pick(GitTips::Branch { name }, cx);
    lists(&setup, &["on the side", "first"], cx).await;
    pick(GitTips::All, cx);
    wait(&setup, cx, |view| {
        listed(view).is_some_and(|listed| listed.len() == 3)
    })
    .await;
}

#[gpui::test]
async fn the_pickers_light_up_under_the_pointer(cx: &mut TestAppContext) {
    let (setup, cx) = setup(two_branches, cx).await;
    lists(&setup, &["second", "first"], cx).await;
    wait(&setup, cx, |view| {
        !view.repository.as_ref().unwrap().is_loading()
    })
    .await;
    let drawn = Rc::new(Cell::new(0));
    let _drawn = cx.update(|_, cx| {
        let drawn = drawn.clone();
        cx.observe(&setup.view, move |_, _| drawn.set(drawn.get() + 1))
    });
    let move_to = |at, cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.run_until_parked();
        drawn.take()
    };
    for picker in ["project-picker", "branch-picker"] {
        move_to(point(px(1.), px(1.)), cx);
        let bounds = cx.debug_bounds(picker).expect(picker);
        assert!(move_to(bounds.center(), cx) > 0, "{picker}");
    }
}

#[gpui::test]
async fn a_new_commit_shows_up(cx: &mut TestAppContext) {
    let (setup, cx) = setup(two_branches, cx).await;
    lists(&setup, &["second", "first"], cx).await;
    commit(setup.folder.path(), "a.txt", "three\n", "third");
    setup.view.update(cx, |view, cx| view.refresh(cx));
    lists(&setup, &["third", "second", "first"], cx).await;
}

#[gpui::test]
async fn a_commit_opens_with_its_changes(cx: &mut TestAppContext) {
    let (setup, cx) = setup(two_branches, cx).await;
    lists(&setup, &["second", "first"], cx).await;
    click("commit-0", MouseButton::Left, cx);
    wait(&setup, cx, |view| {
        let details = view.details.as_ref();
        details.is_some_and(|details| details.loaded.ready().is_some())
    })
    .await;
    click("file-0", MouseButton::Left, cx);
    wait(&setup, cx, |view| {
        let open = view.details.as_ref().and_then(|found| found.open.get(&0));
        open.is_some_and(|open| match &open.diff {
            Loaded::Ready(diff) => !diff.hunks().is_empty(),
            Loaded::Failed(error) => panic!("{error}"),
            Loaded::Not => false,
        })
    })
    .await;
    cx.simulate_keystrokes("escape");
    let page = setup.view.read_with(cx, |view, _| view.page);
    assert_eq!(page, Page::Commits);
}

#[gpui::test]
async fn a_commit_can_be_asked_about(cx: &mut TestAppContext) {
    let (setup, cx) = setup(two_branches, cx).await;
    lists(&setup, &["second", "first"], cx).await;
    let mut events = cx.events(&setup.view);
    click("commit-1", MouseButton::Right, cx);
    let marked = (setup.view).read_with(cx, |view, _| view.menu_for.clone());
    assert!(marked.is_some(), "its menu is open");
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let Ok(HistoryEvent::Ask(ask)) = events.try_recv() else {
        panic!("nothing asked");
    };
    assert_eq!(ask.project, setup.project);
    assert!(ask.text.contains("“first”"), "{}", ask.text);
}

#[gpui::test]
async fn every_project_is_in_the_overview(cx: &mut TestAppContext) {
    let (setup, cx) = setup(two_branches, cx).await;
    setup.view.update_in(cx, |view, window, cx| {
        view.show(Page::Repositories, window, cx)
    });
    wait(&setup, cx, |view| {
        let known = view.overview.get(&setup.project);
        known.is_some_and(|known| match known {
            Loaded::Ready(Some(repository)) => {
                let last = repository.last_commit.as_ref().unwrap();
                last.subject == "second" && repository.weeks.last() == Some(&2)
            }
            _ => false,
        })
    })
    .await;
}

#[gpui::test]
async fn a_folder_without_git_says_so(cx: &mut TestAppContext) {
    let (setup, cx) = setup(|_| {}, cx).await;
    wait(&setup, cx, |view| {
        let repository = view.repository.as_ref().unwrap();
        matches!(repository.info, Loaded::Ready(None))
    })
    .await;
}
