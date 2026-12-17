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
}

pub async fn run(cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd).kill_on_drop(true);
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

// `commit:<first root commit>`, the same on every clone; else `remote:<host/owner/repo>` from
// `origin`, for a repo with no commits yet. `None` outside a repo.
pub async fn repo_identity(root: &Path) -> Option<String> {
    let roots = run(
        root,
        &["rev-list", "--first-parent", "--max-parents=0", "HEAD"],
    )
    .await;
    if let Some(commit) = roots.ok().as_deref().and_then(|roots| roots.lines().next())
        && !commit.is_empty()
    {
        return Some(format!("commit:{commit}"));
    }
    let url = run(root, &["remote", "get-url", "origin"]).await.ok()?;
    normalize_remote(&url).map(|remote| format!("remote:{remote}"))
}

fn normalize_remote(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.to_owned(),
        None => {
            let (host, path) = url.split_once(':')?;
            // A local path, or a Windows drive.
            if host.contains(['/', '\\']) || host.len() == 1 {
                return None;
            }
            format!("{host}/{path}")
        }
    };
    let (authority, path) = rest.split_once('/')?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let path = path.trim_matches('/');
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("{}/{path}", host.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_normalize_to_host_and_path() {
        for url in [
            "https://github.com/kunecodes/kune.git",
            "https://user@GitHub.com/kunecodes/kune/",
            "git@github.com:kunecodes/kune.git",
            "ssh://git@github.com:22/kunecodes/kune",
        ] {
            assert_eq!(
                normalize_remote(url).as_deref(),
                Some("github.com/kunecodes/kune"),
                "{url}"
            );
        }
        for url in ["/srv/repo", "C:\\repos\\kune", "file:///srv/repo", "../kune"] {
            assert_eq!(normalize_remote(url), None, "{url}");
        }
    }

    #[tokio::test]
    async fn clones_share_the_root_commit() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir(&a).unwrap();
        run(&a, &["init", "-q"]).await.unwrap();
        assert_eq!(repo_identity(&a).await, None);
        run(&a, &["remote", "add", "origin", "git@github.com:me/a.git"])
            .await
            .unwrap();
        assert_eq!(
            repo_identity(&a).await.as_deref(),
            Some("remote:github.com/me/a")
        );
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ];
        run(&a, &commit).await.unwrap();
        let a_id = repo_identity(&a).await.unwrap();
        assert!(a_id.starts_with("commit:"), "{a_id}");
        let source = a.to_string_lossy().into_owned();
        run(dir.path(), &["clone", "-q", &source, "b"]).await.unwrap();
        assert_eq!(repo_identity(&b).await, Some(a_id));
        assert_eq!(repo_identity(dir.path()).await, None);
    }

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
}
