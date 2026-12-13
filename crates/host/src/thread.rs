use protocol::{ItemStatus, Seq, ThreadDelta, ThreadEvent, ThreadId, ThreadState, Timestamp};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};

use crate::{
    Start,
    store::{StoreError, StoreHandle},
};

const UPDATE_BUFFER: usize = 1024;

#[derive(Clone, Debug)]
pub(crate) enum ThreadUpdate {
    Event { seq: Seq, event: ThreadEvent },
    Delta(ThreadDelta),
}

pub(crate) struct ThreadSubscription {
    pub start: Start<ThreadState, ThreadEvent>,
    pub updates: broadcast::Receiver<ThreadUpdate>,
}

enum ThreadMsg {
    Subscribe {
        since: Option<Seq>,
        reply: oneshot::Sender<ThreadSubscription>,
    },
}

/// The host's handle to one thread's actor.
pub(crate) struct ThreadHandle {
    tx: mpsc::UnboundedSender<ThreadMsg>,
    task: JoinHandle<()>,
}

impl ThreadHandle {
    /// Must be called inside the host runtime. The actor loads the thread's state first; if
    /// that fails it logs the error and exits.
    pub fn spawn(thread_id: ThreadId, store: StoreHandle) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(thread_id, store, rx));
        Self { tx, task }
    }

    /// The reply is dropped if the actor has stopped.
    pub fn subscribe(&self, since: Option<Seq>, reply: oneshot::Sender<ThreadSubscription>) {
        let _ = self.tx.send(ThreadMsg::Subscribe { since, reply });
    }

    pub fn is_stopped(&self) -> bool {
        self.tx.is_closed()
    }

    /// Closes the actor's inbox and waits for it to exit.
    pub async fn stop(self) {
        drop(self.tx);
        let _ = self.task.await;
    }
}

async fn run(thread_id: ThreadId, store: StoreHandle, mut rx: mpsc::UnboundedReceiver<ThreadMsg>) {
    let log = match ThreadLog::load(thread_id, store).await {
        Ok(log) => log,
        Err(error) => {
            tracing::error!(?thread_id, %error, "failed to load thread");
            return;
        }
    };
    tracing::debug!(?thread_id, seq = %log.state.seq, "thread actor started");
    while let Some(msg) = rx.recv().await {
        match msg {
            ThreadMsg::Subscribe { since, reply } => {
                let _ = reply.send(log.subscribe(since).await);
            }
        }
    }
    tracing::debug!(?thread_id, "thread actor stopped");
}

/// A thread's event stream: its state, its persisted log and its live subscribers.
pub(crate) struct ThreadLog {
    state: ThreadState,
    store: StoreHandle,
    updates: broadcast::Sender<ThreadUpdate>,
}

impl ThreadLog {
    /// Replays the thread's stored events through the shared reducer.
    pub async fn load(thread_id: ThreadId, store: StoreHandle) -> Result<Self, StoreError> {
        let state = store.call(move |s| s.load_thread(thread_id)).await?;
        let (updates, _) = broadcast::channel(UPDATE_BUFFER);
        Ok(Self {
            state,
            store,
            updates,
        })
    }

    /// Assigns the next `Seq`, writes the event, applies it, then broadcasts it, so no
    /// subscriber sees an event a crash would lose. On a write error nothing changes.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "harness sessions will emit events")
    )]
    pub async fn emit(&mut self, event: ThreadEvent) -> Result<Seq, StoreError> {
        let seq = self.state.seq.next();
        let thread_id = self.state.thread_id;
        let stored = event.clone();
        self.store
            .call(move |s| s.append_event(thread_id, seq, &stored, Timestamp::now()))
            .await?;
        self.state.apply(seq, &event).expect("seq is the next one");
        let _ = self.updates.send(ThreadUpdate::Event { seq, event });
        Ok(seq)
    }

    /// Deltas are applied and broadcast but never written.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "harness sessions will emit deltas")
    )]
    pub fn delta(&mut self, delta: ThreadDelta) {
        if self.state.apply_delta(&delta) {
            let _ = self.updates.send(ThreadUpdate::Delta(delta));
        }
    }

    /// Replays from the store when `since` is known, otherwise a snapshot. Always a snapshot
    /// while an item is in progress: replay can't rebuild streamed text, and a subscriber that
    /// lagged may have missed deltas.
    pub async fn subscribe(&self, since: Option<Seq>) -> ThreadSubscription {
        let updates = self.updates.subscribe();
        let in_progress = self
            .state
            .items
            .iter()
            .any(|item| item.status == ItemStatus::InProgress);
        let start = match since {
            _ if in_progress => Start::Snapshot(self.state.clone()),
            Some(since) if since == self.state.seq => Start::Replay(Vec::new()),
            Some(since) if since < self.state.seq => {
                let thread_id = self.state.thread_id;
                match self
                    .store
                    .call(move |s| s.events_after(thread_id, since))
                    .await
                {
                    Ok(events) => Start::Replay(events),
                    Err(error) => {
                        tracing::warn!(?thread_id, %error, "replay failed, sending a snapshot");
                        Start::Snapshot(self.state.clone())
                    }
                }
            }
            _ => Start::Snapshot(self.state.clone()),
        };
        ThreadSubscription { start, updates }
    }
}

