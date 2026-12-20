mod common;

use std::{path::Path, process, time::Duration};

use common::*;
use host::{FakeHarness, Host, HostConfig, WorktreeConfig, WorktreeLocation};
use protocol::{
    Command, ErrorCode, FileRoot, HostEvent, HostMessage, Project, ProtocolError, RunConfig,
    Stream, Thread, ThreadId, ThreadStatus, Worktree, WorktreeBase, WorktreeOptions,
};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

// On `main`, with one commit.
fn repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(dir.path().join(".gitignore"), ".env*\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "one"]);
    dir
}

struct Setup {
    _dir: TempDir,
    root: TempDir,
    host: Host,
    client: Client,
    project: Project,
}

async fn setup() -> Setup {
    let (_dir, host) = start_with(|config| config.harness(FakeHarness::new()));
    let mut client = Client::connect(&host).await;
    let root = repo();
    let project = client.create_project(root.path()).await.unwrap();
    Setup {
        _dir,
        root,
        host,
        client,
        project,
    }
}

fn named(name: &str) -> WorktreeOptions {
    WorktreeOptions {
        prefix: "kune/".into(),
        name: Some(name.into()),
        ..WorktreeOptions::default()
    }
}

fn create(project: &Project, thread_id: ThreadId, options: Option<WorktreeOptions>) -> Command {
    Command::CreateThread {
        project_id: project.id,
        harness: FakeHarness::id(),
        title: None,
        worktree: true,
        config: RunConfig::default(),
        thread_id: Some(thread_id),
        worktree_options: options,
    }
}

impl Setup {
    async fn start(&mut self, options: WorktreeOptions) -> Result<Thread, ProtocolError> {
        let command = create(&self.project, ThreadId::generate(), Some(options));
        self.client.thread_request(command).await
    }

    async fn archive(&mut self, thread: &Thread) -> Thread {
        let command = Command::ArchiveThread {
            thread_id: thread.id,
            archived: true,
            remove_worktree: true,
        };
        self.client.thread_request(command).await.unwrap()
    }

    async fn rename(&mut self, thread: &Thread, name: &str) -> String {
        let command = Command::RenameWorktreeBranch {
            thread_id: thread.id,
            prefix: "kune/".into(),
            name: name.into(),
        };
        let thread = self.client.thread_request(command).await.unwrap();
        tree(&thread).branch.clone()
    }
}

fn tree(thread: &Thread) -> &Worktree {
    thread.worktree.as_ref().unwrap()
}

fn folder(thread: &Thread) -> &Path {
    tree(thread).path.as_path()
}

fn branch(dir: &Path) -> String {
    git(dir, &["symbolic-ref", "--short", "HEAD"])
}

#[tokio::test]
async fn a_thread_gets_a_worktree_on_a_branch_of_its_own() {
    let mut s = setup().await;
    let thread = s.start(named("Fix the login!")).await.unwrap();
    assert_eq!(tree(&thread).branch, "kune/fix-the-login");
    assert!(folder(&thread).starts_with(s._dir.path().join("worktrees")));
    assert!(folder(&thread).ends_with("fix-the-login"));
    assert_eq!(branch(folder(&thread)), "kune/fix-the-login");
    assert_eq!(branch(s.root.path()), "main");

    let second = s.start(named("fix the LOGIN")).await.unwrap();
    assert_eq!(tree(&second).branch, "kune/fix-the-login-2");
    assert!(folder(&second).ends_with("fix-the-login-2"));
    let unnamed = s.start(named("…")).await.unwrap();
    assert_eq!(tree(&unnamed).branch, "kune/thread");

    // The same request again, also while the first is still at it.
    let id = ThreadId::generate();
    let command = create(&s.project, id, Some(named("Again")));
    let mut other = Client::connect(&s.host).await;
    let (first, retried) = tokio::join!(
        s.client.thread_request(command.clone()),
        other.thread_request(command)
    );
    assert_eq!(first.unwrap(), retried.unwrap());
    let trees = git(s.root.path(), &["worktree", "list"]);
    assert_eq!(trees.lines().count(), 5);

    // Without options, the host's own.
    let command = create(&s.project, ThreadId::generate(), None);
    let plain = s.client.thread_request(command).await.unwrap();
    assert_eq!(tree(&plain).branch, "kune/new-thread");
    s.host.shutdown().await;
}

