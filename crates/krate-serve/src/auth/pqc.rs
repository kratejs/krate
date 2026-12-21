//! Post-quantum operations for `@krate/auth/pqc`: ML-DSA signatures
//! (FIPS 204), ML-KEM (FIPS 203) and X-Wing key encapsulation, and the
//! `kx1.` sealed format built on them (packages/auth/src/seal-core.ts).
//!
//! Keys, signatures and ciphertexts use the package's encodings: private
//! keys are seeds, signatures are hedged with an empty context.

use getrandom::SysRng;
use ml_dsa::{EncodedVerifyingKey, MlDsa44, MlDsa65, MlDsa87, MlDsaParams, SigningKey};
use ml_kem::kem::{Decapsulate, Encapsulate, TryKeyInit};
use ring::aead;
use zeroize::Zeroizing;

use super::token::{b64, hkdf_sha256, unb64};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureAlg {
    MlDsa44,
    MlDsa65,
    MlDsa87,
}

impl SignatureAlg {
    pub fn parse(s: &str) -> Option<SignatureAlg> {
        Some(match s {
            "ML-DSA-44" => SignatureAlg::MlDsa44,
            "ML-DSA-65" => SignatureAlg::MlDsa65,
            "ML-DSA-87" => SignatureAlg::MlDsa87,
            _ => return None,
        })
    }

    /// Signs with a 32 byte seed.
    pub fn sign(self, seed: &[u8], message: &[u8]) -> Option<Vec<u8>> {
        match self {
            SignatureAlg::MlDsa44 => sign::<MlDsa44>(seed, message),
            SignatureAlg::MlDsa65 => sign::<MlDsa65>(seed, message),
            SignatureAlg::MlDsa87 => sign::<MlDsa87>(seed, message),
        }
    }

    pub fn verify(self, public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
        match self {
            SignatureAlg::MlDsa44 => verify::<MlDsa44>(public_key, message, signature),
            SignatureAlg::MlDsa65 => verify::<MlDsa65>(public_key, message, signature),
            SignatureAlg::MlDsa87 => verify::<MlDsa87>(public_key, message, signature),
        }
    }
}

fn sign<P: MlDsaParams>(seed: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    let key = SigningKey::<P>::from_seed(&seed.try_into().ok()?);
    let sig = key
        .expanded_key()
        .sign_randomized(message, &[], &mut SysRng)
        .ok()?;
    Some(sig.encode().to_vec())
}

