use std::{
    io,
    path::{Path, PathBuf},
};

use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("failed to run git")]
    Spawn(#[source] io::Error),
    #[error("`git {args}` failed: {stderr}")]
    Failed { args: String, stderr: String },
    #[error("{0:?} isn't a branch name")]
    BranchName(String),
}

impl GitError {
    // What to tell the user: git's own words, without its prefixes and asides.
    pub fn message(&self) -> String {
        let Self::Failed { stderr, .. } = self else {
            return self.to_string();
        };
        let lines: Vec<&str> = (stderr.lines().map(str::trim))
            .filter(|line| !line.is_empty() && !line.starts_with("hint:") && *line != "Aborting")
            .map(|line| {
                (line.strip_prefix("error: "))
                    .or_else(|| line.strip_prefix("fatal: "))
                    .unwrap_or(line)
            })
            .collect();
        match lines.is_empty() {
            true => self.to_string(),
            false => lines.join("\n"),
        }
    }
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

pub async fn run(cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd).kill_on_drop(true);
    // There's no terminal to ask on.
    command.env("GIT_TERMINAL_PROMPT", "0");
    // Without this, a GUI app spawning git flashes a console window.
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let output = command.output().await.map_err(GitError::Spawn)?;
    if !output.status.success() {
        return Err(GitError::Failed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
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

    async fn git(dir: &Path, args: &[&str]) {
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        run(dir, &[&identity[..], args].concat()).await.unwrap();
    }

    // On `main`, with one commit.
    async fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]).await;
        git(dir.path(), &["config", "core.autocrlf", "false"]).await;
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
        let message = error.message();
        assert!(message.contains("a.txt"), "{message}");
        assert!(!message.contains("error:") && !message.contains("Aborting"));
        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"three");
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
        assert!(git_dir(&tree).await.unwrap().join("HEAD").is_file());
        assert_ne!(
            git_dir(&tree).await.unwrap(),
            git_dir(&clone).await.unwrap()
        );
    }
}
