use std::collections::VecDeque;

use protocol::{HostEvent, HostState, Project, ProjectId, Seq, Thread, ThreadId};
use tokio::sync::broadcast;

use crate::{
    HostError,
    subscription::{CatchUp, HostSubscription, Subscription},
};

const EVENT_BUFFER: usize = 1024;
const RECENT_EVENTS: usize = 256;

/// The host stream: state, a short in-memory buffer for reconnects, and live subscribers.
pub(super) struct HostLog {
    state: HostState,
    recent: VecDeque<(Seq, HostEvent)>,
    events: broadcast::Sender<(Seq, HostEvent)>,
}

impl HostLog {
    pub fn new(state: HostState) -> Self {
        Self {
            state,
            recent: VecDeque::with_capacity(RECENT_EVENTS),
            events: broadcast::channel(EVENT_BUFFER).0,
        }
    }

    pub fn state(&self) -> &HostState {
        &self.state
    }

    /// Callers persist the change first.
    pub fn emit(&mut self, event: HostEvent) {
        let seq = self.state.seq.next();
        self.state.apply(seq, &event).expect("seq is the next one");
        if self.recent.len() == RECENT_EVENTS {
            self.recent.pop_front();
        }
        self.recent.push_back((seq, event.clone()));
        let _ = self.events.send((seq, event));
    }

    /// Replays from the recent buffer if it still covers `since`, otherwise a snapshot.
    pub fn subscribe(&self, since: Option<Seq>) -> HostSubscription {
        let live = self.events.subscribe();
        let catch_up = match since.and_then(|since| self.replay(since)) {
            Some(events) => CatchUp::Replay(events),
            None => CatchUp::Snapshot(self.state.clone()),
        };
        Subscription { catch_up, live }
    }

    /// The events after `since`, or `None` if the buffer no longer has them all.
    fn replay(&self, since: Seq) -> Option<Vec<(Seq, HostEvent)>> {
        if since == self.state.seq {
            return Some(Vec::new());
        }
        let (first, _) = self.recent.front()?;
        if since > self.state.seq || *first > since.next() {
            return None;
        }
        Some(
            self.recent
                .iter()
                .filter(|(seq, _)| *seq > since)
                .cloned()
                .collect(),
        )
    }

    pub fn project(&self, project_id: ProjectId) -> Result<&Project, HostError> {
        self.state
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| HostError::not_found(format!("project {project_id}")))
    }

    pub fn thread(&self, thread_id: ThreadId) -> Result<&Thread, HostError> {
        self.state
            .threads
            .iter()
            .find(|t| t.id == thread_id)
            .ok_or_else(|| HostError::not_found(format!("thread {thread_id}")))
    }
}
