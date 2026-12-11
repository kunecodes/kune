use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub fn ensure_dirs() -> io::Result<()> {
    fs::create_dir_all(home_dir())
}

pub fn home_dir() -> &'static Path {
    static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
        std::env::var_os("KUNE_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::home_dir()
                    .expect("no home directory")
                    .join(dir_name())
            })
    });
    &DIR
}

fn dir_name() -> &'static str {
    if cfg!(debug_assertions) { ".kune.dev" } else { ".kune" }
}
