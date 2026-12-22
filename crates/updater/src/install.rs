use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use flate2::read::GzDecoder;

use crate::UpdateError;

// What an archive holds, at its root.
const PAYLOAD: &str = if cfg!(windows) {
    "kune.exe"
} else if cfg!(target_os = "macos") {
    "Kune.app"
} else {
    "kune"
};
// Beside the app, so putting a version in place is a rename.
const STAGING: &str = ".kune-update";
const CLEAN_TRIES: u32 = 20;

// The app on disk: the executable, or the bundle around it on macOS.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Installation {
    app: PathBuf,
    // In `app`; empty when that's the executable itself.
    executable: PathBuf,
}

impl Installation {
    pub fn find() -> Result<Self, UpdateError> {
        let executable = std::env::current_exe().map_err(UpdateError::install)?;
        // An AppImage runs from a read-only mount.
        if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some() {
            return Err(UpdateError::Unsupported);
        }
        if cfg!(target_os = "macos") {
            return Self::bundle(&executable);
        }
        Ok(Self {
            app: executable,
            executable: PathBuf::new(),
        })
    }

    fn bundle(executable: &Path) -> Result<Self, UpdateError> {
        // macOS runs a freshly downloaded app from a read-only copy until it's moved.
        if (executable.components()).any(|part| part.as_os_str() == "AppTranslocation") {
            return Err(UpdateError::Translocated);
        }
        let app = (executable.ancestors())
            .find(|path| path.extension().is_some_and(|extension| extension == "app"))
            .ok_or(UpdateError::Unsupported)?;
        Ok(Self {
            app: app.to_owned(),
            executable: executable
                .strip_prefix(app)
                .unwrap_or(executable)
                .to_owned(),
        })
    }

    pub fn executable(&self) -> PathBuf {
        match self.executable.as_os_str().is_empty() {
            true => self.app.clone(),
            false => self.app.join(&self.executable),
        }
    }

    fn folder(&self) -> &Path {
        self.app.parent().unwrap_or(Path::new("."))
    }

    // An empty folder for one update. Made before anything is downloaded, so that a place Kune
    // can't write to is known at once.
    pub fn stage(&self) -> Result<Staging, UpdateError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = (self.folder().join(STAGING)).join(format!("{}-{next}", process::id()));
        fs::create_dir_all(&folder).map_err(|error| {
            tracing::warn!(%error, folder = %folder.display(), "can't write beside the app");
            UpdateError::ReadOnly(self.folder().to_owned())
        })?;
        Ok(Staging {
            installation: self.clone(),
            folder,
        })
    }

    // Removes what updates left. Blocks while the version before is still quitting.
    pub fn clean_up(&self) {
        let staging = self.folder().join(STAGING);
        for _ in 0..CLEAN_TRIES {
            match fs::remove_dir_all(&staging) {
                Ok(()) => return,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                Err(error) => tracing::debug!(%error, "couldn't remove the last update yet"),
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        tracing::warn!(folder = %staging.display(), "couldn't remove what an update left");
    }
}

// Deleted when dropped.
#[derive(Debug)]
pub(crate) struct Staging {
    installation: Installation,
    folder: PathBuf,
}

impl Drop for Staging {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.folder)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::debug!(%error, "couldn't remove a staged update yet");
        }
        // Fails while there's another in it.
        let _ = self.folder.parent().map(fs::remove_dir);
    }
}

impl Staging {
    pub fn archive(&self) -> PathBuf {
        self.folder.join("archive.tar.gz")
    }

    fn new_app(&self) -> PathBuf {
        self.folder.join("new").join(PAYLOAD)
    }

    fn old_app(&self) -> PathBuf {
        self.folder.join("old").join(PAYLOAD)
    }

    pub fn unpack(&self) -> Result<(), UpdateError> {
        let archive = File::open(self.archive()).map_err(UpdateError::install)?;
        tar::Archive::new(GzDecoder::new(archive))
            .unpack(self.folder.join("new"))
            .map_err(UpdateError::install)?;
        let _ = fs::remove_file(self.archive());
        match self.new_app().exists() {
            true => Ok(()),
            false => Err(UpdateError::Install(format!("{PAYLOAD} is missing"))),
        }
    }

