use kune_proto::ThreadEvent;
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::{self, error::RecvError};

pub fn forward(app: AppHandle, mut rx: broadcast::Receiver<ThreadEvent>) {
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let _ = app.emit("thread-event", event);
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
}
