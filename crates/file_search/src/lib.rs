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
        let hidden = show_hidden && is_hidden(entry.file_name(), || entry.metadata().ok());
        best.push((rank, entry.depth(), key, path.to_owned(), hidden));
        if best.len() > LIMIT {
            best.pop();
            truncated = true;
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
    fn only_a_single_file_answers_to_an_ending() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for path in [
            "a/src/lib.rs",
            "b/src/lib.rs",
            "b/src/view.rs",
            "b/src/preview.rs",
            "target/view.rs",
            ".worktrees/x/b/src/view.rs",
            "b/.env",
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        fs::write(root.join(".gitignore"), "/target\n").unwrap();
        let find = |end| find_ending(root, &[end], || false).remove(0);
        assert_eq!(find("view.rs").as_deref(), Some(Path::new("b/src/view.rs")));
        assert_eq!(
            find("a/src/lib.rs").as_deref(),
            Some(Path::new("a/src/lib.rs"))
        );
        assert_eq!(find(".env").as_deref(), Some(Path::new("b/.env")));
        for end in [
            "lib.rs",
            "src/lib.rs",
            "iew.rs",
            "rc/view.rs",
            "View.rs",
            "src",
            "",
            "x.rs",
        ] {
            assert_eq!(find(end), None, "{end}");
        }
        assert_eq!(find_ending(root, &["view.rs"], || true), [None]);
    }

    #[test]
    fn hidden_files_and_subtrees_are_optional() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".config")).unwrap();
        for path in [".env", ".config/settings", "visible"] {
            fs::write(root.join(path), "").unwrap();
        }
        assert_eq!(
            find(root, "", false, || false).paths,
            [Path::new("visible")]
        );
        let matches = find(root, "", true, || false);
        assert_eq!(matches.paths.len(), 3);
        assert_eq!(matches.hidden, [true, false, false]);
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
}
