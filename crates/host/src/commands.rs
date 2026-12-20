use std::path::{Path, PathBuf};

use protocol::{
    Command, ContentBlock, DEFAULT_THREAD_TITLE, Effort, HarnessId, HostEvent, HostPath, Project,
    ProjectId, Reply, RunConfig, Thread, ThreadId, ThreadStatus, Timestamp,
};

use crate::{
    HostError, attachments,
    branches::{self, Target},
    files,
    harness::GenerateOptions,
    images, project_icon, providers,
    secrets::MAX_SECRET,
    shared::Shared,
    thread::ThreadCommand,
    warm,
};

pub(crate) async fn handle(core: &Shared, command: Command) -> Result<Reply, HostError> {
    match command {
        Command::CreateProject { root, name } => create_project(core, root, name).await,
        Command::RemoveProject { project_id } => remove_project(core, project_id).await,
        Command::GetProjectIcon { project_id } => project_icon(core, project_id).await,
        Command::CreateThread {
            project_id,
            harness,
            title,
            worktree,
            config,
            thread_id,
        } => {
            let new = NewThread {
                thread_id,
                project_id,
                harness,
                title,
                worktree,
                config,
                parent: None,
            };
            let thread = create_thread(core, new).await?;
            Ok(Reply::Thread { thread })
        }
        Command::SetThreadConfig { thread_id, config } => {
            // Not a change to what's in the thread, so it keeps its place in the list.
            let reply = update_thread(core, thread_id, false, move |t| {
                replace(&mut t.config, config)
            })
            .await?;
            if let Err(error) = sync_access(core, thread_id).await {
                tracing::warn!(%thread_id, %error, "couldn't change the session's access");
            }
            Ok(reply)
        }
        Command::RenameThread { thread_id, title } => {
            let title = trimmed(Some(title))
                .ok_or_else(|| HostError::InvalidRequest("title is empty".into()))?;
            update_thread(core, thread_id, true, move |t| replace(&mut t.title, title)).await
        }
        Command::ArchiveThread {
            thread_id,
            archived,
        } => {
            let reply = update_thread(core, thread_id, true, move |t| {
                replace(&mut t.archived, archived)
            })
            .await?;
            if archived && let Err(error) = stop_started(core, thread_id).await {
                tracing::warn!(%thread_id, %error, "couldn't stop an archived thread");
            }
            Ok(reply)
        }
        Command::PinThread { thread_id, pinned } => {
            update_thread(core, thread_id, false, move |t| {
                if t.pinned_at.is_some() == pinned {
                    return false;
                }
                t.pinned_at = pinned.then(Timestamp::now);
                true
            })
            .await
        }
        Command::PrepareSession {
            thread_id,
            new,
            suggest,
        } => {
            let exists = core
                .with(move |core| core.state.threads.iter().any(|t| t.id == thread_id))
                .await?;
            match new {
                Some(new) if !exists => {
                    warm::prepare_new(core, thread_id, new, suggest).await?;
                    Ok(Reply::Ok)
                }
                _ => thread_command(core, thread_id, ThreadCommand::Prepare { suggest }).await,
            }
        }
        Command::SendMessage {
            thread_id,
            content,
            message_id,
            steer,
            suggest,
        } => {
            if content.is_empty() {
                return Err(HostError::InvalidRequest("the message is empty".into()));
            }
            check_attachments(core, &content).await?;
            let command = ThreadCommand::SendMessage {
                message_id,
                content,
                steer,
                suggest,
            };
            thread_command(core, thread_id, command).await
        }
        Command::UploadAttachment { name, data } => {
            let dir = core.with(|core| core.attachments_dir.clone()).await?;
            let attachment = blocking(move || attachments::store(&dir, &name, &data)).await??;
            Ok(Reply::Attachment { attachment })
        }
        Command::GetAttachment { path } => {
            let dir = core.with(|core| core.attachments_dir.clone()).await?;
            let (media_type, data) = blocking(move || attachments::read(&dir, &path)).await??;
            Ok(Reply::AttachmentData { media_type, data })
        }
        Command::Interrupt {
            thread_id,
            take_back,
        } => thread_command(core, thread_id, ThreadCommand::Interrupt { take_back }).await,
        Command::StopThread { thread_id } => {
            core.with(move |core| core.warm.discard(thread_id)).await?;
            core.owner(thread_id).await?.stop().await?;
            Ok(Reply::Ok)
        }
        Command::ResolveApproval {
            thread_id,
            approval_id,
            decision,
            answers,
        } => {
            let command = ThreadCommand::ResolveApproval {
                approval_id,
                decision,
                answers,
            };
            thread_command(core, thread_id, command).await
        }
        Command::ProvideSecret {
            thread_id,
            approval_id,
            secret,
        } => {
            if secret.0.trim().is_empty() {
                return Err(HostError::InvalidRequest("the value is empty".into()));
            }
            if secret.0.len() > MAX_SECRET {
                return Err(HostError::InvalidRequest("the value is too long".into()));
            }
            let command = ThreadCommand::ProvideSecret {
                approval_id,
                secret,
            };
            thread_command(core, thread_id, command).await
        }
        Command::ListHarnesses => {
            let harnesses = core.with(|core| core.harness_infos()).await?;
            Ok(Reply::Harnesses { harnesses })
        }
        Command::GenerateText {
            harness,
            model,
            prompt,
        } => generate_text(core, harness, model, prompt).await,
        Command::RefreshHarnesses { harness } => providers::refresh(core, harness).await,
        Command::SignIn { harness } => providers::sign_in(core, harness).await,
        Command::SubmitSignInCode { harness, code } => {
            providers::submit_code(core, harness, code).await
        }
        Command::CancelSignIn { harness } => providers::cancel_sign_in(core, harness).await,
        Command::SignOut { harness } => providers::sign_out(core, harness).await,
        Command::UpdateHarness { harness } => providers::update(core, harness).await,
        Command::ListSkills {
            harness,
            project_id,
        } => list_skills(core, harness, project_id).await,
        Command::BrowseFolders { path } => blocking(move || browse_folders(path)).await?,
        Command::ListDirectory { root, path } => {
            let root = files::root(core, root).await?;
            blocking(move || files::list(&root, &path)).await?
        }
        Command::SearchFiles {
            root,
            query,
            show_hidden,
        } => {
            let root = files::root(core, root).await?;
            blocking(move || files::search(&root, &query, show_hidden)).await
        }
        Command::CreateEntry {
            root,
            path,
            directory,
        } => {
            let root = files::root(core, root).await?;
            blocking(move || files::create(&root, &path, directory)).await?
        }
        Command::RenameEntry { root, path, name } => {
            let root = files::root(core, root).await?;
            blocking(move || files::rename(&root, &path, &name)).await?
        }
        Command::TrashEntry { root, path } => {
            let root = files::root(core, root).await?;
            blocking(move || files::trash(&root, &path)).await?
        }
        Command::GetImage { root, link } => {
            let root = files::root(core, root).await?;
            blocking(move || images::linked(&root, &link))
                .await?
                .map_err(HostError::InvalidRequest)
        }
        Command::ListBranches { root } => {
            let root = files::root(core, root).await?;
            branches::list(&root).await
        }
        Command::SwitchBranch { root, name, remote } => {
            let target = match remote {
                true => Target::Remote(name),
                false => Target::Local(name),
            };
            branches::switch(core, root, target).await
        }
        Command::CreateBranch { root, name } => {
            branches::switch(core, root, Target::New(name)).await
        }
        Command::Unknown => Err(HostError::Unsupported("unknown command".into())),
    }
}

