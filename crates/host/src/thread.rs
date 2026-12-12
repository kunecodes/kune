use protocol::ThreadId;
use tokio::{sync::mpsc, task::JoinHandle};

pub(crate) enum ThreadMsg {}

/// The host's handle to one thread's actor.
pub struct ThreadHandle {
    thread_id: ThreadId,
    tx: mpsc::UnboundedSender<ThreadMsg>,
    task: JoinHandle<()>,
}

impl ThreadHandle {
    /// Must be called inside the host runtime.
    pub fn spawn(thread_id: ThreadId) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(ThreadActor { thread_id, rx }.run());
        Self {
            thread_id,
            tx,
            task,
        }
    }

    pub fn thread_id(&self) -> ThreadId {
        self.thread_id
    }

    /// Closes the actor's inbox and waits for it to exit.
    pub async fn stop(self) {
        drop(self.tx);
        let _ = self.task.await;
    }
}

struct ThreadActor {
    thread_id: ThreadId,
    rx: mpsc::UnboundedReceiver<ThreadMsg>,
}

impl ThreadActor {
    #[expect(clippy::never_loop, reason = "ThreadMsg has no variants yet")]
    async fn run(mut self) {
        tracing::debug!(thread_id = ?self.thread_id, "thread actor started");
        while let Some(msg) = self.rx.recv().await {
            match msg {}
        }
        tracing::debug!(thread_id = ?self.thread_id, "thread actor stopped");
    }
}
