use std::path::{Component, Path, PathBuf};

use protocol::{DirEntry, FileMatches, FileRoot, Reply};

use crate::{HostError, shared::Shared};

pub(crate) async fn search(
    core: &Shared,
    root: FileRoot,
    query: String,
    include_hidden: bool,
) -> Result<Reply, HostError> {
    let root = resolve(core, root).await?;
    let found =
        blocking(move || file_search::find(&root, &query, include_hidden, || false)).await?;
    let paths = (found.paths.iter())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    let files = FileMatches {
        paths,
        hidden: found.hidden,
        truncated: found.truncated,
        incomplete: found.incomplete,
    };
    Ok(Reply::Files { files })
}

pub(crate) async fn list(core: &Shared, root: FileRoot, path: String) -> Result<Reply, HostError> {
    let root = resolve(core, root).await?;
    let dir = under(&root, &path)?;
    let listed = blocking(move || file_search::list(&dir))
        .await?
        .map_err(|error| HostError::NotFound(format!("couldn't read {path:?}: {error}")))?;
    let entries = (listed.into_iter())
        .map(|listed| DirEntry {
            name: listed.name,
            directory: listed.directory,
            hidden: listed.hidden,
        })
        .collect();
    Ok(Reply::Directory { entries })
}

async fn resolve(core: &Shared, root: FileRoot) -> Result<PathBuf, HostError> {
    core.with(move |core| {
        let state = &core.state;
        let project_id = match root {
            FileRoot::Project { project_id } => project_id,
            FileRoot::Thread { thread_id } => {
                let thread = (state.threads.iter())
                    .find(|thread| thread.id == thread_id)
                    .ok_or_else(|| HostError::NotFound(format!("thread {thread_id}")))?;
                if let Some(worktree) = &thread.worktree {
                    return Ok(worktree.path.as_path().to_owned());
                }
                thread.project_id
            }
        };
        (state.projects.iter())
            .find(|project| project.id == project_id)
            .map(|project| project.root.as_path().to_owned())
            .ok_or_else(|| HostError::NotFound(format!("project {project_id}")))
    })
    .await?
}

// Only plain names: nothing that could climb out of the root.
fn under(root: &Path, relative: &str) -> Result<PathBuf, HostError> {
    let mut path = root.to_owned();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) => path.push(name),
            _ => return Err(HostError::InvalidRequest(format!("bad path {relative:?}"))),
        }
    }
    Ok(path)
}

async fn blocking<R: Send + 'static>(
    f: impl FnOnce() -> R + Send + 'static,
) -> Result<R, HostError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| HostError::Stopped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_under_the_root() {
        let root = Path::new("/repo");
        assert_eq!(under(root, "").unwrap(), root);
        assert_eq!(
            under(root, "src/lib").unwrap(),
            root.join("src").join("lib")
        );
        assert_eq!(under(root, "/etc").unwrap(), root.join("etc"));
        for bad in ["..", "src/../..", "a/./b"] {
            assert!(under(root, bad).is_err(), "{bad}");
        }
        if cfg!(windows) {
            for bad in ["C:\\Windows", "a\\..\\..", "C:"] {
                assert!(under(root, bad).is_err(), "{bad}");
            }
        }
    }
}
