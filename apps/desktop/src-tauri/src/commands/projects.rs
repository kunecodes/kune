use std::{collections::HashMap, path::Path};

use serde_json::Value;
use tauri::State;

use crate::{home::Home, json_file, project_icon};

const FILE: &str = "projects";

#[tauri::command]
pub fn projects_read(home: State<'_, Home>) -> Result<Option<Value>, String> {
    json_file::read(home.root(), FILE).map_err(|err| err.to_string())
}

#[tauri::command]
pub fn projects_write(home: State<'_, Home>, value: Value) -> Result<(), String> {
    json_file::write(home.root(), FILE, &value).map_err(|err| err.to_string())
}

/// Icon data URLs keyed by path; paths without an icon are left out.
#[tauri::command]
pub async fn projects_icons(paths: Vec<String>) -> Result<HashMap<String, String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .into_iter()
            .filter_map(|path| project_icon::find(Path::new(&path)).map(|icon| (path, icon)))
            .collect()
    })
    .await
    .map_err(|err| err.to_string())
}

/// Which of `paths` are no longer directories, so the UI can flag moved or deleted projects.
#[tauri::command]
pub fn projects_missing(paths: Vec<String>) -> Vec<String> {
    paths.into_iter().filter(|path| !Path::new(path).is_dir()).collect()
}
