use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use protocol::{ProjectId, ThreadId, TurnId};

use crate::{HostError, shared::Shared};

// Messages and the ends of turns wait for a checkpoint, but not longer than this.
const LIMIT: Duration = Duration::from_secs(5);

// The files of a thread's folder at the start and the end of each of its turns, kept in its
// repository as `<thread>/<turn>/start` and `…/end`.
pub(crate) struct Checkpoints {
    thread_id: ThreadId,
    folder: PathBuf,
    // Taken before a message went out, for the turn it starts.
    before: Option<String>,
    // The turn that has a start and no end yet.
    turn: Option<TurnId>,
    // It takes too long here.
    off: bool,
}

impl Checkpoints {
    pub fn new(thread_id: ThreadId, folder: PathBuf) -> Self {
        Self {
            thread_id,
            folder,
            before: None,
            turn: None,
            off: false,
        }
    }

    // Before the agent has the message, as it may change files before its turn is reported.
    pub async fn before_message(&mut self) {
        self.before = self.take().await;
    }

    // Agents start turns by themselves too: those begin with what's there now.
    pub async fn start(&mut self, turn: TurnId) {
        self.turn = None;
        let tree = match self.before.take() {
            Some(tree) => Some(tree),
            None => self.take().await,
        };
        if let Some(tree) = tree
            && self.keep(turn, "start", &tree).await
        {
            self.turn = Some(turn);
        }
    }

    pub async fn end(&mut self) {
        self.before = None;
        if let Some(turn) = self.turn.take()
            && let Some(tree) = self.take().await
        {
            self.keep(turn, "end", &tree).await;
        }
    }

    // The turn was withdrawn.
    pub async fn forget(&mut self) {
        if let Some(turn) = self.turn.take() {
            let turn = format!("{}/{turn}", self.thread_id);
            if let Err(error) = git::drop_snapshots(&self.folder, &[turn]).await {
                tracing::warn!(thread_id = %self.thread_id, %error, "couldn't drop a checkpoint");
            }
        }
    }

    async fn take(&mut self) -> Option<String> {
        if self.off {
            return None;
        }
        let thread_id = self.thread_id;
        match tokio::time::timeout(LIMIT, git::snapshot(&self.folder)).await {
            Ok(Ok(tree)) => tree,
            Ok(Err(error)) => {
                tracing::warn!(%thread_id, %error, "couldn't take a checkpoint");
                None
            }
            Err(_) => {
                tracing::warn!(%thread_id, "checkpoints take too long here; no more for this thread");
                self.off = true;
                None
            }
        }
    }

    async fn keep(&self, turn: TurnId, which: &str, tree: &str) -> bool {
        let name = format!("{}/{turn}/{which}", self.thread_id);
        let kept = git::keep_snapshot(&self.folder, &name, tree).await;
        if let Err(error) = &kept {
            tracing::warn!(thread_id = %self.thread_id, %error, "couldn't keep a checkpoint");
        }
        kept.is_ok()
    }
}

pub(crate) async fn of_project(
    core: &Shared,
    project_id: ProjectId,
) -> Result<Option<(PathBuf, Vec<ThreadId>)>, HostError> {
    core.with(move |core| {
        let project = core.state.projects.iter().find(|p| p.id == project_id)?;
        let threads = (core.state.threads.iter())
            .filter(|thread| thread.project_id == project_id)
            .map(|thread| thread.id)
            .collect();
        Some((project.root.as_path().to_owned(), threads))
    })
    .await
}

pub(crate) async fn remove(root: &Path, threads: &[ThreadId]) {
    let threads: Vec<String> = threads.iter().map(ToString::to_string).collect();
    if let Err(error) = git::drop_snapshots(root, &threads).await {
        tracing::debug!(root = %root.display(), %error, "no checkpoints dropped");
    }
}
