use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub fn home_dir() -> &'static Path {
    static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
        std::env::home_dir()
            .expect("no home directory")
            .join(dir_name())
    });
    &DIR
}

fn dir_name() -> &'static str {
    if cfg!(debug_assertions) { ".kune.dev" } else { ".kune" }
}