fn verify<P: MlDsaParams>(public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let Ok(key) = <&EncodedVerifyingKey<P>>::try_from(public_key) else {
        return false;
    };
    let Ok(sig) = ml_dsa::Signature::<P>::try_from(signature) else {
        return false;
    };
    ml_dsa::VerifyingKey::<P>::decode(key).verify_with_context(message, &[], &sig)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KemAlg {
    MlKem768,
    MlKem1024,
    XWing,
}

pub type SharedSecret = Zeroizing<[u8; 32]>;

impl KemAlg {
    pub fn parse(s: &str) -> Option<KemAlg> {
        Some(match s {
            "ML-KEM-768" => KemAlg::MlKem768,
            "ML-KEM-1024" => KemAlg::MlKem1024,
            "X-Wing" => KemAlg::XWing,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            KemAlg::MlKem768 => "ML-KEM-768",
            KemAlg::MlKem1024 => "ML-KEM-1024",
            KemAlg::XWing => "X-Wing",
        }
    }

    /// A shared secret and its ciphertext for a public key. None for a key
    /// of the wrong size or one that is not reduced.
    pub fn encapsulate(self, public_key: &[u8]) -> Option<(SharedSecret, Vec<u8>)> {
        match self {
            KemAlg::MlKem768 => {
                let k = ml_kem::EncapsulationKey768::new_from_slice(public_key).ok()?;
                let (ct, ss) = k.encapsulate();
                Some((Zeroizing::new(ss.into()), ct.to_vec()))
            }
            KemAlg::MlKem1024 => {
                let k = ml_kem::EncapsulationKey1024::new_from_slice(public_key).ok()?;
                let (ct, ss) = k.encapsulate();
                Some((Zeroizing::new(ss.into()), ct.to_vec()))
            }
            KemAlg::XWing => {
                let k = x_wing::EncapsulationKey::new_from_slice(public_key).ok()?;
                let (ct, ss) = k.encapsulate();
                Some((Zeroizing::new(ss.into()), ct.to_vec()))
            }
        }
    }

    /// The shared secret of a ciphertext, with the private seed. A wrong
    /// key or changed ciphertext gives another secret, not an error; None
    /// is a wrong size.
    pub fn decapsulate(self, seed: &[u8], ciphertext: &[u8]) -> Option<SharedSecret> {
        let ss: [u8; 32] = match self {
            KemAlg::MlKem768 => ml_kem::DecapsulationKey768::from_seed(seed.try_into().ok()?)
                .decapsulate_slice(ciphertext)
                .ok()?
                .into(),
            KemAlg::MlKem1024 => ml_kem::DecapsulationKey1024::from_seed(seed.try_into().ok()?)
                .decapsulate_slice(ciphertext)
                .ok()?
                .into(),
            KemAlg::XWing => {
                let seed: [u8; 32] = seed.try_into().ok()?;
                x_wing::DecapsulationKey::from(seed)
                    .decapsulate_slice(ciphertext)
                    .ok()?
                    .into()
            }
        };
        Some(Zeroizing::new(ss))
    }
}

const VERSION: &str = "kx1";
const INFO: &[u8] = b"Krate Auth sealTo v1";

/// The single-use key and nonce of a shared secret.
fn seal_key(secret: &SharedSecret, alg: KemAlg, context: &str) -> (aead::LessSafeKey, [u8; 12]) {
    let info = [INFO, &[0], alg.name().as_bytes(), &[0], context.as_bytes()].concat();
    let mut okm = Zeroizing::new([0u8; 44]);
    hkdf_sha256(&**secret, &[0; 32], &info, &mut *okm);
    let key = aead::UnboundKey::new(&aead::AES_256_GCM, &okm[..32]).expect("a 32 byte key");
    let nonce = okm[32..].try_into().expect("12 bytes");
    (aead::LessSafeKey::new(key), nonce)
}

/// `sealTo()`: `kx1.<alg>.<kem ciphertext>.<aead ciphertext and tag>`.
pub fn seal(alg: KemAlg, public_key: &[u8], plaintext: &[u8], context: &str) -> Option<String> {
    let (secret, ciphertext) = alg.encapsulate(public_key)?;
    let (key, nonce) = seal_key(&secret, alg, context);
    let prefix = format!("{VERSION}.{}.{}", alg.name(), b64(&ciphertext));
    let mut body = plaintext.to_vec();
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(prefix.as_bytes()),
        &mut body,
    )
    .ok()?;
    Some(format!("{prefix}.{}", b64(&body)))
}

/// `openSealed()`: None for a wrong key, context or format.
pub fn open(alg: KemAlg, seed: &[u8], sealed: &str, context: &str) -> Option<Vec<u8>> {
    let (prefix, body) = sealed.rsplit_once('.')?;
    let ciphertext = prefix
        .strip_prefix(VERSION)?
        .strip_prefix('.')?
        .strip_prefix(alg.name())?
        .strip_prefix('.')?;
    let secret = alg.decapsulate(seed, &unb64(ciphertext)?)?;
    let (key, nonce) = seal_key(&secret, alg, context);
    let mut body = unb64(body)?;
    let plain = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(prefix.as_bytes()),
            &mut body,
        )
        .ok()?;
    Some(plain.to_vec())
}

#[cfg(test)]
mod tests {
    use super::super::token::tests::vectors;
    use super::*;
    use ml_dsa::Keypair;
    use ml_kem::kem::KeyExport;
    use serde_json::Value;

    fn bytes(v: &Value) -> Vec<u8> {
        unb64(v.as_str().unwrap()).unwrap()
    }

    fn text(v: &Value) -> &str {
        v.as_str().unwrap()
    }

    fn dsa_public(alg: SignatureAlg, seed: &[u8]) -> Vec<u8> {
        fn of<P: MlDsaParams>(seed: &[u8]) -> Vec<u8> {
            let k = SigningKey::<P>::from_seed(&seed.try_into().unwrap());
            k.verifying_key().encode().to_vec()
        }
        match alg {
            SignatureAlg::MlDsa44 => of::<MlDsa44>(seed),
            SignatureAlg::MlDsa65 => of::<MlDsa65>(seed),
            SignatureAlg::MlDsa87 => of::<MlDsa87>(seed),
        }
    }

    fn kem_public(alg: KemAlg, seed: &[u8]) -> Vec<u8> {
        use ml_kem::kem::Decapsulator;
        match alg {
            KemAlg::MlKem768 => ml_kem::DecapsulationKey768::from_seed(seed.try_into().unwrap())
                .encapsulation_key()
                .to_bytes()
                .to_vec(),
            KemAlg::MlKem1024 => ml_kem::DecapsulationKey1024::from_seed(seed.try_into().unwrap())
                .encapsulation_key()
                .to_bytes()
                .to_vec(),
            KemAlg::XWing => {
                let seed: [u8; 32] = seed.try_into().unwrap();
                x_wing::DecapsulationKey::from(seed)
                    .encapsulation_key()
                    .to_bytes()
                    .to_vec()
            }
        }
    }

