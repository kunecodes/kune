use std::{
    ffi::OsStr,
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
}

/// Runs `git <args>` in `cwd` and returns its trimmed stdout.
pub async fn run<S: AsRef<OsStr>>(cwd: &Path, args: &[S]) -> Result<String, GitError> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(GitError::Spawn)?;
    if !output.status.success() {
        let args: Vec<_> = args.iter().map(|a| a.as_ref().to_string_lossy()).collect();
        return Err(GitError::Failed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The root of the work tree containing `path`. Fails with `Failed` if it isn't in a repo.
pub async fn toplevel(path: &Path) -> Result<PathBuf, GitError> {
    run(path, &["rev-parse", "--show-toplevel"])
        .await
        .map(PathBuf::from)
}

/// `git worktree add -b <branch> <path> HEAD`: a new branch at `repo`'s current commit,
/// checked out at `path`. Git creates missing parent directories.
pub async fn add_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), GitError> {
    let args = [
        OsStr::new("worktree"),
        OsStr::new("add"),
        OsStr::new("-b"),
        OsStr::new(branch),
        path.as_os_str(),
        OsStr::new("HEAD"),
    ];
    run(repo, &args).await.map(drop)
}

/// `git worktree add <path> <branch>`: checks an existing branch out at `path` again.
pub async fn restore_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), GitError> {
    let args = [
        OsStr::new("worktree"),
        OsStr::new("add"),
        path.as_os_str(),
        OsStr::new(branch),
    ];
    run(repo, &args).await.map(drop)
}

/// `git worktree remove <path>`, keeping the branch. Git refuses if the worktree has modified
/// or untracked files; nothing forces it. If the directory is already gone, prunes the stale
/// entry instead.
pub async fn remove_worktree(repo: &Path, path: &Path) -> Result<(), GitError> {
    if !path.exists() {
        return run(repo, &["worktree", "prune"]).await.map(drop);
    }
    let args = [
        OsStr::new("worktree"),
        OsStr::new("remove"),
        path.as_os_str(),
    ];
    run(repo, &args).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_in_cwd() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q"]).await.unwrap();
        let inside = run(dir.path(), &["rev-parse", "--is-inside-work-tree"])
            .await
            .unwrap();
        assert_eq!(inside, "true");
    }

    #[tokio::test]
    async fn finds_the_toplevel_from_a_subdirectory() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q"]).await.unwrap();
        let sub = dir.path().join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        let root = toplevel(&sub).await.unwrap();
        assert_eq!(root, dir.path().canonicalize().unwrap());
    }

    async fn repo_with_commit() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q"]).await.unwrap();
        let commit = [
            "-c",
            "user.name=Kune",
            "-c",
            "user.email=kune@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ];
        run(dir.path(), &commit).await.unwrap();
        dir
    }

    #[tokio::test]
    async fn worktrees_come_and_go_but_branches_stay() {
        let repo = repo_with_commit().await;
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().join("project/thread");

        add_worktree(repo.path(), &path, "kune/test").await.unwrap();
        let head = run(&path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap();
        assert_eq!(head, "kune/test");

        remove_worktree(repo.path(), &path).await.unwrap();
        assert!(!path.exists());
        run(
            repo.path(),
            &["rev-parse", "--verify", "refs/heads/kune/test"],
        )
        .await
        .unwrap();

        restore_worktree(repo.path(), &path, "kune/test")
            .await
            .unwrap();
        assert!(path.exists());
    }

    #[tokio::test]
    async fn removing_a_dirty_worktree_fails() {
        let repo = repo_with_commit().await;
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().join("wt");
        add_worktree(repo.path(), &path, "kune/dirty")
            .await
            .unwrap();
        std::fs::write(path.join("notes.txt"), "keep me").unwrap();

        let err = remove_worktree(repo.path(), &path).await.unwrap_err();
        assert!(matches!(err, GitError::Failed { .. }));
        assert!(path.join("notes.txt").exists());
    }

    #[tokio::test]
    async fn removing_a_deleted_worktree_prunes_it() {
        let repo = repo_with_commit().await;
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().join("wt");
        add_worktree(repo.path(), &path, "kune/gone").await.unwrap();
        std::fs::remove_dir_all(&path).unwrap();

        remove_worktree(repo.path(), &path).await.unwrap();
        let list = run(repo.path(), &["worktree", "list"]).await.unwrap();
        assert_eq!(list.lines().count(), 1);
    }

    #[tokio::test]
    async fn reports_failure() {
        let dir = tempfile::tempdir().unwrap();
        let err = run(dir.path(), &["rev-parse", "HEAD"]).await.unwrap_err();
        assert!(matches!(err, GitError::Failed { .. }));
    }
}
