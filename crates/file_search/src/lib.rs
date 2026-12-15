use std::{
    collections::BinaryHeap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{AppContext, AsyncApp};

const LIMIT: usize = 500;

pub struct Matches {
    pub paths: Vec<PathBuf>,
    pub truncated: bool,
    pub incomplete: bool,
}

pub async fn search(root: PathBuf, query: String, cx: &mut AsyncApp) -> Matches {
    if !query.is_empty() {
        cx.background_executor()
            .timer(Duration::from_millis(140))
            .await;
    }
    // Dropping the foreground task also stops a walk already running on a worker.
    let active = Arc::new(());
    let token = Arc::downgrade(&active);
    cx.background_spawn(async move { find(&root, &query, || token.strong_count() == 0) })
        .await
}

fn find(root: &Path, query: &str, cancelled: impl Fn() -> bool) -> Matches {
    let query = query.to_lowercase().replace('\\', "/");
    let words: Vec<_> = query.split_whitespace().collect();
    let mut best = BinaryHeap::new();
    let mut truncated = false;
    let mut incomplete = false;
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .git_global(false)
        .filter_entry(|entry| entry.depth() == 0 || entry.file_name() != ".git")
        .build();
    for entry in walker {
        if cancelled() {
            break;
        }
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(path) = entry.path().strip_prefix(root) else {
            continue;
        };
        let key = path.to_string_lossy().replace('\\', "/").to_lowercase();
        if !words.iter().all(|word| key.contains(word)) {
            continue;
        }
        let name = key.rsplit('/').next().unwrap();
        let rank = if name == query {
            0
        } else if name.starts_with(&query) {
            1
        } else if words.iter().all(|word| name.contains(word)) {
            2
        } else {
            3
        };
        best.push((rank, entry.depth(), key, path.to_owned()));
        if best.len() > LIMIT {
            best.pop();
            truncated = true;
        }
    }
    Matches {
        paths: best
            .into_sorted_vec()
            .into_iter()
            .map(|(_, _, _, path)| path)
            .collect(),
        truncated,
        incomplete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exact_match_survives_the_result_limit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for i in 0..LIMIT {
            fs::write(root.join(format!("index.{i}")), "").unwrap();
        }
        fs::write(root.join("index"), "").unwrap();
        let matches = find(root, "index", || false);
        assert!(matches.truncated);
        assert_eq!(matches.paths.len(), LIMIT);
        assert_eq!(matches.paths[0], Path::new("index"));
    }

    #[test]
    fn matches_nested_paths_and_ranks_filenames_first() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in ["src", "target", ".git", "lib.rs-dir"] {
            fs::create_dir(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("lib.rs"), "").unwrap();
        }
        fs::write(root.join(".gitignore"), "/target\n").unwrap();
        fs::write(root.join(".env"), "").unwrap();
        fs::write(root.join("lib.rs-dir/main.rs"), "").unwrap();
        let paths = |query| find(root, query, || false).paths;
        assert_eq!(paths("SRC\\lib"), [Path::new("src/lib.rs")]);
        assert_eq!(paths("src RS"), [Path::new("src/lib.rs")]);
        assert_eq!(paths(".env"), [Path::new(".env")]);
        assert_eq!(
            paths("lib.rs"),
            [
                Path::new("lib.rs-dir/lib.rs"),
                Path::new("src/lib.rs"),
                Path::new("lib.rs-dir/main.rs")
            ]
        );
        assert!(paths("absent").is_empty());
        assert!(find(root, "lib", || true).paths.is_empty());
    }
}
