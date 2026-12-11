mod device_id;
mod public_key;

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

pub use device_id::DeviceId;
pub use public_key::PublicKey;

const DEVICE_FILE: &str = "device.json";
const KEY_FILE: &str = "device.key";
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
    #[error("failed to generate a private key")]
    Rng(#[source] getrandom::Error),
}

/// This device's permanent identity. Separate from device settings: losing or replacing it
/// un-pairs the device.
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
    /// Loads the identity from `paths::identity_dir()`, generating one on first run. Fails
    /// instead of regenerating if the files exist but are corrupt or only one of them exists.
    pub fn load_or_create() -> Result<Self, IdentityError> {
        Self::load_or_create_in(paths::identity_dir())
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

    fn load_or_create_in(dir: &Path) -> Result<Self, IdentityError> {
        let device_path = dir.join(DEVICE_FILE);
        let key_path = dir.join(KEY_FILE);
        match (exists(&device_path)?, exists(&key_path)?) {
            (true, true) => Self::load(&device_path, &key_path),
            (false, false) => Self::create(&device_path, &key_path),
            (true, false) => Err(IdentityError::Incomplete { path: key_path }),
            (false, true) => Err(IdentityError::Incomplete { path: device_path }),
        }
    }

    fn load(device_path: &Path, key_path: &Path) -> Result<Self, IdentityError> {
        let device = fs::read(device_path).map_err(|source| io_error(device_path, source))?;
        let device: DeviceFile =
            serde_json::from_slice(&device).map_err(|error| corrupt(device_path, error))?;

        let key = Zeroizing::new(fs::read(key_path).map_err(|source| io_error(key_path, source))?);
        let key = <[u8; 32]>::try_from(key.as_slice()).map_err(|_| {
            corrupt(
                key_path,
                format_args!("expected 32 bytes, found {}", key.len()),
            )
        })?;
        let private_key = StaticSecret::from(key);

        if PublicKey::from(&private_key) != device.public_key {
            return Err(corrupt(
                key_path,
                format_args!("private key does not match the public key in {DEVICE_FILE}"),
            ));
        }

        Ok(Self {
            id: device.id,
            name: device.name,
            public_key: device.public_key,
            private_key,
        })
    }

    fn create(device_path: &Path, key_path: &Path) -> Result<Self, IdentityError> {
        let mut key = Zeroizing::new([0; 32]);
        SysRng
            .try_fill_bytes(key.as_mut())
            .map_err(IdentityError::Rng)?;
        let private_key = StaticSecret::from(*key);

        let identity = Self {
            id: DeviceId::generate(),
            name: default_name(),
            public_key: PublicKey::from(&private_key),
            private_key,
        };
        let device = DeviceFile {
            id: identity.id,
            name: identity.name.clone(),
            public_key: identity.public_key,
        };
        let device = serde_json::to_vec_pretty(&device).expect("device file serializes");

        // The key goes first so that `device.json` existing means the identity is complete.
        write_atomic(key_path, key.as_ref(), true)?;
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
    fn public_key_round_trips_through_hex() {
        let key = PublicKey::from_bytes([0xab; 32]);
        assert_eq!(key.to_string().parse::<PublicKey>().unwrap(), key);
        assert!("abcd".parse::<PublicKey>().is_err());
    }
}
