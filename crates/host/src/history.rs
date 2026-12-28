use std::path::Path;

use protocol::{
    GitCommit, GitCommitFile, GitLines, GitRef, GitRefKind, GitRepository, GitTips, GitUpstream,
    Reply, Timestamp,
};

use crate::{
    HostError,
    branches::{refused, wire},
    files,
};

const WEEKS: usize = 12;
const MAX_COMMITS: u32 = 1000;
const MAX_FOUND: u32 = 200;
const MAX_FILES: usize = 2000;

pub(crate) async fn repository(root: &Path) -> Result<Reply, HostError> {
    let now = Timestamp::now().0 / 1000;
    let found = match git::repository(root, WEEKS, now).await {
        Ok(found) => found,
        Err(git::GitError::Failed { .. }) if git::git_dir(root).await.is_err() => {
            return Ok(Reply::Repository { repository: None });
        }
        Err(error) => return Err(refused(error)),
    };
    let repository = GitRepository {
        head: wire(found.head),
        prefix: found.prefix,
        url: found.url,
        upstream: (found.upstream).map(|(ahead, behind)| GitUpstream { ahead, behind }),
        last_commit: found.last.map(commit),
        weeks: found.weeks,
    };
    Ok(Reply::Repository {
        repository: Some(Box::new(repository)),
    })
}

pub(crate) async fn commits(
    root: &Path,
    tips: &GitTips,
    query: Option<&str>,
    skip: u32,
    limit: u32,
) -> Result<Reply, HostError> {
    let tips = match tips {
        GitTips::Head => git::Tips::Head,
        GitTips::Branch { name } => git::Tips::Branch(name),
        GitTips::All => git::Tips::All,
        GitTips::Unknown => {
            return Err(HostError::Unsupported(
                "can't list the commits from there".into(),
            ));
        }
    };
    let query = query.map(str::trim).filter(|query| !query.is_empty());
    let limit = limit.clamp(
        1,
        if query.is_some() {
            MAX_FOUND
        } else {
            MAX_COMMITS
        },
    );
    // One over, to know whether there are more.
    let found = match query {
        Some(query) => git::search_log(root, tips, query, limit + 1).await,
        None => git::log(root, tips, skip, limit + 1).await,
    };
    let found = found.map_err(refused)?;
    let more = found.len() > limit as usize;
    Ok(Reply::Commits {
        commits: (found.into_iter().take(limit as usize))
            .map(commit)
            .collect(),
        more,
    })
}

pub(crate) async fn details(root: &Path, id: &str) -> Result<Reply, HostError> {
    let (message, files) = git::commit(root, id).await.map_err(refused)?;
    let (files, more) = changed(files);
    Ok(Reply::Commit {
        message,
        files,
        more,
    })
}

pub(crate) async fn file(
    root: &Path,
    id: &str,
    path: &str,
    from: Option<&str>,
) -> Result<Reply, HostError> {
    sides(git::file_in_commit(root, id, path, from).await)
}

// And whether there are more than these.
pub(crate) fn changed(files: Vec<git::CommitFile>) -> (Vec<GitCommitFile>, bool) {
    let more = files.len() > MAX_FILES;
    let files = (files.into_iter().take(MAX_FILES))
        .map(|file| GitCommitFile {
            path: file.path,
            from: file.from,
            status: files::status(file.status),
            lines: (file.lines).map(|(added, removed)| GitLines { added, removed }),
        })
        .collect();
    (files, more)
}

pub(crate) fn sides(
    found: Result<[Option<Vec<u8>>; 2], git::GitError>,
) -> Result<Reply, HostError> {
    let [old, new] = found
        .map_err(refused)?
        .map(|bytes| files::committed_text(&bytes?));
    Ok(Reply::CommitFile { old, new })
}

fn commit(commit: git::Commit) -> GitCommit {
    let refs = (commit.refs.into_iter())
        .map(|found| GitRef {
            name: found.name,
            kind: match found.kind {
                git::RefKind::Branch => GitRefKind::Branch,
                git::RefKind::Remote => GitRefKind::Remote,
                git::RefKind::Tag => GitRefKind::Tag,
            },
        })
        .collect();
    GitCommit {
        id: commit.id,
        parents: commit.parents,
        author: commit.author,
        authored_at: Timestamp(commit.authored_at.saturating_mul(1000)),
        refs,
        subject: commit.subject,
        unpushed: commit.unpushed,
    }
}
