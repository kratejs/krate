//! `fetch` of the engines: HTTP/1.1 with TLS, redirects and compressed
//! bodies, as Node's does it. The body of an answer is read as the script asks
//! for it.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::Deserialize;
use tokio::sync::mpsc;
use url::Url;

const MAX_REDIRECTS: usize = 20;
const CONNECT: Duration = Duration::from_secs(10);
/// How long a server may take for its head, and for each part of the body.
const SILENCE: Duration = Duration::from_secs(300);

type Http = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

#[derive(Deserialize)]
struct Ask {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    #[serde(default)]
    redirect: String,
}

/// The certificates Node trusts: Mozilla's, and those of NODE_EXTRA_CA_CERTS.
fn roots() -> rustls::RootCertStore {
    use rustls::pki_types::{CertificateDer, pem::PemObject as _};
    let mut roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.into(),
    };
    if let Some(file) = std::env::var_os("NODE_EXTRA_CA_CERTS") {
        match CertificateDer::pem_file_iter(&file) {
            Ok(list) => drop(roots.add_parsable_certificates(list.flatten())),
            Err(e) => krate_diag::errln!("  [krate] NODE_EXTRA_CA_CERTS: {e}"),
        }
    }
    roots
}

// The provider is ring, as everywhere in Krate; the newer one needs a C
// compiler and an assembler for the target.
#[allow(deprecated)]
/// One client, whose connections all engines share.
fn client() -> &'static Http {
    static CLIENT: OnceLock<Http> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("ring has the default versions")
        .with_root_certificates(roots())
        .with_no_client_auth();
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        http.set_nodelay(true);
        http.set_connect_timeout(Some(CONNECT));
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .wrap_connector(http);
        Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(4))
            .build(https)
    })
}

/// Undoes `content-encoding` as the parts come in.
enum Decoder {
    Plain,
    Gzip(Box<flate2::write::MultiGzDecoder<Vec<u8>>>),
    Zlib(Box<flate2::write::ZlibDecoder<Vec<u8>>>),
    Brotli(Box<brotli::DecompressorWriter<Vec<u8>>>),
}

impl Decoder {
    fn new(headers: &HeaderMap) -> Decoder {
        let coding = headers.get(header::CONTENT_ENCODING);
        match coding.and_then(|v| v.to_str().ok()).map(str::trim) {
            Some("gzip" | "x-gzip") => {
                Decoder::Gzip(Box::new(flate2::write::MultiGzDecoder::new(Vec::new())))
            }
            Some("deflate") => Decoder::Zlib(Box::new(flate2::write::ZlibDecoder::new(Vec::new()))),
            Some("br") => {
                Decoder::Brotli(Box::new(brotli::DecompressorWriter::new(Vec::new(), 4096)))
            }
            _ => Decoder::Plain,
        }
    }

    fn push(&mut self, data: Bytes) -> std::io::Result<Bytes> {
        use std::io::Write as _;
        let out = match self {
            Decoder::Plain => return Ok(data),
            Decoder::Gzip(d) => {
                d.write_all(&data)?;
                d.flush()?;
                d.get_mut()
            }
            Decoder::Zlib(d) => {
                d.write_all(&data)?;
                d.flush()?;
                d.get_mut()
            }
            Decoder::Brotli(d) => {
                d.write_all(&data)?;
                d.flush()?;
                d.get_mut()
            }
        };
        Ok(std::mem::take(out).into())
    }
}

/// An error with what caused it, as far as it says more.
fn told(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(e) = source {
        let more = e.to_string();
        if !text.contains(&more) {
            text = format!("{text}: {more}");
        }
        source = e.source();
    }
    text
}

fn defaults(headers: &mut HeaderMap) {
    for (name, value) in [
        ("accept", "*/*"),
        ("accept-language", "*"),
        ("sec-fetch-mode", "cors"),
        ("user-agent", "node"),
        ("accept-encoding", "gzip, deflate, br"),
    ] {
        headers
            .entry(HeaderName::from_static(name))
            .or_insert(HeaderValue::from_static(value));
    }
}

