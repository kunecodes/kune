use std::path::{Path, PathBuf};

use protocol::{
    Command, ContentBlock, DEFAULT_THREAD_TITLE, Effort, ForkedFrom, HarnessId, Hidden, HostEvent,
    HostPath, Project, ProjectIcon, ProjectId, Reply, RunConfig, Secret, Thread, ThreadId,
    ThreadStatus, Timestamp, Worktree, WorktreeOptions, secret_name,
};
use tokio::task::JoinSet;

use crate::{
    HostError, attachments,
    branches::{self, Target},
    changes, checkpoints, files,
    harness::GenerateOptions,
    history, images, project_icon, providers, recent_folders,
    secrets::MAX_SECRET,
    shared::{Core, Shared, set_idle},
    terminals::can_start_in,
    thread::{SecretAnswer, ThreadCommand},
    warm, worktrees,
};

pub(crate) async fn handle(core: &Shared, command: Command) -> Result<Reply, HostError> {
    match command {
        Command::CreateProject { root, name } => create_project(core, root, name).await,
        Command::RemoveProject { project_id } => remove_project(core, project_id).await,
        Command::HideProject { project_id } => hide_project(core, project_id).await,
        Command::RenameProject { project_id, name } => rename_project(core, project_id, name).await,
        Command::SetProjectIcon { project_id, icon } => {
            set_project_icon(core, project_id, icon).await
        }
        Command::GetProjectIcon { project_id } => project_icon(core, project_id).await,
        Command::SaveSecret {
            project_id,
            name,
            secret,
            replace,
        } => save_secret(core, project_id, name, secret, replace).await,
        Command::RemoveSecret { project_id, name } => remove_secret(core, project_id, name).await,
        Command::CreateThread {
            project_id,
            harness,
            title,
            worktree,
            config,
            thread_id,
            worktree_options,
        } => {
            let new = NewThread {
                thread_id,
                project_id,
                harness,
                title,
                checkout: match worktree {
                    true => Checkout::New {
                        options: worktree_options,
                        from: None,
                    },
                    false => Checkout::Project,
                },
                config,
                parent: None,
                forked_from: None,
            };
            let thread = create_thread(core, new).await?;
            Ok(Reply::Thread { thread })
        }
        Command::ForkThread {
            thread_id,
            from,
            harness,
            title,
            config,
            worktree,
            worktree_options,
        } => {
            let source = fork_source(core, from, harness.clone()).await?;
            if source.worktree.is_some() {
                worktrees::ensure(core, source.id).await?;
            }
            let checkout = match (worktree, source.worktree) {
                (true, tree) => Checkout::New {
                    options: worktree_options,
                    from: tree.map(|tree| tree.path.as_path().to_owned()),
                },
                (false, Some(tree)) => Checkout::Shared(tree),
                (false, None) => Checkout::Project,
            };
            let new = NewThread {
                thread_id: Some(thread_id),
                project_id: source.project_id,
                harness,
                title: trimmed(title).or(Some(source.title)),
                checkout,
                config,
                parent: None,
                forked_from: Some(from),
            };
            let thread = create_thread(core, new).await?;
            Ok(Reply::Thread { thread })
        }
        Command::SetThreadHarness {
            thread_id,
            harness,
            config,
        } => {
            installed(core, harness.clone()).await?;
            let reply = update_thread(core, thread_id, false, move |t| {
                replace(&mut t.harness, harness) | replace(&mut t.config, config)
            })
            .await?;
            if let Err(error) = sync_access(core, thread_id).await {
                tracing::warn!(%thread_id, %error, "couldn't change the session's access");
            }
            Ok(reply)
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
            remove_worktree,
        } => {
            let reply = update_thread(core, thread_id, true, move |t| {
                replace(&mut t.archived, archived)
            })
            .await?;
            if archived && let Err(error) = stop_started(core, thread_id).await {
                tracing::warn!(%thread_id, %error, "couldn't stop an archived thread");
            }
            if archived
                && remove_worktree
                && let Err(error) = worktrees::remove_archived(core, thread_id).await
            {
                tracing::info!(%thread_id, %error, "kept an archived thread's worktree");
            }
            if !archived && let Err(error) = worktrees::ensure(core, thread_id).await {
                tracing::warn!(%thread_id, %error, "couldn't bring a thread's worktree back");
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
        Command::MarkThread { thread_id, unread } => {
            update_thread(core, thread_id, false, move |t| {
                replace(&mut t.unread, unread)
            })
            .await
        }
        Command::MuteThread { thread_id, muted } => {
            update_thread(core, thread_id, false, move |t| {
                replace(&mut t.muted, muted)
            })
            .await
        }
        Command::HideThread { thread_id, hidden } => {
            if hidden == Some(Hidden::Unknown) {
                return Err(HostError::Unsupported(
                    "unknown way to hide a thread".into(),
                ));
            }
            update_thread(core, thread_id, false, move |t| {
                replace(&mut t.hidden, hidden)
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
                _ => {
                    worktrees::ensure(core, thread_id).await?;
                    thread_command(core, thread_id, ThreadCommand::Prepare { suggest }).await
                }
            }
        }
        Command::SendMessage {
            thread_id,
            mut content,
            message_id,
            steer,
            suggest,
        } => {
            if content.is_empty() {
                return Err(HostError::InvalidRequest("the message is empty".into()));
            }
            check_attachments(core, &content).await?;
            find_secrets(core, thread_id, &mut content).await?;
            // Going on with an archived thread brings it back.
            update_thread(core, thread_id, false, |t| replace(&mut t.archived, false)).await?;
            worktrees::ensure(core, thread_id).await?;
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
        Command::WithdrawMessage {
            thread_id,
            message_id,
        } => thread_command(core, thread_id, ThreadCommand::Withdraw { message_id }).await,
        Command::StopThread { thread_id } => {
            core.with(move |core| core.warm.discard(thread_id)).await?;
            core.owner(thread_id).await?.stop().await?;
            Ok(Reply::Ok)
        }
        Command::StopBackground { thread_id, call } => {
            thread_command(core, thread_id, ThreadCommand::StopBackground { call }).await
        }
        Command::ClearGoal { thread_id } => {
            thread_command(core, thread_id, ThreadCommand::ClearGoal).await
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
            check_secret(&secret)?;
            let command = ThreadCommand::ProvideSecret {
                approval_id,
                secret: SecretAnswer::Value(secret),
            };
            thread_command(core, thread_id, command).await
        }
        Command::ProvideSavedSecret {
            thread_id,
            approval_id,
            name,
        } => {
            let path = core
                .with(move |core| saved_secret(core, thread_id, &name))
                .await??;
            let command = ThreadCommand::ProvideSecret {
                approval_id,
                secret: SecretAnswer::Saved(path),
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
        Command::ListRecentFolders => recent_folders::list(core).await,
        Command::ListDirectory { root, path } => {
            let root = files::root(core, root).await?;
            blocking(move || files::list(&root, &path)).await?
        }
        Command::ReadFile { root, path } => {
            let root = files::root(core, root).await?;
            blocking(move || files::read(&root, &path)).await?
        }
        Command::WriteFile {
            root,
            path,
            text,
            version,
        } => {
            let root = files::root(core, root).await?;
            blocking(move || files::write(&root, &path, &text, version.as_deref())).await?
        }
        Command::ReadCommitted { root, path } => {
            let root = files::root(core, root).await?;
            files::committed(&root, &path).await
        }
        Command::ListChanges { root } => {
            let root = files::root(core, root).await?;
            files::changes(&root).await
        }
        Command::GetRepository { root } => {
            let root = files::root(core, root).await?;
            history::repository(&root).await
        }
        Command::ListCommits {
            root,
            tips,
            query,
            skip,
            limit,
        } => {
            let root = files::root(core, root).await?;
            history::commits(&root, &tips, query.as_deref(), skip, limit).await
        }
        Command::GetCommit { root, id } => {
            let root = files::root(core, root).await?;
            history::details(&root, &id).await
        }
        Command::ReadCommitFile {
            root,
            id,
            path,
            from,
        } => {
            let root = files::root(core, root).await?;
            history::file(&root, &id, &path, from.as_deref()).await
        }
        Command::GetTurnChanges { thread_id, turn_id } => {
            changes::of_turn(core, thread_id, turn_id).await
        }
        Command::ReadTurnFile {
            thread_id,
            turn_id,
            path,
            from,
        } => {
            let turns = [turn_id, turn_id];
            checkpoints::file(core, thread_id, turns, &path, from.as_deref()).await
        }
        Command::GetChangedFiles { root, scope } => changes::list(core, root, scope).await,
        Command::ReadChangedFile {
            root,
            scope,
            path,
            from,
        } => changes::file(core, root, scope, path, from.as_deref()).await,
        Command::SearchFiles {
            root,
            query,
            show_hidden,
        } => {
            let root = files::root(core, root).await?;
            blocking(move || files::search(&root, &query, show_hidden)).await
        }
        Command::FindFiles { root, paths } => {
            let root = files::root(core, root).await?;
            blocking(move || files::find(&root, &paths)).await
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
        Command::RenameWorktreeBranch {
            thread_id,
            prefix,
            name,
        } => worktrees::rename(core, thread_id, prefix, name).await,
        Command::OpenTerminal {
            terminal_id,
            root,
            folder,
            size,
        } => {
            let root = match root {
                Some(root) => files::root(core, root).await?,
                None => home_dir()?,
            };
            let (terminals, shell) = core
                .with(|core| (core.terminals.clone(), core.shell.clone()))
                .await?;
            blocking(move || {
                let folder = folder.filter(|folder| can_start_in(folder.as_path(), &root));
                let dir = folder.as_ref().map_or(root.as_path(), HostPath::as_path);
                terminals.open(terminal_id, shell.as_ref(), dir, size)
            })
            .await??;
            Ok(Reply::Ok)
        }
        Command::CloseTerminal { terminal_id } => {
            let terminals = core.with(|core| core.terminals.clone()).await?;
            blocking(move || terminals.close(terminal_id)).await?;
            Ok(Reply::Ok)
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

fn check_secret(secret: &Secret) -> Result<(), HostError> {
    if secret.0.trim().is_empty() {
        return Err(HostError::InvalidRequest("the value is empty".into()));
    }
    if secret.0.len() > MAX_SECRET {
        return Err(HostError::InvalidRequest("the value is too long".into()));
    }
    Ok(())
}

// The file with the value, of one the thread's project has.
fn saved_secret(core: &mut Core, thread_id: ThreadId, name: &str) -> Result<PathBuf, HostError> {
    let thread = (core.thread(thread_id))
        .ok_or_else(|| HostError::NotFound(format!("thread {thread_id}")))?;
    let project = find_project(core, thread.project_id)?;
    if !project.secrets.iter().any(|saved| saved == name) {
        return Err(HostError::NotFound(format!(
            "{} has no secret {name}",
            project.name
        )));
    }
    let path = core.secrets.saved_path(project.id, name);
    if !path.is_file() {
        return Err(HostError::NotFound(format!(
            "the value of {name} is gone, save it again"
        )));
    }
    Ok(path)
}

// A path from the client is ignored: it could be any file.
async fn find_secrets(
    core: &Shared,
    thread_id: ThreadId,
    content: &mut [ContentBlock],
) -> Result<(), HostError> {
    for block in content {
        if let ContentBlock::Secret { name, path } = block {
            let name = name.clone();
            let found = core
                .with(move |core| saved_secret(core, thread_id, &name))
                .await??;
            *path = Some(HostPath::from(found.as_path()));
        }
    }
    Ok(())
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
    let name = trimmed(name).unwrap_or_else(|| folder_name(&root));
    core.with(move |core| {
        if core.state.projects.iter().any(|p| p.root == root) {
            return Err(HostError::InvalidState(format!(
                "{root} is already a project"
            )));
        }
        if let Some(project) = core.store.hidden_project(&root)? {
            return show_project(core, project);
        }
        let project = Project {
            id: ProjectId::generate(),
            name,
            root,
            created_at: Timestamp::now(),
            custom_icon: false,
            secrets: Vec::new(),
        };
        core.store.put_project(&project)?;
        core.emit(HostEvent::ProjectAdded(project.clone()));
        Ok(Reply::Project { project })
    })
    .await?
}

fn folder_name(root: &HostPath) -> String {
    match root.as_path().file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => root.to_string(),
    }
}

async fn rename_project(
    core: &Shared,
    project_id: ProjectId,
    name: String,
) -> Result<Reply, HostError> {
    core.with(move |core| {
        let mut project = find_project(core, project_id)?;
        let name = trimmed(Some(name)).unwrap_or_else(|| folder_name(&project.root));
        if replace(&mut project.name, name) {
            core.store.put_project(&project)?;
            core.emit(HostEvent::ProjectUpdated(project.clone()));
        }
        Ok(Reply::Project { project })
    })
    .await?
}

async fn set_project_icon(
    core: &Shared,
    project_id: ProjectId,
    icon: Option<ProjectIcon>,
) -> Result<Reply, HostError> {
    if let Some(icon) = &icon {
        project_icon::check(icon)?;
    }
    core.with(move |core| {
        let mut project = find_project(core, project_id)?;
        project.custom_icon = icon.is_some();
        core.store.put_project_icon(&project, icon.as_ref())?;
        // Also when one replaces another and the project stays the same: clients load the icon
        // again on this.
        core.emit(HostEvent::ProjectUpdated(project.clone()));
        Ok(Reply::Project { project })
    })
    .await?
}

// The file first, so a name always has a value.
async fn save_secret(
    core: &Shared,
    project_id: ProjectId,
    name: String,
    secret: Secret,
    replace: bool,
) -> Result<Reply, HostError> {
    let name = secret_name(&name)
        .ok_or_else(|| HostError::InvalidRequest("the name needs letters or digits".into()))?;
    check_secret(&secret)?;
    core.with(move |core| {
        let mut project = find_project(core, project_id)?;
        let place = project.secrets.binary_search(&name);
        if place.is_ok() && !replace {
            return Err(HostError::InvalidState(format!("{name} is already saved")));
        }
        if core.secrets.is_inside(project.root.as_path()) {
            return Err(HostError::InvalidState(
                "this project's folder contains Kune's own data folder, where secrets are kept"
                    .into(),
            ));
        }
        (core.secrets.save(project_id, &name, &secret))
            .map_err(HostError::Secret)
            .inspect_err(|error| {
                tracing::warn!(%project_id, error = ?error, "couldn't save a secret");
            })?;
        if let Err(place) = place {
            project.secrets.insert(place, name);
            core.store.put_project(&project)?;
            core.emit(HostEvent::ProjectUpdated(project.clone()));
        }
        Ok(Reply::Project { project })
    })
    .await?
}

// The file first here too: once the name is gone, so is the value.
async fn remove_secret(
    core: &Shared,
    project_id: ProjectId,
    name: String,
) -> Result<Reply, HostError> {
    core.with(move |core| {
        let mut project = find_project(core, project_id)?;
        if let Ok(place) = project.secrets.binary_search(&name) {
            (core.secrets.remove(project_id, &name)).map_err(HostError::RemoveSecret)?;
            project.secrets.remove(place);
            core.store.put_project(&project)?;
            core.emit(HostEvent::ProjectUpdated(project.clone()));
        }
        Ok(Reply::Project { project })
    })
    .await?
}

fn find_project(core: &Core, project_id: ProjectId) -> Result<Project, HostError> {
    (core.state.projects.iter())
        .find(|project| project.id == project_id)
        .cloned()
        .ok_or_else(|| HostError::NotFound(format!("no project {project_id}")))
}

fn show_project(core: &mut Core, project: Project) -> Result<Reply, HostError> {
    let mut threads = core.store.hidden_threads()?;
    threads.retain(|thread| thread.project_id == project.id);
    set_idle(&core.store, &mut threads)?;
    core.store.show_project(project.id)?;
    core.emit(HostEvent::ProjectAdded(project.clone()));
    for thread in threads {
        core.emit(HostEvent::ThreadCreated(thread));
    }
    Ok(Reply::Project { project })
}

fn home_dir() -> Result<PathBuf, HostError> {
    std::env::home_dir().ok_or_else(|| HostError::NotFound("the host has no home folder".into()))
}

fn browse_folders(path: Option<HostPath>) -> Result<Reply, HostError> {
    let dir: PathBuf = match path {
        Some(path) if !path.as_path().is_absolute() => {
            return Err(HostError::InvalidRequest(format!(
                "{path} is not an absolute path"
            )));
        }
        Some(path) => path.as_path().components().collect(),
        None => home_dir()?,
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
    let trees = worktrees::of_project(core, project_id).await?;
    let checkpoints = checkpoints::of_project(core, project_id).await?;
    for thread_id in trees.iter().flat_map(|(_, threads, _)| threads) {
        if let Err(error) = stop_started(core, *thread_id).await {
            tracing::warn!(%thread_id, %error, "couldn't stop a removed project's thread");
        }
    }
    let reply = delete_project(core, project_id).await?;
    if let Some((root, _, trees)) = trees {
        worktrees::remove_all(core, &root, trees).await;
    }
    if let Some((root, threads)) = checkpoints {
        checkpoints::remove(&root, &threads).await;
    }
    Ok(reply)
}

async fn hide_project(core: &Shared, project_id: ProjectId) -> Result<Reply, HostError> {
    let owners = core
        .with(move |core| {
            core.warm.discard_project(project_id);
            (core.state.threads.iter())
                .filter(|thread| thread.project_id == project_id)
                .filter_map(|thread| core.started_owner(thread.id))
                .collect::<Vec<_>>()
        })
        .await?;
    // At once: each may take all of `stop_grace`.
    let mut stopping = JoinSet::new();
    for owner in owners {
        stopping.spawn(async move { owner.stop().await });
    }
    while let Some(stopped) = stopping.join_next().await {
        if let Ok(Err(error)) = stopped {
            tracing::warn!(%project_id, %error, "couldn't stop a hidden project's thread");
        }
    }
    core.with(move |core| {
        if !core.state.projects.iter().any(|p| p.id == project_id) {
            return Err(HostError::NotFound(format!("no project {project_id}")));
        }
        core.store.hide_project(project_id)?;
        core.emit(HostEvent::ProjectRemoved { project_id });
        Ok(Reply::Ok)
    })
    .await?
}

async fn delete_project(core: &Shared, project_id: ProjectId) -> Result<Reply, HostError> {
    core.with(move |core| {
        if !core.state.projects.iter().any(|p| p.id == project_id) {
            return Err(HostError::NotFound(format!("no project {project_id}")));
        }
        core.store.delete_project(project_id)?;
        if let Err(error) = core.secrets.remove_project(project_id) {
            tracing::warn!(%project_id, %error, "couldn't delete a removed project's secrets");
        }
        core.emit(HostEvent::ProjectRemoved { project_id });
        Ok(Reply::Ok)
    })
    .await?
}

async fn project_icon(core: &Shared, project_id: ProjectId) -> Result<Reply, HostError> {
    let (root, chosen) = core
        .with(move |core| {
            let project = find_project(core, project_id)?;
            let chosen = match project.custom_icon {
                true => core.store.project_icon(project_id)?,
                false => None,
            };
            Ok::<_, HostError>((project.root, chosen))
        })
        .await??;
    if chosen.is_some() {
        return Ok(Reply::ProjectIcon { icon: chosen });
    }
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
    pub checkout: Checkout,
    pub config: RunConfig,
    pub parent: Option<ThreadId>,
    pub forked_from: Option<ForkedFrom>,
}

// Where a new thread works.
pub(crate) enum Checkout {
    Project,
    // Another thread's worktree.
    Shared(Worktree),
    New {
        options: Option<WorktreeOptions>,
        // The folder whose branch is the current one; the project's without it.
        from: Option<PathBuf>,
    },
}

// A `thread_id` the host already has was created by an earlier try whose reply got lost: it
// answers with that thread, as long as it's in the same project.
pub(crate) async fn create_thread(core: &Shared, new: NewThread) -> Result<Thread, HostError> {
    let NewThread {
        thread_id,
        project_id,
        harness,
        title,
        checkout,
        config,
        parent,
        forked_from,
    } = new;
    let title = trimmed(title).unwrap_or_else(|| DEFAULT_THREAD_TITLE.to_owned());
    let name = title.clone();
    let store = |worktree: Option<Worktree>| {
        core.with(move |core| {
            if let Some(existing) = created_before(core, thread_id, project_id)? {
                return Ok(existing);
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
                worktree,
                status: ThreadStatus::Idle,
                archived: false,
                pinned_at: None,
                parent,
                forked_from,
                unread: false,
                muted: false,
                hidden: None,
                config,
                created_at: now,
                updated_at: now,
            };
            core.store.put_thread(&thread)?;
            core.emit(HostEvent::ThreadCreated(thread.clone()));
            Ok(thread)
        })
    };
    let (options, from) = match checkout {
        Checkout::Project => return store(None).await?,
        Checkout::Shared(tree) => return store(Some(tree)).await?,
        Checkout::New { options, from } => (options, from),
    };
    let _lock = worktrees::lock(core).await?;
    let found = core.with(move |core| {
        let existing = created_before(core, thread_id, project_id)?;
        let project = (core.state.projects.iter())
            .find(|p| p.id == project_id)
            .cloned()
            .ok_or_else(|| HostError::NotFound(format!("no project {project_id}")))?;
        Ok::<_, HostError>((existing, project))
    });
    let (existing, project) = found.await??;
    if let Some(existing) = existing {
        return Ok(existing);
    }
    let from = from.unwrap_or_else(|| project.root.as_path().to_owned());
    let tree = worktrees::create(core, &project, &from, options, &name).await?;
    let stored = store(Some(tree.clone())).await.flatten();
    if stored.is_err() {
        worktrees::undo(&project, &tree).await;
    }
    stored
}

async fn installed(core: &Shared, harness_id: HarnessId) -> Result<(), HostError> {
    let id = harness_id.clone();
    let harness = core.with(move |core| core.harness(&id)).await?;
    match harness.map(|harness| harness.info()) {
        Some(info) if info.available => Ok(()),
        Some(info) => Err(HostError::InvalidState(format!(
            "{} isn’t installed",
            info.name
        ))),
        None => Err(HostError::InvalidState(format!(
            "harness {harness_id} is not available"
        ))),
    }
}

// The thread to continue, if the turn it's left at is over.
async fn fork_source(
    core: &Shared,
    from: ForkedFrom,
    harness: HarnessId,
) -> Result<Thread, HostError> {
    installed(core, harness).await?;
    core.with(move |core| {
        let source = (core.thread(from.thread_id).cloned())
            .ok_or_else(|| HostError::NotFound(format!("no thread {}", from.thread_id)))?;
        let state = core.store.thread_state(from.thread_id)?;
        if !(state.items.iter()).any(|item| item.turn_id == Some(from.turn_id)) {
            return Err(HostError::NotFound(format!("no turn {}", from.turn_id)));
        }
        if (state.active_turn).is_some_and(|turn| turn.turn_id == from.turn_id) {
            return Err(HostError::InvalidState("that turn is still running".into()));
        }
        Ok(source)
    })
    .await?
}

fn created_before(
    core: &Core,
    thread_id: Option<ThreadId>,
    project_id: ProjectId,
) -> Result<Option<Thread>, HostError> {
    let existing = (core.state.threads.iter()).find(|thread| Some(thread.id) == thread_id);
    match existing {
        Some(thread) if thread.project_id != project_id => Err(HostError::InvalidState(format!(
            "thread {} is in another project",
            thread.id
        ))),
        existing => Ok(existing.cloned()),
    }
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
