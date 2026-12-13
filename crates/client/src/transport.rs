use futures::future::BoxFuture;
use protocol::{ClientMessage, HostMessage};
use tokio::sync::mpsc;

use crate::TransportError;

pub struct Connection {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

/// Framing, encoding and encryption all happen inside `connect`; it hands back plain channels.
pub trait Transport: 'static {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>;
}
