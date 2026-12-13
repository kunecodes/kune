use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("couldn't reach the host: {0}")]
    Io(#[from] std::io::Error),
}
