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
