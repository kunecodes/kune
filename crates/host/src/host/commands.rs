//! The commands the host actor handles itself; thread commands go to the thread's actor. Each
//! writes to the store before emitting its host event, so no client sees a change a crash
//! would lose.

use protocol::{
    Command, HarnessId, HostEvent, HostPath, Project, ProjectId, Reply, Thread, ThreadId,
    ThreadStatus, Timestamp, Worktree,
};

use super::actor::HostActor;
use crate::{
    HostError,
    git::{self, GitError},
};

const DEFAULT_THREAD_TITLE: &str = "New thread";

impl HostActor {
    pub(super) async fn handle(&mut self, command: Command) -> Result<Reply, HostError> {
        match command {
            Command::CreateProject { root, name } => self.create_project(root, name).await,
            Command::RemoveProject { project_id } => self.remove_project(project_id).await,
            Command::CreateThread {
                project_id,
                harness,
                title,
                worktree,
            } => {
                self.create_thread(project_id, harness, title, worktree)
                    .await
            }
            Command::RenameThread { thread_id, title } => {
                let title = trimmed(Some(title))
                    .ok_or_else(|| HostError::invalid_request("title is empty"))?;
                self.update_thread(thread_id, |t| t.title = title).await
            }
            Command::ArchiveThread {
                thread_id,
                archived,
            } => self.archive_thread(thread_id, archived).await,
            Command::ListHarnesses => Ok(Reply::Harnesses {
                harnesses: self.harnesses.iter().map(|h| h.info()).collect(),
            }),
            Command::SendMessage { .. }
            | Command::Interrupt { .. }
            | Command::StopThread { .. }
            | Command::ResolveApproval { .. } => unreachable!("routed to the thread actor"),
            Command::Unknown => Err(HostError::Unsupported("unknown command".into())),
        }
    }

    /// `root` may be anywhere inside a repo; the project gets the repo's root.
    async fn create_project(
        &mut self,
        root: HostPath,
        name: Option<String>,
    ) -> Result<Reply, HostError> {
        if !root.as_path().is_dir() {
            return Err(HostError::invalid_request(format!(
                "{root} is not a directory"
            )));
        }
        let toplevel = match git::toplevel(root.as_path()).await {
            Ok(toplevel) => toplevel,
            Err(source @ GitError::Failed { .. }) => {
                return Err(HostError::NotARepo { path: root, source });
            }
            Err(error) => return Err(error.into()),
        };
        let root = HostPath::from(toplevel.as_path());
        if self.log.state().projects.iter().any(|p| p.root == root) {
            return Err(HostError::invalid_state(format!(
                "{root} is already a project"
            )));
        }
        let name = trimmed(name)
            .or_else(|| {
                toplevel
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| root.to_string());
        let project = Project {
            id: ProjectId::generate(),
            name,
            root,
            created_at: Timestamp::now(),
        };
        let stored = project.clone();
        self.store.call(move |s| s.put_project(&stored)).await?;
        self.log.emit(HostEvent::ProjectAdded(project.clone()));
        Ok(Reply::Project { project })
    }

    /// Worktree cleanup is best effort: removing the project shouldn't fail on one worktree,
    /// and a worktree git refuses to remove has uncommitted work, which stays on disk.
    async fn remove_project(&mut self, project_id: ProjectId) -> Result<Reply, HostError> {
        let repo = self.log.project(project_id)?.root.as_path().to_owned();
        let threads: Vec<Thread> = self
            .log
            .state()
            .threads
            .iter()
            .filter(|t| t.project_id == project_id)
            .cloned()
            .collect();
        for thread in &threads {
            self.stop_thread(thread.id).await;
        }
        for thread in threads.iter().filter(|t| !t.archived) {
            let Some(worktree) = &thread.worktree else {
                continue;
            };
            if let Err(error) = git::remove_worktree(&repo, worktree.path.as_path()).await {
                tracing::warn!(thread_id = ?thread.id, %error, "failed to remove worktree");
            }
        }
        let _ = std::fs::remove_dir(self.worktrees_dir.join(project_id.to_string()));
        self.store
            .call(move |s| s.delete_project(project_id))
            .await?;
        self.log.emit(HostEvent::ProjectRemoved { project_id });
        Ok(Reply::Ok)
    }

    async fn create_thread(
        &mut self,
        project_id: ProjectId,
        harness: HarnessId,
        title: Option<String>,
        worktree: bool,
    ) -> Result<Reply, HostError> {
        let repo = self.log.project(project_id)?.root.as_path().to_owned();
        if self.harness(&harness).is_none() {
            return Err(HostError::invalid_request(format!(
                "unknown harness {harness}"
            )));
        }
        let id = ThreadId::generate();
        let worktree = if worktree {
            let path = self
                .worktrees_dir
                .join(project_id.to_string())
                .join(id.to_string());
            let branch = branch_name(id);
            git::add_worktree(&repo, &path, &branch).await?;
            Some(Worktree {
                path: HostPath::from(path.as_path()),
                branch,
            })
        } else {
            None
        };
        let now = Timestamp::now();
        let thread = Thread {
            id,
            project_id,
            title: trimmed(title).unwrap_or_else(|| DEFAULT_THREAD_TITLE.to_owned()),
            harness,
            worktree,
            status: ThreadStatus::Idle,
            archived: false,
            created_at: now,
            updated_at: now,
        };
        let stored = thread.clone();
        if let Err(error) = self.store.call(move |s| s.put_thread(&stored)).await {
            if let Some(worktree) = &thread.worktree {
                let _ = git::remove_worktree(&repo, worktree.path.as_path()).await;
            }
            return Err(error.into());
        }
        self.log.emit(HostEvent::ThreadCreated(thread.clone()));
        Ok(Reply::Thread { thread })
    }

    /// Archiving stops the thread's actor (and its session), then removes the thread's worktree
    /// and keeps its branch; unarchiving checks the branch out again at the same path. If git
    /// refuses (e.g. uncommitted changes), nothing changes.
    async fn archive_thread(
        &mut self,
        thread_id: ThreadId,
        archived: bool,
    ) -> Result<Reply, HostError> {
        let thread = self.log.thread(thread_id)?.clone();
        if thread.archived == archived {
            return Ok(Reply::Thread { thread });
        }
        self.stop_thread(thread_id).await;
        if let Some(worktree) = &thread.worktree {
            let repo = self.log.project(thread.project_id)?.root.as_path();
            let path = worktree.path.as_path();
            if archived {
                git::remove_worktree(repo, path).await?;
            } else {
                git::restore_worktree(repo, path, &worktree.branch).await?;
            }
        }
        self.update_thread(thread_id, |t| t.archived = archived)
            .await
    }

    pub(super) async fn update_thread(
        &mut self,
        thread_id: ThreadId,
        change: impl FnOnce(&mut Thread),
    ) -> Result<Reply, HostError> {
        let mut thread = self.log.thread(thread_id)?.clone();
        change(&mut thread);
        thread.updated_at = Timestamp::now();
        let stored = thread.clone();
        self.store.call(move |s| s.put_thread(&stored)).await?;
        self.log.emit(HostEvent::ThreadUpdated(thread.clone()));
        Ok(Reply::Thread { thread })
    }
}

/// The trimmed text, or `None` if there's nothing left.
fn trimmed(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// `kune/<short-id>`, from the random end of the UUIDv7; its start is a timestamp, which
/// threads created close together share.
fn branch_name(thread_id: ThreadId) -> String {
    let id = thread_id.to_string();
    format!("kune/{}", &id[id.len() - 8..])
}
