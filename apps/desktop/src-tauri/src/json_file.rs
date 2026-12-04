use std::{fs, io, path::Path};

use serde_json::Value;

/// Reads `<dir>/<name>.json`. A missing file is `None`; an unparseable one is moved to
/// `<name>.invalid.json` so the next write doesn't destroy the user's edits.
pub fn read(dir: &Path, name: &str) -> io::Result<Option<Value>> {
    let path = dir.join(format!("{name}.json"));
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };

    match serde_json::from_str(&text) {
        Ok(value) => Ok(Some(value)),
        Err(_) => {
            fs::rename(&path, dir.join(format!("{name}.invalid.json")))?;
            Ok(None)
        }
    }
}

pub fn write(dir: &Path, name: &str, value: &Value) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');

    let tmp = dir.join(format!("{name}.json.tmp"));
    fs::write(&tmp, text)?;
    fs::rename(tmp, dir.join(format!("{name}.json")))
}
