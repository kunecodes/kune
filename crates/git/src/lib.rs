mod changes;
mod log;
mod snapshot;
mod worktree;

use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
};

use tokio::{io::AsyncWriteExt, process::Command};

pub use changes::{Base, base, changes_since, file_at};
pub use log::{
    Commit, CommitFile, Ref, RefKind, Repository, Tips, commit, file_in_commit, log, repository,
    search_log,
};
pub use snapshot::{drop_snapshots, file_in_snapshots, keep_snapshot, snapshot, snapshot_changes};
pub use worktree::{
    add_worktree, branch_names, default_branch, delete_branch, forget_worktree, ignored_files,
    is_clean, is_pushed, rename_branch, restore_worktree, slug,
};

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("failed to run git")]
    Spawn(#[source] io::Error),
    #[error("`git {args}` failed: {stderr}")]
    Failed { args: String, stderr: String },
    #[error("{0:?} isn't a branch name")]
    BranchName(String),
    #[error("{0:?} isn't a commit's ID")]
    CommitId(String),
    #[error("couldn't read or copy the repository's files")]
    Files(#[source] io::Error),
}

impl GitError {
    // What to tell the user, in one line: what to do about the usual refusals, or else the first
    // of git's own.
    pub fn message(&self) -> String {
        let Self::Failed { stderr, .. } = self else {
            return self.to_string();
        };
        if let Some(known) = known(stderr) {
            return known.to_owned();
        }
        let line = (stderr.lines().map(str::trim))
            .find(|line| !line.is_empty() && !line.starts_with("hint:"))
            .map(|line| {
                (line.strip_prefix("error: "))
                    .or_else(|| line.strip_prefix("fatal: "))
                    .unwrap_or(line)
            });
        let mut chars = line.unwrap_or("git failed").chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    }
}

fn known(stderr: &str) -> Option<&'static str> {
    const KNOWN: [(&str, &str); 13] = [
        (
            "local changes to the following files would be overwritten",
            "Commit or stash your changes first",
        ),
        (
            "untracked working tree files would be",
            "Commit or move your new files first",
        ),
        (
            "resolve your current index first",
            "Resolve the conflicts first",
        ),
        ("while merging", "Finish the merge first"),
        ("while rebasing", "Finish the rebase first"),
        ("while cherry-picking", "Finish the cherry-pick first"),
        ("while reverting", "Finish the revert first"),
        ("index.lock", "Git is busy in this folder, try again"),
        ("invalid reference", "That branch doesn’t exist anymore"),
        (
            "Needed a single revision",
            "That branch doesn’t exist anymore",
        ),
        (
            "already used by worktree",
            "That branch is open in another worktree",
        ),
        (
            "already checked out at",
            "That branch is open in another worktree",
        ),
        (
            "exists; cannot create",
            "That name clashes with another branch’s",
        ),
    ];
    (KNOWN.iter())
        .find(|(words, _)| stderr.contains(words))
        .map(|(_, message)| *message)
}

// Where HEAD is: on a branch (with no commit before the first one), or detached at a commit.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Head {
    pub branch: Option<String>,
    // Abbreviated.
    pub commit: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Branch {
    // With its remote, for a remote one: `origin/main`.
    pub name: String,
    pub remote: bool,
    // Its last commit, in Unix seconds.
    pub committed_at: i64,
    // Checked out in another worktree, where git won't let this one have it.
    pub elsewhere: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    New,
    Modified,
    Deleted,
}

pub async fn run(cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    let output = run_raw(cwd, args).await?;
    Ok(String::from_utf8_lossy(&output).trim().to_owned())
}

async fn run_raw(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    run_with(cwd, args, None, &[]).await
}

// With another index than the folder's own, and `input` on stdin.
async fn run_with(
    cwd: &Path,
    args: &[&str],
    index: Option<&Path>,
    input: &[u8],
) -> Result<Vec<u8>, GitError> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd).kill_on_drop(true);
    // There's no terminal to ask on.
    command.env("GIT_TERMINAL_PROMPT", "0");
    // `GitError::message` goes by git's English.
    command.env("LC_ALL", "C");
    // Without this, a GUI app spawning git flashes a console window.
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = if input.is_empty() {
        command.output().await
    } else {
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(GitError::Spawn)?;
        let stdin = child.stdin.take();
        let write = async move {
            if let Some(mut stdin) = stdin {
                // Fails if git gave up early, which its status tells.
                let _ = stdin.write_all(input).await;
                let _ = stdin.shutdown().await;
            }
        };
        tokio::join!(child.wait_with_output(), write).0
    };
    let output = output.map_err(GitError::Spawn)?;
    if !output.status.success() {
        return Err(GitError::Failed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(output.stdout)
}

async fn blocking<R: Send + 'static>(
    f: impl FnOnce() -> io::Result<R> + Send + 'static,
) -> Result<R, GitError> {
    let done = tokio::task::spawn_blocking(f).await;
    done.unwrap_or_else(|error| Err(io::Error::other(error)))
        .map_err(GitError::Files)
}

