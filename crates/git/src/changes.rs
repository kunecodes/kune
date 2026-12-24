use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::Path,
};

use crate::{
    CommitFile, GitError, Status, blocking, default_branch, head,
    log::{blob, files},
    run, run_raw, toplevel,
};

// The lines of larger new files aren't counted.
const MAX_COUNTED: u64 = 1024 * 1024;
// Nor those of any more new files than this.
const MAX_NEW: usize = 2000;
// Git looks this far for a zero to tell whether a file is text.
const TEXT_CHECK: usize = 8000;

// Where the current branch comes from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Base {
    // The branch, with its remote for a remote one: `origin/main`.
    pub name: String,
    // The last commit the two share.
    pub commit: String,
}

// The default branch, or what the remote has of it when that's the current one. `None` if there's
// none to tell, or no commit yet.
pub async fn base(path: &Path) -> Result<Option<Base>, GitError> {
    let head = head(path).await?;
    let Some(name) = default_branch(path).await.filter(|_| head.commit.is_some()) else {
        return Ok(None);
    };
    let commit = async |name: &str| {
        // By its full name, as a tag may have the short one.
        for place in ["heads", "remotes"] {
            let full = format!("refs/{place}/{name}^{{commit}}");
            if let Ok(id) = run(path, &["rev-parse", "-q", "--verify", &full]).await {
                return Some(id);
            }
        }
        None
    };
    let remote = format!("origin/{name}");
    let (name, tip) = match commit(&remote).await {
        Some(tip) if head.branch.as_ref() == Some(&name) => (remote, tip),
        _ => match commit(&name).await {
            Some(tip) => (name, tip),
            None => return Ok(None),
        },
    };
    // Without a commit they share, all of it differs.
    let shared = run(path, &["merge-base", &tip, "HEAD"]).await;
    Ok(Some(Base {
        name,
        commit: shared.unwrap_or(tip),
    }))
}

