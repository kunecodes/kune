use serde_json::Value;
use tauri::State;

use crate::{home::Home, settings};

#[tauri::command]
pub fn settings_read(home: State<'_, Home>) -> Result<Option<Value>, String> {
    settings::read(home.root()).map_err(|err| err.to_string())
}

#[tauri::command]
pub fn settings_write(home: State<'_, Home>, value: Value) -> Result<(), String> {
    settings::write(home.root(), &value).map_err(|err| err.to_string())
}
