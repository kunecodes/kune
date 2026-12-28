use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;

use crate::harness::{
    RecentUse,
    recent::{entries, modified},
};

pub(super) fn home() -> Option<PathBuf> {
    std::env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".grok")))
}

// Grok keeps a folder per folder it ran in, named by its percent-encoded path, or with the path in
// `.cwd` when that name would be too long.
pub(super) fn find(home: &Path, limit: usize) -> Vec<RecentUse> {
    let mut used: Vec<RecentUse> = (entries(&home.join("sessions")).iter())
        .filter(|kept| kept.is_dir())
        .filter_map(|kept| {
            Some(RecentUse {
                folder: folder(kept)?,
                at: last_used(kept)?,
            })
        })
        .collect();
    used.sort_by_key(|used| std::cmp::Reverse(used.at));
    used.truncate(limit);
    used
}

fn folder(kept: &Path) -> Option<PathBuf> {
    let path = match std::fs::read_to_string(kept.join(".cwd")) {
        Ok(path) => path.trim().to_owned(),
        Err(_) => {
            let name = kept.file_name()?.to_str()?;
            percent_decode_str(name).decode_utf8().ok()?.into_owned()
        }
    };
    Some(PathBuf::from(path)).filter(|path| path.is_absolute())
}

// Writing to a file leaves its folder's own time as it was. Sessions from before 2.0 are folders
// in here.
fn last_used(kept: &Path) -> Option<protocol::Timestamp> {
    (entries(kept).iter())
        .filter_map(|entry| modified(&entry.join("summary.json")).or_else(|| modified(entry)))
        .max()
        .or_else(|| modified(kept))
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, File},
        time::{Duration, SystemTime},
    };

    use super::*;

    #[test]
    fn finds_the_folders_by_when_they_were_last_used() {
        let home = tempfile::tempdir().unwrap();
        let (plain, old, long) = match cfg!(windows) {
            true => ("E:\\dev\\my app", "C:\\old", "C:\\long"),
            false => ("/dev/my app", "/old", "/long"),
        };
        let encoded = |path: &str| {
            path.replace(':', "%3A")
                .replace('\\', "%5C")
                .replace('/', "%2F")
                .replace(' ', "%20")
        };
        let sessions = home.path().join("sessions");
        let write = |file: &Path, text: &str, hours_ago: u64| {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
            let at = SystemTime::now() - Duration::from_secs(hours_ago * 3600);
            let file = File::options().write(true).open(file).unwrap();
            file.set_modified(at).unwrap();
        };
        let kept = |path: &str| sessions.join(encoded(path));
        write(&kept(plain).join("prompt_history.jsonl"), "{}", 2);
        write(&kept(old).join("an-id/summary.json"), "{}", 30);
        write(&sessions.join("long-1a2b/.cwd"), long, 5);
        write(&sessions.join("not-a-path/prompt_history.jsonl"), "{}", 1);
        write(&sessions.join("session_search.sqlite"), "", 1);

        let folders = |limit| -> Vec<PathBuf> {
            let found = find(home.path(), limit);
            found.into_iter().map(|used| used.folder).collect()
        };
        assert_eq!(folders(9), [plain, long, old].map(PathBuf::from));
        assert_eq!(folders(1), [plain].map(PathBuf::from));
        assert!(find(&home.path().join("none"), 9).is_empty());
    }
}