    /// Keys and signatures of @noble/post-quantum, and the reverse.
    #[test]
    fn signatures_interoperate_with_the_package() {
        let v = vectors();
        let cases = v["signatures"].as_array().unwrap();
        assert_eq!(cases.len(), 3);
        for c in cases {
            let alg = SignatureAlg::parse(text(&c["alg"])).unwrap();
            let (seed, public) = (bytes(&c["privateKey"]), bytes(&c["publicKey"]));
            let (msg, sig) = (bytes(&c["message"]), bytes(&c["signature"]));
            assert_eq!(dsa_public(alg, &seed), public, "{alg:?}");
            assert!(alg.verify(&public, &msg, &sig), "{alg:?}");

            let ours = alg.sign(&seed, &msg).unwrap();
            assert_eq!(ours.len(), sig.len());
            assert!(alg.verify(&public, &msg, &ours));
            // Hedged: two signatures of one message differ.
            assert_ne!(ours, alg.sign(&seed, &msg).unwrap());

            let mut bad = sig.clone();
            bad[40] ^= 1;
            assert!(!alg.verify(&public, &msg, &bad));
            assert!(!alg.verify(&public, b"another message", &sig));
            assert!(!alg.verify(&public[1..], &msg, &sig));
            assert!(!alg.verify(&public, &msg, &sig[1..]));
            assert!(!alg.verify(&[], &msg, &[]));
            assert!(alg.sign(&seed[1..], &msg).is_none());
        }
    }

    #[test]
    fn shared_secrets_and_sealed_values_interoperate_with_the_package() {
        let v = vectors();
        let cases = v["kems"].as_array().unwrap();
        assert_eq!(cases.len(), 3);
        for c in cases {
            let alg = KemAlg::parse(text(&c["alg"])).unwrap();
            let (seed, public) = (bytes(&c["privateKey"]), bytes(&c["publicKey"]));
            assert_eq!(kem_public(alg, &seed), public, "{alg:?}");
            let ct = bytes(&c["ciphertext"]);
            let secret = alg.decapsulate(&seed, &ct).unwrap();
            assert_eq!(secret.to_vec(), bytes(&c["sharedSecret"]), "{alg:?}");

            let (ours, ct2) = alg.encapsulate(&public).unwrap();
            assert_eq!(ct2.len(), ct.len());
            assert_eq!(*alg.decapsulate(&seed, &ct2).unwrap(), *ours);

            // Implicit rejection: another secret, not an error.
            let mut bad = ct.clone();
            bad[7] ^= 1;
            assert_ne!(*alg.decapsulate(&seed, &bad).unwrap(), *secret);
            assert!(alg.decapsulate(&seed, &ct[1..]).is_none());
            assert!(alg.decapsulate(&seed[1..], &ct).is_none());
            assert!(alg.encapsulate(&public[1..]).is_none());

            let (sealed, context) = (text(&c["sealed"]), text(&c["context"]));
            let plain = bytes(&c["plaintext"]);
            assert_eq!(open(alg, &seed, sealed, context).unwrap(), plain, "{alg:?}");
            assert!(open(alg, &seed, sealed, "other context").is_none());
            let again = seal(alg, &public, &plain, context).unwrap();
            assert_eq!(open(alg, &seed, &again, context).unwrap(), plain);
        }
    }

    #[test]
    fn malformed_sealed_values_do_not_open() {
        let c = &vectors()["kems"][2];
        let (seed, sealed) = (bytes(&c["privateKey"]), text(&c["sealed"]));
        let context = text(&c["context"]);
        let parts: Vec<&str> = sealed.split('.').collect();
        for bad in [
            String::new(),
            "kx1".into(),
            parts[..3].join("."),
            format!("{sealed}.x"),
            sealed.replacen("kx1", "kx2", 1),
            sealed.replacen("X-Wing", "ML-KEM-768", 1),
            format!("{}.{}.{}.", parts[0], parts[1], parts[2]),
            format!("{sealed}!"),
        ] {
            assert!(
                open(KemAlg::XWing, &seed, &bad, context).is_none(),
                "{bad:.40}"
            );
        }
    }

    #[test]
    fn unknown_algorithms_are_refused() {
        for a in ["", "ML-KEM-512", "ml-kem-768", "ES256"] {
            assert!(KemAlg::parse(a).is_none() && SignatureAlg::parse(a).is_none());
        }
    }
}
