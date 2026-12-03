use std::{fs, io, path::Path};

use serde_json::Value;

const FILE: &str = "settings.json";
const TMP_FILE: &str = "settings.json.tmp";
const INVALID_FILE: &str = "settings.invalid.json";

pub fn read(dir: &Path) -> io::Result<Option<Value>> {
    let path = dir.join(FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };

    match serde_json::from_str(&text) {
        Ok(value) => Ok(Some(value)),
        Err(_) => {
            // Keep the unparseable file around so the next write doesn't destroy the user's edits.
            fs::rename(&path, dir.join(INVALID_FILE))?;
            Ok(None)
        }
    }
}

pub fn write(dir: &Path, value: &Value) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');

    let tmp = dir.join(TMP_FILE);
    fs::write(&tmp, text)?;
    fs::rename(tmp, dir.join(FILE))
}
