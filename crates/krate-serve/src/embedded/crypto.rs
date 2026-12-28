//! What `js/crypto.js` and `js/node.js` need besides the shared digests:
//! AES-GCM, HKDF and signatures, from ring.

use ring::{aead, hmac, signature};

pub fn aes_gcm(seal: bool, key: &[u8], iv: &[u8], aad: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let algorithm = match key.len() {
        16 => &aead::AES_128_GCM,
        32 => &aead::AES_256_GCM,
        _ => return None,
    };
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(algorithm, key).ok()?);
    let nonce = aead::Nonce::try_assume_unique_for_key(iv).ok()?;
    let mut out = data.to_vec();
    if seal {
        key.seal_in_place_append_tag(nonce, aead::Aad::from(aad), &mut out)
            .ok()?;
    } else {
        let n = key
            .open_in_place(nonce, aead::Aad::from(aad), &mut out)
            .ok()?
            .len();
        out.truncate(n);
    }
    Some(out)
}

/// RFC 5869. ring's own takes its output lengths as types.
pub fn hkdf(hash: &str, ikm: &[u8], salt: &[u8], info: &[u8], size: usize) -> Option<Vec<u8>> {
    let algorithm = match hash {
        "sha1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        "sha256" => hmac::HMAC_SHA256,
        "sha384" => hmac::HMAC_SHA384,
        "sha512" => hmac::HMAC_SHA512,
        _ => return None,
    };
    let n = algorithm.digest_algorithm().output_len();
    if size > 255 * n {
        return None;
    }
    let zeros = vec![0; n];
    let salt = if salt.is_empty() { &zeros } else { salt };
    let prk = hmac::sign(&hmac::Key::new(algorithm, salt), ikm);
    let prk = hmac::Key::new(algorithm, prk.as_ref());
    let (mut out, mut last) = (Vec::with_capacity(size + n), Vec::new());
    let mut round = 1u8;
    while out.len() < size {
        let mut c = hmac::Context::with_key(&prk);
        c.update(&last);
        c.update(info);
        c.update(&[round]);
        last = c.sign().as_ref().to_vec();
        out.extend_from_slice(&last);
        round = round.wrapping_add(1);
    }
    out.truncate(size);
    Some(out)
}

pub fn verify(scheme: &str, key: &[u8], message: &[u8], sig: &[u8]) -> bool {
    let algorithm: &dyn signature::VerificationAlgorithm = match scheme {
        "ES256" => &signature::ECDSA_P256_SHA256_FIXED,
        "ES384" => &signature::ECDSA_P384_SHA384_FIXED,
        "Ed25519" => &signature::ED25519,
        "RS256" => &signature::RSA_PKCS1_2048_8192_SHA256,
        "RS384" => &signature::RSA_PKCS1_2048_8192_SHA384,
        "RS512" => &signature::RSA_PKCS1_2048_8192_SHA512,
        "PS256" => &signature::RSA_PSS_2048_8192_SHA256,
        "PS384" => &signature::RSA_PSS_2048_8192_SHA384,
        "PS512" => &signature::RSA_PSS_2048_8192_SHA512,
        _ => return false,
    };
    signature::UnparsedPublicKey::new(algorithm, key)
        .verify(message, sig)
        .is_ok()
}

/// `key` is the scalar with its `public` point for ECDSA, a seed for Ed25519,
/// and PKCS #8 for RSA.
pub fn sign(scheme: &str, key: &[u8], public: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    let rng = ring::rand::SystemRandom::new();
    let ecdsa = |algorithm| {
        let key =
            signature::EcdsaKeyPair::from_private_key_and_public_key(algorithm, key, public, &rng)
                .ok()?;
        Some(key.sign(&rng, message).ok()?.as_ref().to_vec())
    };
    let padding: &dyn signature::RsaEncoding = match scheme {
        "ES256" => return ecdsa(&signature::ECDSA_P256_SHA256_FIXED_SIGNING),
        "ES384" => return ecdsa(&signature::ECDSA_P384_SHA384_FIXED_SIGNING),
        "Ed25519" => {
            let key = signature::Ed25519KeyPair::from_seed_unchecked(key).ok()?;
            return Some(key.sign(message).as_ref().to_vec());
        }
        "RS256" => &signature::RSA_PKCS1_SHA256,
        "RS384" => &signature::RSA_PKCS1_SHA384,
        "RS512" => &signature::RSA_PKCS1_SHA512,
        "PS256" => &signature::RSA_PSS_SHA256,
        "PS384" => &signature::RSA_PSS_SHA384,
        "PS512" => &signature::RSA_PSS_SHA512,
        _ => return None,
    };
    let key = signature::RsaKeyPair::from_pkcs8(key).ok()?;
    let mut out = vec![0; key.public().modulus_len()];
    key.sign(padding, &rng, message, &mut out).ok()?;
    Some(out)
}

