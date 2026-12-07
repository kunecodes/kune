use kune_engine::Engine;
use kune_proto::{Model, ModelChoice, PermissionMode, Thread, ThreadEvent};
use tauri::State;

#[tauri::command]
pub fn threads_list(engine: State<'_, Engine>) -> Result<Vec<Thread>, String> {
    engine.threads().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn harness_models(
    engine: State<'_, Engine>,
    harness: String,
) -> Result<Vec<Model>, String> {
    engine.models(&harness).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_create(
    engine: State<'_, Engine>,
    project_path: String,
    harness: String,
    choice: ModelChoice,
    permission_mode: PermissionMode,
) -> Result<Thread, String> {
    engine
        .create_thread(project_path, harness, choice, permission_mode)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_set_choice(
    engine: State<'_, Engine>,
    thread_id: String,
    choice: ModelChoice,
) -> Result<(), String> {
    engine
        .set_choice(&thread_id, &choice)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_pin(
    engine: State<'_, Engine>,
    thread_id: String,
    pinned: bool,
) -> Result<(), String> {
    engine
        .set_pinned(&thread_id, pinned)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_rename(
    engine: State<'_, Engine>,
    thread_id: String,
    title: String,
) -> Result<(), String> {
    engine.rename(&thread_id, &title).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_archive(
    engine: State<'_, Engine>,
    thread_id: String,
    archived: bool,
) -> Result<(), String> {
    engine
        .set_archived(&thread_id, archived)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_delete(engine: State<'_, Engine>, thread_id: String) -> Result<(), String> {
    engine.delete_thread(&thread_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_history(
    engine: State<'_, Engine>,
    thread_id: String,
    after_seq: u64,
) -> Result<Vec<ThreadEvent>, String> {
    engine
        .history(&thread_id, after_seq)
        .map_err(|e| e.to_string())
}

// async so it runs on the tokio runtime; Engine::send spawns a task.
#[tauri::command]
pub async fn threads_send(
    engine: State<'_, Engine>,
    thread_id: String,
    prompt: String,
) -> Result<(), String> {
    engine.send(&thread_id, prompt).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn threads_interrupt(engine: State<'_, Engine>, thread_id: String) {
    engine.interrupt(&thread_id);
}

#[tauri::command]
pub fn threads_answer_permission(
    engine: State<'_, Engine>,
    thread_id: String,
    request_id: String,
    allow: bool,
) {
    engine.answer_permission(&thread_id, request_id, allow);
}

#[tauri::command]
pub fn threads_answer_questions(
    engine: State<'_, Engine>,
    thread_id: String,
    request_id: String,
    answers: Option<Vec<String>>,
) {
    engine.answer_questions(&thread_id, request_id, answers);
}

#[tauri::command]
pub fn threads_set_permission_mode(
    engine: State<'_, Engine>,
    thread_id: String,
    mode: PermissionMode,
) -> Result<(), String> {
    engine
        .set_permission_mode(&thread_id, mode)
        .map_err(|e| e.to_string())
}
