use protocol::{ItemStatus, Seq, ThreadDelta, ThreadEvent, ThreadId, ThreadState, Timestamp};
use tokio::sync::broadcast;

use crate::{
    store::{StoreError, StoreHandle},
    subscription::{CatchUp, Subscription, ThreadSubscription, ThreadUpdate},
};

const UPDATE_BUFFER: usize = 1024;

/// A thread's event stream: its state, its persisted log and its live subscribers.
pub(super) struct ThreadLog {
    state: ThreadState,
    store: StoreHandle,
    updates: broadcast::Sender<ThreadUpdate>,
}

impl ThreadLog {
    /// Replays the thread's stored events through the shared reducer.
    pub async fn load(thread_id: ThreadId, store: StoreHandle) -> Result<Self, StoreError> {
        let state = store.call(move |s| s.load_thread(thread_id)).await?;
        Ok(Self {
            state,
            store,
            updates: broadcast::channel(UPDATE_BUFFER).0,
        })
    }

    pub fn state(&self) -> &ThreadState {
        &self.state
    }

    /// Assigns the next `Seq`, writes the event, applies it, then broadcasts it, so no
    /// subscriber sees an event a crash would lose. On a write error nothing changes.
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
    pub fn delta(&mut self, delta: ThreadDelta) {
        if self.state.apply_delta(&delta) {
            let _ = self.updates.send(ThreadUpdate::Delta(delta));
        }
    }

    pub fn subscriber_count(&self) -> usize {
        self.updates.receiver_count()
    }

    /// Replays from the store when `since` is known, otherwise a snapshot. Always a snapshot
    /// while an item is in progress: replay can't rebuild streamed text, and a subscriber that
    /// lagged may have missed deltas.
    pub async fn subscribe(&self, since: Option<Seq>) -> ThreadSubscription {
        let live = self.updates.subscribe();
        let in_progress = self
            .state
            .items
            .iter()
            .any(|item| item.status == ItemStatus::InProgress);
        let catch_up = match since {
            Some(since) if !in_progress && since <= self.state.seq => self.replay(since).await,
            _ => CatchUp::Snapshot(self.state.clone()),
        };
        Subscription { catch_up, live }
    }

    /// The events after `since`, falling back to a snapshot if the store fails.
    async fn replay(&self, since: Seq) -> CatchUp<ThreadState, ThreadEvent> {
        if since == self.state.seq {
            return CatchUp::Replay(Vec::new());
        }
        let thread_id = self.state.thread_id;
        match self
            .store
            .call(move |s| s.events_after(thread_id, since))
            .await
        {
            Ok(events) => CatchUp::Replay(events),
            Err(error) => {
                tracing::warn!(?thread_id, %error, "replay failed, sending a snapshot");
                CatchUp::Snapshot(self.state.clone())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use protocol::{ItemKind, SessionId};

    use super::*;
    use crate::test_support::{assistant_item, message, store_with_thread};

    #[tokio::test]
    async fn emitted_events_survive_a_reload() {
        let (store, thread_id) = store_with_thread();
        let mut log = ThreadLog::load(thread_id, store.clone()).await.unwrap();
        let mut sub = log.subscribe(None).await;
        assert!(matches!(sub.catch_up, CatchUp::Snapshot(ref s) if s.seq == Seq::ZERO));

        let event = message(SessionId::generate(), "hi");
        assert_eq!(log.emit(event).await.unwrap(), Seq(1));
        assert!(matches!(
            sub.live.recv().await.unwrap(),
            ThreadUpdate::Event { seq: Seq(1), .. }
        ));

        let reloaded = ThreadLog::load(thread_id, store).await.unwrap();
        assert_eq!(reloaded.state, log.state);
    }

    #[tokio::test]
    async fn replays_after_since() {
        let (store, thread_id) = store_with_thread();
        let mut log = ThreadLog::load(thread_id, store).await.unwrap();
        for _ in 0..3 {
            log.emit(message(SessionId::generate(), "hi"))
                .await
                .unwrap();
        }
        let CatchUp::Replay(events) = log.subscribe(Some(Seq(1))).await.catch_up else {
            panic!("expected a replay");
        };
        assert_eq!(
            events.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
            [Seq(2), Seq(3)]
        );
        assert!(matches!(
            log.subscribe(Some(Seq(3))).await.catch_up,
            CatchUp::Replay(ref events) if events.is_empty()
        ));
        assert!(matches!(
            log.subscribe(Some(Seq(9))).await.catch_up,
            CatchUp::Snapshot(_)
        ));
    }

    #[tokio::test]
    async fn in_progress_items_force_a_snapshot_with_deltas() {
        let (store, thread_id) = store_with_thread();
        let mut log = ThreadLog::load(thread_id, store).await.unwrap();
        let started = assistant_item(SessionId::generate(), ItemStatus::InProgress, "");
        let item_id = started.id;
        log.emit(ThreadEvent::ItemStarted(started)).await.unwrap();
        log.delta(ThreadDelta::Text {
            item_id,
            text: "hello".into(),
        });

        let CatchUp::Snapshot(state) = log.subscribe(Some(Seq::ZERO)).await.catch_up else {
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
