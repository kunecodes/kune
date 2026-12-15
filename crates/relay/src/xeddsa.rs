use curve25519_dalek::{
    EdwardsPoint, MontgomeryPoint, Scalar, edwards::CompressedEdwardsY, scalar::clamp_integer,
};
use protocol::PublicKey;
use sha2::{Digest as _, Sha512};

pub const SIGNATURE_LEN: usize = 64;

pub fn public_key(private_key: &[u8; 32]) -> PublicKey {
    PublicKey::from_bytes(MontgomeryPoint::mul_base_clamped(*private_key).to_bytes())
}

// XEdDSA (Signal's spec): an Ed25519-compatible signature from an X25519 key, so a device signs
// with the key it already has. It verifies as plain Ed25519 against `edwards_key(public)`.
pub fn sign(private_key: &[u8; 32], message: &[u8]) -> [u8; SIGNATURE_LEN] {
    let mut random = [0; 64];
    getrandom::fill(&mut random).expect("the OS RNG works");
    sign_with(private_key, message, &random)
}

pub(crate) fn sign_with(
    private_key: &[u8; 32],
    message: &[u8],
    random: &[u8; 64],
) -> [u8; SIGNATURE_LEN] {
    let clamped = clamp_integer(*private_key);
    let k = Scalar::from_bytes_mod_order(clamped);
    let e = EdwardsPoint::mul_base_clamped(clamped).compress();
    let (a, a_point) = if sign_bit(&e) == 1 {
        (-k, EdwardsPoint::mul_base(&-k).compress())
    } else {
        (k, e)
    };

    let mut prefix = [0xff; 32];
    prefix[0] = 0xfe;
    let r = scalar_from_hash(&[&prefix, a.as_bytes(), message, random]);
    let r_point = EdwardsPoint::mul_base(&r).compress();
    let h = scalar_from_hash(&[r_point.as_bytes(), a_point.as_bytes(), message]);
    let s = r + h * a;

    let mut signature = [0; SIGNATURE_LEN];
    signature[..32].copy_from_slice(r_point.as_bytes());
    signature[32..].copy_from_slice(s.as_bytes());
    signature
}

pub fn verify(public_key: &PublicKey, message: &[u8], signature: &[u8; SIGNATURE_LEN]) -> bool {
    let Some(a_point) = edwards_key(public_key) else {
        return false;
    };
    let (r_bytes, s_bytes) = signature.split_at(32);
    let Some(s) = Option::from(Scalar::from_canonical_bytes(s_bytes.try_into().unwrap())) else {
        return false;
    };
    let Some(a) = CompressedEdwardsY(a_point).decompress() else {
        return false;
    };
    let h = scalar_from_hash(&[r_bytes, &a_point, message]);
    let r_check = EdwardsPoint::vartime_double_scalar_mul_basepoint(&-h, &a, &s).compress();
    r_check.as_bytes() == r_bytes
}

pub fn edwards_key(public_key: &PublicKey) -> Option<[u8; 32]> {
    let u = public_key.as_bytes();
    // RFC 7748 masks the top bit when decoding; a key with it set wasn't made by X25519.
    if u[31] & 0x80 != 0 {
        return None;
    }
    let point = MontgomeryPoint(*u).to_edwards(0)?;
    Some(point.compress().to_bytes())
}

fn sign_bit(point: &CompressedEdwardsY) -> u8 {
    point.as_bytes()[31] >> 7
}

fn scalar_from_hash(parts: &[&[u8]]) -> Scalar {
    let mut hash = Sha512::new();
    for part in parts {
        hash.update(part);
    }
    Scalar::from_bytes_mod_order_wide(&hash.finalize().into())
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signature, VerifyingKey};
    use x25519_dalek::StaticSecret;

    use super::*;

    fn public_key(private_key: &[u8; 32]) -> PublicKey {
        let secret = StaticSecret::from(*private_key);
        PublicKey::from_bytes(x25519_dalek::PublicKey::from(&secret).to_bytes())
    }

    fn keys() -> impl Iterator<Item = [u8; 32]> {
        (0..32u8).map(|n| {
            let mut key = [n; 32];
            key[0] = n.wrapping_mul(37);
            key
        })
    }

    #[test]
    fn signatures_verify() {
        for key in keys() {
            let public = public_key(&key);
            let signature = sign(&key, b"challenge");
            assert!(verify(&public, b"challenge", &signature));
            assert!(!verify(&public, b"challenge!", &signature));
            let other = public_key(&[key[0] ^ 1; 32]);
            assert!(!verify(&other, b"challenge", &signature));
        }
    }

    #[test]
    fn signatures_are_plain_ed25519_against_the_edwards_key() {
        let mut sign_bits = [0; 2];
        for key in keys() {
            let clamped = clamp_integer(key);
            sign_bits[sign_bit(&EdwardsPoint::mul_base_clamped(clamped).compress()) as usize] += 1;
            let public = public_key(&key);
            let signature = sign(&key, b"challenge");
            let verifying = VerifyingKey::from_bytes(&edwards_key(&public).unwrap()).unwrap();
            verifying
                .verify_strict(b"challenge", &Signature::from_bytes(&signature))
                .unwrap();
        }
        assert!(sign_bits.iter().all(|&count| count > 0), "{sign_bits:?}");
    }

    #[test]
    fn rejects_tampered_signatures() {
        let key = [7; 32];
        let public = public_key(&key);
        let signature = sign(&key, b"challenge");
        for index in [0, 31, 32, 63] {
            let mut tampered = signature;
            tampered[index] ^= 1;
            assert!(!verify(&public, b"challenge", &tampered));
        }
        let mut high_s = signature;
        high_s[63] |= 0xf0;
        assert!(!verify(&public, b"challenge", &high_s));
        let mut high_u = *public.as_bytes();
        high_u[31] |= 0x80;
        assert!(!verify(
            &PublicKey::from_bytes(high_u),
            b"challenge",
            &signature
        ));
    }

    // `server/src/xeddsa.test.ts` verifies the same vector.
    #[test]
    fn matches_the_servers_vector() {
        let key = [0x42; 32];
        let signature = sign_with(&key, b"kune", &[0x24; 64]);
        assert_eq!(
            public_key(&key).to_string(),
            include_str!("../../../server/src/fixtures/xeddsa_public_key.txt").trim()
        );
        assert_eq!(
            hex::encode(signature),
            include_str!("../../../server/src/fixtures/xeddsa_signature.txt").trim()
        );
    }
}