// How the files of the repository `path` is in differ from a commit as they are now, staged or not,
// with the new ones git doesn't know yet, by path from the repository's top. Without a commit it's
// the last one. Only reads, unlike `snapshot`.
pub async fn changes_since(path: &Path, commit: Option<&str>) -> Result<Vec<CommitFile>, GitError> {
    let root = toplevel(path).await?;
    let unborn = commit.is_none() && head(&root).await?.commit.is_none();
    let mut found = match unborn {
        true => Vec::new(),
        false => {
            let args = [
                // Reading must not take the index's lock from an agent.
                "--no-optional-locks",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-relative",
                "-M",
                "-z",
                "--raw",
                "--numstat",
                commit.unwrap_or("HEAD"),
                "--",
            ];
            files(&run_raw(&root, &args).await?)
        }
    };
    let mut args = vec!["ls-files", "--others", "--exclude-standard", "-z"];
    if unborn {
        args.push("--cached");
    }
    let listed = run_raw(&root, &args).await?;
    let new = blocking(move || Ok(new_files(&root, &listed))).await?;

    // One can be here twice: in a conflict, or out of the index but still in the folder.
    found.extend(new);
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut changes: Vec<CommitFile> = Vec::new();
    for file in found {
        match places.get(&file.path) {
            Some(ix) => {
                let known = &mut changes[*ix];
                known.status = Status::Modified;
                known.lines = file.lines.filter(|_| file.status == Status::Modified);
            }
            None => {
                places.insert(file.path.clone(), changes.len());
                changes.push(file);
            }
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(changes)
}

// A file in a commit, or in the last one, by its path from the repository's top. `None` if it isn't
// there.
pub async fn file_at(
    path: &Path,
    commit: Option<&str>,
    file: &str,
) -> Result<Option<Vec<u8>>, GitError> {
    blob(path, &format!("{}:{file}", commit.unwrap_or("HEAD"))).await
}

fn new_files(root: &Path, listed: &[u8]) -> Vec<CommitFile> {
    let listed = String::from_utf8_lossy(listed);
    (listed.split('\0'))
        // A repository in this one ends with a `/`.
        .filter(|path| !path.is_empty() && !path.ends_with('/'))
        .enumerate()
        .map(|(ix, path)| CommitFile {
            path: path.to_owned(),
            from: None,
            status: Status::New,
            lines: (ix < MAX_NEW)
                .then(|| count_lines(&root.join(path)).ok().flatten())
                .flatten()
                .map(|lines| (lines, 0)),
        })
        .collect()
}

// `None` if it isn't text, or too large.
fn count_lines(path: &Path) -> io::Result<Option<u32>> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_COUNTED {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_COUNTED)
        .read_to_end(&mut bytes)?;
    if bytes[..bytes.len().min(TEXT_CHECK)].contains(&0) {
        return Ok(None);
    }
    let ends = bytes.iter().filter(|byte| **byte == b'\n').count();
    let unfinished = bytes.last().is_some_and(|last| *last != b'\n');
    Ok(Some(ends as u32 + u32::from(unfinished)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        create, switch,
        tests::{git, repo},
    };

    fn told(files: &[CommitFile]) -> Vec<String> {
        (files.iter())
            .map(|file| {
                let from = (file.from.as_ref()).map_or(String::new(), |from| format!("{from} > "));
                let lines = (file.lines).map_or("?".to_owned(), |(added, removed)| {
                    format!("+{added} -{removed}")
                });
                format!("{:?} {from}{} {lines}", file.status, file.path)
            })
            .collect()
    }

    async fn since_last(path: &Path) -> Vec<String> {
        told(&changes_since(path, None).await.unwrap())
    }

    #[tokio::test]
    async fn every_kind_of_change_since_the_last_commit() {
        let dir = repo().await;
        let path = dir.path();
        std::fs::write(path.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(path.join("gone.txt"), "1\n2\n").unwrap();
        std::fs::write(path.join("old ä.txt"), "a line\n".repeat(20)).unwrap();
        std::fs::write(path.join("untracked.txt"), "same\n").unwrap();
        git(path, &["add", "."]).await;
        git(path, &["commit", "-q", "-m", "two"]).await;
        assert!(since_last(path).await.is_empty());

        let sub = path.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(path.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::remove_file(path.join("gone.txt")).unwrap();
        std::fs::write(path.join("staged.txt"), "staged\n").unwrap();
        git(path, &["mv", "old ä.txt", "sub/new.txt"]).await;
        git(path, &["add", "staged.txt"]).await;
        git(path, &["rm", "-q", "--cached", "untracked.txt"]).await;
        std::fs::write(sub.join("b.txt"), "1\n2\n3").unwrap();
        std::fs::write(sub.join("c.bin"), [0, 1]).unwrap();
        std::fs::write(sub.join("x.log"), "ignored").unwrap();
        std::fs::create_dir(sub.join("nested")).unwrap();
        git(&sub.join("nested"), &["init", "-q"]).await;
        std::fs::write(sub.join("nested/d.txt"), "d").unwrap();

        let expected = [
            "Modified a.txt +2 -1",
            "Deleted gone.txt +0 -2",
            "New staged.txt +1 -0",
            "New sub/b.txt +3 -0",
            "New sub/c.bin ?",
            "Modified old ä.txt > sub/new.txt +0 -0",
            "Modified untracked.txt ?",
        ];
        // The whole repository's from a folder in it too, whatever the user's settings.
        git(path, &["config", "diff.relative", "true"]).await;
        git(path, &["config", "diff.noprefix", "true"]).await;
        assert_eq!(since_last(&sub).await, expected);
        let old = file_at(&sub, None, "gone.txt").await.unwrap();
        assert_eq!(old.as_deref(), Some(&b"1\n2\n"[..]));
        assert_eq!(file_at(path, None, "staged.txt").await.unwrap(), None);
    }

    #[tokio::test]
    async fn before_the_first_commit_every_file_is_new() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        assert!(changes_since(path, None).await.is_err());
        git(path, &["init", "-q", "-b", "main"]).await;
        std::fs::write(path.join("a.txt"), "a\n").unwrap();
        std::fs::write(path.join("b.txt"), "b\n").unwrap();
        git(path, &["add", "a.txt"]).await;
        assert_eq!(
            since_last(path).await,
            ["New a.txt +1 -0", "New b.txt +1 -0"]
        );
        assert_eq!(base(path).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_conflicted_file_is_listed_once() {
        let dir = repo().await;
        let path = dir.path();
        create(path, "other").await.unwrap();
        std::fs::write(path.join("a.txt"), "theirs\n").unwrap();
        git(path, &["commit", "-q", "-am", "theirs"]).await;
        switch(path, "main").await.unwrap();
        std::fs::write(path.join("a.txt"), "ours\n").unwrap();
        git(path, &["commit", "-q", "-am", "ours"]).await;
        assert!(run(path, &["merge", "other"]).await.is_err());
        let found = changes_since(path, None).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].status, Status::Modified);
        assert_eq!(found[0].lines, Some((4, 0)));
    }

    #[tokio::test]
    async fn a_branch_is_compared_with_where_it_started() {
        let dir = repo().await;
        let path = dir.path();
        let start = run(path, &["rev-parse", "HEAD"]).await.unwrap();
        let named = |name: &str| {
            Some(Base {
                name: name.to_owned(),
                commit: start.clone(),
            })
        };
        create(path, "feature").await.unwrap();
        std::fs::write(path.join("b.txt"), "b\n").unwrap();
        git(path, &["add", "."]).await;
        git(path, &["commit", "-q", "-m", "on the branch"]).await;
        switch(path, "main").await.unwrap();
        std::fs::write(path.join("c.txt"), "c\n").unwrap();
        git(path, &["add", "."]).await;
        git(path, &["commit", "-q", "-m", "meanwhile"]).await;
        switch(path, "feature").await.unwrap();
        // As the branch, which has to be found all the same.
        git(path, &["tag", "main", "feature"]).await;
        std::fs::write(path.join("d.txt"), "d\n").unwrap();

        let found = base(path).await.unwrap();
        assert_eq!(found, named("main"));
        let changes = changes_since(path, Some(&start)).await.unwrap();
        assert_eq!(told(&changes), ["New b.txt +1 -0", "New d.txt +1 -0"]);

        // The default branch itself, with what the remote has of it.
        git(path, &["tag", "-d", "main"]).await;
        switch(path, "main").await.unwrap();
        git(path, &["update-ref", "refs/remotes/origin/main", &start]).await;
        let head = ["symbolic-ref", "refs/remotes/origin/HEAD"];
        git(path, &[&head[..], &["refs/remotes/origin/main"]].concat()).await;
        assert_eq!(base(path).await.unwrap(), named("origin/main"));
    }
}
