//! The session token of `@krate/auth` (packages/auth/src/crypto.ts): a
//! compact JWE with `alg: "dir"`, `enc: "A256GCM"`. The key is
//! HKDF-SHA-256 of the secret, salted with the cookie name, and the header's
//! `kid` names the secret, so a rotated one is found without trying each.

use base64::Engine as _;
use base64::alphabet;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, URL_SAFE_NO_PAD};
use ring::{aead, digest, hkdf, hmac};
use serde_json::Value;

struct Len(usize);

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

pub fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8], out: &mut [u8]) {
    let len = Len(out.len());
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(ikm)
        .expand(&[info], len)
        .and_then(|okm| okm.fill(out))
        .expect("the output is shorter than 255 hashes");
}

pub fn b64(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}

/// base64url without padding, as the package writes it.
pub fn unb64(s: &str) -> Option<Vec<u8>> {
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        GeneralPurposeConfig::new()
            .with_encode_padding(false)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    ENGINE.decode(s).ok()
}

/// `keyId()`: a public identifier of a secret.
pub fn key_id(secret: &str) -> String {
    let mut okm = [0u8; 32];
    hkdf_sha256(secret.as_bytes(), b"kid", b"Krate Auth Key Id", &mut okm);
    b64(&okm[..6])
}

/// One secret's key for one cookie name.
struct Key {
    kid: String,
    key: aead::LessSafeKey,
}

/// The keys that open one cookie, newest secret first.
pub struct Keys(Vec<Key>);

/// A token that opened.
pub struct Opened {
    /// The claims as JSON, exactly as sealed.
    pub json: String,
    pub claims: serde_json::Map<String, Value>,
    pub kid: String,
}

impl Keys {
    /// `salt` is the cookie name.
    pub fn new(secrets: &[String], salt: &str) -> Keys {
        let info = format!("Krate Auth Generated Encryption Key ({salt})");
        Keys(
            secrets
                .iter()
                .map(|s| {
                    let mut raw = zeroize::Zeroizing::new([0u8; 32]);
                    hkdf_sha256(s.as_bytes(), salt.as_bytes(), info.as_bytes(), &mut *raw);
                    let key =
                        aead::UnboundKey::new(&aead::AES_256_GCM, &*raw).expect("a 32 byte key");
                    Key {
                        kid: key_id(s),
                        key: aead::LessSafeKey::new(key),
                    }
                })
                .collect(),
        )
    }

    /// `decodeToken()`: the claims of a token that is authentic and valid
    /// at `now` (Unix seconds). None for everything else.
    pub fn open(&self, token: &str, now: i64) -> Option<Opened> {
        let parts: Vec<&str> = token.split('.').collect();
        let [header, "", iv, ciphertext, tag] = parts.as_slice() else {
            return None;
        };
        let head: Value = serde_json::from_slice(&unb64(header)?).ok()?;
        if head["alg"] != "dir" || head["enc"] != "A256GCM" {
            return None;
        }
        let iv: [u8; 12] = unb64(iv)?.try_into().ok()?;
        let mut sealed = unb64(ciphertext)?;
        let tag = unb64(tag)?;
        if tag.len() != 16 {
            return None;
        }
        sealed.extend_from_slice(&tag);
        // Tokens from before key ids existed have no kid: every key is tried.
        let kid = head["kid"].as_str();
        for k in self.0.iter().filter(|k| kid.is_none_or(|id| id == k.kid)) {
            let mut buf = sealed.clone();
            let nonce = aead::Nonce::assume_unique_for_key(iv);
            let Ok(plain) =
                k.key
                    .open_in_place(nonce, aead::Aad::from(header.as_bytes()), &mut buf)
            else {
                continue;
            };
            let json = std::str::from_utf8(plain).ok()?;
            let claims: serde_json::Map<String, Value> = serde_json::from_str(json).ok()?;
            return valid_at(&claims, now).then(|| Opened {
                json: json.to_owned(),
                claims,
                kid: k.kid.clone(),
            });
        }
        None
    }
}

/// `inValidityPeriod()`.
fn valid_at(claims: &serde_json::Map<String, Value>, now: i64) -> bool {
    let time = |k: &str| claims.get(k).and_then(Value::as_f64);
    let now = now as f64;
    time("exp").is_none_or(|exp| exp > now) && time("nbf").is_none_or(|nbf| nbf <= now)
}

/// The key session headers are signed with, from the sidecar's secret.
/// sidecar.mjs derives the same one.
pub fn header_key(sidecar_secret: &str) -> hmac::Key {
    let k = hmac::Key::new(hmac::HMAC_SHA256, sidecar_secret.as_bytes());
    let derived = hmac::sign(&k, b"krate-auth-session");
    hmac::Key::new(hmac::HMAC_SHA256, derived.as_ref())
}

