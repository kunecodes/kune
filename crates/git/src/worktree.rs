use std::path::{Path, PathBuf};

use crate::{GitError, checked, run};

// Keeps paths short: Windows stops at 260 characters, and the repository's own come after it.
const MAX_SLUG: usize = 40;

// `text` as the last part of a branch's name: its first words, or nothing if it has none.
pub fn slug(text: &str) -> String {
    let text: String = (text.chars())
        .filter(|c| !matches!(c, '\'' | '’'))
        .flat_map(char::to_lowercase)
        .collect();
    let mut slug = String::new();
    let mut len = 0;
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        let word_len = word.chars().count();
        if slug.is_empty() {
            slug.extend(word.chars().take(MAX_SLUG));
            len = word_len;
            continue;
        }
        len += 1 + word_len;
        if len > MAX_SLUG {
            break;
        }
        slug.push('-');
        slug.push_str(word);
    }
    slug
}

// Every local branch's name, and every remote one's without its remote.
pub async fn branch_names(path: &Path) -> Result<Vec<String>, GitError> {
    let args = [
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ];
    let refs = run(path, &args).await?;
    let name = |line: &str| match line.strip_prefix("refs/heads/") {
        Some(name) => Some(name.to_owned()),
        None => {
            let (_, name) = line.strip_prefix("refs/remotes/")?.split_once('/')?;
            Some(name.to_owned())
        }
    };
    Ok(refs.lines().filter_map(name).collect())
}

// The branch the remote has as its default, or else `main` or `master`. The remote's version of
// it, unless the local one has commits of its own.
pub async fn default_branch(path: &Path) -> Option<String> {
    let exists = async |name: &str| {
        run(path, &["rev-parse", "-q", "--verify", name])
            .await
            .is_ok()
    };
    let remote = (run(path, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
        .await
        .ok())
    .and_then(|name| Some(name.strip_prefix("refs/remotes/")?.to_owned()));
    let Some(remote) = remote else {
        for name in ["main", "master"] {
            if exists(&format!("refs/heads/{name}")).await {
                return Some(name.to_owned());
            }
        }
        return None;
    };
    let local = remote.strip_prefix("origin/")?.to_owned();
    let local_ref = format!("refs/heads/{local}");
    if !exists(&local_ref).await {
        return Some(remote);
    }
    let behind = ["merge-base", "--is-ancestor", &local_ref, &remote];
    match run(path, &behind).await {
        Ok(_) => Some(remote),
        Err(_) => Some(local),
    }
}

// On a new branch from `from`, which it doesn't track: a push would go there.
pub async fn add_worktree(
    repo: &Path,
    path: &Path,
    branch: &str,
    from: &str,
) -> Result<(), GitError> {
    let (branch, from) = (checked(branch)?, checked(from)?);
    let path = path.to_string_lossy();
    let args = [
        "worktree",
        "add",
        "-q",
        "--no-track",
        "-b",
        branch,
        &path,
        from,
    ];
    run(repo, &args).await?;
    Ok(())
}

// One whose folder is gone, on a branch that's still there.
pub async fn restore_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), GitError> {
    let branch = checked(branch)?;
    // Git may still have it registered, and wouldn't add it again.
    let _ = forget_worktree(repo, path).await;
    let path = path.to_string_lossy();
    run(repo, &["worktree", "add", "-q", &path, branch]).await?;
    Ok(())
}

// Unregisters one whose folder is gone. Not `prune`, which would take the user's own too, like
// those on a drive that isn't connected.
pub async fn forget_worktree(repo: &Path, path: &Path) -> Result<(), GitError> {
    let path = path.to_string_lossy();
    run(repo, &["worktree", "remove", &path]).await?;
    Ok(())
}

// Nothing changed, and no new files besides ignored ones.
pub async fn is_clean(path: &Path) -> Result<bool, GitError> {
    let args = ["status", "--porcelain", "--untracked-files=normal"];
    Ok(run(path, &args).await?.is_empty())
}

pub async fn rename_branch(path: &Path, from: &str, to: &str) -> Result<(), GitError> {
    let (from, to) = (checked(from)?, checked(to)?);
    run(path, &["branch", "-m", from, to]).await?;
    Ok(())
}

pub async fn delete_branch(path: &Path, branch: &str) -> Result<(), GitError> {
    run(path, &["branch", "-D", checked(branch)?]).await?;
    Ok(())
}

// Whether a remote has it, or it's set to follow one there.
pub async fn is_pushed(path: &Path, branch: &str) -> Result<bool, GitError> {
    let (local, remote) = (
        format!("refs/heads/{branch}"),
        format!("refs/remotes/*/{branch}"),
    );
    let upstream = run(path, &["for-each-ref", "--format=%(upstream)", &local]).await?;
    let there = run(path, &["for-each-ref", "--format=%(refname)", &remote]).await?;
    Ok(!upstream.is_empty() || !there.is_empty())
}

