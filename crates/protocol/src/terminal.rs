use std::fmt;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

// What a shell reads or prints, which isn't always text: base64 on the wire. `Debug` leaves it
// out, as people type passwords.
#[derive(Clone, PartialEq, Eq)]
pub struct TerminalData(pub Vec<u8>);

impl fmt::Debug for TerminalData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TerminalData({} bytes)", self.0.len())
    }
}

impl Serialize for TerminalData {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64_STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for TerminalData {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let data = String::deserialize(deserializer)?;
        let bytes = BASE64_STANDARD.decode(data).map_err(de::Error::custom)?;
        Ok(Self(bytes))
    }
}
