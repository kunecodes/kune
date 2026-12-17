use std::{io, time::Duration};

use client::{Connection, Refusal, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use protocol::{DeviceId, PublicKey, relay::DenyReason};
use remote::{DialError, LinkStatus};

use crate::LinkSlot;

// The relay stays up when the host behind it sleeps or dies; pings find out.
const KEEPALIVE: Duration = Duration::from_secs(15);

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
        let signed_out = link
            .as_ref()
            .is_none_or(|link| link.state().borrow().status == LinkStatus::SignedOut);
        let Some(link) = link.filter(|_| !signed_out) else {
            return async { Err(TransportError::Refused(Refusal::SignedOut)) }.boxed();
        };
        let dial = link.dial(self.host, self.key, None);
        async move {
            let remote::Connection { tx, rx } = dial.await.map_err(transport_error)?;
            Ok(Connection { tx, rx })
        }
        .boxed()
    }

    fn keepalive(&self) -> Option<Duration> {
        Some(KEEPALIVE)
    }
}

// What can't change by retrying is a refusal; the rest (offline, the relay away, a timeout)
// is worth another try.
pub(crate) fn transport_error(error: DialError) -> TransportError {
    let refusal = match error {
        DialError::IdentityChanged => Refusal::IdentityChanged,
        DialError::PairingRequired => Refusal::PairingRequired,
        DialError::Denied(DenyReason::Revoked) => Refusal::Revoked,
        DialError::Denied(DenyReason::IncomingDisabled) => Refusal::IncomingDisabled,
        DialError::Denied(DenyReason::Incompatible) => Refusal::Incompatible,
        // It doesn't know this device's key, or a pairing it never asked for ended.
        DialError::Denied(
            DenyReason::IdentityChanged
            | DenyReason::Declined
            | DenyReason::Expired
            | DenyReason::RateLimited,
        ) => Refusal::PairingRequired,
        DialError::Denied(DenyReason::Unknown)
        | DialError::RelayUnavailable
        | DialError::Offline
        | DialError::UnknownDevice
        | DialError::Timeout
        | DialError::Closed => return io::Error::other(error).into(),
    };
    TransportError::Refused(refusal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_retrying_cant_fix_is_a_refusal() {
        let refused = |error| match transport_error(error) {
            TransportError::Refused(refusal) => Some(refusal),
            TransportError::Io(_) => None,
        };
        assert_eq!(
            refused(DialError::Denied(DenyReason::Revoked)),
            Some(Refusal::Revoked)
        );
        assert_eq!(
            refused(DialError::PairingRequired),
            Some(Refusal::PairingRequired)
        );
        assert_eq!(
            refused(DialError::IdentityChanged),
            Some(Refusal::IdentityChanged)
        );
        assert_eq!(
            refused(DialError::Denied(DenyReason::IncomingDisabled)),
            Some(Refusal::IncomingDisabled)
        );
        assert_eq!(
            refused(DialError::Denied(DenyReason::Incompatible)),
            Some(Refusal::Incompatible)
        );
        for error in [
            DialError::Offline,
            DialError::RelayUnavailable,
            DialError::Timeout,
            DialError::Closed,
        ] {
            assert_eq!(refused(error), None, "{error:?}");
        }
    }
}