async fn blocking<R: Send + 'static>(
    f: impl FnOnce() -> R + Send + 'static,
) -> Result<R, HostError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| HostError::Stopped)
}

// The harness reads them from disk, so they must be ones the host stored.
async fn check_attachments(core: &Shared, content: &[ContentBlock]) -> Result<(), HostError> {
    let paths: Vec<HostPath> = (content.iter())
        .filter_map(|block| match block {
            ContentBlock::Attachment(attachment) => Some(attachment.path.clone()),
            _ => None,
        })
        .collect();
    if paths.is_empty() {
        return Ok(());
    }
    let dir = core.with(|core| core.attachments_dir.clone()).await?;
    let missing =
        blocking(move || (paths.into_iter()).find(|path| !attachments::exists(&dir, path))).await?;
    match missing {
        Some(path) => Err(HostError::InvalidRequest(format!("no attachment {path}"))),
        None => Ok(()),
    }
}

async fn thread_command(
    core: &Shared,
    thread_id: ThreadId,
    command: ThreadCommand,
) -> Result<Reply, HostError> {
    core.owner(thread_id).await?.command(command).await?;
    Ok(Reply::Ok)
}

// A thread nobody has touched since the host started has no session to stop.
async fn stop_started(core: &Shared, thread_id: ThreadId) -> Result<(), HostError> {
    let owner = core
        .with(move |core| {
            core.warm.discard(thread_id);
            core.started_owner(thread_id)
        })
        .await?;
    match owner {
        Some(owner) => owner.stop().await,
        None => Ok(()),
    }
}

