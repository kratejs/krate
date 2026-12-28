//! `fetch` of the host code, and the parts of the Web APIs that the server
//! shares.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

pub use krate_webapi::{CORE, FEATURES, derive, hash, parse_multipart, parse_url, random, sign};

const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: u32 = 20;
/// The largest response body a host fetch keeps in memory.
const MAX_RESPONSE: u64 = 1 << 30;

#[derive(Deserialize)]
struct FetchRequest {
    url: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    redirect: String,
}

/// Runs one `fetch`. Blocks. Returns the head of the response as JSON, and
/// its body.
pub fn fetch(payload: &str, body: Vec<u8>) -> Result<(String, Vec<u8>), String> {
    use ureq::ResponseExt;
    let r: FetchRequest =
        serde_json::from_str(payload).map_err(|e| format!("invalid fetch request: {e}"))?;
    let method = if r.method.is_empty() {
        "GET"
    } else {
        &r.method
    };
    let mut request = http::Request::builder().method(method).uri(&r.url);
    for (name, value) in &r.headers {
        request = request.header(name, value);
    }
    let bodiless = body.is_empty() && matches!(method, "GET" | "HEAD" | "OPTIONS");
    let failed = |e: ureq::Error| format!("fetch failed: {e}");
    let built = |e: http::Error| format!("failed to create request: {e}");
    let (follow, strict) = match r.redirect.as_str() {
        "manual" => (0, false),
        "error" => (0, true),
        _ => (MAX_REDIRECTS, true),
    };
    macro_rules! send {
        ($body:expr) => {{
            let request = request.body($body).map_err(built)?;
            let request = crate::net::agent()
                .configure_request(request)
                .timeout_global(Some(FETCH_TIMEOUT))
                .max_redirects(follow)
                .max_redirects_will_error(strict)
                .save_redirect_history(true)
                .allow_non_standard_methods(true)
                .build();
            crate::net::agent().run(request).map_err(failed)?
        }};
    }
    let mut response = if bodiless { send!(()) } else { send!(body) };
    // The history starts with the address asked for.
    let redirected = response.get_redirect_history().is_some_and(|h| h.len() > 1);
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let head = json!({
        "status": response.status().as_u16(),
        "statusText": response.status().canonical_reason().unwrap_or_default(),
        "headers": headers,
        "url": response.get_uri().to_string(),
        "redirected": redirected,
    });
    let data = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|e| format!("failed to read response: {e}"))?;
    Ok((head.to_string(), data))
}
