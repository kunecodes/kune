use kune_engine::Engine;
use kune_proto::{HarnessInfo, Model};
use tauri::State;

#[tauri::command]
pub async fn harness_list(engine: State<'_, Engine>) -> Result<Vec<HarnessInfo>, String> {
    Ok(engine.harnesses().await)
}

#[tauri::command]
pub async fn harness_models(
    engine: State<'_, Engine>,
    harness: String,
    refresh: Option<bool>,
) -> Result<Vec<Model>, String> {
    let models = if refresh.unwrap_or(false) {
        engine.refresh_models(&harness).await
    } else {
        engine.models(&harness).await
    };
    models.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn harness_update(engine: State<'_, Engine>, harness: String) -> Result<String, String> {
    engine.update(&harness).await.map_err(|e| e.to_string())
}
