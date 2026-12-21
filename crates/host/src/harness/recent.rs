use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use protocol::Timestamp;
use serde_json::Value;

// A session's folder is on one of its first lines, though the prompt can come before it.
const MAX_HEAD: u64 = 512 * 1024;

// The first folder `find` sees in a session's log, one JSON value per line.
pub(super) fn folder_in(log: &Path, find: fn(&Value) -> Option<&str>) -> Option<PathBuf> {
    let head = BufReader::new(File::open(log).ok()?.take(MAX_HEAD));
    (head.lines())
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .find_map(|line| find(&line).map(PathBuf::from))
}

pub(super) fn is_log(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "jsonl")
}

pub(super) fn modified(path: &Path) -> Option<Timestamp> {
    let since = (fs::metadata(path).ok()?.modified().ok()?)
        .duration_since(UNIX_EPOCH)
        .ok()?;
    i64::try_from(since.as_millis()).ok().map(Timestamp)
}

pub(super) fn entries(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten();
    entries.flatten().map(|entry| entry.path()).collect()
}
