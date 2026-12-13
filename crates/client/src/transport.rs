use futures::future::BoxFuture;
use protocol::{ClientMessage, HostMessage};
use tokio::sync::mpsc;

use crate::TransportError;

/// The client's end of a connection: the protocol over two channels, the same shape as
/// `host::Connection`.
pub struct Connection {
    pub tx: mpsc::Sender<ClientMessage>,
    pub rx: mpsc::Receiver<HostMessage>,
}

/// A way to reach a host. Transports that frame, encode or encrypt do it all inside
/// `connect` and hand back plain channels, so the rest of the client never changes.
pub trait Transport: 'static {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>;
}
