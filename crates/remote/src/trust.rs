use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use protocol::{DeviceId, PublicKey, Timestamp};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::watch;

// Devices allowed to control this one. Keyed by device and key together: a device with a
// new key is someone new.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TrustedController {
    pub device_id: DeviceId,
    pub public_key: PublicKey,
    pub name: String,
    pub platform: String,
    pub approved_at: Timestamp,
    #[serde(default)]
    pub last_connected_at: Option<Timestamp>,
}

// Devices this one controls, with the key pinned when they were paired.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct KnownHost {
    pub device_id: DeviceId,
    pub public_key: PublicKey,
    pub name: String,
    pub platform: String,
    pub paired_at: Timestamp,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TrustState {
    // Off until the user turns it on.
    #[serde(default)]
    pub accept_incoming: bool,
    #[serde(default)]
    pub controllers: Vec<TrustedController>,
    #[serde(default)]
    pub hosts: Vec<KnownHost>,
}

impl TrustState {
    pub fn controller(&self, device: DeviceId, key: PublicKey) -> Option<&TrustedController> {
        self.controllers
            .iter()
            .find(|c| c.device_id == device && c.public_key == key)
    }

    pub fn host(&self, device: DeviceId) -> Option<&KnownHost> {
        self.hosts.iter().find(|h| h.device_id == device)
    }
}

#[derive(Debug, Error)]
pub enum TrustError {
    #[error("couldn't read or write {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{path} is corrupt: {source}")]
    Corrupt {
        path: PathBuf,
        source: serde_json::Error,
    },
}

// `remote.json`: written whole and atomically on every change, so what was approved or
// revoked survives a crash or restart.
pub struct Trust {
    path: PathBuf,
    state: Mutex<TrustState>,
    changed: watch::Sender<TrustState>,
}

impl Trust {
    // A missing file is an empty store with incoming connections off.
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, TrustError> {
        let path = path.into();
        let state = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|source| TrustError::Corrupt {
                path: path.clone(),
                source,
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => TrustState::default(),
            Err(source) => return Err(TrustError::Io { path, source }),
        };
        Ok(Self {
            path,
            changed: watch::Sender::new(state.clone()),
            state: Mutex::new(state),
        })
    }

    pub fn state(&self) -> TrustState {
        self.lock().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<TrustState> {
        self.changed.subscribe()
    }

    pub fn set_accept_incoming(&self, accept: bool) -> Result<(), TrustError> {
        self.update(|state| state.accept_incoming = accept)
    }

    pub fn trust(&self, controller: TrustedController) -> Result<(), TrustError> {
        self.update(|state| {
            state
                .controllers
                .retain(|c| c.device_id != controller.device_id);
            state.controllers.push(controller);
        })
    }

    // Whatever key it had: the device has to pair again.
    pub fn revoke(&self, device: DeviceId) -> Result<(), TrustError> {
        self.update(|state| state.controllers.retain(|c| c.device_id != device))
    }

    pub fn connected(&self, device: DeviceId) -> Result<(), TrustError> {
        self.update(|state| {
            for controller in state
                .controllers
                .iter_mut()
                .filter(|c| c.device_id == device)
            {
                controller.last_connected_at = Some(Timestamp::now());
            }
        })
    }

    pub fn pin(&self, host: KnownHost) -> Result<(), TrustError> {
        self.update(|state| {
            state.hosts.retain(|h| h.device_id != host.device_id);
            state.hosts.push(host);
        })
    }

    pub fn forget(&self, device: DeviceId) -> Result<(), TrustError> {
        self.update(|state| state.hosts.retain(|h| h.device_id != device))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TrustState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, change: impl FnOnce(&mut TrustState)) -> Result<(), TrustError> {
        let mut state = self.lock();
        let mut next = state.clone();
        change(&mut next);
        if next == *state {
            return Ok(());
        }
        write_atomic(&self.path, &next).map_err(|source| TrustError::Io {
            path: self.path.clone(),
            source,
        })?;
        *state = next.clone();
        drop(state);
        self.changed.send_replace(next);
        Ok(())
    }
}

fn write_atomic(path: &Path, state: &TrustState) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state).map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn controller(n: u128, key: u8) -> TrustedController {
        TrustedController {
            device_id: DeviceId::from_uuid(Uuid::from_u128(n)),
            public_key: PublicKey::from_bytes([key; 32]),
            name: "Laptop".into(),
            platform: "macos".into(),
            approved_at: Timestamp(1),
            last_connected_at: None,
        }
    }

    #[test]
    fn starts_empty_with_incoming_off() {
        let dir = tempfile::tempdir().unwrap();
        let trust = Trust::load(dir.path().join("remote.json")).unwrap();
        assert_eq!(trust.state(), TrustState::default());
        assert!(!trust.state().accept_incoming);
        assert!(!dir.path().join("remote.json").exists());
    }

    #[test]
    fn what_was_approved_or_revoked_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote.json");
        let trust = Trust::load(&path).unwrap();
        trust.set_accept_incoming(true).unwrap();
        trust.trust(controller(1, 1)).unwrap();
        trust.trust(controller(2, 2)).unwrap();
        trust.revoke(controller(2, 2).device_id).unwrap();
        trust
            .pin(KnownHost {
                device_id: DeviceId::from_uuid(Uuid::from_u128(3)),
                public_key: PublicKey::from_bytes([3; 32]),
                name: "Gaming PC".into(),
                platform: "windows".into(),
                paired_at: Timestamp(2),
            })
            .unwrap();

        let again = Trust::load(&path).unwrap().state();
        assert!(again.accept_incoming);
        assert_eq!(again.controllers, vec![controller(1, 1)]);
        assert_eq!(again.hosts.len(), 1);
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn a_new_key_is_someone_new() {
        let dir = tempfile::tempdir().unwrap();
        let trust = Trust::load(dir.path().join("remote.json")).unwrap();
        trust.trust(controller(1, 1)).unwrap();
        let state = trust.state();
        assert!(
            state
                .controller(controller(1, 1).device_id, PublicKey::from_bytes([1; 32]))
                .is_some()
        );
        assert!(
            state
                .controller(controller(1, 1).device_id, PublicKey::from_bytes([9; 32]))
                .is_none()
        );
        // Pairing again with a new key replaces the old trust.
        trust.trust(controller(1, 9)).unwrap();
        assert_eq!(trust.state().controllers, vec![controller(1, 9)]);
    }

    #[test]
    fn a_corrupt_file_is_an_error_not_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote.json");
        fs::write(&path, b"{ nope").unwrap();
        assert!(matches!(
            Trust::load(&path),
            Err(TrustError::Corrupt { .. })
        ));
    }

    #[test]
    fn changes_are_announced() {
        let dir = tempfile::tempdir().unwrap();
        let trust = Trust::load(dir.path().join("remote.json")).unwrap();
        let mut changes = trust.subscribe();
        trust.set_accept_incoming(true).unwrap();
        assert!(changes.has_changed().unwrap());
        assert!(changes.borrow_and_update().accept_incoming);
        trust.set_accept_incoming(true).unwrap();
        assert!(!changes.has_changed().unwrap());
    }
}
