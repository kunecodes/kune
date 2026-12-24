use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use protocol::{ProjectId, Reply, ThreadId, TurnChanges, TurnId};

use crate::{HostError, branches::refused, history, shared::Shared};

// Messages and the ends of turns wait for a checkpoint, but not longer than this.
const LIMIT: Duration = Duration::from_secs(5);

// The files of a thread's folder at the start and the end of each of its turns, kept in its
// repository as `<thread>/<turn>/start` and `…/end`.
pub(crate) struct Checkpoints {
    thread_id: ThreadId,
    folder: PathBuf,
    // Taken before a message went out, for the turn it starts.
    before: Option<String>,
    // The turn that has a start and no end yet, and the start.
    turn: Option<(TurnId, String)>,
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
            self.turn = Some((turn, tree));
        }
    }

    // Gives back the turn and what it changed, if it did.
    pub async fn end(&mut self) -> Option<(TurnId, TurnChanges)> {
        self.before = None;
        let (turn, start) = self.turn.take()?;
        let end = self.take().await?;
        if !self.keep(turn, "end", &end).await || start == end {
            return None;
        }
        let names = names(self.thread_id, [turn, turn]);
        let compared = git::snapshot_changes(&self.folder, both(&names));
        let files = match tokio::time::timeout(LIMIT, compared).await {
            Ok(Ok(files)) => files,
            Ok(Err(error)) => {
                tracing::warn!(thread_id = %self.thread_id, %error, "couldn't compare checkpoints");
                return None;
            }
            Err(_) => {
                tracing::warn!(thread_id = %self.thread_id, "comparing checkpoints takes too long");
                return None;
            }
        };
        let lines = |count: fn((u32, u32)) -> u32| {
            (files.iter().filter_map(|file| file.lines))
                .fold(0, |sum: u32, lines| sum.saturating_add(count(lines)))
        };
        let changes = TurnChanges {
            files: files.len() as u32,
            added: lines(|(added, _)| added),
            removed: lines(|(_, removed)| removed),
        };
        (changes.files > 0).then_some((turn, changes))
    }

    // The turn was withdrawn.
    pub async fn forget(&mut self) {
        if let Some((turn, _)) = self.turn.take() {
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

// As `keep` names them: the start of the first turn and the end of the last.
fn names(thread_id: ThreadId, [first, last]: [TurnId; 2]) -> [String; 2] {
    [
        format!("{thread_id}/{first}/start"),
        format!("{thread_id}/{last}/end"),
    ]
}

fn both([start, end]: &[String; 2]) -> [&str; 2] {
    [start, end]
}

// What the thread's files were changed by from the one turn to the other, and the project's place in
// the repository.
pub(crate) async fn changes(
    core: &Shared,
    thread_id: ThreadId,
    turns: [TurnId; 2],
) -> Result<(String, Vec<git::CommitFile>), HostError> {
    let root = root(core, thread_id).await?;
    let found = git::snapshot_changes(&root, both(&names(thread_id, turns))).await;
    let found = found.map_err(|error| match error {
        git::GitError::Failed { .. } => {
            tracing::info!(%thread_id, %error, "no checkpoints to compare");
            let what = match turns {
                [first, last] if first == last => "What this turn changed",
                _ => "What this chat changed",
            };
            HostError::NotFound(format!("{what} isn’t kept anymore"))
        }
        error => refused(error),
    })?;
    let prefix = git::run(&root, &["rev-parse", "--show-prefix"]).await;
    Ok((prefix.map_err(refused)?, found))
}

pub(crate) async fn file(
    core: &Shared,
    thread_id: ThreadId,
    turns: [TurnId; 2],
    path: &str,
    from: Option<&str>,
) -> Result<Reply, HostError> {
    let root = root(core, thread_id).await?;
    let names = names(thread_id, turns);
    history::sides(git::file_in_snapshots(&root, both(&names), path, from).await)
}

// The project's folder: a worktree may be gone, and they all share the checkpoints.
async fn root(core: &Shared, thread_id: ThreadId) -> Result<PathBuf, HostError> {
    core.with(move |core| {
        let state = &core.state;
        let thread = state.threads.iter().find(|t| t.id == thread_id)?;
        let project = (state.projects.iter()).find(|p| p.id == thread.project_id)?;
        Some(project.root.as_path().to_owned())
    })
    .await?
    .ok_or_else(|| HostError::NotFound(format!("no thread {thread_id}")))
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
