use std::{
    collections::BinaryHeap,
    fs, io,
    path::{Path, PathBuf},
};
#[cfg(feature = "gpui")]
use std::{sync::Arc, time::Duration};

#[cfg(feature = "gpui")]
use gpui::{AppContext, AsyncApp};

const LIMIT: usize = 500;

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matches {
    pub paths: Vec<PathBuf>,
    pub hidden: Vec<bool>,
    pub truncated: bool,
    pub incomplete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub directory: bool,
    pub hidden: bool,
}

// One folder, folders first, then by name ignoring case; without `.git`.
pub fn list(dir: &Path) -> io::Result<Vec<Listed>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir)?.flatten() {
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        if item.file_name() == ".git" {
            continue;
        }
        entries.push(Listed {
            name: item.file_name().to_string_lossy().into_owned(),
            directory: file_type.is_dir(),
            hidden: is_hidden(&item.file_name(), || item.metadata().ok()),
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_lowercase()));
    Ok(entries)
}

#[cfg(feature = "gpui")]
pub async fn search(root: PathBuf, query: String, cx: &mut AsyncApp) -> Matches {
    search_with_hidden(root, query, true, cx).await
}

#[cfg(feature = "gpui")]
pub async fn search_with_hidden(
    root: PathBuf,
    query: String,
    show_hidden: bool,
    cx: &mut AsyncApp,
) -> Matches {
    if !query.is_empty() {
        cx.background_executor()
            .timer(Duration::from_millis(140))
            .await;
    }
    // Dropping the foreground task also stops a walk already running on a worker.
    let active = Arc::new(());
    let token = Arc::downgrade(&active);
    cx.background_spawn(
        async move { find(&root, &query, show_hidden, || token.strong_count() == 0) },
    )
    .await
}

// Blocks while it walks the folder; `cancelled` is checked between entries.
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
