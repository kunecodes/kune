//! Message encoding. JSON for now; callers only see `encode`/`decode`, so the format can change.
//! Framing (length prefixes, WebSocket messages, relay chunks) belongs to each transport.

use serde::{Serialize, de::DeserializeOwned};

/// The largest encoded message either side will produce or accept.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("failed to encode message")]
    Encode(#[source] BoxError),
    #[error("failed to decode message")]
    Decode(#[source] BoxError),
    #[error("message is {size} bytes, over the {max} byte limit")]
    TooLarge { size: usize, max: usize },
}

pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, CodecError> {
    let bytes = serde_json::to_vec(value).map_err(|error| CodecError::Encode(error.into()))?;
    check_size(bytes.len())?;
    Ok(bytes)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CodecError> {
    check_size(bytes.len())?;
    serde_json::from_slice(bytes).map_err(|error| CodecError::Decode(error.into()))
}

fn check_size(size: usize) -> Result<(), CodecError> {
    if size > MAX_FRAME {
        Err(CodecError::TooLarge {
            size,
            max: MAX_FRAME,
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_oversized_messages() {
        let big = "x".repeat(MAX_FRAME);
        assert!(matches!(encode(&big), Err(CodecError::TooLarge { .. })));
        let bytes = vec![b' '; MAX_FRAME + 1];
        assert!(matches!(
            decode::<String>(&bytes),
            Err(CodecError::TooLarge { .. })
        ));
    }

    #[test]
    fn reports_garbage_as_decode_error() {
        assert!(matches!(
            decode::<String>(b"{ nope"),
            Err(CodecError::Decode(_))
        ));
    }
}
