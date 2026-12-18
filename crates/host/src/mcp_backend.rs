use std::sync::Arc;

use identity::Identity;
use mcp::{Backend, Device, McpFuture};
use protocol::{
    EndReason, HostState, Seq, SessionId, ThreadEvent, ThreadId, ThreadState, Timestamp,
};

use crate::{shared::Shared, thread::ThreadHandle};

// The host as Kune's MCP tools see it.
pub(crate) struct McpBackend {
    identity: Arc<Identity>,
    core: Shared,
}

impl McpBackend {
    pub fn new(identity: Arc<Identity>, core: Shared) -> Self {
        Self { identity, core }
    }
}

enum Source {
    Owner(ThreadHandle),
    Stored(Box<ThreadState>),
}

impl Backend for McpBackend {
    fn device(&self) -> Device {
        Device {
            id: self.identity.id(),
            name: self.identity.name().to_owned(),
        }
    }

    fn state(&self) -> McpFuture<Option<HostState>> {
        let core = self.core.clone();
        Box::pin(async move { core.with(|core| core.snapshot()).await.ok() })
    }

    // Reading doesn't start an owner: one that's running has the live state, otherwise the
    // stored events are all there is.
    fn thread(&self, thread_id: ThreadId) -> McpFuture<Option<ThreadState>> {
        let core = self.core.clone();
        Box::pin(async move {
            let source = core
                .with(move |core| {
                    if !core
                        .state
                        .threads
                        .iter()
                        .any(|thread| thread.id == thread_id)
                    {
                        return None;
                    }
                    if let Some(owner) = core.started_owner(thread_id) {
                        return Some(Source::Owner(owner));
                    }
                    match core.store.thread_state(thread_id) {
                        Ok(state) => Some(Source::Stored(Box::new(state))),
                        Err(error) => {
                            tracing::error!(%thread_id, %error, "couldn't read a thread for MCP");
                            None
                        }
                    }
                })
                .await
                .ok()??;
            match source {
                Source::Owner(owner) => owner.state().await.ok(),
                Source::Stored(state) => Some(end_stale_sessions(*state)),
            }
        })
    }
}

// Sessions still open in the log ended with the host that ran them; the owner records that when
// it starts, so a copy read before then says the same.
fn end_stale_sessions(mut state: ThreadState) -> ThreadState {
    let open: Vec<SessionId> = (state.sessions.iter())
        .filter(|session| session.ended_at.is_none())
        .map(|session| session.id)
        .collect();
    for session_id in open {
        let event = ThreadEvent::SessionEnded {
            session_id,
            reason: EndReason::Stopped,
            at: Timestamp::now(),
        };
        let _ = state.apply(Seq(state.seq.0 + 1), &event);
    }
    state
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use protocol::{
        HarnessId, Item, ItemKind, ItemStatus, Project, ProjectId, RunConfig, Session, Thread,
        ThreadStatus,
    };

    use super::*;
    use crate::{Store, shared::Core};

    #[tokio::test]
    async fn reading_a_thread_without_starting_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let project = Project {
            id: ProjectId::generate(),
            name: "kune".into(),
            root: dir.path().into(),
            created_at: Timestamp::now(),
        };
        let thread = Thread {
            id: ThreadId::generate(),
            project_id: project.id,
            title: "Fix the relay".into(),
            harness: HarnessId::CODEX,
            worktree: None,
            status: ThreadStatus::Idle,
            archived: false,
            pinned_at: None,
            config: RunConfig::default(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        };
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();
        let session = Session {
            id: SessionId::generate(),
            thread_id: thread.id,
            harness: HarnessId::CODEX,
            harness_session_id: None,
            model: None,
            started_at: Timestamp::now(),
            ended_at: None,
            end_reason: None,
        };
        let item = Item::new(
            session.id,
            None,
            ItemStatus::InProgress,
            ItemKind::AssistantMessage {
                text: "On it".into(),
            },
        );
        store
            .append_thread_event(thread.id, Seq(1), &ThreadEvent::SessionStarted(session))
            .unwrap();
        store
            .append_thread_event(thread.id, Seq(2), &ThreadEvent::ItemStarted(item))
            .unwrap();
        let core = Core::load(
            store,
            Vec::new(),
            dir.path().to_owned(),
            Duration::from_secs(1),
            None,
        )
        .unwrap();
        let shared = Shared::new(core);
        let identity = Arc::new(Identity::load_or_create_in(dir.path()).unwrap());
        let backend = McpBackend::new(identity, shared.clone());

        let state = backend.thread(thread.id).await.unwrap();
        assert_eq!(state.items[0].status, ItemStatus::Interrupted);
        assert!(state.sessions[0].ended_at.is_some());
        let started = shared.with(move |core| core.started_owner(thread.id).is_some());
        assert!(!started.await.unwrap());

        shared.owner(thread.id).await.unwrap();
        let state = backend.thread(thread.id).await.unwrap();
        assert_eq!(state.seq, Seq(3));
        assert_eq!(state.items[0].status, ItemStatus::Interrupted);

        assert!(backend.thread(ThreadId::generate()).await.is_none());
    }
}
