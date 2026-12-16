use std::{
    fs, io,
    path::{Path, PathBuf},
};

use protocol::{DeviceId, PublicKey, Timestamp};
use serde::{Deserialize, Serialize};

use crate::RelayError;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    pub device_id: DeviceId,
    pub name: String,
    pub public_key: PublicKey,
    pub added_at: Timestamp,
}

// `clients` may use this device's host; `hosts` are the keys this device paired with, checked
// against what the server says on every later connection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trust {
    #[serde(default)]
    pub clients: Vec<TrustedDevice>,
    #[serde(default)]
    pub hosts: Vec<TrustedDevice>,
}

impl Trust {
    pub fn client(&self, key: &PublicKey) -> Option<&TrustedDevice> {
        self.clients.iter().find(|device| &device.public_key == key)
    }

    pub fn host(&self, device_id: DeviceId) -> Option<&TrustedDevice> {
        self.hosts
            .iter()
            .find(|device| device.device_id == device_id)
    }

    pub(crate) fn add_client(&mut self, device: TrustedDevice) {
        self.clients.retain(|known| {
            known.device_id != device.device_id && known.public_key != device.public_key
        });
        self.clients.push(device);
    }

    pub(crate) fn add_host(&mut self, device: TrustedDevice) {
        self.hosts
            .retain(|known| known.device_id != device.device_id);
        self.hosts.push(device);
    }

    pub(crate) fn remove_host(&mut self, device_id: DeviceId) -> bool {
        let before = self.hosts.len();
        self.hosts.retain(|known| known.device_id != device_id);
        self.hosts.len() != before
    }

    pub(crate) fn remove_client(&mut self, device_id: DeviceId) -> bool {
        let before = self.clients.len();
        self.clients.retain(|known| known.device_id != device_id);
        self.clients.len() != before
    }
}

pub(crate) struct TrustFile {
    path: PathBuf,
}

impl TrustFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    // A missing file is an empty list; a corrupt one is an error, so nothing gets trusted or
    // forgotten by accident.
    pub fn load(&self) -> Result<Trust, RelayError> {
        match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| RelayError::Trust {
                path: self.path.clone(),
                reason: error.to_string(),
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Trust::default()),
            Err(error) => Err(self.io_error(error)),
        }
    }

    pub fn save(&self, trust: &Trust) -> Result<(), RelayError> {
        let bytes = serde_json::to_vec_pretty(trust).expect("trust serializes");
        write_atomic(&self.path, &bytes).map_err(|error| self.io_error(error))
    }

    fn io_error(&self, error: io::Error) -> RelayError {
        RelayError::Trust {
            path: self.path.clone(),
            reason: error.to_string(),
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> DeviceId {
        format!("01930000-0000-7000-8000-0000000000{n:02x}")
            .parse()
            .unwrap()
    }

    fn device(n: u8) -> TrustedDevice {
        TrustedDevice {
            device_id: id(n),
            name: format!("Device {n}"),
            public_key: PublicKey::from_bytes([n; 32]),
            added_at: Timestamp(1),
        }
    }

    #[test]
    fn round_trips_and_replaces_entries() {
        let dir = tempfile::tempdir().unwrap();
        let file = TrustFile::new(dir.path().join("trust.json"));
        assert_eq!(file.load().unwrap(), Trust::default());

        let mut trust = Trust::default();
        trust.add_client(device(1));
        trust.add_client(TrustedDevice {
            name: "Renamed".into(),
            ..device(1)
        });
        trust.add_host(device(2));
        file.save(&trust).unwrap();

        let loaded = file.load().unwrap();
        assert_eq!(loaded.clients.len(), 1);
        assert_eq!(
            loaded.client(&PublicKey::from_bytes([1; 32])).unwrap().name,
            "Renamed"
        );
        assert_eq!(
            loaded.host(id(2)).unwrap().public_key,
            PublicKey::from_bytes([2; 32])
        );
        assert!(loaded.client(&PublicKey::from_bytes([2; 32])).is_none());

        let mut trust = loaded;
        assert!(trust.remove_client(id(1)));
        assert!(!trust.remove_client(id(1)));
    }

    #[test]
    fn a_corrupt_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust.json");
        fs::write(&path, b"{ nope").unwrap();
        assert!(TrustFile::new(path).load().is_err());
    }
}
