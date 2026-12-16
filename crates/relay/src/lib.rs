mod link;
mod node;
mod secure;
mod trust;

use std::path::PathBuf;

use protocol::{ClientMessage, HostMessage};
use tokio::sync::mpsc;

pub use link::relay_url;
pub use node::{
    DialTarget, Node, NodeConfig, NodeEvent, PairingId, PairingRequest, Presence, Serve,
};
pub use secure::PairingCode;
pub use trust::{Trust, TrustedDevice};

// A client's end of a connection to a host, local or remote: the same pair of channels the
// in-process host hands out.
pub struct Connection {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelayError {
    #[error("couldn't reach the relay: {0}")]
    Connect(String),
    #[error("the relay turned down this device's sign-in")]
    Unauthorized,
    #[error("the relay closed the connection ({code}): {reason}")]
    Closed { code: u16, reason: String },
    #[error("already connected to the relay")]
    AlreadyRunning,
    #[error("encryption failed: {0}")]
    Noise(String),
    #[error("unexpected message: {0}")]
    Protocol(String),
    #[error("couldn't use {}: {reason}", path.display())]
    Trust { path: PathBuf, reason: String },
    #[error("the other device didn't answer in time")]
    TimedOut,
    #[error("the connection to the relay was lost")]
    LinkLost,
    #[error("the other device closed the connection")]
    ChannelClosed,
    #[error("the other device isn't online")]
    Unreachable,
}

impl RelayError {
    // The relay closes a device's link with 4000 when the same device connects again, and 4001
    // when it was signed out.
    pub fn is_replaced(&self) -> bool {
        matches!(self, Self::Closed { code: 4000, .. })
    }

    pub fn is_signed_out(&self) -> bool {
        matches!(self, Self::Unauthorized | Self::Closed { code: 4001, .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DialError {
    #[error("this device isn't connected to the relay")]
    NotConnected,
    #[error("the device isn't online")]
    Offline,
    #[error("the device's key changed since you paired with it")]
    KeyChanged,
    #[error("this device isn't paired with it")]
    NotPaired,
    #[error("the device turned down the connection")]
    Denied,
    #[error("the device doesn't let other devices connect")]
    Refused,
    #[error("the device didn't answer in time")]
    TimedOut,
    #[error("{0}")]
    Failed(RelayError),
}

impl From<RelayError> for DialError {
    fn from(error: RelayError) -> Self {
        match error {
            RelayError::Unreachable => Self::Offline,
            RelayError::TimedOut => Self::TimedOut,
            RelayError::LinkLost => Self::NotConnected,
            error => Self::Failed(error),
        }
    }
}

#[cfg(test)]
mod tests;
