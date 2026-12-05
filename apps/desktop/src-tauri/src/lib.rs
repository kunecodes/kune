mod commands;
mod events;
mod home;
mod json_file;
mod project_icon;

use std::sync::Arc;

use kune_engine::Engine;
use kune_harness::Mock;
use kune_store::Store;
use tauri::Manager;

use crate::home::Home;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(|app| {
            let home = Home::init(app.handle())?;
            let store = Store::open(&home.root().join("kune.db"))?;
            let engine = Engine::new(store, vec![Arc::new(Mock)]);
            events::forward(app.handle().clone(), engine.subscribe());
            app.manage(engine);
            app.manage(home);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::devtools::devtools_open,
            commands::projects::projects_icons,
            commands::projects::projects_missing,
            commands::projects::projects_read,
            commands::projects::projects_write,
            commands::settings::settings_read,
            commands::settings::settings_write,
            commands::threads::threads_create,
            commands::threads::threads_history,
            commands::threads::threads_list,
            commands::threads::threads_send,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
