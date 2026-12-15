use protocol::{CodecError, MAX_FRAME, relay::RelayError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LinkError {
    #[error("invalid relay URL {url:?}: {reason}")]
    InvalidUrl { url: String, reason: String },
    #[error("TLS setup failed: {0}")]
    Tls(#[from] rustls::Error),
    #[error("relay connection failed: {0}")]
    Socket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("malformed relay frame: {0}")]
    Frame(#[from] RelayError),
    #[error("Noise handshake or decryption failed: {0}")]
    Noise(#[from] snow::Error),
    #[error("couldn't encode or decode a message: {0}")]
    Codec(#[from] CodecError),
    #[error("message is over the {MAX_FRAME} byte limit")]
    TooLarge,
    #[error("unexpected {0} frame")]
    UnexpectedFrame(&'static str),
    #[error("the relay closed the connection")]
    RelayClosed,
    #[error("the peer ended the session")]
    PeerClosed,
    #[error("the relay or the host didn't answer in time")]
    Timeout,
    #[error("relay login failed: {0}")]
    Login(String),
    #[error("the relay refused the login: {0}")]
    LoginRefused(String),
}