    // Puts the new version in place of the running one, which can be renamed but not replaced
    // on Windows.
    pub fn swap(self) -> Result<Swapped, UpdateError> {
        let app = &self.installation.app;
        fs::create_dir_all(self.folder.join("old")).map_err(UpdateError::install)?;
        fs::rename(app, self.old_app()).map_err(UpdateError::install)?;
        if let Err(error) = fs::rename(self.new_app(), app) {
            if let Err(error) = fs::rename(self.old_app(), app) {
                tracing::error!(%error, "couldn't put the running version back");
            }
            return Err(UpdateError::install(error));
        }
        Ok(Swapped(Some(self)))
    }
}

// The new version is in place, and the old one is kept beside it until the new one cleans up.
#[derive(Debug)]
pub struct Swapped(Option<Staging>);

impl Swapped {
    pub fn executable(&self) -> PathBuf {
        let staging = self.0.as_ref();
        staging.map_or_else(PathBuf::new, |staging| staging.installation.executable())
    }

    pub fn revert(mut self) -> io::Result<()> {
        let Some(staging) = self.0.take() else {
            return Ok(());
        };
        fs::rename(&staging.installation.app, staging.new_app())?;
        fs::rename(staging.old_app(), &staging.installation.app)
    }
}

impl Drop for Swapped {
    fn drop(&mut self) {
        // The old version runs from in there.
        std::mem::forget(self.0.take());
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    fn installed(dir: &Path) -> Installation {
        let app = dir.join("installed");
        match PAYLOAD.ends_with(".app") {
            true => {
                fs::create_dir(&app).unwrap();
                fs::write(app.join("kune"), "old").unwrap();
            }
            false => fs::write(&app, "old").unwrap(),
        }
        Installation {
            app,
            executable: match PAYLOAD.ends_with(".app") {
                true => "kune".into(),
                false => PathBuf::new(),
            },
        }
    }

    fn archive(to: &Path, name: &str) {
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o755);
        tar.append_data(&mut header, name, &b"new"[..]).unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        File::create(to).unwrap().write_all(&bytes).unwrap();
    }

    fn payload() -> String {
        match PAYLOAD.ends_with(".app") {
            true => format!("{PAYLOAD}/kune"),
            false => PAYLOAD.into(),
        }
    }

    #[test]
    fn a_new_version_goes_in_and_can_come_out_again() {
        let dir = tempfile::tempdir().unwrap();
        let installation = installed(dir.path());
        let running = || fs::read_to_string(installation.executable()).unwrap();

        let staging = installation.stage().unwrap();
        archive(&staging.archive(), &payload());
        staging.unpack().unwrap();
        assert_eq!(running(), "old");
        let swapped = staging.swap().unwrap();
        assert_eq!(swapped.executable(), installation.executable());
        assert_eq!(running(), "new");
        swapped.revert().unwrap();
        assert_eq!(running(), "old");
        assert!(!dir.path().join(STAGING).exists());

        let staging = installation.stage().unwrap();
        archive(&staging.archive(), &payload());
        staging.unpack().unwrap();
        drop(staging.swap().unwrap());
        assert_eq!(running(), "new");
        assert!(dir.path().join(STAGING).exists());
        installation.clean_up();
        assert!(!dir.path().join(STAGING).exists());
    }

    #[test]
    fn a_download_that_isnt_an_app_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let installation = installed(dir.path());
        let staging = installation.stage().unwrap();
        archive(&staging.archive(), "something-else");
        assert!(matches!(staging.unpack(), Err(UpdateError::Install(_))));
        assert!(matches!(staging.swap(), Err(UpdateError::Install(_))));
        assert!(!dir.path().join(STAGING).exists());
        assert_eq!(
            fs::read_to_string(installation.executable()).unwrap(),
            "old"
        );
    }

    #[test]
    fn a_mac_app_is_its_whole_bundle() {
        let find = |path: &str| Installation::bundle(Path::new(path));
        let found = find("/Applications/Kune.app/Contents/MacOS/kune").unwrap();
        assert_eq!(found.app, Path::new("/Applications/Kune.app"));
        assert_eq!(
            found.executable(),
            Path::new("/Applications/Kune.app/Contents/MacOS/kune")
        );
        assert_eq!(find("/usr/local/bin/kune"), Err(UpdateError::Unsupported));
        assert_eq!(
            find("/private/var/folders/x/AppTranslocation/1/d/Kune.app/Contents/MacOS/kune"),
            Err(UpdateError::Translocated)
        );
    }
}
