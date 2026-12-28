use std::path::Path;

use crate::harness::{
    RecentUse,
    recent::{entries, folder_in, is_log, modified},
};

// Claude Code keeps a folder of session logs per folder it ran in. Its name can't be turned back
// into the path (every symbol is a `-`), but the logs say it.
pub(super) fn find(config: &Path, limit: usize) -> Vec<RecentUse> {
    let mut latest: Vec<_> = (entries(&config.join("projects")).iter())
        .filter_map(|project| {
            (entries(project).into_iter())
                .filter(|path| is_log(path))
                .filter_map(|log| Some((modified(&log)?, log)))
                .max()
        })
        .collect();
    latest.sort_by(|a, b| b.cmp(a));
    (latest.into_iter())
        .filter_map(|(at, log)| {
            let folder = folder_in(&log, |line| line["cwd"].as_str())?;
            Some(RecentUse { folder, at })
        })
        .take(limit)
        .collect()
}
