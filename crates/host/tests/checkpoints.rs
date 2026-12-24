mod common;

use std::{path::Path, process, time::Duration};

use common::*;
use host::{FakeHarness, Host};
use protocol::{
    ChangesScope, Command, FileRoot, GitCommitFile, GitLines, GitStatus, Project, Reply, Thread,
    ThreadEvent, ThreadState, TurnChanges, TurnId,
};
use tempfile::TempDir;

struct Setup {
    _dir: TempDir,
    root: TempDir,
    host: Host,
    client: Client,
    project: Project,
    thread: Thread,
    state: ThreadState,
}

async fn setup(harness: FakeHarness) -> Setup {
    let (_dir, host) = start_with(|config| config.harness(harness));
    let mut client = Client::connect(&host).await;
    let root = git_repo();
    let project = client.create_project(root.path()).await.unwrap();
    let thread = (client.create_thread_with(project.id, FakeHarness::id(), None))
        .await
        .unwrap();
    client.subscribe_thread(thread.id, None).await;
    let state = client.thread_snapshot().await;
    Setup {
        _dir,
        root,
        host,
        client,
        project,
        thread,
        state,
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

impl Setup {
    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.root.path().join(name), text).unwrap();
    }

    async fn send(&mut self) -> TurnId {
        let sent = self.client.send_message(self.thread.id, "hi").await;
        sent.unwrap();
        let running = |state: &ThreadState| state.active_turn.is_some();
        self.client.follow(&mut self.state, running).await;
        self.state.active_turn.unwrap().turn_id
    }

    // The turn has ended for the client by then.
    async fn ended(&mut self) -> Vec<ThreadEvent> {
        let over = |state: &ThreadState| state.active_turn.is_none();
        self.client.follow(&mut self.state, over).await
    }

    async fn interrupt(&mut self, take_back: bool) -> Vec<ThreadEvent> {
        let command = Command::Interrupt {
            thread_id: self.thread.id,
            take_back,
        };
        self.client.ok(command).await.unwrap();
        self.ended().await
    }

    fn all(&self) -> Vec<String> {
        let args = [
            "for-each-ref",
            "--format=%(refname)",
            "refs/kune/checkpoints",
        ];
        let refs = git(self.root.path(), &args);
        refs.lines().map(str::to_owned).collect()
    }

    fn name(&self, turn: TurnId, which: &str) -> String {
        format!("refs/kune/checkpoints/{}/{turn}/{which}", self.thread.id)
    }

    fn changed(&self, from: &str, to: &str) -> String {
        let args = ["diff-tree", "-r", "--name-status", from, to];
        git(self.root.path(), &args).replace('\t', " ")
    }

    // Its start is kept just after the client hears of it.
    async fn started(&self, turn: TurnId) {
        let start = self.name(turn, "start");
        tokio::time::timeout(TIMEOUT, async {
            while !self.all().contains(&start) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("no checkpoint");
    }
}

#[tokio::test]
async fn turns_have_the_files_from_before_and_after_them() {
    let mut s = setup(FakeHarness::new().holding()).await;
    s.write("a.txt", "one");
    s.write("b.txt", "one");
    let first = s.send().await;
    s.started(first).await;
    s.write("a.txt", "agent");
    s.write("new.txt", "agent");
    s.interrupt(false).await;
    let (start, end) = (s.name(first, "start"), s.name(first, "end"));
    assert_eq!(s.changed(&start, &end), "M a.txt\nA new.txt");

    s.write("b.txt", "user");
    let second = s.send().await;
    s.started(second).await;
    std::fs::remove_file(s.root.path().join("new.txt")).unwrap();
    let stop = Command::StopThread {
        thread_id: s.thread.id,
    };
    s.client.ok(stop).await.unwrap();
    s.ended().await;
    let (start, last) = (s.name(second, "start"), s.name(second, "end"));
    assert_eq!(s.changed(&end, &start), "M b.txt", "the user's own");
    assert_eq!(s.changed(&start, &last), "D new.txt", "stopped, not ended");
    assert_eq!(git(s.root.path(), &["ls-files"]), "", "nothing is staged");

    let project_id = s.project.id;
    s.client
        .ok(Command::RemoveProject { project_id })
        .await
        .unwrap();
    assert!(s.all().is_empty());
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_message_taken_back_leaves_none() {
    let mut s = setup(FakeHarness::new().silent()).await;
    let turn = s.send().await;
    s.started(turn).await;
    s.interrupt(true).await;
    assert!(s.state.items.is_empty());
    assert!(s.state.changes.is_empty());
    assert!(s.all().is_empty());
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_turn_says_what_it_changed() {
    let mut s = setup(FakeHarness::new().holding()).await;
    s.write("a.txt", "one\ntwo\n");
    let first = s.send().await;
    s.started(first).await;
    s.write("a.txt", "one\n2\n3\n");
    s.write("new.txt", "new\n");
    let events = s.interrupt(false).await;
    let changes = TurnChanges {
        files: 2,
        added: 3,
        removed: 1,
    };
    let at = |wanted: fn(&ThreadEvent) -> bool| events.iter().position(wanted).unwrap();
    let changed = at(|event| matches!(event, ThreadEvent::TurnChanged { .. }));
    assert!(changed < at(|event| matches!(event, ThreadEvent::TurnCompleted { .. })));
    assert_eq!(s.state.changes[&first], changes);

    let second = s.send().await;
    s.started(second).await;
    s.interrupt(false).await;
    assert!(!s.state.changes.contains_key(&second), "nothing changed");

    // Later changes aren't the turn's.
    s.write("a.txt", "later");
    let thread_id = s.thread.id;
    let get = |turn_id| Command::GetTurnChanges { thread_id, turn_id };
    let file = |path: &str, status, added, removed| GitCommitFile {
        path: path.into(),
        from: None,
        status,
        lines: Some(GitLines { added, removed }),
    };
    assert_eq!(
        s.client.request(get(first)).await.unwrap(),
        Reply::TurnChanges {
            prefix: String::new(),
            files: vec![
                file("a.txt", GitStatus::Modified, 2, 1),
                file("new.txt", GitStatus::New, 1, 0),
            ],
            more: false,
        }
    );
    let read = Command::ReadTurnFile {
        thread_id,
        turn_id: first,
        path: "a.txt".into(),
        from: None,
    };
    assert_eq!(
        s.client.request(read).await.unwrap(),
        Reply::CommitFile {
            old: Some("one\ntwo\n".into()),
            new: Some("one\n2\n3\n".into()),
        }
    );
    let gone = s.client.request(get(TurnId::generate())).await.unwrap_err();
    assert_eq!(gone.message, "What this turn changed isn’t kept anymore");
    s.host.shutdown().await;
}

#[tokio::test]
async fn files_are_compared_with_the_last_commit_the_branch_and_turns() {
    let mut s = setup(FakeHarness::new().holding()).await;
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        self::git(s.root.path(), &[&who[..], args].concat())
    };
    git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
    git(&["config", "core.autocrlf", "true"]);
    s.write("a.txt", "one\r\ntwo\r\n");
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    git(&["switch", "-q", "-c", "feature"]);
    s.write("b.txt", "b\r\n");
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "two"]);

    let first = s.send().await;
    s.started(first).await;
    s.write("a.txt", "one\r\n2\r\n");
    s.interrupt(false).await;
    s.write("c.txt", "user\n");
    let second = s.send().await;
    s.started(second).await;
    s.write("a.txt", "1\r\n2\r\n");
    s.interrupt(false).await;

    let root = FileRoot {
        project_id: s.project.id,
        thread_id: Some(s.thread.id),
    };
    let turns = |first, last| ChangesScope::Turns {
        thread_id: s.thread.id,
        first,
        last,
    };
    let file = |path: &str, status, added, removed| GitCommitFile {
        path: path.into(),
        from: None,
        status,
        lines: Some(GitLines { added, removed }),
    };
    let new = |path: &str| file(path, GitStatus::New, 1, 0);
    let edited = |lines| file("a.txt", GitStatus::Modified, lines, lines);
    let text = |lines: [&str; 2]| Some(format!("{}\n{}\n", lines[0], lines[1]));
    let old = text(["one", "two"]);
    for (scope, files, base, before) in [
        (
            ChangesScope::Uncommitted,
            vec![edited(2), new("c.txt")],
            None,
            &old,
        ),
        (
            ChangesScope::Branch,
            vec![edited(2), new("b.txt"), new("c.txt")],
            Some("main"),
            &old,
        ),
        (
            turns(second, second),
            vec![edited(1)],
            None,
            &text(["one", "2"]),
        ),
        (
            turns(first, second),
            vec![edited(2), new("c.txt")],
            None,
            &old,
        ),
    ] {
        assert_eq!(
            s.client
                .request(Command::GetChangedFiles { root, scope })
                .await
                .unwrap(),
            Reply::ChangedFiles {
                prefix: String::new(),
                files,
                more: false,
                base: base.map(str::to_owned),
            },
            "{scope:?}"
        );
        let read = Command::ReadChangedFile {
            root,
            scope,
            path: "a.txt".into(),
            from: None,
        };
        assert_eq!(
            s.client.request(read).await.unwrap(),
            Reply::CommitFile {
                old: before.clone(),
                new: text(["1", "2"]),
            },
            "{scope:?}"
        );
    }

    std::fs::remove_file(s.root.path().join("a.txt")).unwrap();
    let read = |path: &str| Command::ReadChangedFile {
        root,
        scope: ChangesScope::Uncommitted,
        path: path.into(),
        from: None,
    };
    let gone = Reply::CommitFile { old, new: None };
    assert_eq!(s.client.request(read("a.txt")).await.unwrap(), gone);
    assert!(s.client.request(read("../a.txt")).await.is_err());
    s.host.shutdown().await;
}
