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

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;

    #[test]
    fn a_projects_latest_log_says_its_folder() {
        let config = tempfile::tempdir().unwrap();
        let project = config.path().join("projects/-code-my-app");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("a.jsonl"),
            "{\"type\":\"queue-operation\"}\nnot json\n{\"type\":\"user\",\"cwd\":\"/code/my.app\"}\n",
        )
        .unwrap();
        fs::write(project.join("notes.txt"), "{\"cwd\":\"/other\"}").unwrap();
        fs::create_dir_all(config.path().join("projects/empty")).unwrap();

        let found = find(config.path(), 10);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].folder, PathBuf::from("/code/my.app"));
        assert!(find(&config.path().join("missing"), 10).is_empty());
    }
}
