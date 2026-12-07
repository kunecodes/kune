mod commands;
mod engine;
mod home;
mod json_file;
#[cfg(target_os = "macos")]
mod menu;
mod project_icon;

use tauri::Manager;

use crate::home::Home;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu::app_menu);
    builder
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(|app| {
            let home = Home::init(app.handle())?;
            app.manage(engine::start(app.handle(), &home)?);
            app.manage(home);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::attachments::attachments_preview,
            commands::attachments::attachments_save,
            commands::devtools::devtools_open,
            commands::harnesses::harness_list,
            commands::harnesses::harness_models,
            commands::harnesses::harness_update,
            commands::projects::projects_icons,
            commands::projects::projects_missing,
            commands::projects::projects_read,
            commands::projects::projects_write,
            commands::settings::settings_read,
            commands::settings::settings_write,
            commands::threads::threads_answer_permission,
            commands::threads::threads_answer_questions,
            commands::threads::threads_archive,
            commands::threads::threads_create,
            commands::threads::threads_delete,
            commands::threads::threads_history,
            commands::threads::threads_interrupt,
            commands::threads::threads_list,
            commands::threads::threads_pin,
            commands::threads::threads_rename,
            commands::threads::threads_send,
            commands::threads::threads_set_choice,
            commands::threads::threads_set_permission_mode,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
