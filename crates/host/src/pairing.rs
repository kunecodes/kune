use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use identity::Identity;
use protocol::{
    ClientMessage, DeviceId, HostMessage, PAIRING_SECRET_LEN, PairedDevice, PairingCode,
    PairingSecret, ProtocolError, PublicKey, Timestamp,
};
use relay::{HostTarget, LinkError, LocalDevice, connect_to_host};
use tokio::sync::watch;

use crate::{StoreError, shared::Shared};

pub const PAIRING_CODE_TTL: Duration = Duration::from_secs(10 * 60);
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_NAME_LEN: usize = 64;
const FALLBACK_NAME: &str = "Unknown device";

/// The devices this one trusts, kept in the host's store. A paired device may reach this host
/// through the relay, and this device may reach the paired one's host.
#[derive(Clone)]
pub struct PairedDevices {
    devices: Arc<watch::Sender<HashMap<DeviceId, PairedDevice>>>,
    offer: Arc<Mutex<Option<Offer>>>,
    core: Shared,
}

struct Offer {
    secret: PairingSecret,
    expires: Instant,
}

impl PairedDevices {
    pub(crate) fn load(core: Shared) -> Result<Self, StoreError> {
        let devices = core.lock().store.paired_devices()?;
        let devices = devices.into_iter().map(|d| (d.id, d)).collect();
        Ok(Self {
            devices: Arc::new(watch::channel(devices).0),
            offer: Arc::default(),
            core,
        })
    }

    /// Oldest first.
    pub fn list(&self) -> Vec<PairedDevice> {
        let mut devices: Vec<_> = self.devices.borrow().values().cloned().collect();
        devices.sort_by_key(|device| (device.paired_at, device.id));
        devices
    }

    pub fn get(&self, id: DeviceId) -> Option<PairedDevice> {
        self.devices.borrow().get(&id).cloned()
    }

    pub fn subscribe(&self) -> watch::Receiver<HashMap<DeviceId, PairedDevice>> {
        self.devices.subscribe()
    }

    /// Replaces a device paired under the same ID. Blocks on the store.
    pub fn insert(&self, device: PairedDevice) -> Result<(), StoreError> {
        self.core.lock().store.put_paired_device(&device)?;
        self.devices.send_modify(|devices| {
            devices.insert(device.id, device);
        });
        Ok(())
    }

    /// Blocks on the store.
    pub fn remove(&self, id: DeviceId) -> Result<bool, StoreError> {
        let removed = self.core.lock().store.delete_paired_device(id)?;
        self.devices
            .send_if_modified(|devices| devices.remove(&id).is_some());
        Ok(removed)
    }

    /// A device is its static key; `device` is only the ID the relay routes it under, and the
    /// key must be the one paired with it.
    pub(crate) fn authorizes(&self, device: DeviceId, key: PublicKey) -> bool {
        self.devices
            .borrow()
            .get(&device)
            .is_some_and(|paired| paired.public_key == key)
    }

    pub(crate) fn offer(&self) -> PairingSecret {
        let mut secret = [0; PAIRING_SECRET_LEN];
        getrandom::fill(&mut secret).expect("the OS RNG works");
        let secret = PairingSecret::from_bytes(secret);
        *self.lock_offer() = Some(Offer {
            secret,
            expires: Instant::now() + PAIRING_CODE_TTL,
        });
        secret
    }

    pub(crate) fn cancel_offer(&self) {
        self.lock_offer().take();
    }

    /// Each code pairs one device.
    pub(crate) fn redeem(&self, secret: &PairingSecret) -> bool {
        let mut offer = self.lock_offer();
        match offer.as_ref() {
            Some(current) if current.expires <= Instant::now() => {
                offer.take();
                false
            }
            Some(current) if current.secret.matches(secret) => {
                offer.take();
                true
            }
            _ => false,
        }
    }

