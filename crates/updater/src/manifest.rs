use std::collections::BTreeMap;

use base64::{Engine, prelude::BASE64_STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::Deserialize;

use crate::UpdateError;

pub(crate) const MANIFEST: &str = "update.json";
pub(crate) const SIGNATURE: &str = "update.json.sig";

// What a release holds. Signed whole, so a signed file can't pass for another version's or
// another system's.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
pub(crate) struct Manifest {
    pub version: Version,
    // By `target()`.
    pub files: BTreeMap<String, ManifestFile>,
}

#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
pub(crate) struct ManifestFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

pub(crate) fn target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Manifest {
    // `signature` and `key` are base64.
    pub fn verify(bytes: &[u8], signature: &str, key: &str) -> Result<Self, UpdateError> {
        let decode = |text: &str| BASE64_STANDARD.decode(text.trim());
        let (Ok(signature), Ok(key)) = (decode(signature), decode(key)) else {
            return Err(UpdateError::Signature);
        };
        UnparsedPublicKey::new(&ED25519, key)
            .verify(bytes, &signature)
            .map_err(|_| UpdateError::Signature)?;
        serde_json::from_slice(bytes).map_err(|error| UpdateError::Protocol(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    #[test]
    fn only_what_was_signed_is_read() {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let other = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
        let encode = |bytes: &[u8]| BASE64_STANDARD.encode(bytes);
        let key = encode(pair.public_key().as_ref());
        let json = br#"{"version":"0.2.0","files":{"windows-x86_64":{"name":"a","size":3,"sha256":"00"}}}"#;
        let signature = encode(pair.sign(json).as_ref());

        let manifest = Manifest::verify(json, &format!("{signature}\n"), &key).unwrap();
        assert_eq!(manifest.version, Version::new(0, 2, 0));
        assert_eq!(manifest.files["windows-x86_64"].size, 3);

        let changed = String::from_utf8_lossy(json).replace("0.2.0", "0.3.0");
        for (json, signature) in [
            (changed.as_bytes(), signature.clone()),
            (&json[..], encode(other.sign(json).as_ref())),
            (&json[..], "nonsense".into()),
            (&json[..], String::new()),
        ] {
            assert_eq!(
                Manifest::verify(json, &signature, &key),
                Err(UpdateError::Signature)
            );
        }
    }
}
