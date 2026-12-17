use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use protocol::{DeviceId, ErrorCode, ProtocolError, Reply, RequestId};
use tokio::sync::watch;

// Longer than a client keeps a request (30 s), so any repeat finds the first run.
const REMEMBER: Duration = Duration::from_secs(5 * 60);
const MAX_REMEMBERED: usize = 4096;

type Outcome = Result<Reply, ProtocolError>;

// Each client device's recent requests, so one sent again after a reconnect isn't run twice.
#[derive(Clone, Default)]
pub(crate) struct Requests(Arc<Mutex<HashMap<(DeviceId, RequestId), Entry>>>);

struct Entry {
    outcome: watch::Receiver<Option<Outcome>>,
    at: Instant,
}

impl Requests {
    // Runs the command the first time; a repeat waits for that run and gets its outcome.
    pub async fn run<F>(
        &self,
        device_id: DeviceId,
        id: RequestId,
        start: impl FnOnce() -> F,
    ) -> Outcome
    where
        F: Future<Output = Outcome>,
    {
        let (mut outcome, first) = {
            let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            prune(&mut entries);
            match entries.get(&(device_id, id)) {
                Some(entry) => (entry.outcome.clone(), None),
                None => {
                    let (tx, rx) = watch::channel(None);
                    let entry = Entry {
                        outcome: rx.clone(),
                        at: Instant::now(),
                    };
                    entries.insert((device_id, id), entry);
                    (rx, Some(tx))
                }
            }
        };
        if let Some(tx) = first {
            let result = start().await;
            _ = tx.send(Some(result.clone()));
            return result;
        }
        match outcome.wait_for(Option::is_some).await {
            Ok(result) => result.clone().expect("waited for it"),
            Err(_) => Err(ProtocolError::new(
                ErrorCode::Internal,
                "the first try of this request ended without an answer",
            )),
        }
    }
}

fn prune(entries: &mut HashMap<(DeviceId, RequestId), Entry>) {
    let done = |entry: &Entry| entry.outcome.borrow().is_some();
    entries.retain(|_, entry| !done(entry) || entry.at.elapsed() < REMEMBER);
    if entries.len() >= MAX_REMEMBERED {
        entries.retain(|_, entry| !done(entry));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn a_repeat_gets_the_first_answer_without_running_again() {
        let requests = Requests::default();
        let runs = Arc::new(AtomicUsize::new(0));
        let device = DeviceId::generate();
        let id = RequestId::generate();
        let run = |runs: Arc<AtomicUsize>| async move {
            runs.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Ok(Reply::Ok)
        };

        let (first, second) = tokio::join!(
            requests.run(device, id, || run(runs.clone())),
            requests.run(device, id, || run(runs.clone())),
        );
        assert_eq!((first, second), (Ok(Reply::Ok), Ok(Reply::Ok)));
        let later = requests.run(device, id, || run(runs.clone())).await;
        assert_eq!(later, Ok(Reply::Ok));
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        let other_device = requests.run(DeviceId::generate(), id, || run(runs.clone()));
        assert_eq!(other_device.await, Ok(Reply::Ok));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }
}