    fn lock_offer(&self) -> std::sync::MutexGuard<'_, Option<Offer>> {
        self.offer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn expire_offer(&self) {
        if let Some(offer) = self.lock_offer().as_mut() {
            offer.expires = Instant::now();
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingError {
    #[error("that's this device's own pairing code")]
    OwnCode,
    #[error(transparent)]
    Link(#[from] LinkError),
    #[error("the host refused to pair: {}", .0.message)]
    Refused(ProtocolError),
    #[error("the host didn't answer the pairing request")]
    NoAnswer,
    #[error("couldn't store the paired host")]
    Store(#[from] StoreError),
    #[error("the host is stopping")]
    Stopped,
}

pub(crate) fn device_name(name: &str) -> String {
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_LEN)
        .collect();
    if name.is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        name
    }
}

pub(crate) async fn join(
    relay_url: String,
    code: PairingCode,
    identity: Arc<Identity>,
    paired: PairedDevices,
) -> Result<PairedDevice, PairingError> {
    if code.host_id == identity.id() {
        return Err(PairingError::OwnCode);
    }
    let local = LocalDevice::new(identity.id(), identity.private_key().to_bytes());
    let target = HostTarget {
        relay_url,
        host_id: code.host_id,
        host_key: code.host_key,
    };
    let mut link = connect_to_host(&local, &target).await?;
    let pair = ClientMessage::Pair {
        secret: code.secret,
        name: identity.name().to_owned(),
    };
    link.tx
        .send(pair)
        .await
        .map_err(|_| LinkError::PeerClosed)?;
    let reply = tokio::time::timeout(REPLY_TIMEOUT, link.rx.recv())
        .await
        .map_err(|_| LinkError::Timeout)?;
    let host_name = match reply {
        Some(HostMessage::Paired { host_name }) => host_name,
        Some(HostMessage::Rejected { error }) => return Err(PairingError::Refused(error)),
        Some(_) | None => return Err(PairingError::NoAnswer),
    };
    let device = PairedDevice {
        id: code.host_id,
        name: device_name(&host_name),
        public_key: code.host_key,
        paired_at: Timestamp::now(),
    };
    let stored = device.clone();
    tokio::task::spawn_blocking(move || paired.insert(stored))
        .await
        .map_err(|_| PairingError::Stopped)??;
    tracing::info!(host = ?device.id, name = device.name, "paired with a host");
    Ok(device)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{Store, shared::Core};

    use super::*;

    fn paired() -> PairedDevices {
        let core = Core::load(
            Store::open_in_memory().unwrap(),
            Vec::new(),
            PathBuf::from("attachments"),
            Duration::ZERO,
        )
        .unwrap();
        PairedDevices::load(Shared::new(core)).unwrap()
    }

    fn device(key: u8) -> PairedDevice {
        PairedDevice {
            id: DeviceId::generate(),
            name: "Laptop".into(),
            public_key: PublicKey::from_bytes([key; 32]),
            paired_at: Timestamp::now(),
        }
    }

    #[test]
    fn a_code_pairs_once() {
        let paired = paired();
        let secret = paired.offer();
        assert!(!paired.redeem(&PairingSecret::from_bytes([0; PAIRING_SECRET_LEN])));
        assert!(paired.redeem(&secret));
        assert!(!paired.redeem(&secret));
    }

    #[test]
    fn a_new_code_replaces_the_last() {
        let paired = paired();
        let first = paired.offer();
        let second = paired.offer();
        assert!(!paired.redeem(&first));
        assert!(paired.redeem(&second));
    }

    #[test]
    fn expired_and_cancelled_codes_dont_pair() {
        let paired = paired();
        let secret = paired.offer();
        paired.expire_offer();
        assert!(!paired.redeem(&secret));

        let secret = paired.offer();
        paired.cancel_offer();
        assert!(!paired.redeem(&secret));
    }

    #[test]
    fn devices_are_stored() {
        let paired = paired();
        let (a, b) = (device(1), device(2));
        paired.insert(a.clone()).unwrap();
        paired.insert(b.clone()).unwrap();
        assert!(paired.authorizes(a.id, a.public_key));
        assert!(!paired.authorizes(a.id, b.public_key));
        assert_eq!(paired.core.lock().store.paired_devices().unwrap().len(), 2);

        assert!(paired.remove(a.id).unwrap());
        assert!(!paired.remove(a.id).unwrap());
        assert!(!paired.authorizes(a.id, a.public_key));
        assert_eq!(paired.list(), std::slice::from_ref(&b));
        assert_eq!(paired.core.lock().store.paired_devices().unwrap(), [b]);
    }

    #[test]
    fn names_are_tidied() {
        assert_eq!(device_name("  Studio\n"), "Studio");
        assert_eq!(device_name("a\u{7}b"), "ab");
        assert_eq!(device_name(" "), FALLBACK_NAME);
        assert_eq!(device_name(&"x".repeat(100)).len(), MAX_NAME_LEN);
    }
}
