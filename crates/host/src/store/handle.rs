use std::{io, sync::mpsc, thread::JoinHandle};

use tokio::sync::oneshot;

use super::{Store, StoreError};

type Job = Box<dyn FnOnce(&mut Store) + Send>;

/// Async access to a `Store` running on its own thread. Cheap to clone; jobs run one at a
/// time, in the order they were sent. The thread exits once every handle is dropped.
#[derive(Clone)]
pub struct StoreHandle {
    tx: mpsc::Sender<Job>,
}

impl StoreHandle {
    pub fn spawn(mut store: Store) -> io::Result<(Self, JoinHandle<()>)> {
        let (tx, rx) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name("kune-store".into())
            .spawn(move || {
                for job in rx {
                    job(&mut store);
                }
                if let Err(error) = store.close() {
                    tracing::error!(%error, "failed to close the store");
                }
            })?;
        Ok((Self { tx }, thread))
    }

    /// Runs `f` on the store thread. Works on any executor.
    pub async fn call<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<R, StoreError> + Send + 'static,
    ) -> Result<R, StoreError> {
        let (reply, rx) = oneshot::channel();
        let job: Job = Box::new(move |store| {
            let _ = reply.send(f(store));
        });
        self.tx.send(job).map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::project;

    #[tokio::test]
    async fn handle_runs_jobs_on_the_store_thread() {
        let (store, thread) = StoreHandle::spawn(Store::open_in_memory().unwrap()).unwrap();
        let project = project();
        let put = project.clone();
        store.call(move |s| s.put_project(&put)).await.unwrap();
        let projects = store.call(|s| s.projects()).await.unwrap();
        assert_eq!(projects, vec![project]);
        drop(store);
        thread.join().unwrap();
    }
}