// The ignored files that match any of `patterns` (`.env*`, in any folder), relative to the
// repository at `root`. Folders that are ignored whole, like `node_modules`, aren't looked into.
pub async fn ignored_files(root: &Path, patterns: &[String]) -> Result<Vec<PathBuf>, GitError> {
    let patterns: Vec<String> = (patterns.iter())
        .map(|pattern| pattern.trim().trim_start_matches("./").trim_matches('/'))
        .filter(|pattern| !pattern.is_empty())
        .map(|pattern| format!(":(glob)**/{pattern}"))
        .collect();
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
        "--",
    ];
    args.extend(patterns.iter().map(String::as_str));
    let found = run(root, &args).await?;
    Ok((found.split('\0'))
        .filter(|path| !path.is_empty() && !path.ends_with('/'))
        .map(PathBuf::from)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        branches, create, head, switch,
        tests::{git, repo},
        track,
    };

    #[test]
    fn slugs_are_the_first_words() {
        assert_eq!(slug("Fix the login bug!"), "fix-the-login-bug");
        assert_eq!(slug("  Don't   break “this”… "), "dont-break-this");
        assert_eq!(slug("Näytä kuvat"), "näytä-kuvat");
        assert_eq!(slug("../../etc -x"), "etc-x");
        assert_eq!(slug(" \n…!"), "");
        assert_eq!(
            slug("Refactor the reconnect logic so that pending requests are retried"),
            "refactor-the-reconnect-logic-so-that"
        );
        assert_eq!(slug(&"x".repeat(100)), "x".repeat(40));
        assert_eq!(slug(&format!("{} y", "x".repeat(100))), "x".repeat(40));
    }

    #[tokio::test]
    async fn worktrees_come_and_go_with_their_branch_kept() {
        let dir = repo().await;
        let root = dir.path();
        let trees = tempfile::tempdir().unwrap();
        let tree = trees.path().join("a");
        add_worktree(root, &tree, "kune/a", "HEAD").await.unwrap();
        let on = head(&tree).await.unwrap().branch;
        assert_eq!(on.as_deref(), Some("kune/a"));
        assert!(
            add_worktree(root, &trees.path().join("b"), "kune/a", "HEAD")
                .await
                .is_err()
        );

        assert!(is_clean(&tree).await.unwrap());
        std::fs::write(tree.join("new.txt"), "new").unwrap();
        assert!(!is_clean(&tree).await.unwrap());
        git(&tree, &["add", "."]).await;
        git(&tree, &["commit", "-q", "-m", "new"]).await;
        assert!(is_clean(&tree).await.unwrap());

        std::fs::remove_dir_all(&tree).unwrap();
        restore_worktree(root, &tree, "kune/a").await.unwrap();
        assert!(tree.join("new.txt").is_file());
        std::fs::remove_dir_all(&tree).unwrap();
        forget_worktree(root, &tree).await.unwrap();
        let (_, found) = branches(root).await.unwrap();
        assert!(found.iter().all(|branch| !branch.elsewhere));
        restore_worktree(root, &tree, "kune/a").await.unwrap();

        rename_branch(&tree, "kune/a", "kune/b").await.unwrap();
        let on = head(&tree).await.unwrap().branch;
        assert_eq!(on.as_deref(), Some("kune/b"));
        let mut names = branch_names(root).await.unwrap();
        names.sort();
        assert_eq!(names, ["kune/b", "main"]);
    }

    #[tokio::test]
    async fn the_default_branch_is_the_remotes_unless_ours_is_ahead() {
        let origin = repo().await;
        create(origin.path(), "topic").await.unwrap();
        assert_eq!(
            default_branch(origin.path()).await.as_deref(),
            Some("main"),
            "without a remote"
        );
        switch(origin.path(), "main").await.unwrap();

        let dir = tempfile::tempdir().unwrap();
        let clone = dir.path().join("clone");
        let from = origin.path().to_string_lossy().into_owned();
        let to = clone.to_string_lossy().into_owned();
        git(dir.path(), &["clone", "-q", &from, &to]).await;
        track(&clone, "origin/topic").await.unwrap();
        assert!(is_pushed(&clone, "topic").await.unwrap());
        let default = default_branch(&clone).await;
        assert_eq!(default.as_deref(), Some("origin/main"));

        let tree = dir.path().join("tree");
        add_worktree(&clone, &tree, "kune/a", "origin/main")
            .await
            .unwrap();
        assert!(!is_pushed(&clone, "kune/a").await.unwrap());

        switch(&clone, "main").await.unwrap();
        git(&clone, &["commit", "-q", "--allow-empty", "-m", "ours"]).await;
        assert_eq!(default_branch(&clone).await.as_deref(), Some("main"));
    }

    #[tokio::test]
    async fn ignored_files_are_found_by_pattern() {
        let dir = repo().await;
        let root = dir.path();
        let write = |path: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        };
        std::fs::write(
            root.join(".gitignore"),
            "node_modules\n.env*\n!.env.example\nlocal.json\n",
        )
        .unwrap();
        for path in [
            ".env",
            ".env.example",
            "apps/web/.env.local",
            "node_modules/x/.env",
            "config/local.json",
        ] {
            write(path);
        }
        let found = async |patterns: &[&str]| {
            let patterns: Vec<String> = patterns.iter().map(|p| p.to_string()).collect();
            let mut found = ignored_files(root, &patterns).await.unwrap();
            found.sort();
            found
        };
        assert_eq!(
            found(&[".env*"]).await,
            [Path::new(".env"), Path::new("apps/web/.env.local")]
        );
        assert_eq!(
            found(&["./config/local.json", " "]).await,
            [Path::new("config/local.json")]
        );
        assert!(found(&[]).await.is_empty());
    }
}
