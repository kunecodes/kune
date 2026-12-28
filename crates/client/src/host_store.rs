use std::cmp::Reverse;

use gpui::{Context, EventEmitter};
use protocol::{
    FileRoot, HarnessId, HarnessInfo, HostEvent, HostPath, HostState, Project, ProjectId, Thread,
    ThreadId, ThreadStatus,
};

#[derive(Default)]
pub struct HostStore {
    state: HostState,
    loaded: bool,
}

/// Every change also notifies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostStoreEvent {
    /// A snapshot replaced everything.
    Snapshot,
    ProjectAdded(ProjectId),
    ProjectUpdated(ProjectId),
    ProjectRemoved(ProjectId),
    ThreadCreated(ThreadId),
    ThreadUpdated(ThreadId),
    ThreadRemoved(ThreadId),
    HarnessUpdated,
}

impl EventEmitter<HostStoreEvent> for HostStore {}

/// Pinned first, most recently pinned on top; then most recently updated first.
#[derive(Default, Debug)]
pub struct ProjectThreads<'a> {
    pub active: Vec<&'a Thread>,
    pub archived: Vec<&'a Thread>,
}

impl HostStore {
    /// Whether the first snapshot has arrived, to tell "no projects" from "not loaded yet".
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn projects(&self) -> &[Project] {
        &self.state.projects
    }

    pub fn project(&self, id: ProjectId) -> Option<&Project> {
        self.state.projects.iter().find(|p| p.id == id)
    }

    pub fn threads(&self, project_id: ProjectId) -> ProjectThreads<'_> {
        let mut threads: Vec<&Thread> = self
            .state
            .threads
            .iter()
            .filter(|t| t.project_id == project_id)
            .collect();
        threads.sort_by_key(|t| Reverse((t.pinned_at, t.updated_at, t.created_at, t.id.as_uuid())));
        let (archived, active) = threads.into_iter().partition(|t| t.archived);
        ProjectThreads { active, archived }
    }

    pub fn all_threads(&self) -> &[Thread] {
        &self.state.threads
    }

    pub fn thread(&self, id: ThreadId) -> Option<&Thread> {
        self.state.threads.iter().find(|t| t.id == id)
    }

    // `None` if the project, or the thread's worktree, is gone.
    pub fn folder(&self, root: FileRoot) -> Option<&HostPath> {
        match root.thread_id {
            Some(thread) => Some(&self.thread(thread)?.worktree.as_ref()?.path),
            None => Some(&self.project(root.project_id)?.root),
        }
    }

    pub fn children(&self, id: ThreadId) -> impl Iterator<Item = &Thread> {
        (self.state.threads.iter()).filter(move |t| t.parent == Some(id))
    }

    // A running thread whose child waits for the user waits on it, since its approvals show there.
    pub fn status(&self, thread: &Thread) -> ThreadStatus {
        let waiting = || {
            (self.children(thread.id))
                .any(|child| child.status == ThreadStatus::AwaitingApproval && !child.archived)
        };
        match thread.status {
            ThreadStatus::Running if waiting() => ThreadStatus::AwaitingApproval,
            status => status,
        }
    }

    pub fn harness(&self, id: &HarnessId) -> Option<&HarnessInfo> {
        self.state.harnesses.iter().find(|h| h.id == *id)
    }

    pub fn harnesses(&self) -> &[HarnessInfo] {
        &self.state.harnesses
    }

    pub(crate) fn apply_snapshot(&mut self, state: HostState, cx: &mut Context<Self>) {
        self.state = state;
        self.loaded = true;
        cx.emit(HostStoreEvent::Snapshot);
        cx.notify();
    }

    pub(crate) fn apply_event(&mut self, event: &HostEvent, cx: &mut Context<Self>) {
        let removed_threads: Vec<ThreadId> = match event {
            HostEvent::ProjectRemoved { project_id } => self
                .state
                .threads
                .iter()
                .filter(|t| t.project_id == *project_id)
                .map(|t| t.id)
                .collect(),
            _ => Vec::new(),
        };
        self.state.apply(event);
        for thread_id in removed_threads {
            cx.emit(HostStoreEvent::ThreadRemoved(thread_id));
        }
        let change = match event {
            HostEvent::ProjectAdded(project) => HostStoreEvent::ProjectAdded(project.id),
            HostEvent::ProjectUpdated(project) => HostStoreEvent::ProjectUpdated(project.id),
            HostEvent::ProjectRemoved { project_id } => HostStoreEvent::ProjectRemoved(*project_id),
            HostEvent::ThreadCreated(thread) => HostStoreEvent::ThreadCreated(thread.id),
            HostEvent::ThreadUpdated(thread) => HostStoreEvent::ThreadUpdated(thread.id),
            HostEvent::ThreadRemoved { thread_id } => HostStoreEvent::ThreadRemoved(*thread_id),
            HostEvent::HarnessUpdated(_) => HostStoreEvent::HarnessUpdated,
            HostEvent::Unknown => return,
        };
        cx.emit(change);
        cx.notify();
    }
}
