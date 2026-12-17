use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use getrandom::SysRng;
use rand_core::TryRng;
use serde::{Deserialize, Serialize};
use x25519_dalek::StaticSecret;
use zeroize::Zeroizing;

pub use protocol::{DeviceId, PublicKey};

const DEVICE_FILE: &str = "device.json";
const KEY_FILE: &str = "device.key";
const KEYCHAIN_USER: &str = "device-key";
const FALLBACK_NAME: &str = "Unknown device";

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("failed to access {}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} is corrupt: {reason}", path.display())]
    Corrupt { path: PathBuf, reason: String },
    #[error("device identity is incomplete: {} is missing", path.display())]
    Incomplete { path: PathBuf },
    #[error("device identity is incomplete: its private key is missing from the OS keychain")]
    KeyMissing,
    #[error("couldn't use the OS keychain: {0}")]
    Keychain(String),
    #[error("failed to generate a private key")]
    Rng(#[source] getrandom::Error),
}

/// Losing or replacing it un-pairs the device.
pub struct Identity {
    id: DeviceId,
    name: String,
    public_key: PublicKey,
    private_key: StaticSecret,
}

#[derive(Serialize, Deserialize)]
struct DeviceFile {
    id: DeviceId,
    name: String,
    public_key: PublicKey,
}

impl Identity {
    /// Loads the identity from `paths::identity_dir()` and the OS keychain, generating one on
    /// first run. Fails instead of regenerating if any part of it is missing or corrupt.
    pub fn load_or_create() -> Result<Self, IdentityError> {
        Self::open(paths::identity_dir(), Some(&Keychain))
    }

    pub fn id(&self) -> DeviceId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn public_key(&self) -> PublicKey {
        self.public_key
    }

    /// The static X25519 private key; `as_bytes()` gives the raw key Noise expects.
    pub fn private_key(&self) -> &StaticSecret {
        &self.private_key
    }

    /// `load_or_create` in `dir` instead of `paths::identity_dir()`, with the key kept in
    /// `device.key` rather than the OS keychain. `dir` must exist.
    pub fn load_or_create_in(dir: &Path) -> Result<Self, IdentityError> {
        Self::open(dir, None)
    }

    fn open(dir: &Path, vault: Option<&dyn Vault>) -> Result<Self, IdentityError> {
        let device_path = dir.join(DEVICE_FILE);
        let key_path = dir.join(KEY_FILE);
        let key_file = exists(&key_path)?;
        if !exists(&device_path)? {
            if key_file {
                return Err(IdentityError::Incomplete { path: device_path });
            }
            return Self::create(&device_path, &key_path, vault);
        }

        let device = fs::read(&device_path).map_err(|source| io_error(&device_path, source))?;
        let device: DeviceFile =
            serde_json::from_slice(&device).map_err(|error| corrupt(&device_path, error))?;
        let private_key = if key_file {
            let key =
                Zeroizing::new(fs::read(&key_path).map_err(|source| io_error(&key_path, source))?);
            let key =
                secret(&key, device.public_key).map_err(|reason| corrupt(&key_path, reason))?;
            if let Some(vault) = vault {
                move_to(vault, &key, &key_path);
            }
            key
        } else {
            let vault = vault.ok_or(IdentityError::Incomplete { path: key_path })?;
            let key = vault
                .get()
                .map_err(IdentityError::Keychain)?
                .ok_or(IdentityError::KeyMissing)?;
            secret(&key, device.public_key).map_err(|reason| {
                IdentityError::Keychain(format!("its device key is corrupt: {reason}"))
            })?
        };

        Ok(Self {
            id: device.id,
            name: device.name,
            public_key: device.public_key,
            private_key,
        })
    }

    fn create(
        device_path: &Path,
        key_path: &Path,
        vault: Option<&dyn Vault>,
    ) -> Result<Self, IdentityError> {
        let mut key = Zeroizing::new([0; 32]);
        SysRng
            .try_fill_bytes(key.as_mut())
            .map_err(IdentityError::Rng)?;
        let private_key = StaticSecret::from(*key);

        let identity = Self {
            id: DeviceId::generate(),
            name: default_name(),
            public_key: public_key_of(&private_key),
            private_key,
        };
        let device = DeviceFile {
            id: identity.id,
            name: identity.name.clone(),
            public_key: identity.public_key,
        };
        let device = serde_json::to_vec_pretty(&device).expect("device file serializes");

        // The key goes first so that `device.json` existing means the identity is complete.
        let stored = vault.is_some_and(|vault| match store(vault, &identity.private_key) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "couldn't keep the device key in the OS keychain; using {KEY_FILE}");
                false
            }
        });
        if !stored {
            write_atomic(key_path, key.as_ref(), true)?;
        }
        write_atomic(device_path, &device, false)?;
        Ok(identity)
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

