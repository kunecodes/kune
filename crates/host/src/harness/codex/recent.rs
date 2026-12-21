use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::harness::{
    RecentUse,
    recent::{entries, folder_in, is_log, modified},
};

// Logs are read until enough folders turn up, but someone may only ever work in one.
const MAX_LOGS: usize = 300;

pub(super) fn home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".codex")))
}

// Codex keeps its session logs by day (`sessions/2026/12/21/rollout-….jsonl`), each starting
// with the folder it's for.
pub(super) fn find(home: &Path, limit: usize) -> Vec<RecentUse> {
    let newest_first = |dir: PathBuf| {
        let mut found = entries(&dir);
        found.sort_by(|a, b| b.cmp(a));
        found
    };
    let logs = (newest_first(home.join("sessions")).into_iter())
        .flat_map(newest_first)
        .flat_map(newest_first)
        .flat_map(newest_first)
        .filter(|path| is_log(path))
        .take(MAX_LOGS);
    let mut seen = HashSet::new();
    logs.filter_map(|log| {
        let folder = folder_in(&log, |line| line["payload"]["cwd"].as_str())?;
        let at = modified(&log)?;
        Some(RecentUse { folder, at })
    })
    .filter(|used| seen.insert(used.folder.clone()))
    .take(limit)
    .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn folders_come_newest_first_and_once() {
        let home = tempfile::tempdir().unwrap();
        for (day, folder) in [
            ("2025/12/30", "/a"),
            ("2026/01/02", "/b"),
            ("2026/01/03", "/a"),
        ] {
            let day = home.path().join("sessions").join(day);
            fs::create_dir_all(&day).unwrap();
            let line =
                format!("{{\"type\":\"session_meta\",\"payload\":{{\"cwd\":\"{folder}\"}}}}\n");
            fs::write(day.join("rollout-1.jsonl"), line).unwrap();
        }
        let folders = |limit| -> Vec<PathBuf> {
            (find(home.path(), limit).into_iter())
                .map(|used| used.folder)
                .collect()
        };
        assert_eq!(folders(10), [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert_eq!(folders(1), [PathBuf::from("/a")]);
    }
}
