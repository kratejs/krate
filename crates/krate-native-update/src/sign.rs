use std::io::Read;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::digest::{Context, SHA512};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::{Error, Result};

/// What a signature binds a file to.
pub trait Signed {
    const PREFIX: &'static str;
    fn fields(&self) -> Vec<&str>;
}

/// The file of a whole update.
#[derive(Debug, Clone, Copy)]
pub struct Artifact<'a> {
    pub app_id: &'a str,
    pub target: &'a str,
    /// As the feed writes it.
    pub version: &'a str,
}

impl Signed for Artifact<'_> {
    const PREFIX: &'static str = "krate-update-v1";
    fn fields(&self) -> Vec<&str> {
        vec![self.app_id, self.target, self.version]
    }
}

/// A file that turns one version into another.
#[derive(Debug, Clone, Copy)]
pub struct PatchOf<'a> {
    pub app_id: &'a str,
    pub target: &'a str,
    pub from: &'a str,
    pub to: &'a str,
}

impl Signed for PatchOf<'_> {
    const PREFIX: &'static str = "krate-patch-v1";
    fn fields(&self) -> Vec<&str> {
        vec![self.app_id, self.target, self.from, self.to]
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-512 of what is read, in hex, and its size.
pub(crate) fn digest(mut from: impl Read) -> std::io::Result<(String, u64)> {
    let mut hash = Context::new(&SHA512);
    let mut buffer = vec![0; 128 << 10];
    let mut size = 0;
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok((hex(hash.finish().as_ref()), size)),
            Ok(n) => {
                hash.update(&buffer[..n]);
                size += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn message<S: Signed>(what: &S, data: impl Read) -> Result<String> {
    let fields = what.fields();
    // A line break would let one field pass for two.
    if fields
        .iter()
        .any(|f| f.is_empty() || f.contains(['\r', '\n']))
    {
        let why = "app id, target and version must be words of one line";
        return Err(Error::failed(why));
    }
    let (hash, size) = digest(data).map_err(Error::at("reading the file"))?;
    Ok(format!(
        "{}\n{}\n{hash}\n{size}",
        S::PREFIX,
        fields.join("\n")
    ))
}

fn decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    STANDARD.decode(text.trim()).ok()?.try_into().ok()
}

/// Whether the text can be a signature at all.
pub(crate) fn is_signature(text: &str) -> bool {
    decode::<64>(text).is_some()
}

/// The key an app checks its updates with.
#[derive(Debug, Clone)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    pub fn parse(text: &str) -> Result<Self> {
        let why = "the public key must be 32 bytes in base64";
        decode(text).map(Self).ok_or_else(|| Error::failed(why))
    }

    /// Reads the data to its end and compares it with what was signed.
    pub fn verify<S: Signed>(&self, what: &S, data: impl Read, signature: &str) -> Result<()> {
        let signature: [u8; 64] = decode(signature).ok_or(Error::BadSignature)?;
        let message = message(what, data)?;
        UnparsedPublicKey::new(&ED25519, &self.0)
            .verify(message.as_bytes(), &signature)
            .map_err(|_| Error::BadSignature)
    }
}

/// The private key of a publisher.
pub struct Key {
    seed: [u8; 32],
    pair: Ed25519KeyPair,
}

impl Key {
    pub fn generate() -> Result<Self> {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).map_err(|e| Error::failed(format!("no random key: {e}")))?;
        Self::from_seed(seed)
    }

    fn from_seed(seed: [u8; 32]) -> Result<Self> {
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed);
        let pair = pair.map_err(|e| Error::failed(format!("the private key: {e}")))?;
        Ok(Self { seed, pair })
    }

    /// Reads what [`Self::private`] wrote.
    pub fn parse(text: &str) -> Result<Self> {
        let why = "the private key must be a seed of 32 bytes in base64";
        Self::from_seed(decode(text).ok_or_else(|| Error::failed(why))?)
    }

    pub fn private(&self) -> String {
        STANDARD.encode(self.seed)
    }

    pub fn public(&self) -> String {
        STANDARD.encode(self.pair.public_key())
    }

    pub fn sign<S: Signed>(&self, what: &S, data: impl Read) -> Result<String> {
        let message = message(what, data)?;
        Ok(STANDARD.encode(self.pair.sign(message.as_bytes())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: Artifact<'static> = Artifact {
        app_id: "com.acme.app",
        target: "linux-amd64",
        version: "1.2.0",
    };

    #[test]
    fn a_signature_is_for_one_file_of_one_version() {
        let key = Key::generate().expect("a key");
        let key = Key::parse(&key.private()).expect("the same key");
        let public = PublicKey::parse(&key.public()).expect("a key");
        let data: &[u8] = b"the update";
        let good = key.sign(&APP, data).expect("signed");
        assert!(is_signature(&good));
        assert_eq!(public.verify(&APP, data, &good), Ok(()));

        let refused = Err(Error::BadSignature);
        assert_eq!(public.verify(&APP, &b"tampered"[..], &good), refused);
        for other in [
            Artifact {
                app_id: "com.acme.other",
                ..APP
            },
            Artifact {
                target: "windows-amd64",
                ..APP
            },
            Artifact {
                version: "1.3.0",
                ..APP
            },
        ] {
            assert_eq!(public.verify(&other, data, &good), refused, "{other:?}");
        }
        let stranger = Key::generate().expect("a key").public();
        let stranger = PublicKey::parse(&stranger).expect("a key");
        assert_eq!(stranger.verify(&APP, data, &good), refused);
        for bad in ["", "not base64!", "AAAA"] {
            assert_eq!(public.verify(&APP, data, bad), refused, "{bad}");
        }
        PublicKey::parse("AAAA").expect_err("too short");
        let two = Artifact {
            version: "1\n2",
            ..APP
        };
        key.sign(&two, data).expect_err("a field of two lines");
    }

    #[test]
    fn a_patch_is_no_update() {
        let key = Key::generate().expect("a key");
        let public = PublicKey::parse(&key.public()).expect("a key");
        let patch = PatchOf {
            app_id: "a",
            target: "linux-amd64",
            from: "1.0.0",
            to: "1.1.0",
        };
        let data: &[u8] = b"patch";
        let good = key.sign(&patch, data).expect("signed");
        assert_eq!(public.verify(&patch, data, &good), Ok(()));
        for other in [
            PatchOf {
                app_id: "b",
                ..patch
            },
            PatchOf {
                target: "x",
                ..patch
            },
            PatchOf {
                from: "0.9.0",
                ..patch
            },
            PatchOf {
                to: "1.2.0",
                ..patch
            },
        ] {
            let result = public.verify(&other, data, &good);
            assert_eq!(result, Err(Error::BadSignature), "{other:?}");
        }
        let whole = Artifact {
            app_id: "a",
            target: "linux-amd64",
            version: "1.1.0",
        };
        let whole = key.sign(&whole, data).expect("signed");
        assert_eq!(
            public.verify(&patch, data, &whole),
            Err(Error::BadSignature)
        );
    }
}
