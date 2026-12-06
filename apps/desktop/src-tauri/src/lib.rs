mod commands;
mod events;
mod home;
mod json_file;
mod project_icon;

use std::sync::Arc;

use kune_engine::Engine;
use kune_harness::{Claude, Harness, Mock};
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
            let harnesses: Vec<Arc<dyn Harness>> = vec![Arc::new(Claude), Arc::new(Mock)];
            let engine = Engine::new(Store::open(&home.root().join("kune.db"))?, harnesses);
            match engine.recover() {
                Ok(0) => {}
                Ok(closed) => eprintln!("engine: closed {closed} turn(s) left open"),
                Err(err) => eprintln!("engine: recovery failed: {err}"),
            }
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
            commands::threads::threads_answer,
            commands::threads::threads_answer_questions,
            commands::threads::threads_create,
            commands::threads::threads_history,
            commands::threads::threads_interrupt,
            commands::threads::threads_list,
            commands::threads::threads_send,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
