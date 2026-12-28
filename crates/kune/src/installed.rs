// What the Windows installer (scripts/installer.iss) needs from the app it installed.

#[cfg(all(windows, not(debug_assertions)))]
mod imp {
    use std::{fs, path::Path};

    use anyhow::Context as _;
    use windows_registry::CURRENT_USER;
    use windows_sys::{Win32::System::Threading::CreateMutexW, w};

    const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\codes.kune.Kune_is1";

    pub fn announce() {
        // Never closed: it's there for as long as the process.
        // SAFETY: the name is a static, nul-terminated string.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, w!("codes.kune.Kune")) };
        if mutex.is_null() {
            let error = std::io::Error::last_os_error();
            tracing::warn!(%error, "the installer won't see that Kune is running");
        }
    }

    pub fn record_version() {
        if let Err(error) = record() {
            tracing::warn!("couldn't update the version Windows shows: {error:#}");
        }
    }

    fn record() -> anyhow::Result<()> {
        // Not installed, just run from somewhere.
        let Ok(entry) = CURRENT_USER.options().read().write().open(ENTRY) else {
            return Ok(());
        };
        let folder = entry.get_string("InstallLocation")?;
        let executable = std::env::current_exe()?;
        let running = executable.parent().context("no folder")?;
        let version = env!("CARGO_PKG_VERSION");
        if fs::canonicalize(Path::new(&folder)).ok() != Some(fs::canonicalize(running)?)
            || entry.get_string("DisplayVersion").ok().as_deref() == Some(version)
        {
            return Ok(());
        }
        entry.set_string("DisplayVersion", version)?;
        Ok(())
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
mod imp {
    pub fn announce() {}

    pub fn record_version() {}
}

// Setup and the uninstaller ask to close Kune while it runs.
pub fn announce() {
    imp::announce();
}

// The updater only replaces the executable, so Windows' list of apps would keep showing the
// version that was installed first.
pub fn record_version() {
    imp::record_version();
}
