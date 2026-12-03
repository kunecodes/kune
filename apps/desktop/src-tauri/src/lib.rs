mod commands;
mod home;
mod settings;

use tauri::Manager;

use crate::home::Home;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(|app| {
            let home = Home::init(app.handle())?;
            app.manage(home);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::devtools::devtools_open,
            commands::settings::settings_read,
            commands::settings::settings_write,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
