use std::path::Path;

use protocol::{ChangesScope, FileRoot, Reply, ThreadId, TurnId};

use crate::{HostError, branches::refused, checkpoints, files, history, shared::Shared};

pub(crate) async fn list(
    core: &Shared,
    root: FileRoot,
    scope: ChangesScope,
) -> Result<Reply, HostError> {
    let mut base = None;
    let (prefix, found) = match scope {
        ChangesScope::Turns {
            thread_id,
            first,
            last,
        } => checkpoints::changes(core, thread_id, [first, last]).await?,
        scope => {
            let root = files::root(core, root).await?;
            let since = since(&root, scope).await?;
            let found = git::changes_since(&root, since.commit()).await;
            base = since.0.map(|base| base.name);
            let prefix = git::run(&root, &["rev-parse", "--show-prefix"]).await;
            (prefix.map_err(refused)?, found.map_err(refused)?)
        }
    };
    let (files, more) = history::changed(found);
    Ok(Reply::ChangedFiles {
        prefix,
        files,
        more,
        base,
    })
}

pub(crate) async fn file(
    core: &Shared,
    root: FileRoot,
    scope: ChangesScope,
    path: String,
    from: Option<&str>,
) -> Result<Reply, HostError> {
    if let ChangesScope::Turns {
        thread_id,
        first,
        last,
    } = scope
    {
        return checkpoints::file(core, thread_id, [first, last], &path, from).await;
    }
    let root = files::root(core, root).await?;
    let since = since(&root, scope).await?;
    let old = git::file_at(&root, since.commit(), from.unwrap_or(&path)).await;
    let old = (old.map_err(refused)?).and_then(|bytes| files::committed_text(&bytes));
    let top = git::toplevel(&root).await.map_err(refused)?;
    let new = tokio::task::spawn_blocking(move || files::text(&top, &path));
    let new = new.await.map_err(|_| HostError::Stopped)??;
    // Git may keep other line endings than it writes to the disk, and every line would differ.
    let [old, new] = [old, new].map(|text| Some(text?.replace("\r\n", "\n")));
    Ok(Reply::CommitFile { old, new })
}

// `None`: the last commit.
struct Since(Option<git::Base>);

impl Since {
    fn commit(&self) -> Option<&str> {
        self.0.as_ref().map(|base| base.commit.as_str())
    }
}

async fn since(root: &Path, scope: ChangesScope) -> Result<Since, HostError> {
    match scope {
        ChangesScope::Uncommitted => Ok(Since(None)),
        ChangesScope::Branch => match git::base(root).await.map_err(refused)? {
            Some(base) => Ok(Since(Some(base))),
            None => Err(HostError::NotFound(
                "There’s no default branch to compare with".into(),
            )),
        },
        ChangesScope::Turns { .. } | ChangesScope::Unknown => Err(HostError::Unsupported(
            "can't compare the files with that".into(),
        )),
    }
}

pub(crate) async fn of_turn(
    core: &Shared,
    thread_id: ThreadId,
    turn: TurnId,
) -> Result<Reply, HostError> {
    let (prefix, found) = checkpoints::changes(core, thread_id, [turn, turn]).await?;
    let (files, more) = history::changed(found);
    Ok(Reply::TurnChanges {
        prefix,
        files,
        more,
    })
}
