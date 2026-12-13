use std::{
    panic,
    sync::{Arc, Mutex, PoisonError},
};

use protocol::{HostEvent, HostState};
use tokio::sync::broadcast;

use crate::{HostError, Store, StoreError};

const EVENT_CAPACITY: usize = 256;

pub(crate) struct Core {
    pub store: Store,
    pub state: HostState,
    events: broadcast::Sender<HostEvent>,
}

impl Core {
    pub fn load(store: Store) -> Result<Self, StoreError> {
        let state = HostState {
            projects: store.projects()?,
            threads: store.threads()?,
        };
        Ok(Self {
            store,
            state,
            events: broadcast::channel(EVENT_CAPACITY).0,
        })
    }

    /// The receiver gets exactly the events after the snapshot: both happen under the lock
    /// `emit` runs under.
    pub fn subscribe(&self) -> (HostState, broadcast::Receiver<HostEvent>) {
        (self.state.clone(), self.events.subscribe())
    }

    /// Call once the change is in the store, so no client sees what a crash would lose.
    pub fn emit(&mut self, event: HostEvent) {
        self.state.apply(&event);
        let _ = self.events.send(event);
    }
}

#[derive(Clone)]
pub(crate) struct Shared(Arc<Mutex<Core>>);

impl Shared {
    pub fn new(core: Core) -> Self {
        Self(Arc::new(Mutex::new(core)))
    }

    pub async fn with<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Core) -> R + Send + 'static,
    ) -> Result<R, HostError> {
        let core = self.0.clone();
        let task = tokio::task::spawn_blocking(move || {
            f(&mut core.lock().unwrap_or_else(PoisonError::into_inner))
        });
        match task.await {
            Ok(result) => Ok(result),
            Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
            Err(_) => Err(HostError::Stopped),
        }
    }

    /// Skipped if a task that outlived the runtime still holds the lock.
    pub fn checkpoint(&self) {
        let Ok(core) = self.0.try_lock() else {
            tracing::warn!("store busy at shutdown, skipping the WAL checkpoint");
            return;
        };
        if let Err(error) = core.store.checkpoint() {
            tracing::error!(%error, "failed to checkpoint the store");
        }
    }
}
