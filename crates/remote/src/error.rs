use protocol::relay::DenyReason;
use thiserror::Error;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Error)]
pub enum DialError {
    #[error("not connected to the relay")]
    RelayUnavailable,
    #[error("the device is offline")]
    Offline,
    #[error("the device isn't in this account")]
    UnknownDevice,
    // The directory's key for the device isn't the one we have, or the device's key isn't
    // the one the directory says.
    #[error("the device's identity changed")]
    IdentityChanged,
    #[error("the device needs to be paired again")]
    PairingRequired,
    #[error("{}", refusal(*.0))]
    Denied(DenyReason),
    #[error("the device didn't answer in time")]
    Timeout,
    #[error("the connection closed")]
    Closed,
}

fn refusal(reason: DenyReason) -> &'static str {
    match reason {
        DenyReason::Revoked => "the device doesn't trust this one anymore",
        DenyReason::IncomingDisabled => "the device doesn't allow connections",
        DenyReason::IdentityChanged => "the device doesn't recognize this one's key",
        DenyReason::RateLimited => "the device isn't taking requests right now",
        DenyReason::Incompatible => "the device runs an incompatible version of Kune",
        DenyReason::Declined => "the device declined",
        DenyReason::Expired => "nobody answered on the device",
        DenyReason::Unknown => "the device refused",
    }
}

#[derive(Debug, Error)]
pub(crate) enum ChannelError {
    #[error("channel closed")]
    Closed,
    #[error("timed out")]
    Timeout,
    #[error("noise: {0}")]
    Noise(#[from] snow::Error),
    #[error("codec: {0}")]
    Codec(#[from] protocol::CodecError),
    #[error("the OS random number generator failed")]
    Random,
    #[error("message over the size limit")]
    TooLarge,
    #[error("unexpected message: {0}")]
    Unexpected(&'static str),
    #[error(transparent)]
    Dial(#[from] DialError),
}

impl From<tokio::time::error::Elapsed> for ChannelError {
    fn from(_: tokio::time::error::Elapsed) -> Self {
        Self::Timeout
    }
}

impl From<ChannelError> for DialError {
    fn from(error: ChannelError) -> Self {
        match error {
            ChannelError::Dial(error) => error,
            ChannelError::Timeout => Self::Timeout,
            // A wrong key fails the handshake's decryption: the host isn't who we think.
            ChannelError::Noise(_) => Self::IdentityChanged,
            ChannelError::Closed
            | ChannelError::Codec(_)
            | ChannelError::Random
            | ChannelError::TooLarge
            | ChannelError::Unexpected(_) => Self::Closed,
        }
    }
}
