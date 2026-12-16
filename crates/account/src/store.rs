use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::{AccountError, DeviceRef, User};

const KEYCHAIN_USER: &str = "refresh-token";

fn keychain_service() -> &'static str {
    if cfg!(debug_assertions) {
        "codes.kune.dev"
    } else {
        "codes.kune"
    }
}

// The keychain is shared by every copy of the app, but each data folder is its own device
// with its own session, so a custom one gets its own entry.
fn keychain_user() -> String {
    if paths::is_custom_home() {
        format!("{KEYCHAIN_USER}:{}", paths::home_dir().display())
    } else {
        KEYCHAIN_USER.to_owned()
    }
}

fn entry() -> Result<keyring::Entry, AccountError> {
    keyring::Entry::new(keychain_service(), &keychain_user())
        .map_err(|error| AccountError::Keychain(error.to_string()))
}

pub(crate) fn load_refresh_token() -> Result<Option<String>, AccountError> {
    match entry()?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(AccountError::Keychain(error.to_string())),
    }
}

pub(crate) fn save_refresh_token(token: &str) -> Result<(), AccountError> {
    entry()?
        .set_password(token)
        .map_err(|error| AccountError::Keychain(error.to_string()))
}

pub(crate) fn delete_refresh_token() -> Result<(), AccountError> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(AccountError::Keychain(error.to_string())),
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
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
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
}