// Where the private key lives instead of `device.key`.
trait Vault {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String>;
    fn set(&self, key: &[u8]) -> Result<(), String>;
}

struct Keychain;

impl Keychain {
    fn entry() -> Result<keyring::Entry, String> {
        keyring::Entry::new(&paths::keychain_service(), KEYCHAIN_USER)
            .map_err(|error| error.to_string())
    }
}

impl Vault for Keychain {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        match Self::entry()?.get_secret() {
            Ok(key) => Ok(Some(Zeroizing::new(key))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn set(&self, key: &[u8]) -> Result<(), String> {
        Self::entry()?
            .set_secret(key)
            .map_err(|error| error.to_string())
    }
}

// Only a key the vault reads back counts as stored.
fn store(vault: &dyn Vault, key: &StaticSecret) -> Result<(), String> {
    vault.set(key.as_bytes())?;
    match vault.get()? {
        Some(stored) if stored.as_slice() == key.as_bytes() => Ok(()),
        _ => Err("the stored key reads back differently".into()),
    }
}

// A key file from before the keychain, or from when it failed. Kept if it still fails.
fn move_to(vault: &dyn Vault, key: &StaticSecret, key_path: &Path) {
    match store(vault, key) {
        Ok(()) => {
            if let Err(error) = fs::remove_file(key_path) {
                tracing::warn!(%error, "moved the device key to the OS keychain but couldn't delete {KEY_FILE}");
            }
        }
        Err(error) => {
            tracing::warn!(%error, "couldn't move the device key to the OS keychain; keeping {KEY_FILE}");
        }
    }
}

fn secret(bytes: &[u8], public_key: PublicKey) -> Result<StaticSecret, String> {
    let key = <[u8; 32]>::try_from(bytes)
        .map_err(|_| format!("expected 32 bytes, found {}", bytes.len()))?;
    let key = StaticSecret::from(key);
    if public_key_of(&key) != public_key {
        return Err(format!(
            "private key does not match the public key in {DEVICE_FILE}"
        ));
    }
    Ok(key)
}

fn public_key_of(secret: &StaticSecret) -> PublicKey {
    PublicKey::from_bytes(x25519_dalek::PublicKey::from(secret).to_bytes())
}

fn default_name() -> String {
    let host = gethostname::gethostname();
    let host = host.to_string_lossy();
    // macOS reports the Bonjour name, e.g. `Eekas-MacBook.local`.
    let host = host.strip_suffix(".local").unwrap_or(&host).trim();
    if host.is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        host.to_owned()
    }
}

fn exists(path: &Path) -> Result<bool, IdentityError> {
    fs::exists(path).map_err(|source| io_error(path, source))
}

fn write_atomic(path: &Path, contents: &[u8], private: bool) -> Result<(), IdentityError> {
    let mut tmp_name = path
        .file_name()
        .expect("identity file has a name")
        .to_owned();
    tmp_name.push(".tmp");
    let tmp_path = path.with_file_name(tmp_name);

    let write = || -> io::Result<()> {
        match fs::remove_file(&tmp_path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut file = options.open(&tmp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        fs::rename(&tmp_path, path)
    };
    write().map_err(|source| io_error(path, source))
}

fn io_error(path: &Path, source: io::Error) -> IdentityError {
    IdentityError::Io {
        path: path.to_owned(),
        source,
    }
}

fn corrupt(path: &Path, reason: impl fmt::Display) -> IdentityError {
    IdentityError::Corrupt {
        path: path.to_owned(),
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Memory {
        key: Mutex<Option<Vec<u8>>>,
        broken: bool,
    }

    impl Vault for Memory {
        fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
            if self.broken {
                return Err("no keychain here".into());
            }
            Ok(self.key.lock().unwrap().clone().map(Zeroizing::new))
        }

        fn set(&self, key: &[u8]) -> Result<(), String> {
            if self.broken {
                return Err("no keychain here".into());
            }
            *self.key.lock().unwrap() = Some(key.to_vec());
            Ok(())
        }
    }

    fn broken() -> Memory {
        Memory {
            broken: true,
            ..Memory::default()
        }
    }

    fn create(dir: &Path) -> Identity {
        Identity::load_or_create_in(dir).unwrap()
    }

    #[test]
    fn creates_then_loads_the_same_identity() {
        let dir = tempfile::tempdir().unwrap();
        let created = create(dir.path());
        let loaded = create(dir.path());

        assert_eq!(created.id(), loaded.id());
        assert_eq!(created.name(), loaded.name());
        assert_eq!(created.public_key(), loaded.public_key());
        assert_eq!(
            created.private_key().as_bytes(),
            loaded.private_key().as_bytes()
        );
        assert_eq!(created.id().as_uuid().get_version_num(), 7);
        assert!(!created.name().is_empty());
    }

    #[test]
    fn writes_expected_files() {
        let dir = tempfile::tempdir().unwrap();
        let identity = create(dir.path());

        let key = fs::read(dir.path().join(KEY_FILE)).unwrap();
        assert_eq!(key, identity.private_key().as_bytes());

        let device: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join(DEVICE_FILE)).unwrap()).unwrap();
        assert_eq!(device["id"], identity.id().to_string());
        assert_eq!(device["name"], identity.name());
        assert_eq!(device["public_key"], identity.public_key().to_string());

        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn private_key_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        create(dir.path());
        let mode = fs::metadata(dir.path().join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn corrupt_device_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        create(dir.path());
        fs::write(dir.path().join(DEVICE_FILE), "{ not json").unwrap();

        let error = Identity::load_or_create_in(dir.path()).unwrap_err();
        assert!(
            matches!(error, IdentityError::Corrupt { path, .. } if path.ends_with(DEVICE_FILE))
        );
    }

    #[test]
    fn truncated_key_fails() {
        let dir = tempfile::tempdir().unwrap();
        create(dir.path());
        fs::write(dir.path().join(KEY_FILE), [0; 31]).unwrap();

        let error = Identity::load_or_create_in(dir.path()).unwrap_err();
        assert!(matches!(error, IdentityError::Corrupt { path, .. } if path.ends_with(KEY_FILE)));
    }

    #[test]
    fn mismatched_key_fails() {
        let dir = tempfile::tempdir().unwrap();
        create(dir.path());
        fs::write(dir.path().join(KEY_FILE), [7; 32]).unwrap();

        let error = Identity::load_or_create_in(dir.path()).unwrap_err();
        assert!(matches!(error, IdentityError::Corrupt { path, .. } if path.ends_with(KEY_FILE)));
    }

    #[test]
    fn missing_file_fails_instead_of_regenerating() {
        for file in [DEVICE_FILE, KEY_FILE] {
            let dir = tempfile::tempdir().unwrap();
            create(dir.path());
            fs::remove_file(dir.path().join(file)).unwrap();

            let error = Identity::load_or_create_in(dir.path()).unwrap_err();
            assert!(matches!(error, IdentityError::Incomplete { path } if path.ends_with(file)));
            assert!(!dir.path().join(file).exists());
        }
    }

    #[test]
    fn a_new_key_goes_to_the_keychain_only() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Memory::default();
        let created = Identity::open(dir.path(), Some(&vault)).unwrap();
        assert!(!dir.path().join(KEY_FILE).exists());
        assert_eq!(
            vault.key.lock().unwrap().as_deref(),
            Some(created.private_key().as_bytes().as_slice())
        );

        let loaded = Identity::open(dir.path(), Some(&vault)).unwrap();
        assert_eq!(created.id(), loaded.id());
        assert_eq!(
            created.private_key().as_bytes(),
            loaded.private_key().as_bytes()
        );
    }

    #[test]
    fn a_key_file_moves_to_the_keychain() {
        let dir = tempfile::tempdir().unwrap();
        let created = create(dir.path());
        let vault = Memory::default();
        let loaded = Identity::open(dir.path(), Some(&vault)).unwrap();
        assert_eq!(created.public_key(), loaded.public_key());
        assert!(!dir.path().join(KEY_FILE).exists());
        let reloaded = Identity::open(dir.path(), Some(&vault)).unwrap();
        assert_eq!(created.public_key(), reloaded.public_key());
    }

    #[test]
    fn without_a_keychain_the_key_stays_in_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let created = Identity::open(dir.path(), Some(&broken())).unwrap();
        assert!(dir.path().join(KEY_FILE).exists());
        let loaded = Identity::open(dir.path(), Some(&broken())).unwrap();
        assert_eq!(created.public_key(), loaded.public_key());
        assert!(dir.path().join(KEY_FILE).exists());
    }

    #[test]
    fn a_key_missing_from_the_keychain_fails_instead_of_regenerating() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Memory::default();
        Identity::open(dir.path(), Some(&vault)).unwrap();

        let error = Identity::open(dir.path(), Some(&broken())).unwrap_err();
        assert!(matches!(error, IdentityError::Keychain(_)));
        let error = Identity::open(dir.path(), Some(&Memory::default())).unwrap_err();
        assert!(matches!(error, IdentityError::KeyMissing));
        *vault.key.lock().unwrap() = Some(vec![7; 32]);
        let error = Identity::open(dir.path(), Some(&vault)).unwrap_err();
        assert!(matches!(error, IdentityError::Keychain(_)));
        assert!(!dir.path().join(KEY_FILE).exists());
    }
}
