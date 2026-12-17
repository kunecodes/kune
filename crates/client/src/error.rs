use protocol::ProtocolError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("couldn't reach the host: {0}")]
    Io(#[from] std::io::Error),
    // Trying again can't help until something changes, so the client waits for
    // `reconnect_now` instead of retrying.
    #[error("{0}")]
    Refused(Refusal),
}

// Why a host can't be reached until the user (or the other device) does something. Read
// after "Disconnected from Gaming PC: ".
#[derive(Clone, Copy, PartialEq, Eq, Debug, Error)]
pub enum Refusal {
    #[error("sign in to Kune to reach it")]
    SignedOut,
    #[error("it needs to be paired again")]
    PairingRequired,
    #[error("it doesn't trust this device anymore")]
    Revoked,
    #[error("its identity changed, so it needs to be paired again")]
    IdentityChanged,
    #[error("it doesn't allow connections")]
    IncomingDisabled,
    #[error("it runs an incompatible version of Kune")]
    Incompatible,
}

#[derive(Clone, PartialEq, Eq, Debug, Error)]
pub enum ClientError {
    #[error("not connected to the host")]
    Disconnected,
    #[error("the host rejected the connection: {0}")]
    Rejected(ProtocolError),
    #[error("{0}")]
    Refused(Refusal),
    #[error("{0}")]
    Command(ProtocolError),
    #[error("the host sent an unexpected reply")]
    UnexpectedReply,
    #[error("the host didn't reply in time")]
    Timeout,
}
