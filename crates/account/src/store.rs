use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use serde::{Deserialize, Serialize};

use crate::{AccountError, DeviceRef, User};

const KEYCHAIN_USER: &str = "refresh-token";

// Without an Apple Team ID, macOS asks for the keychain password again after every build, so the
// token is in a file there. Older versions kept it in the keychain.
const IN_FILE: bool = cfg!(target_os = "macos");

pub(crate) fn load_refresh_token() -> Result<Option<String>, AccountError> {
    if IN_FILE {
        load_or_move(paths::refresh_token_file(), keychain_get, keychain_delete)
    } else {
        keychain_get()
    }
}

pub(crate) fn save_refresh_token(token: &str) -> Result<(), AccountError> {
    if IN_FILE {
        write_token(paths::refresh_token_file(), token).map_err(file_error)
    } else {
        keychain_entry()?
            .set_password(token)
            .map_err(keychain_error)
    }
}

pub(crate) fn delete_refresh_token() -> Result<(), AccountError> {
    if IN_FILE {
        remove(paths::refresh_token_file()).map_err(file_error)?;
    }
    keychain_delete()
}

fn keychain_entry() -> Result<keyring::Entry, AccountError> {
    keyring::Entry::new(&paths::keychain_service(), KEYCHAIN_USER).map_err(keychain_error)
}

fn keychain_get() -> Result<Option<String>, AccountError> {
    match keychain_entry()?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(keychain_error(error)),
    }
}

fn keychain_delete() -> Result<(), AccountError> {
    match keychain_entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(keychain_error(error)),
    }
}

fn keychain_error(error: keyring::Error) -> AccountError {
    AccountError::Keychain(error.to_string())
}

fn file_error(error: io::Error) -> AccountError {
    AccountError::TokenFile(error.to_string())
}

fn load_or_move(
    path: &Path,
    old: impl FnOnce() -> Result<Option<String>, AccountError>,
    delete_old: impl FnOnce() -> Result<(), AccountError>,
) -> Result<Option<String>, AccountError> {
    match fs::read_to_string(path) {
        Ok(token) => return Ok(Some(token)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(file_error(error)),
    }
    let Some(token) = old()? else {
        return Ok(None);
    };
    if let Err(error) = write_token(path, &token) {
        tracing::warn!(%error, "couldn't move the refresh token out of the keychain");
    } else if let Err(error) = delete_old() {
        tracing::warn!(%error, "couldn't delete the moved refresh token from the keychain");
    }
    Ok(Some(token))
}

fn write_token(path: &Path, token: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    remove(&tmp)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    fs::rename(tmp, path)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub server: String,
    pub user: User,
    pub device: DeviceRef,
}

impl Profile {
    pub fn display_name(&self) -> &str {
        self.user.name.as_deref().unwrap_or(&self.user.email)
    }
}

pub(crate) fn load_profile(path: &Path) -> Option<Profile> {
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(profile) => Some(profile),
        Err(error) => {
            tracing::warn!(%error, ?path, "ignoring unreadable account file");
            None
        }
    }
}

pub(crate) fn save_profile(path: &Path, profile: &Profile) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(profile)?)?;
    fs::rename(tmp, path)
}

pub(crate) fn delete_profile(path: &Path) -> io::Result<()> {
    remove(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_round_trips_and_deletes() {
        let dir = std::env::temp_dir().join(format!("kune-account-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("account.json");
        let profile = Profile {
            server: "http://localhost:8787".into(),
            user: User {
                id: "u".into(),
                email: "a@b.c".into(),
                name: None,
                avatar_url: None,
            },
            device: DeviceRef {
                id: "d".into(),
                name: "Laptop".into(),
            },
        };
        assert_eq!(load_profile(&path), None);
        save_profile(&path, &profile).unwrap();
        assert_eq!(load_profile(&path), Some(profile));
        delete_profile(&path).unwrap();
        delete_profile(&path).unwrap();
        assert_eq!(load_profile(&path), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refresh_token_moves_from_the_keychain_to_its_file() {
        let dir = std::env::temp_dir().join(format!("kune-token-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("refresh-token");
        let untouched = || -> Result<(), AccountError> { panic!("touched the keychain") };

        assert_eq!(load_or_move(&path, || Ok(None), untouched).unwrap(), None);
        let denied = || Err(AccountError::Keychain("denied".into()));
        assert!(load_or_move(&path, denied, untouched).is_err());
        assert!(!path.exists());

        let mut deleted = false;
        let moved = load_or_move(
            &path,
            || Ok(Some("old".into())),
            || {
                deleted = true;
                Ok(())
            },
        );
        assert_eq!(moved.unwrap().as_deref(), Some("old"));
        assert!(deleted);

        write_token(&path, "new").unwrap();
        let loaded = load_or_move(&path, || panic!("touched the keychain"), untouched);
        assert_eq!(loaded.unwrap().as_deref(), Some("new"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
