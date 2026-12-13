//! What a stream subscriber gets: a catch-up, then live updates from the same moment, so
//! nothing falls between the two.

use protocol::{HostEvent, HostState, Seq, ThreadDelta, ThreadEvent, ThreadState};
use tokio::sync::broadcast;

pub(crate) enum CatchUp<S, E> {
    Snapshot(S),
    /// The events after the subscriber's `since`; empty if it's already current.
    Replay(Vec<(Seq, E)>),
}

pub(crate) struct Subscription<S, E, U> {
    pub catch_up: CatchUp<S, E>,
    pub live: broadcast::Receiver<U>,
}

pub(crate) type HostSubscription = Subscription<HostState, HostEvent, (Seq, HostEvent)>;
pub(crate) type ThreadSubscription = Subscription<ThreadState, ThreadEvent, ThreadUpdate>;

#[derive(Clone, Debug)]
pub(crate) enum ThreadUpdate {
    Event { seq: Seq, event: ThreadEvent },
    Delta(ThreadDelta),
}
