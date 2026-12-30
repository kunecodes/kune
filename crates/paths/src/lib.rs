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
    fs::create_dir_all(link_previews_dir())?;
    fs::create_dir_all(themes_dir())?;
    fs::create_dir_all(identity_dir())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(identity_dir(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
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

// The OS keychain's service for this install's secrets. A `KUNE_HOME` is its own install, so two
// of them on one machine don't share them.
pub fn keychain_service() -> String {
    let service = match cfg!(debug_assertions) {
        true => "codes.kune.dev",
        false => "codes.kune",
    };
    match std::env::var_os("KUNE_HOME").filter(|home| !home.is_empty()) {
        Some(_) => format!("{service}:{}", home_dir().display()),
        None => service.to_owned(),
    }
}

pub fn settings_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("settings.json"));
    &PATH
}

pub fn device_settings_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("device.json"));
    &PATH
}

pub fn themes_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("themes"));
    &PATH
}

pub fn drafts_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("drafts.json"));
    &PATH
}

pub fn unsaved_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("unsaved.json"));
    &PATH
}

pub fn account_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("account.json"));
    &PATH
}

pub fn identity_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("identity"));
    &PATH
}

pub fn refresh_token_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| identity_dir().join("refresh-token"));
    &PATH
}

pub fn remote_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| identity_dir().join("remote.json"));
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

pub fn speech_models_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| data_dir().join("speech_models"));
    &PATH
}

pub fn link_previews_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> =
        LazyLock::new(|| home_dir().join("cache").join("link_previews"));
    &PATH
}

pub fn webview_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("cache").join("webview"));
    &PATH
}

pub fn page_pictures_dir() -> &'static Path {
    static PATH: LazyLock<PathBuf> =
        LazyLock::new(|| home_dir().join("cache").join("page_pictures"));
    &PATH
}

pub fn app_icon_file() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| home_dir().join("icon.png"));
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
