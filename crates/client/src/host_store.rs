use std::cmp::Reverse;

use gpui::{Context, EventEmitter};
use protocol::{HostEvent, HostState, Project, ProjectId, Seq, Thread, ThreadId};

/// The host's projects and threads: what the sidebar shows. The `Client` keeps it current
/// from the host stream.
#[derive(Default)]
pub struct HostStore {
    state: HostState,
    loaded: bool,
    catching_up: bool,
}

/// What changed, for views that care about one thing. Every change also notifies.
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
}

impl EventEmitter<HostStoreEvent> for HostStore {}

/// A project's threads, most recently updated first.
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
        threads.sort_by_key(|t| Reverse((t.updated_at, t.created_at, t.id.as_uuid())));
        let (archived, active) = threads.into_iter().partition(|t| t.archived);
        ProjectThreads { active, archived }
    }

    pub fn thread(&self, id: ThreadId) -> Option<&Thread> {
        self.state.threads.iter().find(|t| t.id == id)
    }

    /// The `since` for a fresh host subscription: replay from where this store is, or a
    /// snapshot if it has nothing yet.
    pub(crate) fn subscribe_since(&mut self) -> Option<Seq> {
        self.catching_up = false;
        self.loaded.then_some(self.state.seq)
    }

    pub(crate) fn apply_snapshot(&mut self, state: HostState, cx: &mut Context<Self>) {
        self.state = state;
        self.loaded = true;
        self.catching_up = false;
        cx.emit(HostStoreEvent::Snapshot);
        cx.notify();
    }

    /// Returns the `since` to resubscribe with after a gap, once per gap: the events still in
    /// flight from the old subscription would gap too. Ignores events before the first
    /// snapshot, since one is on its way and they're left over from an earlier subscription.
    pub(crate) fn apply_event(
        &mut self,
        seq: Seq,
        event: &HostEvent,
        cx: &mut Context<Self>,
    ) -> Option<Seq> {
        if !self.loaded {
            return None;
        }
        let before = self.state.seq;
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
        if let Err(gap) = self.state.apply(seq, event) {
            if self.catching_up {
                return None;
            }
            tracing::debug!(%gap, "host stream gap, resubscribing");
            self.catching_up = true;
            return Some(self.state.seq);
        }
        if self.state.seq == before {
            return None;
        }
        self.catching_up = false;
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
            HostEvent::Unknown => return None,
        };
        cx.emit(change);
        cx.notify();
        None
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{AppContext, Entity, TestAppContext};
    use protocol::{HarnessId, ThreadStatus, Timestamp};

    use super::*;

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::generate(),
            name: name.into(),
            root: format!("/repos/{name}").into(),
            created_at: Timestamp(0),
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
            seq: Seq(10),
            projects: vec![a.clone()],
            threads: vec![old.clone(), archived.clone(), other, new.clone()],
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
    fn events_apply_and_emit(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        let a = project("a");
        let t = thread(a.id, 1, false);
        let state = HostState {
            seq: Seq(10),
            projects: vec![a.clone()],
            threads: vec![t.clone()],
        };
        store.update(cx, |store, cx| {
            store.apply_snapshot(state, cx);
            let b = project("b");
            assert_eq!(
                store.apply_event(Seq(11), &HostEvent::ProjectAdded(b), cx),
                None
            );
            assert_eq!(
                store.apply_event(Seq(11), &HostEvent::ProjectAdded(project("c")), cx),
                None
            );
            let removed = HostEvent::ProjectRemoved { project_id: a.id };
            assert_eq!(store.apply_event(Seq(12), &removed, cx), None);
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
    fn gap_resubscribes_once(cx: &mut TestAppContext) {
        let (store, _) = store(cx);
        store.update(cx, |store, cx| {
            assert_eq!(store.subscribe_since(), None);
            let state = HostState {
                seq: Seq(10),
                ..Default::default()
            };
            store.apply_snapshot(state, cx);
            let added = |p| HostEvent::ProjectAdded(project(p));
            assert_eq!(store.apply_event(Seq(12), &added("a"), cx), Some(Seq(10)));
            assert_eq!(store.apply_event(Seq(13), &added("b"), cx), None);
            assert_eq!(store.apply_event(Seq(11), &added("c"), cx), None);
            assert_eq!(store.apply_event(Seq(13), &added("d"), cx), Some(Seq(11)));
            assert_eq!(store.subscribe_since(), Some(Seq(11)));
        });
    }
}
