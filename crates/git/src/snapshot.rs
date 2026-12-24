use std::{
    fs::{self, File},
    io,
    path::Path,
};

use crate::{
    CommitFile, GitError, git_dir,
    log::{blob, files},
    run, run_raw, run_with, toplevel,
};

const REFS: &str = "refs/kune/checkpoints";
// New files over this are left out: git would keep all of every version.
const MAX_NEW_FILE: u64 = 10 * 1024 * 1024;

// All the files of the repository `path` is in as they are now, besides ignored ones, as the ID of
// a tree in it. The user's index, branch and files stay as they are. `None` outside a repository.
// Git deletes a tree after some time unless `keep_snapshot` gives it a name.
pub async fn snapshot(path: &Path) -> Result<Option<String>, GitError> {
    let root = match toplevel(path).await {
        Ok(root) => root,
        Err(GitError::Failed { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let git_dir = git_dir(path).await?;
    let (index, dir) = blocking(move || {
        let dir = tempfile::Builder::new()
            .prefix("kune-snapshot-")
            .tempdir_in(&git_dir)?;
        let index = dir.path().join("index");
        copy_index(&git_dir.join("index"), &index)?;
        Ok((index, dir))
    })
    .await?;
    let git = async |args: &[&str], input: &[u8]| run_with(&root, args, Some(&index), input).await;

    // A user's `core.safecrlf` can refuse files over their line endings.
    let lenient = ["-c", "core.safecrlf=false"];
    git(&[&lenient[..], &["add", "-u"]].concat(), &[]).await?;
    let others = ["ls-files", "--others", "--exclude-standard", "-z"];
    let others = git(&others, &[]).await?;
    let folder = root.clone();
    let new = blocking(move || Ok(small_files(&folder, &others))).await?;
    if !new.is_empty() {
        // `--remove`: one that's gone by now is no error.
        let add = [
            "update-index",
            "--add",
            "--replace",
            "--remove",
            "-z",
            "--stdin",
        ];
        git(&[&lenient[..], &add].concat(), &new).await?;
    }
    let tree = git(&["write-tree"], &[]).await?;
    drop(dir);
    Ok(Some(String::from_utf8_lossy(&tree).trim().to_owned()))
}

// Under `name`, which can have `/` in it, until it's dropped. All worktrees share the names.
pub async fn keep_snapshot(path: &Path, name: &str, tree: &str) -> Result<(), GitError> {
    // The tree itself, not a commit of it: `git log --all` would show those.
    run(path, &["update-ref", &format!("{REFS}/{name}"), tree]).await?;
    Ok(())
}

// What differs between two kept ones, with paths from the repository's top.
pub async fn snapshot_changes(
    path: &Path,
    [old, new]: [&str; 2],
) -> Result<Vec<CommitFile>, GitError> {
    let (old, new) = (format!("{REFS}/{old}"), format!("{REFS}/{new}"));
    let args = [
        "diff-tree",
        "-r",
        "-M",
        "-z",
        "--raw",
        "--numstat",
        &old,
        &new,
    ];
    Ok(files(&run_raw(path, &args).await?))
}

// A file in each of two kept ones, by its path from the repository's top. `None` where it isn't
// there.
pub async fn file_in_snapshots(
    path: &Path,
    [old, new]: [&str; 2],
    file: &str,
    from: Option<&str>,
) -> Result<[Option<Vec<u8>>; 2], GitError> {
    let old = format!("{REFS}/{old}:{}", from.unwrap_or(file));
    let new = format!("{REFS}/{new}:{file}");
    Ok([blob(path, &old).await?, blob(path, &new).await?])
}

// Those in any of `folders`: `a` has `a/b` and `a/b/c`.
pub async fn drop_snapshots(path: &Path, folders: &[String]) -> Result<(), GitError> {
    let refs = run(path, &["for-each-ref", "--format=%(refname)", REFS]).await?;
    let dropped: String = (refs.lines())
        .filter(|name| {
            let name = (name.strip_prefix(REFS)).and_then(|name| name.strip_prefix('/'));
            name.is_some_and(|name| {
                (folders.iter()).any(|folder| {
                    (name.strip_prefix(folder.as_str())).is_some_and(|rest| rest.starts_with('/'))
                })
            })
        })
        .map(|name| format!("delete {name}\n"))
        .collect();
    if !dropped.is_empty() {
        run_with(path, &["update-ref", "--stdin"], None, dropped.as_bytes()).await?;
    }
    Ok(())
}

// A copy, so git needs to read only what changed since the user's own was written.
fn copy_index(from: &Path, to: &Path) -> io::Result<()> {
    let modified = match fs::metadata(from) {
        Ok(metadata) => metadata.modified()?,
        // Nothing was ever added.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    fs::copy(from, to)?;
    // Git checks files changed at the same moment as the index or later more closely, so a copy
    // that looks newer would hide changes.
    File::options().write(true).open(to)?.set_modified(modified)
}

// Of the paths `ls-files` gave, those to add. One that can't be read would fail all of them, and
// so would a repository in this one, which ends with a `/`.
fn small_files(root: &Path, listed: &[u8]) -> Vec<u8> {
    let mut small = Vec::new();
    for name in listed.split(|byte| *byte == 0) {
        let Ok(path) = std::str::from_utf8(name) else {
            continue;
        };
        if path.is_empty() || path.ends_with('/') {
            continue;
        }
        let path = root.join(path);
        let wanted = fs::symlink_metadata(&path).is_ok_and(|metadata| {
            metadata.is_symlink()
                || metadata.is_file() && metadata.len() <= MAX_NEW_FILE && File::open(&path).is_ok()
        });
        if wanted {
            small.extend_from_slice(name);
            small.push(0);
        }
    }
    small
}

async fn blocking<R: Send + 'static>(
    f: impl FnOnce() -> io::Result<R> + Send + 'static,
) -> Result<R, GitError> {
    let done = tokio::task::spawn_blocking(f).await;
    done.unwrap_or_else(|error| Err(io::Error::other(error)))
        .map_err(GitError::Index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Status, create,
        tests::{git, repo},
    };

    async fn taken(path: &Path) -> String {
        snapshot(path).await.unwrap().unwrap()
    }

    async fn listed(path: &Path, tree: &str) -> String {
        let args = ["-c", "core.quotePath=false", "ls-tree", "-r", "--name-only"];
        run(path, &[&args[..], &[tree]].concat()).await.unwrap()
    }

    async fn content(path: &Path, tree: &str, name: &str) -> String {
        let file = format!("{tree}:{name}");
        run(path, &["cat-file", "blob", &file]).await.unwrap()
    }

    async fn between(path: &Path, from: &str, to: &str) -> String {
        let args = ["diff-tree", "-r", "--name-status", from, to];
        run(path, &args).await.unwrap().replace('\t', " ")
    }

    #[tokio::test]
    async fn snapshots_have_every_change_and_leave_the_user_alone() {
        let dir = repo().await;
        let path = dir.path();
        std::fs::write(path.join(".gitignore"), "*.log").unwrap();
        std::fs::write(path.join("gone.txt"), "gone").unwrap();
        std::fs::write(path.join("staged.txt"), "one").unwrap();
        git(path, &["add", "."]).await;
        git(path, &["commit", "-q", "-m", "two"]).await;
        let head = run(path, &["rev-parse", "HEAD^{tree}"]).await.unwrap();
        assert_eq!(taken(path).await, head, "nothing changed");

        std::fs::write(path.join("staged.txt"), "two").unwrap();
        git(path, &["add", "staged.txt"]).await;
        std::fs::write(path.join("staged.txt"), "three").unwrap();
        std::fs::write(path.join("a.txt"), "changed").unwrap();
        std::fs::remove_file(path.join("gone.txt")).unwrap();
        let sub = path.join("a b");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("ä.txt"), "new").unwrap();
        std::fs::write(sub.join("x.log"), "ignored").unwrap();
        let big = File::create(sub.join("big.bin")).unwrap();
        big.set_len(MAX_NEW_FILE + 1).unwrap();
        std::fs::create_dir(sub.join("nested")).unwrap();
        git(&sub.join("nested"), &["init", "-q"]).await;
        std::fs::write(sub.join("nested/b.txt"), "b").unwrap();

        let status = ["status", "--porcelain", "-uall"];
        let before = run(path, &status).await.unwrap();
        let tree = taken(&sub).await;
        assert_eq!(
            listed(path, &tree).await,
            ".gitignore\na b/ä.txt\na.txt\nstaged.txt"
        );
        assert_eq!(content(path, &tree, "staged.txt").await, "three");
        assert_eq!(run(path, &status).await.unwrap(), before);
        let left = std::fs::read_dir(path.join(".git")).unwrap();
        assert!(
            left.flatten().all(|entry| {
                !(entry.file_name().to_string_lossy()).starts_with("kune-snapshot-")
            })
        );

        std::fs::write(path.join("a.txt"), "again").unwrap();
        let next = taken(path).await;
        assert_eq!(between(path, &tree, &next).await, "M a.txt");
    }

    #[tokio::test]
    async fn changes_as_old_as_the_index_are_seen() {
        let dir = repo().await;
        let path = dir.path();
        for n in 0..5 {
            let (old, new) = (format!("a{n}"), format!("b{n}"));
            std::fs::write(path.join("a.txt"), &old).unwrap();
            git(path, &["add", "."]).await;
            let index = path.join(".git/index");
            let at = std::fs::metadata(path.join("a.txt")).unwrap().modified();
            let at = at.unwrap();
            std::fs::write(path.join("a.txt"), &new).unwrap();
            for file in [&path.join("a.txt"), &index] {
                let file = File::options().write(true).open(file).unwrap();
                file.set_modified(at).unwrap();
            }
            let tree = taken(path).await;
            assert_eq!(content(path, &tree, "a.txt").await, new);
        }
    }

    #[tokio::test]
    async fn without_a_commit_in_a_merge_and_outside_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(snapshot(dir.path()).await.unwrap(), None);
        git(dir.path(), &["init", "-q"]).await;
        assert_eq!(listed(dir.path(), &taken(dir.path()).await).await, "");
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        assert_eq!(listed(dir.path(), &taken(dir.path()).await).await, "a.txt");

        let dir = repo().await;
        let path = dir.path();
        create(path, "other").await.unwrap();
        std::fs::write(path.join("a.txt"), "theirs").unwrap();
        git(path, &["commit", "-q", "-am", "theirs"]).await;
        git(path, &["switch", "-q", "main"]).await;
        std::fs::write(path.join("a.txt"), "ours").unwrap();
        git(path, &["commit", "-q", "-am", "ours"]).await;
        assert!(run(path, &["merge", "other"]).await.is_err());
        assert_eq!(listed(path, &taken(path).await).await, "a.txt");
        let unmerged = run(path, &["ls-files", "-u"]).await.unwrap();
        assert!(!unmerged.is_empty());
    }

    #[tokio::test]
    async fn a_file_can_become_a_folder_and_back() {
        let dir = repo().await;
        let path = dir.path();
        let file = taken(path).await;
        std::fs::remove_file(path.join("a.txt")).unwrap();
        std::fs::create_dir(path.join("a.txt")).unwrap();
        std::fs::write(path.join("a.txt/b"), "b").unwrap();
        assert_eq!(listed(path, &taken(path).await).await, "a.txt/b");
        git(path, &["add", "."]).await;
        std::fs::remove_dir_all(path.join("a.txt")).unwrap();
        std::fs::write(path.join("a.txt"), "one").unwrap();
        assert_eq!(taken(path).await, file);
    }

    #[tokio::test]
    async fn two_kept_ones_are_compared() {
        let dir = repo().await;
        let path = dir.path();
        let long = "a line\n".repeat(20);
        std::fs::write(path.join("old ä.txt"), &long).unwrap();
        std::fs::write(path.join("gone.txt"), "1\n2\n").unwrap();
        keep_snapshot(path, "t/start", &taken(path).await)
            .await
            .unwrap();
        std::fs::create_dir(path.join("sub")).unwrap();
        std::fs::rename(path.join("old ä.txt"), path.join("sub/new.txt")).unwrap();
        std::fs::remove_file(path.join("gone.txt")).unwrap();
        std::fs::write(path.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(path.join("c.bin"), [0, 1]).unwrap();
        keep_snapshot(path, "t/end", &taken(path).await)
            .await
            .unwrap();

        let both = ["t/start", "t/end"];
        // From a folder below the top too, as a project can be in one.
        let found = snapshot_changes(&path.join("sub"), both).await.unwrap();
        let file = |path: &str, from: Option<&str>, status, lines| CommitFile {
            path: path.into(),
            from: from.map(str::to_owned),
            status,
            lines,
        };
        assert_eq!(
            found,
            [
                file("a.txt", None, Status::Modified, Some((2, 1))),
                file("c.bin", None, Status::New, None),
                file("gone.txt", None, Status::Deleted, Some((0, 2))),
                file(
                    "sub/new.txt",
                    Some("old ä.txt"),
                    Status::Modified,
                    Some((0, 0))
                ),
            ]
        );
        assert_eq!(snapshot_changes(path, ["t/end"; 2]).await.unwrap(), []);
        assert!(snapshot_changes(path, ["t/end", "t/none"]).await.is_err());

        let texts = async |file: &str, from: Option<&str>| {
            let sub = path.join("sub");
            (file_in_snapshots(&sub, both, file, from).await.unwrap())
                .map(|bytes| bytes.map(|bytes| String::from_utf8(bytes).unwrap()))
        };
        let same = Some(long);
        assert_eq!(
            texts("sub/new.txt", Some("old ä.txt")).await,
            [same.clone(), same]
        );
        assert_eq!(texts("gone.txt", None).await, [Some("1\n2\n".into()), None]);
    }

    #[tokio::test]
    async fn kept_ones_outlive_gc_until_dropped() {
        let dir = repo().await;
        let path = dir.path();
        std::fs::write(path.join("new.txt"), "new").unwrap();
        let tree = taken(path).await;
        for name in ["one/a", "one/b/c", "oneself/a", "two/a"] {
            keep_snapshot(path, name, &tree).await.unwrap();
        }
        let log = run(path, &["log", "--all", "--format=%s"]).await.unwrap();
        assert_eq!(log, "one");
        run(path, &["gc", "-q", "--prune=now"]).await.unwrap();
        assert_eq!(listed(path, &tree).await, "a.txt\nnew.txt");

        drop_snapshots(path, &["one".into(), "none".into()])
            .await
            .unwrap();
        let kept = run(path, &["for-each-ref", "--format=%(refname)", REFS]).await;
        assert_eq!(
            kept.unwrap(),
            format!("{REFS}/oneself/a\n{REFS}/two/a"),
            "whole names only"
        );
        drop_snapshots(path, &["oneself".into(), "two".into()])
            .await
            .unwrap();
        run(path, &["gc", "-q", "--prune=now"]).await.unwrap();
        assert!(run(path, &["cat-file", "-e", &tree]).await.is_err());
    }
}
