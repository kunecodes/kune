use std::time::Duration;

use futures::future::BoxFuture;
use protocol::{ClientMessage, HostMessage};
use tokio::sync::mpsc;

use crate::TransportError;

pub struct Connection {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

/// After `interval` without a message from the host the client sends `Ping`; if nothing at all
/// comes back within `timeout`, the connection is dead and the client reconnects.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Keepalive {
    pub interval: Duration,
    pub timeout: Duration,
}

impl Keepalive {
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(15),
        timeout: Duration::from_secs(10),
    };
}

/// Framing, encoding and encryption all happen inside `connect`; it hands back plain channels.
pub trait Transport: 'static {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>;

    /// `None` for a connection that can't silently die, like an in-process one.
    fn keepalive(&self) -> Option<Keepalive> {
        None
    }
}
