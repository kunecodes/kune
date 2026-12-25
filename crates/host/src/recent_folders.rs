use std::{
    cmp::Reverse,
    path::{Component, Path, PathBuf},
};

use protocol::{HarnessId, HostPath, RecentFolder, Reply};

use crate::{HostError, harness::RecentUse, shared::Shared};

const MAX_FOLDERS: usize = 5;
// Asked of each harness: many turn out to be the same project, or not to be one.
const MAX_ASKED: usize = 60;

pub(crate) async fn list(core: &Shared) -> Result<Reply, HostError> {
    let (harnesses, projects) = core
        .with(|core| {
            let projects: Vec<PathBuf> = (core.state.projects.iter())
                .map(|project| project.root.as_path().to_owned())
                .collect();
            (core.harnesses(), projects)
        })
        .await?;
    let mut used = Vec::new();
    for (id, harness) in harnesses {
        for recent in harness.recent_folders(MAX_ASKED).await {
            used.push((id.clone(), recent));
        }
    }
    let folders = tokio::task::spawn_blocking(move || {
        let mut skipped = vec![std::env::temp_dir()];
        if cfg!(unix) {
            skipped.extend(["/tmp", "/private/tmp"].map(PathBuf::from));
        }
        merge(used, &projects, std::env::home_dir().as_deref(), &skipped)
    })
    .await
    .map_err(|_| HostError::Stopped)?;
    Ok(Reply::RecentFolders { folders })
}

fn merge(
    mut used: Vec<(HarnessId, RecentUse)>,
    projects: &[PathBuf],
    home: Option<&Path>,
    skipped: &[PathBuf],
) -> Vec<RecentFolder> {
    used.sort_by_key(|(_, recent)| Reverse(recent.at));
    let projects: Vec<PathBuf> = projects.iter().map(|root| comparable(root)).collect();
    let skipped: Vec<PathBuf> = skipped.iter().map(|dir| comparable(dir)).collect();
    let home = home.map(comparable);
    let mut found: Vec<(PathBuf, RecentFolder)> = Vec::new();
    for (harness, recent) in used {
        if skipped
            .iter()
            .any(|dir| comparable(&recent.folder).starts_with(dir))
            || !recent.folder.is_dir()
        {
            continue;
        }
        let root = project_root(&recent.folder);
        let key = comparable(&root);
        if let Some((_, folder)) = found.iter_mut().find(|(other, _)| *other == key) {
            if !folder.harnesses.contains(&harness) {
                folder.harnesses.push(harness);
            }
            continue;
        }
        let is_project = projects.contains(&key);
        if is_project
            || root.parent().is_none()
            || Some(&key) == home.as_ref()
            || is_generated(&root)
            || !root.is_dir()
        {
            continue;
        }
        let folder = RecentFolder {
            path: HostPath::from(root.as_path()),
            used_at: recent.at,
            harnesses: vec![harness],
        };
        found.push((key, folder));
    }
    found.truncate(MAX_FOLDERS);
    found.into_iter().map(|(_, folder)| folder).collect()
}

// Named by an ID, so made by a tool for one run.
fn is_generated(folder: &Path) -> bool {
    let name = folder.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| uuid::Uuid::parse_str(name).is_ok())
}

// The repo's folder, for a worktree the main one's, else the folder itself. Without git, which
// would take a process per folder.
fn project_root(folder: &Path) -> PathBuf {
    let folder = tidy(folder);
    for dir in folder.ancestors() {
        let git = dir.join(".git");
        if git.is_dir() {
            return dir.to_owned();
        }
        // A worktree's or a submodule's names the folder git keeps it in.
        if let Ok(link) = std::fs::read_to_string(&git) {
            let kept = Path::new(link.trim().trim_start_matches("gitdir:").trim());
            let main = (kept.ancestors())
                .find(|dir| dir.ends_with(".git/worktrees"))
                .and_then(|worktrees| worktrees.parent()?.parent());
            return main.map_or_else(|| dir.to_owned(), tidy);
        }
    }
    folder
}

// With native separators and an upper-case drive, which Codex writes in lower case.
fn tidy(path: &Path) -> PathBuf {
    (path.components())
        .map(|component| match component {
            Component::Prefix(prefix) => prefix.as_os_str().to_ascii_uppercase(),
            other => other.as_os_str().to_owned(),
        })
        .collect()
}

fn comparable(path: &Path) -> PathBuf {
    let path = tidy(path);
    match cfg!(windows) {
        true => PathBuf::from(path.to_string_lossy().to_lowercase()),
        false => path,
    }
}
