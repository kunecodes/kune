use futures::future::BoxFuture;
use protocol::{
    ProtocolVersion, Timestamp,
    relay::{DenyReason, DirectoryDevice, PairingCode},
};

use crate::Connection;

// A device asking to control this one, once its handshake is done and its key matches the
// account's directory.
#[derive(Clone, Debug)]
pub struct Peer {
    pub device: DirectoryDevice,
    // When the account last revoked this exact key, if it has.
    pub revoked_at: Option<Timestamp>,
    // What both screens show while pairing.
    pub code: PairingCode,
    pub app_version: String,
    pub protocol: ProtocolVersion,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Admission {
    Admitted,
    PairingRequired,
    Denied(DenyReason),
}

// Decides who may control this device, and connects them to its host.
pub trait Gatekeeper: Send + Sync + 'static {
    fn open(&self, peer: &Peer) -> BoxFuture<'static, Admission>;
    // After `PairingRequired`, when the peer asks to pair: `Ok` once the user approved.
    fn pair(&self, peer: &Peer) -> BoxFuture<'static, Result<(), DenyReason>>;
    fn connect(&self, peer: &Peer) -> Connection;
}