// Access changes reach a running session at once; the rest waits for the next message.
async fn sync_access(core: &Shared, thread_id: ThreadId) -> Result<(), HostError> {
    let owner = core.with(move |core| core.started_owner(thread_id)).await?;
    match owner {
        Some(owner) => owner.command(ThreadCommand::SyncAccess).await,
        None => Ok(()),
    }
}

async fn create_project(
    core: &Shared,
    path: HostPath,
    name: Option<String>,
) -> Result<Reply, HostError> {
    let root_path = project_root(path.as_path()).await?;
    let root = HostPath::from(root_path.as_path());
    let name = trimmed(name)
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

fn browse_folders(path: Option<HostPath>) -> Result<Reply, HostError> {
    let dir: PathBuf = match path {
        Some(path) if !path.as_path().is_absolute() => {
            return Err(HostError::InvalidRequest(format!(
                "{path} is not an absolute path"
            )));
        }
        Some(path) => path.as_path().components().collect(),
        None => std::env::home_dir()
            .ok_or_else(|| HostError::NotFound("the host has no home folder".into()))?,
    };
    let entries = std::fs::read_dir(&dir)
        .map_err(|error| HostError::NotFound(format!("can't open {}: {error}", dir.display())))?;
    let mut folders: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    folders.sort_by_key(|name| name.to_lowercase());
    Ok(Reply::Folders {
        path: HostPath::from(dir.as_path()),
        parent: dir.parent().map(HostPath::from),
        folders,
        roots: roots(),
    })
}

#[cfg(windows)]
fn roots() -> Vec<HostPath> {
    (b'A'..=b'Z')
        .map(|letter| format!("{}:\\", letter as char))
        .filter(|root| Path::new(root).exists())
        .map(HostPath::from)
        .collect()
}

#[cfg(not(windows))]
fn roots() -> Vec<HostPath> {
    vec![HostPath::from("/".to_owned())]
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

async fn project_icon(core: &Shared, project_id: ProjectId) -> Result<Reply, HostError> {
    let root = core
        .with(move |core| {
            core.state
                .projects
                .iter()
                .find(|p| p.id == project_id)
                .map(|p| p.root.clone())
        })
        .await?
        .ok_or_else(|| HostError::NotFound(format!("no project {project_id}")))?;
    let icon = tokio::task::spawn_blocking(move || project_icon::find(root.as_path()))
        .await
        .map_err(|_| HostError::Stopped)?;
    Ok(Reply::ProjectIcon { icon })
}

async fn list_skills(
    core: &Shared,
    harness_id: HarnessId,
    project_id: ProjectId,
) -> Result<Reply, HostError> {
    let id = harness_id.clone();
    let (harness, root) = core
        .with(move |core| {
            let root = (core.state.projects.iter())
                .find(|p| p.id == project_id)
                .map(|p| p.root.clone());
            (core.harness(&id), root)
        })
        .await?;
    let harness = harness.ok_or_else(|| HostError::NotFound(format!("no harness {harness_id}")))?;
    let root = root.ok_or_else(|| HostError::NotFound(format!("no project {project_id}")))?;
    if !harness.info().skills {
        return Ok(Reply::Skills { skills: Vec::new() });
    }
    let skills = harness.skills(root.as_path().to_owned()).await?;
    Ok(Reply::Skills { skills })
}

pub(crate) struct NewThread {
    pub thread_id: Option<ThreadId>,
    pub project_id: ProjectId,
    pub harness: HarnessId,
    pub title: Option<String>,
    pub worktree: bool,
    pub config: RunConfig,
    pub parent: Option<ThreadId>,
}

// A `thread_id` the host already has was created by an earlier try whose reply got lost: it
// answers with that thread, as long as it's in the same project.
pub(crate) async fn create_thread(core: &Shared, new: NewThread) -> Result<Thread, HostError> {
    let NewThread {
        thread_id,
        project_id,
        harness,
        title,
        worktree,
        config,
        parent,
    } = new;
    if worktree {
        return Err(HostError::Unsupported(
            "worktree threads are not implemented yet".into(),
        ));
    }
    let title = trimmed(title).unwrap_or_else(|| DEFAULT_THREAD_TITLE.to_owned());
    core.with(move |core| {
        if let Some(id) = thread_id
            && let Some(existing) = core.state.threads.iter().find(|t| t.id == id)
        {
            if existing.project_id != project_id {
                return Err(HostError::InvalidState(format!(
                    "thread {id} is in another project"
                )));
            }
            return Ok(existing.clone());
        }
        if !core.state.projects.iter().any(|p| p.id == project_id) {
            return Err(HostError::NotFound(format!("no project {project_id}")));
        }
        let now = Timestamp::now();
        let thread = Thread {
            id: thread_id.unwrap_or_else(ThreadId::generate),
            project_id,
            title,
            harness,
            worktree: None,
            status: ThreadStatus::Idle,
            archived: false,
            pinned_at: None,
            parent,
            config,
            created_at: now,
            updated_at: now,
        };
        core.store.put_thread(&thread)?;
        core.emit(HostEvent::ThreadCreated(thread.clone()));
        Ok(thread)
    })
    .await?
}

// Short text needs little thinking: low effort, where the model takes it.
async fn generate_text(
    core: &Shared,
    harness_id: HarnessId,
    model: Option<String>,
    prompt: String,
) -> Result<Reply, HostError> {
    if prompt.trim().is_empty() {
        return Err(HostError::InvalidRequest("the prompt is empty".into()));
    }
    let id = harness_id.clone();
    let harness = (core.with(move |core| core.harness(&id)).await?)
        .ok_or_else(|| HostError::InvalidState(format!("harness {harness_id} is not available")))?;
    let config = harness.info().fit(&RunConfig {
        model,
        effort: Some(Effort::Low),
        ..RunConfig::default()
    });
    let text = harness.generate(GenerateOptions { prompt, config }).await?;
    Ok(Reply::Text { text })
}

// `change` returns whether it changed anything; if not, nothing is stored or sent.
async fn update_thread(
    core: &Shared,
    thread_id: ThreadId,
    touch: bool,
    change: impl FnOnce(&mut Thread) -> bool + Send + 'static,
) -> Result<Reply, HostError> {
    core.with(move |core| {
        let Some(mut thread) = core
            .state
            .threads
            .iter()
            .find(|t| t.id == thread_id)
            .cloned()
        else {
            return Err(HostError::NotFound(format!("no thread {thread_id}")));
        };
        if !change(&mut thread) {
            return Ok(Reply::Thread { thread });
        }
        if touch {
            thread.updated_at = Timestamp::now();
        }
        core.store.put_thread(&thread)?;
        core.emit(HostEvent::ThreadUpdated(thread.clone()));
        Ok(Reply::Thread { thread })
    })
    .await?
}

fn replace<T: PartialEq>(field: &mut T, value: T) -> bool {
    let changed = *field != value;
    *field = value;
    changed
}

fn trimmed(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}
