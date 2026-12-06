use std::sync::Arc;

use kune_engine::Engine;
use kune_harness::Claude;
use kune_store::{Store, StoreError};
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::error::RecvError;

use crate::home::Home;

const THREAD_EVENT: &str = "thread-event";

// Opens the engine, closes turns the last run left open and forwards its events to the UI.
pub fn start(app: &AppHandle, home: &Home) -> Result<Engine, StoreError> {
    let store = Store::open(&home.root().join("kune.db"))?;
    let engine = Engine::new(store, vec![Arc::new(Claude)]);
    match engine.recover() {
        Ok(0) => {}
        Ok(closed) => eprintln!("engine: closed {closed} turn(s) left open"),
        Err(err) => eprintln!("engine: recovery failed: {err}"),
    }

    let app = app.clone();
    let mut events = engine.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let _ = app.emit(THREAD_EVENT, event);
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
    Ok(engine)
}
