use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use protocol::{
    HostEvent, HostPath, Project, ProjectId, Reply, Thread, ThreadId, Worktree, WorktreeBase,
    WorktreeOptions,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::{HostError, branches::refused, shared::Shared};

const MOVE_TRIES: usize = 20;
const MOVE_RETRY: Duration = Duration::from_millis(50);

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WorktreeConfig {
    pub location: WorktreeLocation,
    // For threads that come without options of their own: those agents start.
    pub options: WorktreeOptions,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WorktreeLocation {
    // In a folder per project in this one.
    Folder(PathBuf),
    // In `<project>-worktrees`, next to the project's folder.
    BesideProject,
}

impl WorktreeLocation {
    fn folder(&self, project: &Path) -> PathBuf {
        let name = (project.file_name()).map_or("project".into(), |name| name.to_string_lossy());
        match self {
            Self::Folder(dir) => dir.join(&*name),
            Self::BesideProject => project.with_file_name(format!("{name}-worktrees")),
        }
    }
}

// One worktree is made, renamed or removed at a time: names are looked up before they're taken,
// and a retried `CreateThread` has to wait for the first.
#[derive(Clone, Default)]
pub(crate) struct WorktreeLock(Arc<Mutex<()>>);

pub(crate) async fn lock(core: &Shared) -> Result<OwnedMutexGuard<()>, HostError> {
    let lock = core.with(|core| core.worktree_lock.clone()).await?;
    Ok(lock.0.lock_owned().await)
}

// `from`: where the current branch is looked up, in any of the project's worktrees.
pub(crate) async fn create(
    core: &Shared,
    project: &Project,
    from: &Path,
    options: Option<WorktreeOptions>,
    title: &str,
) -> Result<Worktree, HostError> {
    let config = core.with(|core| core.worktrees.clone()).await?;
    let options = options.unwrap_or(config.options);
    let head = match git::head(from).await {
        Ok(head) => head,
        Err(error @ git::GitError::Failed { .. }) if git::git_dir(from).await.is_ok() => {
            return Err(refused(error));
        }
        Err(git::GitError::Failed { .. }) => {
            return Err(HostError::InvalidState(
                "Worktrees need a Git repository, and this project isn’t one".into(),
            ));
        }
        Err(error) => return Err(refused(error)),
    };
    if head.commit.is_none() {
        return Err(HostError::InvalidState(
            "Worktrees start from a commit, and this repository has none yet".into(),
        ));
    }
    let base = match options.base {
        WorktreeBase::Branch { name } => name,
        WorktreeBase::Default => git::default_branch(from)
            .await
            .unwrap_or_else(|| "HEAD".into()),
        WorktreeBase::Current | WorktreeBase::Unknown => "HEAD".into(),
    };
    let root = project.root.as_path();
    let folder = config.location.folder(root);
    let taken = git::branch_names(from).await.map_err(refused)?;
    let slug = some_slug(options.name.as_deref().unwrap_or(title));
    // Folders that are gone included: they come back when their thread is unarchived, or its
    // hidden project added again.
    let used = core
        .with(|core| {
            let hidden = core.store.hidden_threads()?;
            let trees =
                (core.state.threads.iter().chain(&hidden)).filter_map(|t| t.worktree.as_ref());
            Ok::<_, HostError>(trees.map(|tree| tree.path.clone()).collect::<Vec<_>>())
        })
        .await??;
    let (branch, path) = (numbered(&slug))
        .map(|name| (format!("{}{name}", options.prefix), folder.join(name)))
        .find(|(branch, path)| {
            !is_taken(&taken, branch)
                && !path.exists()
                && !used.iter().any(|used| used.as_path() == path)
        })
        .expect("the numbers don't run out");
    fs::create_dir_all(&folder).map_err(|error| {
        HostError::InvalidState(format!("Couldn’t create {}: {error}", folder.display()))
    })?;
    (git::add_worktree(from, &path, &branch, &base).await).map_err(refused)?;
    tracing::info!(path = %path.display(), %branch, %base, "made a worktree");
    copy_ignored(root, &path, &options.copy).await;
    Ok(Worktree {
        path: HostPath::from(path.as_path()),
        branch,
    })
}

// For a thread that couldn't be stored: nothing is in it yet.
pub(crate) async fn undo(project: &Project, tree: &Worktree) {
    let root = project.root.as_path();
    let undone = async {
        delete_folder(root, tree.path.as_path()).await?;
        (git::delete_branch(root, &tree.branch).await).map_err(refused)
    };
    if let Err(error) = undone.await {
        tracing::warn!(path = %tree.path, %error, "couldn't undo a worktree");
    }
}

fn some_slug(text: &str) -> String {
    Some(git::slug(text))
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| "thread".into())
}

// `fix`, `fix-2`, `fix-3`…
fn numbered(slug: &str) -> impl Iterator<Item = String> {
    (1u32..).map(move |n| match n {
        1 => slug.to_owned(),
        n => format!("{slug}-{n}"),
    })
}

// Branches are files, which may not differ by case alone.
fn is_taken(taken: &[String], branch: &str) -> bool {
    let branch = branch.to_lowercase();
    taken.iter().any(|name| name.to_lowercase() == branch)
}

// The thread is worth starting without them.
async fn copy_ignored(root: &Path, tree: &Path, patterns: &[String]) {
    let files = match git::ignored_files(root, patterns).await {
        Ok(files) => files,
        Err(error) => {
            tracing::warn!(%error, "couldn't look for ignored files to copy");
            return;
        }
    };
    let (root, tree) = (root.to_owned(), tree.to_owned());
    let copied = tokio::task::spawn_blocking(move || {
        for file in files {
            if let Err(error) = copy(&root.join(&file), &tree.join(&file)) {
                tracing::warn!(file = %file.display(), %error, "couldn't copy a file to the worktree");
            }
        }
    });
    let _ = copied.await;
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() || !from.is_file() {
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(from, to).map(|_| ())
}

struct Found {
    thread: Thread,
    root: PathBuf,
    tree: Worktree,
}

async fn find(core: &Shared, thread_id: ThreadId) -> Result<Option<Found>, HostError> {
    core.with(move |core| {
        let thread = core.state.threads.iter().find(|t| t.id == thread_id)?;
        let project = (core.state.projects.iter()).find(|p| p.id == thread.project_id)?;
        Some(Found {
            thread: thread.clone(),
            root: project.root.as_path().to_owned(),
            tree: thread.worktree.clone()?,
        })
    })
    .await
}

// Before an agent runs there: the folder may have been removed, by Kune when the thread was
// archived or by the user.
pub(crate) async fn ensure(core: &Shared, thread_id: ThreadId) -> Result<(), HostError> {
    let missing = async || {
        let found = find(core, thread_id).await?;
        Ok::<_, HostError>(found.filter(|found| !found.tree.path.as_path().exists()))
    };
    if missing().await?.is_none() {
        return Ok(());
    }
    let _lock = lock(core).await?;
    let Some(Found { root, tree, .. }) = missing().await? else {
        return Ok(());
    };
    let path = tree.path.as_path();
    tracing::info!(%thread_id, path = %path.display(), "bringing a worktree back");
    (git::restore_worktree(&root, path, &tree.branch).await).map_err(refused)?;
    let copy = core
        .with(|core| core.worktrees.options.copy.clone())
        .await?;
    copy_ignored(&root, path, &copy).await;
    Ok(())
}

// Once its thread is archived. Kept if it has anything git doesn't, or another thread uses it.
pub(crate) async fn remove_archived(core: &Shared, thread_id: ThreadId) -> Result<(), HostError> {
    let _lock = lock(core).await?;
    let Some(Found { thread, root, tree }) = find(core, thread_id).await? else {
        return Ok(());
    };
    if !thread.archived || !tree.path.as_path().exists() {
        return Ok(());
    }
    let path = tree.path.clone();
    let used = core
        .with(move |core| {
            (core.state.threads.iter())
                .any(|t| !t.archived && t.worktree.as_ref().is_some_and(|t| t.path == path))
        })
        .await?;
    if used {
        return Ok(());
    }
    let branch = remove(core, &root, &tree).await?;
    // The agent may have switched to another, which it comes back on.
    record_branch(core, tree.path, branch).await
}

pub(crate) async fn of_project(
    core: &Shared,
    project_id: ProjectId,
) -> Result<Option<(PathBuf, Vec<ThreadId>, Vec<Worktree>)>, HostError> {
    core.with(move |core| {
        let project = core.state.projects.iter().find(|p| p.id == project_id)?;
        let mut ids = Vec::new();
        let mut trees: Vec<Worktree> = Vec::new();
        for thread in (core.state.threads.iter()).filter(|t| t.project_id == project_id) {
            let Some(tree) = &thread.worktree else {
                continue;
            };
            ids.push(thread.id);
            if !trees.iter().any(|known| known.path == tree.path) {
                trees.push(tree.clone());
            }
        }
        Some((project.root.as_path().to_owned(), ids, trees))
    })
    .await
}

pub(crate) async fn remove_all(core: &Shared, root: &Path, trees: Vec<Worktree>) {
    let Ok(_lock) = lock(core).await else {
        return;
    };
    for tree in trees {
        if !tree.path.as_path().exists() {
            continue;
        }
        if let Err(error) = remove(core, root, &tree).await {
            tracing::info!(path = %tree.path, %error, "kept a removed project's worktree");
        }
    }
}

// Answers with the branch it was on, which stays.
async fn remove(core: &Shared, root: &Path, tree: &Worktree) -> Result<String, HostError> {
    let path = tree.path.as_path();
    // Commits on no branch would be lost.
    let branch = (git::head(path).await.map_err(refused)?.branch)
        .ok_or_else(|| HostError::InvalidState("the worktree isn't on a branch".into()))?;
    if !git::is_clean(path).await.map_err(refused)? {
        return Err(HostError::InvalidState(
            "the worktree has uncommitted changes".into(),
        ));
    }
    let terminals = core.with(|core| core.terminals.clone()).await?;
    terminals.close_in(path).await;
    delete_folder(root, path).await?;
    tracing::info!(path = %path.display(), %branch, "removed a worktree");
    Ok(branch)
}

// Moved away first, which Windows refuses while a program still runs in it; deleting it in
// place (as git does) would leave half of it then.
async fn delete_folder(root: &Path, path: &Path) -> Result<(), HostError> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let doomed = path.with_file_name(format!(".{name}.removing"));
    let _ = fs::remove_dir_all(&doomed);
    // Our own git may be in it for a moment, as `HeadWatch` looks after a commit.
    let mut moved = fs::rename(path, &doomed);
    for _ in 1..MOVE_TRIES {
        if moved.is_ok() {
            break;
        }
        tokio::time::sleep(MOVE_RETRY).await;
        moved = fs::rename(path, &doomed);
    }
    moved.map_err(|error| {
        HostError::InvalidState(format!("{} is in use: {error}", path.display()))
    })?;
    if let Err(error) = git::forget_worktree(root, path).await {
        tracing::warn!(path = %path.display(), %error, "git still has a removed worktree");
    }
    let folder = path.parent().map(Path::to_owned);
    let deleted = tokio::task::spawn_blocking(move || {
        fs::remove_dir_all(&doomed)?;
        // The project's, if that was its last.
        if let Some(folder) = folder {
            let _ = fs::remove_dir(folder);
        }
        Ok::<_, io::Error>(())
    });
    if let Ok(Err(error)) = deleted.await {
        tracing::warn!(path = %path.display(), %error, "couldn't delete all of a worktree");
    }
    Ok(())
}

// Only while the branch is still the one Kune made, and nobody else may have it.
pub(crate) async fn rename(
    core: &Shared,
    thread_id: ThreadId,
    prefix: String,
    name: String,
) -> Result<Reply, HostError> {
    let _lock = lock(core).await?;
    let Found { thread, tree, .. } = (find(core, thread_id).await?)
        .ok_or_else(|| HostError::InvalidState(format!("{thread_id} has no worktree")))?;
    let slug = git::slug(&name);
    let path = tree.path.as_path();
    let current = git::head(path).await.map_err(refused)?.branch;
    let keep = slug.is_empty()
        || current.as_ref() != Some(&tree.branch)
        || (git::is_pushed(path, &tree.branch).await).map_err(refused)?;
    if keep {
        return Ok(Reply::Thread { thread });
    }
    let mut taken = git::branch_names(path).await.map_err(refused)?;
    taken.retain(|name| *name != tree.branch);
    let branch = (numbered(&slug))
        .map(|name| format!("{prefix}{name}"))
        .find(|branch| !is_taken(&taken, branch))
        .expect("the numbers don't run out");
    if branch != tree.branch {
        (git::rename_branch(path, &tree.branch, &branch).await).map_err(refused)?;
        record_branch(core, tree.path, branch).await?;
    }
    let thread = (find(core, thread_id).await?).map_or(thread, |found| found.thread);
    Ok(Reply::Thread { thread })
}

async fn record_branch(core: &Shared, path: HostPath, branch: String) -> Result<(), HostError> {
    core.with(move |core| {
        let changed: Vec<Thread> = (core.state.threads.iter())
            .filter_map(|thread| {
                let mut thread = thread.clone();
                let tree = thread.worktree.as_mut()?;
                if tree.path != path || tree.branch == branch {
                    return None;
                }
                tree.branch = branch.clone();
                Some(thread)
            })
            .collect();
        for thread in changed {
            core.store.put_thread(&thread)?;
            core.emit(HostEvent::ThreadUpdated(thread));
        }
        Ok(())
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_worktrees_go() {
        let project = Path::new("/src/kune");
        let kune = WorktreeLocation::Folder("/data/worktrees".into());
        assert_eq!(kune.folder(project), Path::new("/data/worktrees/kune"));
        assert_eq!(
            WorktreeLocation::BesideProject.folder(project),
            Path::new("/src/kune-worktrees")
        );
    }
}