#[tokio::test]
async fn where_a_worktree_starts_and_what_comes_along() {
    let mut s = setup().await;
    let root = s.root.path().to_owned();
    git(&root, &["switch", "-q", "-c", "topic"]);
    std::fs::write(root.join("topic.txt"), "topic").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "topic"]);
    std::fs::write(root.join("new.txt"), "uncommitted").unwrap();
    std::fs::create_dir(root.join("web")).unwrap();
    std::fs::write(root.join("web/.env.local"), "KEY=1").unwrap();

    let current = s
        .start(WorktreeOptions {
            copy: vec![".env*".into()],
            ..named("current")
        })
        .await
        .unwrap();
    let has = |thread: &Thread, file: &str| folder(thread).join(file).exists();
    assert!(has(&current, "topic.txt") && has(&current, "web/.env.local"));
    assert!(!has(&current, "new.txt"));

    let mut default = named("default");
    default.base = WorktreeBase::Default;
    let default = s.start(default).await.unwrap();
    assert!(!has(&default, "topic.txt") && !has(&default, "web/.env.local"));

    let mut picked = named("picked");
    picked.base = WorktreeBase::Branch {
        name: "main".into(),
    };
    assert!(!has(&s.start(picked).await.unwrap(), "topic.txt"));

    let mut gone = named("gone");
    gone.base = WorktreeBase::Branch {
        name: "nope".into(),
    };
    let error = s.start(gone).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    assert_eq!(error.message, "That branch doesn’t exist anymore");
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_repository_without_commits_is_refused() {
    let (_dir, host) = start_with(|config| config.harness(FakeHarness::new()));
    let mut client = Client::connect(&host).await;
    let root = git_repo();
    let project = client.create_project(root.path()).await.unwrap();
    let command = create(&project, ThreadId::generate(), Some(named("x")));
    let error = client.thread_request(command).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    assert!(error.message.contains("none yet"), "{}", error.message);
    assert!(client.subscribe().await.threads.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn worktrees_can_go_beside_the_project() {
    let outer = tempfile::tempdir().unwrap();
    let root = outer.path().join("app");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let (_dir, host) = start_with(|config: HostConfig| {
        config
            .harness(FakeHarness::new())
            .worktrees(WorktreeConfig {
                location: WorktreeLocation::BesideProject,
                options: WorktreeOptions::default(),
            })
    });
    let mut client = Client::connect(&host).await;
    let project = client.create_project(&root).await.unwrap();
    let command = create(&project, ThreadId::generate(), Some(named("x")));
    let thread = client.thread_request(command).await.unwrap();
    assert!(same_dir(
        folder(&thread),
        &outer.path().join("app-worktrees/x")
    ));
    host.shutdown().await;
}

#[tokio::test]
async fn archiving_removes_a_clean_worktree_and_it_comes_back() {
    let mut s = setup().await;
    let thread = s.start(named("a")).await.unwrap();
    let path = folder(&thread).to_owned();
    // As an open tab does.
    let root = FileRoot {
        project_id: s.project.id,
        thread_id: Some(thread.id),
    };
    for stream in [Stream::Files { root }, Stream::Git { root }] {
        let since = None;
        let subscribe = protocol::ClientMessage::Subscribe { stream, since };
        s.client.send(subscribe).await;
    }
    while !matches!(s.client.next().await, HostMessage::GitHead { .. }) {}
    s.client.send_message(thread.id, "hi").await.unwrap();

    std::fs::write(path.join("new.txt"), "new").unwrap();
    s.archive(&thread).await;
    assert!(path.join("new.txt").exists(), "uncommitted work is kept");

    git(&path, &["add", "."]);
    git(&path, &["switch", "-q", "-c", "theirs"]);
    git(&path, &["commit", "-q", "-m", "new"]);
    s.archive(&thread).await;
    assert!(!path.exists());
    assert!(!path.parent().unwrap().exists(), "it was the last");
    let list = ["worktree", "list"];
    assert_eq!(git(s.root.path(), &list).lines().count(), 1);

    let back = s.client.archive_thread(thread.id, false).await.unwrap();
    assert_eq!(tree(&back).branch, "theirs");
    assert!(path.join("new.txt").exists());

    // Also when someone else deleted it.
    s.client
        .ok(Command::StopThread {
            thread_id: thread.id,
        })
        .await
        .unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    s.client
        .send_message(thread.id, "still there?")
        .await
        .unwrap();
    assert!(path.join("new.txt").exists());
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_removed_worktrees_folder_isnt_given_away() {
    let mut s = setup().await;
    let thread = s.start(named("fix")).await.unwrap();
    assert_eq!(s.rename(&thread, "Better").await, "kune/better");
    s.archive(&thread).await;
    assert!(!folder(&thread).exists());

    let second = s.start(named("fix")).await.unwrap();
    assert!(folder(&second).ends_with("fix-2"));
    s.client.archive_thread(thread.id, false).await.unwrap();
    assert_eq!(branch(folder(&thread)), "kune/better");
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_detached_worktree_is_kept() {
    let mut s = setup().await;
    let thread = s.start(named("a")).await.unwrap();
    git(folder(&thread), &["switch", "-q", "--detach"]);
    s.archive(&thread).await;
    assert!(folder(&thread).exists());
    s.host.shutdown().await;
}

#[tokio::test]
async fn a_branch_is_renamed_until_its_pushed_or_left() {
    let mut s = setup().await;
    let thread = s.start(named("hey can you")).await.unwrap();
    let path = folder(&thread).to_owned();
    git(s.root.path(), &["branch", "kune/fix-login"]);
    s.client.subscribe().await;

    assert_eq!(s.rename(&thread, "Fix login").await, "kune/fix-login-2");
    assert_eq!(branch(&path), "kune/fix-login-2");
    let HostEvent::ThreadUpdated(updated) = s.client.event().await else {
        panic!("expected the thread");
    };
    assert_eq!(tree(&updated).branch, "kune/fix-login-2");
    assert_eq!(folder(&updated), path, "the agent works there");
    assert_eq!(s.rename(&thread, "Fix login").await, "kune/fix-login-2");
    assert_eq!(s.rename(&thread, "!").await, "kune/fix-login-2");

    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]);
    let url = remote.path().to_string_lossy().into_owned();
    git(&path, &["remote", "add", "origin", &url]);
    git(&path, &["push", "-q", "origin", "kune/fix-login-2"]);
    assert_eq!(s.rename(&thread, "Other").await, "kune/fix-login-2");

    let second = s.start(named("second")).await.unwrap();
    git(folder(&second), &["switch", "-q", "-c", "mine"]);
    assert_eq!(s.rename(&second, "Other").await, "kune/second");
    assert_eq!(branch(folder(&second)), "mine");
    s.host.shutdown().await;
}

#[tokio::test]
async fn removing_a_project_takes_its_clean_worktrees() {
    let mut s = setup().await;
    let clean = s.start(named("clean")).await.unwrap();
    let dirty = s.start(named("dirty")).await.unwrap();
    std::fs::write(folder(&dirty).join("new.txt"), "new").unwrap();
    s.client.subscribe().await;
    s.client.send_message(clean.id, "hi").await.unwrap();
    statuses_until(&mut s.client, clean.id, ThreadStatus::Running).await;

    let project_id = s.project.id;
    s.client
        .ok(Command::RemoveProject { project_id })
        .await
        .unwrap();
    assert!(!folder(&clean).exists());
    assert!(folder(&dirty).join("new.txt").exists());
    let branches = git(s.root.path(), &["branch", "--list", "kune/*"]);
    assert_eq!(branches.lines().count(), 2);
    s.host.shutdown().await;
}

#[tokio::test]
async fn hiding_a_project_keeps_its_worktrees() {
    let mut s = setup().await;
    let thread = s.start(named("fix")).await.unwrap();
    let project_id = s.project.id;
    s.client
        .ok(Command::HideProject { project_id })
        .await
        .unwrap();
    assert!(folder(&thread).exists());

    s.client.create_project(s.root.path()).await.unwrap();
    assert_eq!(s.client.subscribe().await.threads, [thread]);
    s.host.shutdown().await;
}

#[tokio::test]
async fn new_settings_reach_the_next_worktree() {
    let mut s = setup().await;
    s.host.set_worktrees(WorktreeConfig {
        location: WorktreeLocation::BesideProject,
        options: WorktreeOptions {
            prefix: "max-".into(),
            ..WorktreeOptions::default()
        },
    });
    for _ in 0..100 {
        let command = create(&s.project, ThreadId::generate(), None);
        let thread = s.client.thread_request(command).await.unwrap();
        if tree(&thread).branch.starts_with("max-new-thread") {
            let beside = folder(&thread).parent().unwrap().to_owned();
            std::fs::remove_dir_all(beside).unwrap();
            return s.host.shutdown().await;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never changed");
}
