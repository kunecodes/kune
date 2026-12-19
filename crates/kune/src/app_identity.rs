use gpui::App;

// The same as the macOS bundle's (scripts/bundle.ts).
const ID: &str = if cfg!(debug_assertions) {
    "codes.kune.Kune-Dev"
} else {
    "codes.kune.Kune"
};
const NAME: &str = if cfg!(debug_assertions) {
    "Kune Dev"
} else {
    "Kune"
};

// Who system notifications come from. Call before opening windows.
pub fn set(cx: &App) {
    cx.set_app_identity(ID, NAME);
    #[cfg(windows)]
    if let Err(error) = set_icon() {
        tracing::warn!("couldn't set the notification icon: {error:#}");
    }
}

// GPUI registers the name of an app that isn't packaged, but no icon.
#[cfg(windows)]
fn set_icon() -> anyhow::Result<()> {
    const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/kune.png"));
    let path = paths::app_icon_file();
    if std::fs::read(path).ok().as_deref() != Some(ICON) {
        std::fs::write(path, ICON)?;
    }
    windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{ID}"))?
        .set_string("IconUri", &*path.to_string_lossy())?;
    Ok(())
}
