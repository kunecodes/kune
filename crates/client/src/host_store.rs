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

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{AppContext, Entity, TestAppContext};
    use protocol::{ThreadStatus, Timestamp};

    use super::*;

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::generate(),
            name: name.into(),
            root: format!("/repos/{name}").into(),
            created_at: Timestamp(0),
            custom_icon: false,
            secrets: Vec::new(),
        }
    }

    fn thread(project_id: ProjectId, updated_at: i64, archived: bool) -> Thread {
        Thread {
            id: ThreadId::generate(),
            project_id,
            title: "thread".into(),
            harness: HarnessId::CLAUDE_CODE,
            worktree: None,
            status: ThreadStatus::Idle,
            archived,
            pinned_at: None,
            parent: None,
            unread: false,
            muted: false,
            forked_from: None,
            hidden: None,
            config: Default::default(),
            created_at: Timestamp(0),
            updated_at: Timestamp(updated_at),
        }
    }

    fn store(cx: &mut TestAppContext) -> (Entity<HostStore>, Rc<RefCell<Vec<HostStoreEvent>>>) {
        let store = cx.new(|_| HostStore::default());
        let events = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&store, move |_, event, _| events.borrow_mut().push(*event))
                .detach();
        });
        (store, events)
    }

    #[gpui::test]
    fn threads_sorted_with_archived_apart(cx: &mut TestAppContext) {
        let (store, _) = store(cx);
        let a = project("a");
        let old = thread(a.id, 1, false);
        let new = thread(a.id, 3, false);
        let archived = thread(a.id, 2, true);
        let other = thread(ProjectId::generate(), 4, false);
        let state = HostState {
            projects: vec![a.clone()],
            threads: vec![old.clone(), archived.clone(), other, new.clone()],
            harnesses: vec![],
        };
        store.update(cx, |store, cx| store.apply_snapshot(state, cx));

        store.read_with(cx, |store, _| {
            let threads = store.threads(a.id);
            assert_eq!(threads.active, vec![&new, &old]);
            assert_eq!(threads.archived, vec![&archived]);
            assert_eq!(store.project(a.id), Some(&a));
            assert_eq!(store.thread(old.id), Some(&old));
        });
    }

    #[gpui::test]
    fn pinned_threads_come_first(cx: &mut TestAppContext) {
        let (store, _) = store(cx);
        let a = project("a");
        let newest = thread(a.id, 9, false);
        let pinned_first = Thread {
            pinned_at: Some(Timestamp(1)),
            ..thread(a.id, 1, false)
        };
        let pinned_later = Thread {
            pinned_at: Some(Timestamp(2)),
            ..thread(a.id, 2, false)
        };
        let state = HostState {
            projects: vec![a.clone()],
            threads: vec![newest.clone(), pinned_first.clone(), pinned_later.clone()],
            harnesses: vec![],
        };
        store.update(cx, |store, cx| store.apply_snapshot(state, cx));

        store.read_with(cx, |store, _| {
            let active = store.threads(a.id).active;
            assert_eq!(active, vec![&pinned_later, &pinned_first, &newest]);
        });
    }

    #[gpui::test]
    fn events_apply_and_emit(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        let a = project("a");
        let t = thread(a.id, 1, false);
        let state = HostState {
            projects: vec![a.clone()],
            threads: vec![t.clone()],
            harnesses: vec![],
        };
        store.update(cx, |store, cx| {
            store.apply_snapshot(state, cx);
            store.apply_event(&HostEvent::ProjectAdded(project("b")), cx);
            store.apply_event(&HostEvent::Unknown, cx);
            store.apply_event(&HostEvent::ProjectRemoved { project_id: a.id }, cx);
            assert_eq!(store.projects().len(), 1);
            assert_eq!(store.thread(t.id), None);
        });

        let events = events.borrow();
        assert_eq!(events.len(), 4);
        assert_eq!(events[0], HostStoreEvent::Snapshot);
        assert!(matches!(events[1], HostStoreEvent::ProjectAdded(_)));
        assert_eq!(events[2], HostStoreEvent::ThreadRemoved(t.id));
        assert_eq!(events[3], HostStoreEvent::ProjectRemoved(a.id));
    }

    #[gpui::test]
    fn a_later_snapshot_replaces_everything(cx: &mut TestAppContext) {
        let (store, _) = store(cx);
        store.update(cx, |store, cx| {
            assert!(!store.is_loaded());
            store.apply_event(&HostEvent::ProjectAdded(project("a")), cx);
            let state = HostState {
                projects: vec![project("b")],
                threads: vec![],
                harnesses: vec![],
            };
            store.apply_snapshot(state, cx);
            assert!(store.is_loaded());
            let names: Vec<_> = store.projects().iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, ["b"]);
        });
    }
}