/// Tells the package which session a cookie holds, so it need not decrypt
/// it again. The payload names the cookie and hashes its value: the header
/// says nothing about any other cookie, name or secret.
pub fn session_header(
    key: &hmac::Key,
    cookie_name: &str,
    raw_cookie: &str,
    session: &Opened,
) -> String {
    let hash = digest::digest(&digest::SHA256, raw_cookie.as_bytes());
    let payload = b64(format!(
        "{{\"name\":{},\"cookie\":\"{}\",\"kid\":\"{}\",\"claims\":{}}}",
        Value::from(cookie_name),
        b64(hash.as_ref()),
        session.kid,
        session.json,
    )
    .as_bytes());
    let mac = hmac::sign(key, payload.as_bytes());
    format!("{payload}.{}", b64(mac.as_ref()))
}

/// `parseCookies()`: the last value of each name, percent-decoded.
pub fn cookies(h: &hyper::HeaderMap) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for part in h
        .get_all(hyper::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
    {
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        let (name, mut value) = (name.trim(), value.trim());
        if name.is_empty() {
            continue;
        }
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value = &value[1..value.len() - 1];
        }
        let value = crate::url::decode(value);
        match out.iter_mut().find(|(n, _)| n == name) {
            Some(e) => e.1 = value,
            None => out.push((name.to_owned(), value)),
        }
    }
    out
}

/// `readChunked()`: a cookie, or its numbered pieces (`name.0`, `name.1`).
pub fn read_chunked(jar: &[(String, String)], name: &str) -> Option<String> {
    let get = |n: &str| jar.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    if let Some(v) = get(name) {
        return Some(v.to_owned()).filter(|v| !v.is_empty());
    }
    let pieces: String = (0..).map_while(|i| get(&format!("{name}.{i}"))).collect();
    Some(pieces).filter(|p| !p.is_empty())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hyper::header::{COOKIE, HeaderMap, HeaderValue};

    /// Written by packages/auth (scripts/native-vectors.mjs).
    pub fn vectors() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/auth-vectors.json")).unwrap()
    }

    fn strings(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    }

    /// The package's own expectations, for tokens it minted.
    #[test]
    fn opens_what_the_package_sealed() {
        let v = vectors();
        let salt = v["salt"].as_str().unwrap();
        let cases = v["tokens"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for c in cases {
            let keys = Keys::new(&strings(&c["secrets"]), salt);
            let got = keys.open(c["token"].as_str().unwrap(), c["now"].as_i64().unwrap());
            let claims = got.map_or(Value::Null, |o| {
                assert_eq!(
                    serde_json::from_str::<Value>(&o.json).unwrap(),
                    Value::Object(o.claims.clone())
                );
                Value::Object(o.claims)
            });
            assert_eq!(claims, c["claims"], "{}", c["name"]);
        }
    }

    #[test]
    fn key_ids_match_the_package() {
        for k in vectors()["keyIds"].as_array().unwrap() {
            assert_eq!(
                key_id(k["secret"].as_str().unwrap()),
                k["kid"].as_str().unwrap()
            );
        }
    }

    /// Every single-character change to a token is refused.
    #[test]
    fn a_changed_token_never_opens() {
        let v = vectors();
        let c = &v["tokens"][0];
        let keys = Keys::new(&strings(&c["secrets"]), v["salt"].as_str().unwrap());
        let (token, now) = (c["token"].as_str().unwrap(), c["now"].as_i64().unwrap());
        assert!(keys.open(token, now).is_some());
        for i in 0..token.len() {
            let mut b = token.as_bytes().to_vec();
            b[i] = if b[i] == b'A' { b'B' } else { b'A' };
            assert!(
                keys.open(std::str::from_utf8(&b).unwrap(), now).is_none(),
                "byte {i}"
            );
        }
        for cut in 0..token.len() {
            assert!(keys.open(&token[..cut], now).is_none(), "cut at {cut}");
        }
    }

    #[test]
    fn no_secret_opens_nothing() {
        let v = vectors();
        let keys = Keys::new(&[], v["salt"].as_str().unwrap());
        let c = &v["tokens"][0];
        assert!(
            keys.open(c["token"].as_str().unwrap(), c["now"].as_i64().unwrap())
                .is_none()
        );
    }

    #[test]
    fn cookies_read_as_the_package_reads_them() {
        let mut h = HeaderMap::new();
        h.append(
            COOKIE,
            HeaderValue::from_static("a=1; b=\"x%20y\"; s.0=one; s.1=two; s.3=no"),
        );
        h.append(COOKIE, HeaderValue::from_static("a=2; =x; bare; e="));
        let jar = cookies(&h);
        assert_eq!(read_chunked(&jar, "a").as_deref(), Some("2"));
        assert_eq!(read_chunked(&jar, "b").as_deref(), Some("x y"));
        assert_eq!(read_chunked(&jar, "s").as_deref(), Some("onetwo"));
        assert_eq!(read_chunked(&jar, "e"), None);
        assert_eq!(read_chunked(&jar, "missing"), None);
    }
}
