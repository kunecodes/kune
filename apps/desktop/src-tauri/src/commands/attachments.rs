use std::{fs, path::Path};

use base64::{Engine, engine::general_purpose::STANDARD};
use kune_proto::Attachment;
use percent_encoding::percent_decode_str;
use tauri::{
    State,
    ipc::{InvokeBody, Request},
};

use crate::home::Home;

const DIR: &str = "attachments";
const FALLBACK_NAME: &str = "attachment";
const MAX_PREVIEW_BYTES: u64 = 20 * 1024 * 1024;

/// Keeps a pasted or dropped file (raw body, URI-encoded `x-name` header) under the home
/// directory, so the agent can read it by path. Returns that path.
#[tauri::command]
pub fn attachments_save(home: State<'_, Home>, request: Request<'_>) -> Result<String, String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("expected the file's bytes".into());
    };
    let name = request
        .headers()
        .get("x-name")
        .and_then(|value| value.to_str().ok())
        .map(|value| percent_decode_str(value).decode_utf8_lossy().into_owned())
        .unwrap_or_default();
    let dir = home
        .root()
        .join(DIR)
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let path = dir.join(file_name(&name));
    fs::write(&path, bytes).map_err(|err| err.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

/// A data URL for an attachment the agent sees as an image; `None` for other files.
#[tauri::command]
pub async fn attachments_preview(path: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mime = Attachment::from_path(path.as_str()).mime?;
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_PREVIEW_BYTES {
            return None;
        }
        let bytes = fs::read(&path).ok()?;
        Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
    })
    .await
    .ok()
    .flatten()
}

fn file_name(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .map(|base| base.to_string_lossy().into_owned())
        .unwrap_or_default();
    let clean: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let clean = clean.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if clean.is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        clean.to_owned()
    }
}
