use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub fn ensure_dirs() -> io::Result<()> {
    fs::create_dir_all(home_dir())?;
    fs::create_dir_all(logs_dir())?;
    fs::create_dir_all(data_dir())?;
    fs::create_dir_all(worktrees_dir())?;
    fs::create_dir_all(identity_dir())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(identity_dir(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn custom_home() -> Option<PathBuf> {
    std::env::var_os("KUNE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

// Set with `KUNE_HOME`, e.g. for a second copy of the app on the same machine.
pub fn is_custom_home() -> bool {
    custom_home().is_some()
}

pub fn home_dir() -> &'static Path {
    static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
        custom_home().unwrap_or_else(|| {
            std::env::home_dir()
                .expect("no home directory")
                .join(dir_name())
        })
    });
    &DIR
}

pub fn settings_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("settings.json"));
    &PATH
}

pub fn device_settings_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("device.json"));
    &PATH
}

pub fn account_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("account.json"));
    &PATH
}

pub fn trust_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("trust.json"));
    &PATH
}

pub fn identity_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("identity"));
    &PATH
}

pub fn logs_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("logs"));
    &PATH
}

pub fn data_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("data"));
    &PATH
}

pub fn host_db_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| data_dir().join("host.db"));
    &PATH
}

pub fn worktrees_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| data_dir().join("worktrees"));
    &PATH
}

pub fn lock_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("app.lock"));
    &PATH
}

pub fn socket_path() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("app.sock"));
    &PATH
}

fn dir_name() -> &'static str {
    if cfg!(debug_assertions) {
        ".kune.dev"
    } else {
        ".kune"
    }
}
