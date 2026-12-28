use protocol::{ContentBlock, GitStatus, TurnId};

use super::*;
use crate::changes::{ChangesView, Scope};

struct Setup {
    started: Started,
    view: Entity<ChangesView>,
}

// With a new chat of the only project in the active tab.
async fn setup(
    make: impl FnOnce(&Path),
    cx: &mut TestAppContext,
) -> (Setup, &mut VisualTestContext) {
    let started = start(make, cx).await;
    let project = started.project;
    let window = cx.add_window(|window, cx| {
        Workspace::init(window, cx).update(cx, |workspace, cx| {
            workspace.new_thread(project, window, cx);
        });
        ChangesView::new(window, cx)
    });
    let view = window.root(cx).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.simulate_resize(size(px(420.), px(600.)));
    cx.update(|window, _| window.activate_window());
    (Setup { started, view }, cx)
}

impl Setup {
    fn folder(&self) -> &Path {
        self.started.folder.path()
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.folder().join(name), text).unwrap();
    }

    async fn wait(&self, cx: &mut VisualTestContext, done: impl Fn(&ChangesView) -> bool) {
        for _ in 0..500 {
            cx.run_until_parked();
            if self.view.read_with(cx, |view, _| done(view)) {
                return;
            }
            cx.background_executor
                .timer(Duration::from_millis(50))
                .await;
            std::thread::sleep(Duration::from_millis(10));
        }
        let at = self.view.read_with(cx, |view, _| listed(view));
        panic!("never got there, still at {at:?}");
    }

    async fn lists(&self, expected: &[&str], cx: &mut VisualTestContext) {
        self.wait(cx, |view| {
            listed(view).is_ok_and(|listed| listed == expected)
        })
        .await;
    }

    async fn shows(&self, path: &str, expected: &str, cx: &mut VisualTestContext) {
        self.wait(cx, |view| {
            (view.open.get(path)).is_some_and(|open| match &open.diff {
                Loaded::Ready(diff) => lines(diff) == expected,
                Loaded::Failed(told) => told == expected,
                Loaded::Not => false,
            })
        })
        .await;
    }

    fn pick(&self, scope: Scope, cx: &mut VisualTestContext) {
        self.view.update(cx, |view, cx| view.pick(scope, cx));
    }
}

fn listed(view: &ChangesView) -> Result<Vec<String>, String> {
    match &view.files {
        Loaded::Not => Err("loading".into()),
        Loaded::Failed(told) => Err(told.to_string()),
        Loaded::Ready(found) => Ok((found.files.iter())
            .map(|file| {
                let status = match file.status {
                    GitStatus::New => "new",
                    GitStatus::Deleted => "deleted",
                    _ => "changed",
                };
                let lines = file.lines.map(|lines| (lines.added, lines.removed));
                let (added, removed) = lines.unwrap_or_default();
                format!("{status} {} +{added} -{removed}", file.path)
            })
            .collect()),
    }
}

fn lines(diff: &diff::Diff) -> String {
    let lines = diff.hunks().iter().flat_map(|hunk| &hunk.lines);
    let lines: Vec<String> = lines
        .map(|line| format!("{:?}", line.kind).to_lowercase() + " " + &line.text)
        .collect();
    lines.join("\n")
}

fn edited(folder: &Path) {
    two_branches(folder);
    fs::write(folder.join("a.txt"), "three\n").unwrap();
    fs::write(folder.join("c.txt"), "new\n").unwrap();
}

#[gpui::test]
async fn a_changed_file_opens_and_keeps_up(cx: &mut TestAppContext) {
    let (setup, cx) = setup(edited, cx).await;
    let both = ["changed a.txt +1 -1", "new c.txt +1 -0"];
    setup.lists(&both, cx).await;
    assert!(setup.view.read_with(cx, |view, _| view.open.is_empty()));
    click("change-0", MouseButton::Left, cx);
    setup.shows("a.txt", "removed two\nadded three", cx).await;

    setup.write("a.txt", "three\nfour\n");
    setup.write("b.txt", "b\n");
    let more = ["changed a.txt +2 -1", "new b.txt +1 -0", "new c.txt +1 -0"];
    setup.lists(&more, cx).await;
    let expected = "removed two\nadded three\nadded four";
    setup.shows("a.txt", expected, cx).await;

    git(setup.folder(), &["add", "."]);
    git(setup.folder(), &["commit", "-q", "-m", "third"]);
    setup.lists(&[], cx).await;
    assert!(setup.view.read_with(cx, |view, _| view.open.is_empty()));
}

#[gpui::test]
async fn turns_show_what_they_changed(cx: &mut TestAppContext) {
    let (setup, cx) = setup(two_branches, cx).await;
    setup.pick(Scope::LastTurn, cx);
    setup.lists(&[], cx).await;

    let client = setup.started.client.clone();
    let project = setup.started.project.project;
    let thread = cx.update(|_, cx| {
        client.create_thread(
            project,
            FakeHarness::id(),
            None,
            None,
            Default::default(),
            cx,
        )
    });
    let thread = thread.await.unwrap().id;
    cx.run_until_parked();
    let store = cx.update(|window, cx| {
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.open_thread(client.thread_ref(thread), false, window, cx);
        });
        client.open_thread(thread, cx)
    });

    let turn = async |change: &dyn Fn(), cx: &mut VisualTestContext| {
        let content = vec![ContentBlock::Text { text: "hi".into() }];
        let sent = cx.update(|_, cx| client.send_message(thread, content, None, false, false, cx));
        sent.await.unwrap();
        cx.condition(&store, |store, _| store.active_turn().is_some())
            .await;
        let id = store.read_with(cx, |store, _| store.active_turn().unwrap().turn_id);
        started(setup.folder(), id);
        change();
        let ended = cx.update(|_, cx| client.interrupt(thread, false, cx));
        ended.await.unwrap();
        cx.condition(&store, |store, _| {
            store.active_turn().is_none() && store.changes().contains_key(&id)
        })
        .await;
    };
    turn(&|| setup.write("a.txt", "agent\n"), cx).await;
    setup.lists(&["changed a.txt +1 -1"], cx).await;
    turn(&|| setup.write("new.txt", "agent\n"), cx).await;
    setup.lists(&["new new.txt +1 -0"], cx).await;
    click("change-0", MouseButton::Left, cx);
    setup.shows("new.txt", "added agent", cx).await;

    setup.pick(Scope::Chat, cx);
    let all = ["changed a.txt +1 -1", "new new.txt +1 -0"];
    setup.lists(&all, cx).await;
}

// Its checkpoint is kept just after the turn has started.
fn started(folder: &Path, turn: TurnId) {
    for _ in 0..500 {
        let refs = std::process::Command::new("git")
            .args(["for-each-ref", "--format=%(refname)", "refs/kune"])
            .current_dir(folder)
            .output()
            .unwrap();
        if String::from_utf8_lossy(&refs.stdout).contains(&format!("{turn}/start")) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("no checkpoint");
}
