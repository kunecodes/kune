use std::{fs, io, io::Write, path::Path, time::SystemTime};

use serde::{Serialize, de::DeserializeOwned};

#[derive(Debug)]
pub(crate) enum Loaded<T> {
    Missing,
    Parsed(T),
    /// Unreadable or invalid. Logged; the file must not be overwritten.
    Broken,
}

pub(crate) fn load<T: DeserializeOwned>(path: &Path) -> Loaded<T> {
    let json = match fs::read(path) {
        Ok(json) => json,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Loaded::Missing,
        Err(err) => {
            tracing::warn!("failed to read {}: {err}", path.display());
            return Loaded::Broken;
        }
    };
    match serde_json::from_slice(&json) {
        Ok(value) => Loaded::Parsed(value),
        Err(err) => {
            tracing::warn!("failed to parse {}: {err}", path.display());
            Loaded::Broken
        }
    }
}

/// Writes to `<file>.tmp`, fsyncs, then renames over `path`, so a crash never leaves a half-written file.
pub(crate) fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut json = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    json.push(b'\n');
    let mut tmp_name = path.file_name().unwrap_or_default().to_owned();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let mut file = fs::File::create(&tmp)?;
    file.write_all(&json)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

/// Changes whenever the file is written, replaced or removed.
pub(crate) fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}
