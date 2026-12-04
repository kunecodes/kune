use serde_json::Value;
use tauri::State;

use crate::{home::Home, json_file};

const FILE: &str = "settings";

#[tauri::command]
pub fn settings_read(home: State<'_, Home>) -> Result<Option<Value>, String> {
    json_file::read(home.root(), FILE).map_err(|err| err.to_string())
}

#[tauri::command]
pub fn settings_write(home: State<'_, Home>, value: Value) -> Result<(), String> {
    json_file::write(home.root(), FILE, &value).map_err(|err| err.to_string())
}
