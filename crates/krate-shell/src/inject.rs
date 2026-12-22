//! Scripts the shell puts into the HTML pages it serves.

use bytes::Bytes;
use http::{HeaderValue, Method, header};
use krate_native_platform::{Body, Request, Response};

use crate::chrome;

/// Tells the page which window it is in, for the `x-krate-window` header. A
/// scoped window opens at a URL with the `__krate_win` parameter; the value
/// stays in sessionStorage for the later pages of the window. In a native
/// window the header is only a label, because every request already names its
/// webview.
const WINDOW_ID: &str = r#"<script>(function(){try{var k="__krate_win",v=new URLSearchParams(location.search).get(k)||sessionStorage.getItem(k);if(v){sessionStorage.setItem(k,v);globalThis.__KRATE_WINDOW__=v}}catch(e){}})()</script>"#;

/// Records what a page throws from its first line on, for the test driver.
pub const DEV_ERRORS: &str = r#"<script>(function(){var a=globalThis.__krateDriverErrs=[];function s(e){try{return String((e&&e.stack)||(e&&e.message)||e)}catch(_){return "unprintable error"}}addEventListener("error",function(e){a.push(s(e.error||e.message))});addEventListener("unhandledrejection",function(e){a.push(s(e.reason))})})()</script>"#;

/// Puts `WINDOW_ID` and `extra` into an HTML response to a page request, and
/// the script for drag regions when the page has some or `chrome` says so.
pub async fn inject(method: &Method, mut r: Response, extra: &str, chrome: bool) -> Response {
    let html = r.content_type().starts_with("text/html")
        && !r.headers.contains_key(header::CONTENT_ENCODING);
    if !html || (method != Method::GET && method != Method::HEAD) {
        return r;
    }
    let page = r.body.collect().await;
    let chrome = if chrome || chrome::wanted(&page) {
        chrome::SCRIPT.as_str()
    } else {
        ""
    };
    let added = WINDOW_ID.len() + extra.len() + chrome.len();
    let old = r
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    if let Some(old) = old {
        r.headers
            .insert(header::CONTENT_LENGTH, HeaderValue::from(old + added));
    }
    if method == Method::GET {
        let at = insert_at(&page);
        let mut out = Vec::with_capacity(page.len() + added);
        out.extend_from_slice(&page[..at]);
        out.extend_from_slice(WINDOW_ID.as_bytes());
        out.extend_from_slice(extra.as_bytes());
        out.extend_from_slice(chrome.as_bytes());
        out.extend_from_slice(&page[at..]);
        r.body = Body::Full(Bytes::from(out));
    } else {
        r.body = Body::Full(Bytes::new());
    }
    r
}

/// Whether a request may be answered with a page that needs the scripts.
pub fn is_page_request(r: &Request) -> bool {
    !r.path().starts_with("/__krate/")
}

/// After the opening tag of the head, or the closest thing the page has.
fn insert_at(page: &[u8]) -> usize {
    ["<head", "<html", "<!doctype"]
        .iter()
        .find_map(|tag| {
            let start = page
                .windows(tag.len())
                .position(|w| w.eq_ignore_ascii_case(tag.as_bytes()))?;
            let end = page[start..].iter().position(|b| *b == b'>')?;
            Some(start + end + 1)
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::StatusCode;

    async fn page(html: &'static str) -> String {
        let r = Response::full(StatusCode::OK, "text/html; charset=utf-8", html)
            .header(header::CONTENT_LENGTH, HeaderValue::from(html.len()));
        let r = inject(&Method::GET, r, "[extra]", false).await;
        let len = r.headers[header::CONTENT_LENGTH]
            .to_str()
            .expect("ascii")
            .to_owned();
        let body = String::from_utf8(r.body.collect().await).expect("utf-8");
        assert_eq!(len, body.len().to_string());
        body.replace(WINDOW_ID, "[id]")
            .replace(chrome::SCRIPT.as_str(), "[chrome]")
    }

    #[tokio::test]
    async fn scripts_go_into_the_head() {
        for (html, want) in [
            (
                "<!DOCTYPE html><html><HEAD lang=x><p>",
                "<!DOCTYPE html><html><HEAD lang=x>[id][extra]<p>",
            ),
            ("<html><p>", "<html>[id][extra]<p>"),
            ("<!doctype html>hi", "<!doctype html>[id][extra]hi"),
            ("hi", "[id][extra]hi"),
            (
                "<p data-krate-drag>",
                "[id][extra][chrome]<p data-krate-drag>",
            ),
        ] {
            assert_eq!(page(html).await, want);
        }
        let js = inject(
            &Method::GET,
            Response::full(StatusCode::OK, "text/javascript", "<head>"),
            "x",
            true,
        )
        .await;
        assert_eq!(js.body.collect().await, b"<head>");
    }
}
