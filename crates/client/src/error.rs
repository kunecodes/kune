use protocol::ProtocolError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("couldn't reach the host: {0}")]
    Io(#[from] std::io::Error),
    #[error("couldn't reach the host through the relay: {0}")]
    Relay(#[from] relay::LinkError),
}

#[derive(Clone, PartialEq, Eq, Debug, Error)]
pub enum ClientError {
    #[error("not connected to the host")]
    Disconnected,
    #[error("the host rejected the connection: {0}")]
    Rejected(ProtocolError),
    #[error("{0}")]
    Command(ProtocolError),
    #[error("the host sent an unexpected reply")]
    UnexpectedReply,
    #[error("the host didn't reply in time")]
    Timeout,
}
