use std::io;

use client::{Connection, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use protocol::{DeviceId, PublicKey};

use crate::LinkSlot;

// A paired host's client connection: a channel over this device's relay link, to the key
// pinned when pairing.
pub struct RelayTransport {
    slot: LinkSlot,
    host: DeviceId,
    key: PublicKey,
}

impl RelayTransport {
    pub(crate) fn new(slot: LinkSlot, host: DeviceId, key: PublicKey) -> Self {
        Self { slot, host, key }
    }
}

impl Transport for RelayTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let link = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(link) = link else {
            return async { Err(io::Error::other("not signed in").into()) }.boxed();
        };
        let dial = link.dial(self.host, self.key, None);
        async move {
            let remote::Connection { tx, rx } = dial.await.map_err(io::Error::other)?;
            Ok(Connection { tx, rx })
        }
        .boxed()
    }
}
