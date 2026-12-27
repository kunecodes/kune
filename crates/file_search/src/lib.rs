use std::{
    collections::{BinaryHeap, HashMap},
    path::{Path, PathBuf},
};

pub const LIMIT: usize = 500;

pub fn is_hidden(
    name: &std::ffi::OsStr,
    _metadata: impl FnOnce() -> Option<std::fs::Metadata>,
) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if _metadata().is_some_and(|md| md.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0) {
            return true;
        }
    }
    name.as_encoded_bytes().starts_with(b".")
}

pub struct Matches {
    pub paths: Vec<PathBuf>,
    pub hidden: Vec<bool>,
    pub truncated: bool,
    pub incomplete: bool,
}

pub fn find(root: &Path, query: &str, show_hidden: bool, cancelled: impl Fn() -> bool) -> Matches {
    let query = query.to_lowercase().replace('\\', "/");
    let words: Vec<_> = query.split_whitespace().collect();
    let mut best = BinaryHeap::new();
    let mut truncated = false;
    let mut incomplete = false;
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .git_global(false)
        .filter_entry(move |entry| {
            entry.depth() == 0
                || (entry.file_name() != ".git"
                    && (show_hidden || !is_hidden(entry.file_name(), || entry.metadata().ok())))
        })
        .build();
    let mut add = |path: &Path, depth: usize, hidden: bool| {
        let Ok(path) = path.strip_prefix(root) else {
            return;
        };
        let key = path.to_string_lossy().replace('\\', "/").to_lowercase();
        if !words.iter().all(|word| key.contains(word)) {
            return;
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
        best.push((rank, depth, key, path.to_owned(), hidden));
        if best.len() > LIMIT {
            best.pop();
            truncated = true;
        }
    };
    for entry in walker {
        if cancelled() {
            break;
        }
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        let kind = entry.file_type();
        if entry.depth() == 0 || kind.is_some_and(|kind| kind.is_dir()) {
            if show_hidden {
                for path in hidden_files(entry.path()) {
                    add(&path, entry.depth() + 1, true);
                }
            }
            continue;
        }
        // The hidden ones came with their folder.
        if kind.is_some_and(|kind| kind.is_file())
            && !(show_hidden && is_hidden(entry.file_name(), || entry.metadata().ok()))
        {
            add(entry.path(), entry.depth(), false);
        }
    }
    let (paths, hidden) = best
        .into_sorted_vec()
        .into_iter()
        .map(|(_, _, _, path, hidden)| (path, hidden))
        .unzip();
    Matches {
        paths,
        hidden,
        truncated,
        incomplete,
    }
}

// Ignored ones too, like `.env`, which the walker leaves out. In a worktree `.git` is a file.
fn hidden_files(dir: &Path) -> impl Iterator<Item = PathBuf> {
    (std::fs::read_dir(dir).into_iter().flatten().flatten())
        .filter(|item| {
            item.file_name() != ".git"
                && item.file_type().is_ok_and(|kind| kind.is_file())
                && is_hidden(&item.file_name(), || item.metadata().ok())
        })
        .map(|item| item.path())
}

// For each of `ends`, the only file whose path is it or ends in it, a whole name at a time and
// with the same case. `None` for several, and for all if cancelled: there may be more.
pub fn find_ending(
    root: &Path,
    ends: &[&str],
    cancelled: impl Fn() -> bool,
) -> Vec<Option<PathBuf>> {
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (ix, end) in ends.iter().enumerate() {
        let name = end.rsplit('/').next().unwrap_or(end);
        by_name.entry(name).or_default().push(ix);
    }
    let mut found: Vec<Vec<PathBuf>> = vec![Vec::new(); ends.len()];
    // Tools keep whole copies of a repository in hidden folders.
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .git_global(false)
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_some_and(|kind| kind.is_dir())
                || !is_hidden(entry.file_name(), || entry.metadata().ok())
        })
        .build();
    for entry in walker {
        if cancelled() {
            return vec![None; ends.len()];
        }
        let Ok(entry) = entry else {
            continue;
        };
        let wanted = entry
            .file_name()
            .to_str()
            .and_then(|name| by_name.get(name));
        let Some(wanted) = wanted else {
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(path) = entry.path().strip_prefix(root) else {
            continue;
        };
        for ix in wanted {
            // `Path` compares whole names.
            if path.ends_with(ends[*ix]) && found[*ix].len() < 2 {
                found[*ix].push(path.to_owned());
            }
        }
    }
    (found.into_iter())
        .map(|mut paths| match paths.len() {
            1 => paths.pop(),
            _ => None,
        })
        .collect()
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
        let matches = find(root, "index", true, || false);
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
        let paths = |query| find(root, query, true, || false).paths;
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
        assert!(find(root, "lib", true, || true).paths.is_empty());
    }

    #[test]
    fn ignored_hidden_files_are_found_outside_ignored_folders() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in ["server", "node_modules", ".cache"] {
            fs::create_dir(root.join(dir)).unwrap();
            fs::write(root.join(dir).join(".env"), "").unwrap();
        }
        fs::write(
            root.join(".gitignore"),
            ".env\n*.log\nnode_modules\n.cache\n",
        )
        .unwrap();
        fs::write(root.join(".git"), "gitdir: elsewhere").unwrap();
        fs::write(root.join("a.log"), "").unwrap();
        let found = find(root, ".env", true, || false);
        assert_eq!(found.paths, [Path::new("server/.env")]);
        assert_eq!(found.hidden, [true]);
        assert_eq!(
            find(root, "", true, || false).paths,
            [Path::new(".gitignore"), Path::new("server/.env")]
        );
        assert!(find(root, "", false, || false).paths.is_empty());
    }
}