async fn follow(
    ask: Ask,
    mut body: Bytes,
) -> Result<(Url, bool, Response<hyper::body::Incoming>), String> {
    let mut url = Url::parse(&ask.url).map_err(|e| e.to_string())?;
    let mut method = Method::from_bytes(ask.method.as_bytes()).map_err(|e| e.to_string())?;
    let mut headers = HeaderMap::new();
    for (k, v) in &ask.headers {
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| e.to_string())?;
        let value = HeaderValue::from_bytes(v.as_bytes()).map_err(|e| e.to_string())?;
        headers.append(name, value);
    }
    defaults(&mut headers);
    // The client sets it from the body.
    headers.remove(header::CONTENT_LENGTH);
    let mut redirects = 0;
    loop {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("unknown scheme: {}", url.scheme()));
        }
        let mut req = Request::builder().method(method.clone()).uri(url.as_str());
        if let Some(h) = req.headers_mut() {
            *h = headers.clone();
        }
        let req = req
            .body(Full::new(body.clone()))
            .map_err(|e| e.to_string())?;
        let res = tokio::time::timeout(SILENCE, client().request(req))
            .await
            .map_err(|_| "the server did not answer in time".to_owned())?
            .map_err(|e| told(&e))?;
        let to = matches!(res.status().as_u16(), 301 | 302 | 303 | 307 | 308)
            .then(|| res.headers().get(header::LOCATION))
            .flatten();
        let Some(to) = to.filter(|_| ask.redirect != "manual") else {
            return Ok((url, redirects > 0, res));
        };
        if ask.redirect == "error" {
            return Err("unexpected redirect".into());
        }
        redirects += 1;
        if redirects > MAX_REDIRECTS {
            return Err("redirect count exceeded".into());
        }
        let next = std::str::from_utf8(to.as_bytes())
            .ok()
            .and_then(|to| url.join(to).ok())
            .ok_or("invalid redirect URL")?;
        // The fetch standard: a form that was posted is not posted again.
        let status = res.status();
        if (status == StatusCode::SEE_OTHER && method != Method::HEAD)
            || (matches!(status.as_u16(), 301 | 302) && method == Method::POST)
        {
            if method != Method::GET {
                headers.remove(header::CONTENT_TYPE);
                headers.remove(header::CONTENT_ENCODING);
                body = Bytes::new();
            }
            method = Method::GET;
        }
        if next.origin() != url.origin() {
            for name in [
                header::AUTHORIZATION,
                header::PROXY_AUTHORIZATION,
                header::COOKIE,
                header::HOST,
            ] {
                headers.remove(name);
            }
        }
        url = next;
    }
}

/// Runs one fetch. `head` gets the head of the answer as JSON. After that each
/// message in `wanted` is answered through `part`; `None` ends the body.
pub async fn run(
    payload: String,
    body: Bytes,
    mut wanted: mpsc::UnboundedReceiver<()>,
    head: impl FnOnce(Result<String, String>),
    part: impl Fn(Result<Option<Bytes>, String>),
) {
    let got = match serde_json::from_str::<Ask>(&payload) {
        Ok(ask) => follow(ask, body).await,
        Err(e) => Err(e.to_string()),
    };
    let (url, redirected, res) = match got {
        Ok(got) => got,
        Err(e) => return head(Err(e)),
    };
    let headers: Vec<(&str, std::borrow::Cow<'_, str>)> = res
        .headers()
        .iter()
        .map(|(k, v)| (k.as_str(), String::from_utf8_lossy(v.as_bytes())))
        .collect();
    head(Ok(serde_json::json!({
        "status": res.status().as_u16(),
        "statusText": res.status().canonical_reason().unwrap_or_default(),
        "headers": headers,
        "url": url.as_str(),
        "redirected": redirected,
    })
    .to_string()));
    let mut decoder = Decoder::new(res.headers());
    let mut body = res.into_body();
    while wanted.recv().await.is_some() {
        loop {
            let frame = match tokio::time::timeout(SILENCE, body.frame()).await {
                Err(_) => return part(Err("the server stopped sending".into())),
                Ok(None) => return part(Ok(None)),
                Ok(Some(Err(e))) => return part(Err(told(&e))),
                Ok(Some(Ok(f))) => f,
            };
            let Ok(data) = frame.into_data() else {
                continue;
            };
            match decoder.push(data) {
                Ok(b) if b.is_empty() => {}
                Ok(b) => break part(Ok(Some(b))),
                Err(e) => return part(Err(e.to_string())),
            }
        }
    }
}
