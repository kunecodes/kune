//! Fixtures shared by the unit tests.

use protocol::{
    EndReason, HarnessId, Item, ItemKind, ItemStatus, Project, ProjectId, Session, SessionId,
    Thread, ThreadEvent, ThreadId, ThreadStatus, Timestamp,
};

use crate::store::{Store, StoreHandle};

pub(crate) fn project() -> Project {
    Project {
        id: ProjectId::generate(),
        name: "kune".into(),
        root: "/src/kune".into(),
        created_at: Timestamp(1),
    }
}

pub(crate) fn thread(project_id: ProjectId) -> Thread {
    Thread {
        id: ThreadId::generate(),
        project_id,
        title: "New thread".into(),
        harness: HarnessId::CLAUDE_CODE,
        worktree: None,
        status: ThreadStatus::Idle,
        archived: false,
        created_at: Timestamp(1),
        updated_at: Timestamp(1),
    }
}

/// A Claude Code session, open or already `Completed`.
pub(crate) fn session(thread_id: ThreadId, ended: bool) -> Session {
    Session {
        id: SessionId::generate(),
        thread_id,
        harness: HarnessId::CLAUDE_CODE,
        harness_session_id: None,
        model: None,
        started_at: Timestamp(1),
        ended_at: ended.then_some(Timestamp(2)),
        end_reason: ended.then_some(EndReason::Completed),
    }
}

pub(crate) fn assistant_item(session_id: SessionId, status: ItemStatus, text: &str) -> Item {
    Item::new(
        session_id,
        None,
        status,
        ItemKind::AssistantMessage { text: text.into() },
    )
}

/// A completed assistant message.
pub(crate) fn message(session_id: SessionId, text: &str) -> ThreadEvent {
    ThreadEvent::ItemCompleted(assistant_item(session_id, ItemStatus::Completed, text))
}

/// A store thread holding one project with one thread.
pub(crate) fn store_with_thread() -> (StoreHandle, ThreadId) {
    let store = Store::open_in_memory().unwrap();
    let project = project();
    let thread = thread(project.id);
    store.put_project(&project).unwrap();
    store.put_thread(&thread).unwrap();
    let (handle, _) = StoreHandle::spawn(store).unwrap();
    (handle, thread.id)
}
