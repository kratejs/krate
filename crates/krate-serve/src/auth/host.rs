//! What the sidecar asks of the server for `@krate/auth`, on the
//! loopback-only internal port and with its secret (see
//! [`crate::revalidate::handle`]): counting an attempt, and post-quantum
//! operations.

use hyper::StatusCode;
use serde_json::{Value, json};

use super::pqc::{self, KemAlg, SignatureAlg};
use super::token::{b64, unb64};
use crate::body::{self, Response};
use crate::server::App;

pub const LIMIT_PATH: &str = "/__krate/internal/auth-limit";
pub const CRYPTO_PATH: &str = "/__krate/internal/auth-crypto";

fn bad_request() -> Response {
    body::json(
        StatusCode::BAD_REQUEST,
        &json!({ "error": "invalid request" }),
    )
}

/// `{key, max, window}` to `{allowed, retryAfter}`.
pub async fn limit(app: &App, req: &[u8]) -> Response {
    let v: Value = serde_json::from_slice(req).unwrap_or_default();
    let (Some(key), Some(max), Some(window)) =
        (v["key"].as_str(), v["max"].as_f64(), v["window"].as_f64())
    else {
        return bad_request();
    };
    let r = app.auth.limiter.consume(key, max, window).await;
    body::json(
        StatusCode::OK,
        &json!({ "allowed": r.allowed, "retryAfter": r.retry_after }),
    )
}

/// One operation; bytes are base64url.
pub async fn crypto(req: bytes::Bytes) -> Response {
    let done =
        tokio::task::spawn_blocking(move || run(&serde_json::from_slice(&req).unwrap_or_default()));
    match done.await {
        Ok(Some(v)) => body::json(StatusCode::OK, &v),
        Ok(None) => bad_request(),
        Err(_) => body::status(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// None for a request that makes no sense, on which the package falls back
/// to JavaScript and reports what is wrong with it.
fn run(v: &Value) -> Option<Value> {
    let bytes = |k: &str| v[k].as_str().and_then(unb64);
    let secret = |k: &str| bytes(k).map(zeroize::Zeroizing::new);
    let alg = v["alg"].as_str()?;
    Some(match v["op"].as_str()? {
        "sign" => {
            let sig = SignatureAlg::parse(alg)?.sign(&secret("privateKey")?, &bytes("message")?)?;
            json!({ "signature": b64(&sig) })
        }
        "verify" => json!({
            "valid": SignatureAlg::parse(alg)?.verify(
                &bytes("publicKey")?,
                &bytes("message")?,
                &bytes("signature")?,
            ),
        }),
        "encapsulate" => {
            let (ss, ct) = KemAlg::parse(alg)?.encapsulate(&bytes("publicKey")?)?;
            json!({ "sharedSecret": b64(&*ss), "ciphertext": b64(&ct) })
        }
        "decapsulate" => {
            let ss =
                KemAlg::parse(alg)?.decapsulate(&secret("privateKey")?, &bytes("ciphertext")?)?;
            json!({ "sharedSecret": b64(&*ss) })
        }
        "seal" => {
            let context = v["context"].as_str()?;
            let alg = KemAlg::parse(alg)?;
            let sealed = pqc::seal(alg, &bytes("publicKey")?, &bytes("plaintext")?, context)?;
            json!({ "sealed": sealed })
        }
        "open" => {
            let (sealed, context) = (v["sealed"].as_str()?, v["context"].as_str()?);
            let plain = pqc::open(KemAlg::parse(alg)?, &secret("privateKey")?, sealed, context);
            json!({ "plaintext": plain.map(|p| b64(&p)) })
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_run_and_nonsense_does_not() {
        let v = crate::auth::token::tests::vectors();
        let s = &v["signatures"][0];
        let field = |c: &Value, k: &str| c[k].clone();
        let verify = |sig: Value| {
            run(
                &json!({ "op": "verify", "alg": s["alg"], "publicKey": field(s, "publicKey"), "message": field(s, "message"), "signature": sig }),
            )
        };
        assert_eq!(
            verify(field(s, "signature")),
            Some(json!({ "valid": true }))
        );
        assert_eq!(verify("AAAA".into()), Some(json!({ "valid": false })));

        let k = &v["kems"][2];
        let open = |context: &str| {
            run(
                &json!({ "op": "open", "alg": k["alg"], "privateKey": k["privateKey"], "sealed": k["sealed"], "context": context }),
            )
        };
        let context = k["context"].as_str().unwrap();
        assert_eq!(open(context), Some(json!({ "plaintext": k["plaintext"] })));
        assert_eq!(open("no"), Some(json!({ "plaintext": null })));

        for bad in [
            Value::Null,
            json!({ "op": "sign", "alg": "ML-DSA-65" }),
            json!({ "op": "sign", "alg": "none", "privateKey": "AA", "message": "AA" }),
            json!({ "op": "erase", "alg": "X-Wing" }),
            json!({ "op": "encapsulate", "alg": "X-Wing", "publicKey": "AA" }),
        ] {
            assert_eq!(run(&bad), None, "{bad}");
        }
    }
}