#[cfg(test)]
mod tests {
    use protocol::{
        HarnessId, Item, ItemId, ItemKind, Project, ProjectId, SessionId, Thread, ThreadStatus,
    };

    use super::*;
    use crate::store::Store;

    async fn setup() -> (StoreHandle, ThreadId) {
        let store = Store::open_in_memory().unwrap();
        let project = Project {
            id: ProjectId::generate(),
            name: "p".into(),
            root: "/p".into(),
            created_at: Timestamp(0),
        };
        let thread = Thread {
            id: ThreadId::generate(),
            project_id: project.id,
            title: "t".into(),
            harness: HarnessId::CLAUDE_CODE,
            worktree: None,
            status: ThreadStatus::Idle,
            archived: false,
            created_at: Timestamp(0),
            updated_at: Timestamp(0),
        };
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();
        let (handle, _) = StoreHandle::spawn(store).unwrap();
        (handle, thread.id)
    }

    fn item(status: ItemStatus) -> Item {
        Item {
            id: ItemId::generate(),
            session_id: SessionId::generate(),
            turn_id: None,
            status,
            created_at: Timestamp(0),
            kind: ItemKind::AssistantMessage {
                text: String::new(),
            },
        }
    }

    #[tokio::test]
    async fn emitted_events_survive_a_reload() {
        let (store, thread_id) = setup().await;
        let mut log = ThreadLog::load(thread_id, store.clone()).await.unwrap();
        let mut sub = log.subscribe(None).await;
        assert!(matches!(sub.start, Start::Snapshot(ref s) if s.seq == Seq::ZERO));

        let event = ThreadEvent::ItemCompleted(item(ItemStatus::Completed));
        assert_eq!(log.emit(event.clone()).await.unwrap(), Seq(1));
        assert!(matches!(
            sub.updates.recv().await.unwrap(),
            ThreadUpdate::Event { seq: Seq(1), .. }
        ));

        let reloaded = ThreadLog::load(thread_id, store).await.unwrap();
        assert_eq!(reloaded.state, log.state);
    }

    #[tokio::test]
    async fn replays_after_since() {
        let (store, thread_id) = setup().await;
        let mut log = ThreadLog::load(thread_id, store).await.unwrap();
        for _ in 0..3 {
            log.emit(ThreadEvent::ItemCompleted(item(ItemStatus::Completed)))
                .await
                .unwrap();
        }
        let Start::Replay(events) = log.subscribe(Some(Seq(1))).await.start else {
            panic!("expected a replay");
        };
        assert_eq!(
            events.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
            [Seq(2), Seq(3)]
        );
        assert!(matches!(
            log.subscribe(Some(Seq(3))).await.start,
            Start::Replay(ref events) if events.is_empty()
        ));
        assert!(matches!(
            log.subscribe(Some(Seq(9))).await.start,
            Start::Snapshot(_)
        ));
    }

    #[tokio::test]
    async fn in_progress_items_force_a_snapshot_with_deltas() {
        let (store, thread_id) = setup().await;
        let mut log = ThreadLog::load(thread_id, store).await.unwrap();
        let started = item(ItemStatus::InProgress);
        let item_id = started.id;
        log.emit(ThreadEvent::ItemStarted(started)).await.unwrap();
        log.delta(ThreadDelta::Text {
            item_id,
            text: "hello".into(),
        });

        let Start::Snapshot(state) = log.subscribe(Some(Seq::ZERO)).await.start else {
            panic!("expected a snapshot");
        };
        assert_eq!(
            state.items[0].kind,
            ItemKind::AssistantMessage {
                text: "hello".into()
            }
        );
    }
}