pub fn ed25519_public(seed: &[u8]) -> Option<Vec<u8>> {
    use signature::KeyPair as _;
    let key = signature::Ed25519KeyPair::from_seed_unchecked(seed).ok()?;
    Some(key.public_key().as_ref().to_vec())
}

/// One DER value at the start of `der`: its tag, its contents, and the rest.
fn value(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = der.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let mut n = usize::from(first);
    if first & 0x80 != 0 {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 {
            return None;
        }
        let (len, after) = rest.split_at_checked(count)?;
        n = len.iter().fold(0, |n, b| n << 8 | usize::from(*b));
        rest = after;
    }
    let (inside, rest) = rest.split_at_checked(n)?;
    Some((tag, inside, rest))
}

/// The key in a SubjectPublicKeyInfo: a point, or an RSAPublicKey.
pub fn spki(der: &[u8]) -> Option<Vec<u8>> {
    let (0x30, inside, _) = value(der)? else {
        return None;
    };
    let (0x30, _, rest) = value(inside)? else {
        return None;
    };
    let (0x03, bits, _) = value(rest)? else {
        return None;
    };
    Some(bits.strip_prefix(&[0])?.to_vec())
}

/// The DER of an RSAPublicKey.
pub fn rsa_public(n: &[u8], e: &[u8]) -> Vec<u8> {
    fn tagged(tag: u8, inside: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match inside.len() {
            n @ 0..=127 => out.push(n as u8),
            n => {
                let be = n.to_be_bytes();
                let len = &be[be.iter().take_while(|b| **b == 0).count()..];
                out.push(0x80 | len.len() as u8);
                out.extend_from_slice(len);
            }
        }
        out.extend_from_slice(inside);
        out
    }
    let integer = |v: &[u8]| {
        let mut v = v[v.iter().take_while(|b| **b == 0).count()..].to_vec();
        if v.first().is_none_or(|b| b & 0x80 != 0) {
            v.insert(0, 0);
        }
        tagged(0x02, &v)
    };
    tagged(0x30, &[integer(n), integer(e)].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The first test case of RFC 5869.
    #[test]
    fn hkdf_vector() {
        let salt: Vec<u8> = (0..=12).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let okm = hkdf("sha256", &[0x0b; 22], &salt, &info, 42).unwrap();
        assert_eq!(
            hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn sealed_text_opens_only_whole() {
        let sealed = aes_gcm(true, &[1; 32], &[2; 12], b"a", b"text").unwrap();
        let open = |aad: &[u8], data: &[u8]| aes_gcm(false, &[1; 32], &[2; 12], aad, data);
        assert_eq!(open(b"a", &sealed).unwrap(), b"text");
        assert!(open(b"b", &sealed).is_none() && open(b"a", &sealed[1..]).is_none());
        assert!(aes_gcm(true, &[1; 24], &[2; 12], b"", b"").is_none());
    }

    #[test]
    fn keys_and_signatures() {
        let public = ed25519_public(&[7; 32]).unwrap();
        let sig = sign("Ed25519", &[7; 32], &[], b"m").unwrap();
        assert!(verify("Ed25519", &public, b"m", &sig) && !verify("Ed25519", &public, b"n", &sig));
        let key = rsa_public(&[0, 0x80, 1], &[1, 0, 1]);
        assert_eq!(hex(&key), "300a02030080010203010001");
        let info = [0x30, 8, 0x30, 2, 5, 0, 0x03, 2, 0, 9];
        assert_eq!(spki(&info).unwrap(), [9]);
        assert!(spki(&info[..5]).is_none());
    }
}
