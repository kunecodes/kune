use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use protocol::{FileRoot, GitBranch, GitHead, HostMessage, Reply, ThreadStatus, Timestamp};
use tokio::{sync::mpsc, task::JoinHandle};

use crate::{HostError, files, shared::Shared};

// Git replaces HEAD in a few steps.
const DEBOUNCE: Duration = Duration::from_millis(50);

pub(crate) enum Target {
    Local(String),
    Remote(String),
    New(String),
}

pub(crate) async fn list(root: &Path) -> Result<Reply, HostError> {
    let (found, default) = tokio::join!(git::branches(root), git::default_branch(root));
    let (head, found) = match found {
        Ok(found) => found,
        Err(git::GitError::Failed { .. }) if git::git_dir(root).await.is_err() => {
            return Ok(Reply::Branches {
                head: None,
                branches: Vec::new(),
                default: None,
            });
        }
        Err(error) => return Err(refused(error)),
    };
    let branches = (found.into_iter())
        .map(|branch| GitBranch {
            name: branch.name,
            remote: branch.remote,
            updated_at: Timestamp(branch.committed_at.saturating_mul(1000)),
            elsewhere: branch.elsewhere,
        })
        .collect();
    Ok(Reply::Branches {
        head: Some(wire(head)),
        branches,
        default,
    })
}

// The files change under whoever works there, so not while an agent does.
pub(crate) async fn switch(
    core: &Shared,
    root: FileRoot,
    target: Target,
) -> Result<Reply, HostError> {
    let path = files::root(core, root).await?;
    let folder = path.clone();
    let busy = core
        .with(move |core| {
            core.state.threads.iter().any(|thread| {
                let working = matches!(
                    thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingApproval
                );
                let runs_in = match &thread.worktree {
                    Some(tree) => Some(&tree.path),
                    None => (core.state.projects.iter())
                        .find(|project| project.id == thread.project_id)
                        .map(|project| &project.root),
                };
                working && runs_in.is_some_and(|dir| dir.as_path() == folder)
            })
        })
        .await?;
    if busy {
        return Err(HostError::InvalidState(
            "An agent is still working in this folder".into(),
        ));
    }
    match target {
        Target::Local(name) => git::switch(&path, &name).await,
        Target::Remote(name) => git::track(&path, &name).await,
        Target::New(name) => git::create(&path, &name).await,
    }
    .map_err(refused)?;
    // Agents read the branch as they start, so one started early knows the old one.
    core.with(move |core| core.warm.discard_project(root.project_id))
        .await?;
    Ok(Reply::Ok)
}

pub(crate) fn refused(error: git::GitError) -> HostError {
    tracing::info!(%error, "git refused");
    match error {
        git::GitError::BranchName(_) | git::GitError::CommitId(_) => {
            HostError::InvalidRequest(error.message())
        }
        _ => HostError::InvalidState(error.message()),
    }
}

pub(crate) fn wire(head: git::Head) -> GitHead {
    GitHead {
        branch: head.branch,
        commit: head.commit,
    }
}

// A connection's watch on one root's HEAD, and the commit it's at, sending `GitHead` until dropped.
pub(crate) struct HeadWatch(JoinHandle<()>);

impl Drop for HeadWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) async fn watch(
    core: &Shared,
    root: FileRoot,
    tx: mpsc::Sender<HostMessage>,
) -> Result<HeadWatch, HostError> {
    let path = files::root(core, root).await?;
    Ok(HeadWatch(tokio::spawn(follow(root, path, tx))))
}

async fn follow(root: FileRoot, path: PathBuf, tx: mpsc::Sender<HostMessage>) {
    let (events_tx, mut events) = mpsc::unbounded_channel();
    let mut watching: Option<(Option<PathBuf>, Option<RecommendedWatcher>)> = None;
    let mut sent = None;
    loop {
        let git_dir = git::git_dir(&path).await.ok();
        if watching.as_ref().map(|(dir, _)| dir) != Some(&git_dir) {
            // Outside a repository, for one to be made there.
            let (dir, name) = match &git_dir {
                Some(dir) => (dir.as_path(), "HEAD"),
                None => (path.as_path(), ".git"),
            };
            let watcher = watch_entry(dir, name, events_tx.clone())
                .inspect_err(|error| tracing::debug!(?dir, %error, "couldn't watch HEAD"))
                .ok();
            watching = Some((git_dir.clone(), watcher));
        }
        // Read once it's watched, so a switch in between isn't missed.
        let head = match git_dir {
            Some(_) => git::head(&path).await.ok().map(wire),
            None => None,
        };
        if sent.as_ref() != Some(&head) {
            sent = Some(head.clone());
            if tx.send(HostMessage::GitHead { root, head }).await.is_err() {
                return;
            }
        }
        if events.recv().await.is_none() {
            return;
        }
        tokio::time::sleep(DEBOUNCE).await;
        while events.try_recv().is_ok() {}
    }
}

fn watch_entry(
    dir: &Path,
    name: &'static str,
    changed: mpsc::UnboundedSender<()>,
) -> notify::Result<RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let relevant = match event {
            // Reading HEAD is an access too.
            Ok(event) => {
                !matches!(event.kind, EventKind::Access(_))
                    && (event.need_rescan()
                        || (event.paths.iter())
                            .filter_map(|path| path.file_name())
                            // A commit leaves HEAD as it is, on its branch, but locks it.
                            .any(|file| file == name || file == "HEAD.lock"))
            }
            Err(_) => true,
        };
        if relevant {
            let _ = changed.send(());
        }
    })?;
    watcher.watch(dir, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}
