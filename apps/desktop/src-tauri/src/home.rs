use std::{
    fs,
    path::{Path, PathBuf},
};

use tauri::{AppHandle, Manager, Runtime};

pub struct Home {
    root: PathBuf,
}

impl Home {
    pub fn init<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Self> {
        let root = app.path().home_dir()?.join(dir_name());
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn dir_name() -> &'static str {
    if tauri::is_dev() { ".kune.dev" } else { ".kune" }
}
