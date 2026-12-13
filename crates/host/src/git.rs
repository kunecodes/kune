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
}
