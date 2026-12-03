use tauri::WebviewWindow;

// `open_devtools` only exists in debug builds unless tauri's `devtools` feature is on.
#[tauri::command]
pub fn devtools_open(window: WebviewWindow) {
    #[cfg(debug_assertions)]
    window.open_devtools();
    #[cfg(not(debug_assertions))]
    let _ = window;
}
