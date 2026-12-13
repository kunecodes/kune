use std::path::{Path, PathBuf};

use protocol::{Command, HostEvent, HostPath, Project, ProjectId, Reply, Timestamp};

use crate::{HostError, git, shared::Shared};

pub(crate) async fn handle(core: &Shared, command: Command) -> Result<Reply, HostError> {
    match command {
        Command::CreateProject { root, name } => create_project(core, root, name).await,
        Command::RemoveProject { project_id } => remove_project(core, project_id).await,
        Command::Unknown => Err(HostError::Unsupported("unknown command".into())),
        command => Err(HostError::Unsupported(format!(
            "{command:?} is not implemented yet"
        ))),
    }
}

async fn create_project(
    core: &Shared,
    path: HostPath,
    name: Option<String>,
) -> Result<Reply, HostError> {
    let root_path = project_root(path.as_path()).await?;
    let root = HostPath::from(root_path.as_path());
    let name = name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            root_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| root.to_string());
    core.with(move |core| {
        if core.state.projects.iter().any(|p| p.root == root) {
            return Err(HostError::InvalidState(format!(
                "{root} is already a project"
            )));
        }
        let project = Project {
            id: ProjectId::generate(),
            name,
            root,
            created_at: Timestamp::now(),
        };
        core.store.put_project(&project)?;
        core.emit(HostEvent::ProjectAdded(project.clone()));
        Ok(Reply::Project { project })
    })
    .await?
}

async fn project_root(path: &Path) -> Result<PathBuf, HostError> {
    if !path.is_absolute() {
        return Err(HostError::InvalidRequest(format!(
            "{} is not an absolute path",
            path.display()
        )));
    }
    if !path.is_dir() {
        return Err(HostError::InvalidRequest(format!(
            "{} is not a directory",
            path.display()
        )));
    }
    // Projects needn't be repos: git missing or failing just means `path` is the root.
    match git::toplevel(path).await {
        Ok(toplevel) => Ok(toplevel),
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "not in a git repo");
            Ok(path.components().collect())
        }
    }
}

async fn remove_project(core: &Shared, project_id: ProjectId) -> Result<Reply, HostError> {
    core.with(move |core| {
        if !core.state.projects.iter().any(|p| p.id == project_id) {
            return Err(HostError::NotFound(format!("no project {project_id}")));
        }
        core.store.delete_project(project_id)?;
        core.emit(HostEvent::ProjectRemoved { project_id });
        Ok(Reply::Ok)
    })
    .await?
}