/// Fails with `Failed` if `path` isn't inside a work tree.
pub async fn toplevel(path: &Path) -> Result<PathBuf, GitError> {
    let toplevel = run(path, &["rev-parse", "--show-toplevel"]).await?;
    // Git prints `C:/a/b` on Windows; rebuilding from components gives native separators.
    Ok(Path::new(&toplevel).components().collect())
}

// Where HEAD is kept: `.git`, or a worktree's own folder under the main one's.
pub async fn git_dir(path: &Path) -> Result<PathBuf, GitError> {
    let dir = run(path, &["rev-parse", "--absolute-git-dir"]).await?;
    Ok(Path::new(&dir).components().collect())
}

pub async fn head(path: &Path) -> Result<Head, GitError> {
    // Not `--short`, which says `heads/x` when there's a tag `x` too.
    let branch = (run(path, &["symbolic-ref", "-q", "HEAD"]).await.ok())
        .and_then(|name| Some(name.strip_prefix("refs/heads/")?.to_owned()));
    let commit = run(path, &["rev-parse", "--short", "--verify", "HEAD"]).await;
    match (branch, commit) {
        (None, Err(error)) => Err(error),
        (branch, commit) => Ok(Head {
            branch,
            commit: commit.ok(),
        }),
    }
}

// The file `name` in `folder` as it is in the last commit. `None` if it isn't in it, there's none
// yet, or the folder isn't in a repository.
pub async fn committed(folder: &Path, name: &str) -> Result<Option<Vec<u8>>, GitError> {
    match run_raw(folder, &["cat-file", "blob", &format!("HEAD:./{name}")]).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(GitError::Failed { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

// What differs from the last commit in `folder`, staged or not, by paths relative to it with `/`
// between names. The new files git doesn't know yet come last. A repository inside it is one path.
pub async fn status(folder: &Path) -> Result<Vec<(String, Status)>, GitError> {
    // Git's paths are relative to the repository, which may start further up.
    let prefix = run(folder, &["rev-parse", "--show-prefix"]).await?;
    let args = [
        // Reading must not take the index's lock from an agent.
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--",
        ".",
    ];
    let listed = run_raw(folder, &args).await?;
    Ok((listed.split(|byte| *byte == 0))
        .filter_map(|entry| changed(&String::from_utf8_lossy(entry), &prefix))
        .collect())
}

// An entry is the index's letter, the folder's, a space and the path.
fn changed(entry: &str, prefix: &str) -> Option<(String, Status)> {
    let status = match entry.get(..2)? {
        // Added and gone again.
        "AD" => return None,
        "??" => Status::New,
        // Conflicts have an `A` or a `D` too.
        "AA" | "AU" | "UA" | "DD" | "DU" | "UD" => Status::Modified,
        letters if letters.starts_with('A') => Status::New,
        letters if letters.contains('D') => Status::Deleted,
        _ => Status::Modified,
    };
    let path = entry.get(3..)?.strip_prefix(prefix)?.trim_end_matches('/');
    (!path.is_empty()).then(|| (path.to_owned(), status))
}

// The local branches, then the remotes' that have no local one by their name; the latest commit
// first in both. A branch without a commit yet isn't one to git, so only `Head` has it.
pub async fn branches(path: &Path) -> Result<(Head, Vec<Branch>), GitError> {
    let head = head(path).await?;
    let format = "--format=%(refname)%00%(symref)%00%(committerdate:unix)%00%(worktreepath)";
    let args = [
        "for-each-ref",
        "--sort=-committerdate",
        format,
        "refs/heads",
        "refs/remotes",
    ];
    let refs = run(path, &args).await?;
    let (mut local, mut remote) = (Vec::new(), Vec::new());
    for line in refs.lines() {
        let mut fields = line.split('\0');
        let mut field = || fields.next().unwrap_or_default();
        let (name, symref, committed_at, worktree) = (field(), field(), field(), field());
        // `origin/HEAD` only points at another one.
        if !symref.is_empty() {
            continue;
        }
        let branch = |name: &str, remote| Branch {
            name: name.to_owned(),
            remote,
            committed_at: committed_at.parse().unwrap_or_default(),
            elsewhere: !worktree.is_empty() && head.branch.as_deref() != Some(name),
        };
        if let Some(name) = name.strip_prefix("refs/heads/") {
            local.push(branch(name, false));
        } else if let Some(name) = name.strip_prefix("refs/remotes/") {
            remote.push(branch(name, true));
        }
    }
    remote.retain(|branch| {
        let name = branch.name.split_once('/').map(|(_, name)| name);
        !local.iter().any(|local| Some(local.name.as_str()) == name)
    });
    local.extend(remote);
    Ok((head, local))
}

// Uncommitted changes come along; git refuses when they'd be overwritten.
pub async fn switch(path: &Path, branch: &str) -> Result<(), GitError> {
    let branch = checked(branch)?;
    run(path, &["switch", "--no-guess", branch]).await?;
    Ok(())
}

// To a new local branch that tracks `branch` (`origin/main`), named like it.
pub async fn track(path: &Path, branch: &str) -> Result<(), GitError> {
    let branch = checked(branch)?;
    run(path, &["switch", "--track", branch]).await?;
    Ok(())
}

// From where HEAD is, and switches to it.
pub async fn create(path: &Path, branch: &str) -> Result<(), GitError> {
    let branch = checked(branch)?;
    run(path, &["switch", "-c", branch]).await?;
    Ok(())
}

// Git would take a leading dash for an option; no branch can have one.
fn checked(branch: &str) -> Result<&str, GitError> {
    match branch.is_empty() || branch.starts_with('-') {
        true => Err(GitError::BranchName(branch.to_owned())),
        false => Ok(branch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finds_the_toplevel_from_a_subdirectory() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q"]).await.unwrap();
        let sub = dir.path().join("a").join("b");
        std::fs::create_dir_all(&sub).unwrap();
        let root = toplevel(&sub).await.unwrap();
        assert_eq!(
            root.canonicalize().unwrap(),
            dir.path().canonicalize().unwrap()
        );
        assert!(
            !root
                .to_string_lossy()
                .contains(if cfg!(windows) { '/' } else { '\\' })
        );
    }

    #[tokio::test]
    async fn outside_a_repo_fails() {
        let dir = tempfile::tempdir().unwrap();
        let error = toplevel(dir.path()).await.unwrap_err();
        assert!(matches!(error, GitError::Failed { .. }));
    }

    pub(crate) async fn git(dir: &Path, args: &[&str]) {
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        run(dir, &[&identity[..], args].concat()).await.unwrap();
    }

    // On `main`, with one commit.
    pub(crate) async fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]).await;
        git(dir.path(), &["config", "core.autocrlf", "false"]).await;
        // For what's run without `git`: a merge stops when git doesn't know who you are.
        git(dir.path(), &["config", "user.name", "t"]).await;
        git(dir.path(), &["config", "user.email", "t@example.com"]).await;
        std::fs::write(dir.path().join("a.txt"), "one").unwrap();
        git(dir.path(), &["add", "."]).await;
        git(dir.path(), &["commit", "-q", "-m", "one"]).await;
        dir
    }

    fn names(branches: &[Branch]) -> Vec<&str> {
        branches.iter().map(|branch| branch.name.as_str()).collect()
    }

    #[tokio::test]
    async fn head_on_a_branch_before_the_first_commit_and_detached() {
        let dir = tempfile::tempdir().unwrap();
        assert!(head(dir.path()).await.is_err());
        git(dir.path(), &["init", "-q", "-b", "start"]).await;
        let unborn = Head {
            branch: Some("start".into()),
            commit: None,
        };
        assert_eq!(head(dir.path()).await.unwrap(), unborn);
        assert_eq!(branches(dir.path()).await.unwrap(), (unborn, Vec::new()));

        let dir = repo().await;
        git(dir.path(), &["tag", "main"]).await;
        let on_main = head(dir.path()).await.unwrap();
        assert_eq!(on_main.branch.as_deref(), Some("main"));
        assert!(on_main.commit.is_some());
        git(dir.path(), &["switch", "-q", "--detach"]).await;
        let detached = head(dir.path()).await.unwrap();
        assert_eq!(detached.branch, None);
        assert_eq!(detached.commit, on_main.commit);
    }

    #[tokio::test]
    async fn creates_and_switches_branches() {
        let dir = repo().await;
        create(dir.path(), "feature/a").await.unwrap();
        let (head, found) = branches(dir.path()).await.unwrap();
        assert_eq!(head.branch.as_deref(), Some("feature/a"));
        assert_eq!(names(&found), ["feature/a", "main"]);
        assert!(found.iter().all(|b| !b.elsewhere && b.committed_at > 0));

        switch(dir.path(), "main").await.unwrap();
        assert!(switch(dir.path(), "nope").await.is_err());
        assert!(create(dir.path(), "main").await.is_err());
        for name in ["", "-", "--detach"] {
            let error = switch(dir.path(), name).await.unwrap_err();
            assert!(matches!(error, GitError::BranchName(_)), "{name:?}");
        }
        let (head, _) = branches(dir.path()).await.unwrap();
        assert_eq!(head.branch.as_deref(), Some("main"));
    }

    #[tokio::test]
    async fn changes_that_would_be_lost_stop_a_switch() {
        let dir = repo().await;
        create(dir.path(), "other").await.unwrap();
        std::fs::write(dir.path().join("a.txt"), "two").unwrap();
        git(dir.path(), &["commit", "-q", "-am", "two"]).await;
        std::fs::write(dir.path().join("a.txt"), "three").unwrap();
        let error = switch(dir.path(), "main").await.unwrap_err();
        assert_eq!(error.message(), "Commit or stash your changes first");
        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"three");
    }

    #[tokio::test]
    async fn refusals_are_told_in_a_line() {
        let dir = repo().await;
        let path = dir.path();
        create(path, "other").await.unwrap();
        std::fs::write(path.join("new.txt"), "theirs").unwrap();
        std::fs::write(path.join("a.txt"), "theirs").unwrap();
        git(path, &["add", "."]).await;
        git(path, &["commit", "-q", "-m", "two"]).await;
        switch(path, "main").await.unwrap();

        let told = |result: Result<(), GitError>| result.unwrap_err().message();
        assert_eq!(
            told(switch(path, "nope").await),
            "That branch doesn’t exist anymore"
        );
        assert_eq!(
            told(create(path, "other").await),
            "A branch named 'other' already exists"
        );
        assert_eq!(
            told(create(path, "other/one").await),
            "That name clashes with another branch’s"
        );
        assert_eq!(
            told(create(path, "a..b").await),
            "'a..b' is not a valid branch name"
        );

        std::fs::write(path.join("new.txt"), "ours").unwrap();
        assert_eq!(
            told(switch(path, "other").await),
            "Commit or move your new files first"
        );
        std::fs::remove_file(path.join("new.txt")).unwrap();

        std::fs::write(path.join(".git/index.lock"), "").unwrap();
        assert_eq!(
            told(switch(path, "other").await),
            "Git is busy in this folder, try again"
        );
        std::fs::remove_file(path.join(".git/index.lock")).unwrap();

        std::fs::write(path.join("a.txt"), "ours").unwrap();
        git(path, &["commit", "-q", "-am", "three"]).await;
        assert!(run(path, &["merge", "other"]).await.is_err());
        assert_eq!(told(switch(path, "other").await), "Finish the merge first");
        git(path, &["merge", "--abort"]).await;

        std::fs::write(path.join("a.txt"), "stashed").unwrap();
        git(path, &["stash", "-q"]).await;
        std::fs::write(path.join("a.txt"), "four").unwrap();
        git(path, &["commit", "-q", "-am", "four"]).await;
        assert!(run(path, &["stash", "pop"]).await.is_err());
        assert_eq!(
            told(switch(path, "other").await),
            "Resolve the conflicts first"
        );
    }

    #[tokio::test]
    async fn committed_files_are_as_in_the_last_commit() {
        let dir = repo().await;
        let folder = dir.path().join("a b");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("ä.txt"), "two \r\n\n").unwrap();
        assert_eq!(committed(&folder, "ä.txt").await.unwrap(), None);
        git(dir.path(), &["add", "."]).await;
        assert_eq!(committed(&folder, "ä.txt").await.unwrap(), None);
        git(dir.path(), &["commit", "-q", "-m", "two"]).await;
        std::fs::write(folder.join("ä.txt"), "three").unwrap();
        let bytes = committed(&folder, "ä.txt").await.unwrap();
        assert_eq!(bytes.as_deref(), Some(&b"two \r\n\n"[..]));
        assert_eq!(committed(dir.path(), "a b").await.unwrap(), None);

        let elsewhere = tempfile::tempdir().unwrap();
        assert_eq!(committed(elsewhere.path(), "a.txt").await.unwrap(), None);
    }

    #[tokio::test]
    async fn status_is_what_differs_from_the_last_commit() {
        let dir = repo().await;
        let path = dir.path();
        assert_eq!(status(path).await.unwrap(), []);
        let sub = path.join("a b");
        std::fs::create_dir_all(sub.join("deep")).unwrap();
        for name in ["gone.txt", "staged.txt", "same.txt", "old name.txt"] {
            std::fs::write(sub.join(name), name).unwrap();
        }
        std::fs::write(path.join(".gitignore"), "*.log").unwrap();
        git(path, &["add", "."]).await;
        git(path, &["commit", "-q", "-m", "two"]).await;

        std::fs::write(path.join("a.txt"), "changed").unwrap();
        std::fs::remove_file(sub.join("gone.txt")).unwrap();
        std::fs::write(sub.join("staged.txt"), "changed").unwrap();
        git(path, &["mv", "a b/old name.txt", "a b/new name.txt"]).await;
        std::fs::write(sub.join("added.txt"), "added").unwrap();
        std::fs::write(sub.join("brief.txt"), "brief").unwrap();
        git(
            path,
            &["add", "a b/staged.txt", "a b/added.txt", "a b/brief.txt"],
        )
        .await;
        std::fs::remove_file(sub.join("brief.txt")).unwrap();
        std::fs::write(sub.join("deep/ä.txt"), "new").unwrap();
        std::fs::write(sub.join("x.log"), "ignored").unwrap();
        std::fs::create_dir(sub.join("nested")).unwrap();
        git(&sub.join("nested"), &["init", "-q"]).await;
        std::fs::write(sub.join("nested/b.txt"), "b").unwrap();

        let mut found = status(&sub).await.unwrap();
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        let expected = [
            ("added.txt", Status::New),
            ("deep/ä.txt", Status::New),
            ("gone.txt", Status::Deleted),
            ("nested", Status::New),
            ("new name.txt", Status::New),
            ("old name.txt", Status::Deleted),
            ("staged.txt", Status::Modified),
        ];
        assert_eq!(
            found,
            expected.map(|(path, status)| (path.to_owned(), status))
        );
        let found = status(path).await.unwrap();
        assert!(found.contains(&("a.txt".into(), Status::Modified)));
        assert!(found.contains(&("a b/added.txt".into(), Status::New)));

        let elsewhere = tempfile::tempdir().unwrap();
        assert!(status(elsewhere.path()).await.is_err());
    }

    #[test]
    fn conflicts_are_modified() {
        for letters in ["UU", "AA", "DU", "UD", "AU", "UA", "DD"] {
            let found = changed(&format!("{letters} a.txt"), "");
            assert_eq!(found, Some(("a.txt".into(), Status::Modified)), "{letters}");
        }
    }

    #[tokio::test]
    async fn remote_branches_are_tracked_and_worktrees_keep_theirs() {
        let origin = repo().await;
        create(origin.path(), "shared").await.unwrap();
        switch(origin.path(), "main").await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let clone = dir.path().join("clone");
        let from = origin.path().to_string_lossy().into_owned();
        let to = clone.to_string_lossy().into_owned();
        git(dir.path(), &["clone", "-q", &from, &to]).await;

        let (_, found) = branches(&clone).await.unwrap();
        assert_eq!(names(&found), ["main", "origin/shared"]);
        assert!(found[1].remote);
        track(&clone, "origin/shared").await.unwrap();
        let (head, found) = branches(&clone).await.unwrap();
        assert_eq!(head.branch.as_deref(), Some("shared"));
        assert!(found.iter().all(|branch| !branch.remote));

        let tree = dir.path().join("tree");
        let tree_path = tree.to_string_lossy().into_owned();
        git(&clone, &["worktree", "add", "-q", &tree_path, "main"]).await;
        let (_, found) = branches(&clone).await.unwrap();
        let elsewhere: Vec<&str> = (found.iter().filter(|b| b.elsewhere))
            .map(|b| b.name.as_str())
            .collect();
        assert_eq!(elsewhere, ["main"]);
        let error = switch(&clone, "main").await.unwrap_err();
        assert_eq!(error.message(), "That branch is open in another worktree");
        assert!(git_dir(&tree).await.unwrap().join("HEAD").is_file());
        assert_ne!(
            git_dir(&tree).await.unwrap(),
            git_dir(&clone).await.unwrap()
        );
    }
}
