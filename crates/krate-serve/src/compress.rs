//! On-the-fly compression of compressible responses that have no
//! precompressed sibling (request-time HTML, API JSON, small files): brotli
//! when the client accepts it, else gzip. Each chunk is flushed through
//! the encoder as it comes, so streamed pages keep streaming.

use std::io::Write as _;

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::header::{self, HeaderValue};
use hyper::{Method, StatusCode};

use crate::body::{Body, Response};

/// Bodies with a known length below this are sent as they are (the
/// encoding would not make them smaller).
const MIN_SIZE: u64 = 256;
/// Brotli quality for on-the-fly compression: fast, and smaller than gzip.
const BR_QUALITY: u32 = 4;
const GZIP_LEVEL: u32 = 6;

fn compressible(ct: &str) -> bool {
    let ct = ct.to_ascii_lowercase();
    // An event stream goes out event by event, as written.
    if ct.starts_with("text/event-stream") {
        return false;
    }
    ct.starts_with("text/")
        || ct.contains("javascript")
        || ct.contains("json")
        || ct.contains("svg")
        || ct.contains("xml")
}

fn add_vary(h: &mut hyper::HeaderMap) {
    let has = h
        .get_all(header::VARY)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("accept-encoding"))
        });
    if !has {
        h.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
}

enum Encoder {
    Br(Box<brotli::CompressorWriter<Vec<u8>>>),
    Gzip(Box<flate2::write::GzEncoder<Vec<u8>>>),
}

impl Encoder {
    fn chunk(&mut self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        match self {
            Encoder::Br(w) => {
                w.write_all(data)?;
                w.flush()?;
                Ok(std::mem::take(w.get_mut()))
            }
            Encoder::Gzip(w) => {
                w.write_all(data)?;
                w.flush()?;
                Ok(std::mem::take(w.get_mut()))
            }
        }
    }

    fn finish(self) -> std::io::Result<Vec<u8>> {
        match self {
            Encoder::Br(w) => Ok(w.into_inner()),
            Encoder::Gzip(w) => (*w).finish(),
        }
    }
}

/// Compresses `res` when the client and the content allow it.
pub fn maybe_compress(
    mut res: Response,
    accept: Option<&HeaderValue>,
    range: bool,
    method: &Method,
) -> Response {
    let h = res.headers();
    let ct = h
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !compressible(ct) {
        return res;
    }
    add_vary(res.headers_mut());
    let h = res.headers();
    if h.contains_key(header::CONTENT_ENCODING)
        || h.contains_key(header::CONTENT_RANGE)
        || res.status() == StatusCode::PARTIAL_CONTENT
        || res.status() == StatusCode::NOT_MODIFIED
        || res.status() == StatusCode::NO_CONTENT
        || range
        || *method == Method::HEAD
    {
        return res;
    }
    let small = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n < MIN_SIZE)
        || http_body::Body::size_hint(res.body())
            .exact()
            .is_some_and(|n| n < MIN_SIZE);
    if small {
        return res;
    }
    let mut hm = hyper::HeaderMap::new();
    if let Some(a) = accept {
        hm.insert(header::ACCEPT_ENCODING, a.clone());
    }
    let acc = crate::files::accepts(&hm);
    let (enc, name) = if acc.br {
        (
            Encoder::Br(Box::new(brotli::CompressorWriter::new(
                Vec::new(),
                16 * 1024,
                BR_QUALITY,
                22,
            ))),
            "br",
        )
    } else if acc.gzip {
        (
            Encoder::Gzip(Box::new(flate2::write::GzEncoder::new(
                Vec::new(),
                flate2::Compression::new(GZIP_LEVEL),
            ))),
            "gzip",
        )
    } else {
        return res;
    };
    let h = res.headers_mut();
    h.remove(header::CONTENT_LENGTH);
    h.insert(header::CONTENT_ENCODING, HeaderValue::from_static(name));
    // A strong validator names one representation.
    if let Some(tag) = h
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    {
        let weak = if tag.starts_with("W/") {
            tag
        } else {
            format!("W/{tag}")
        };
        if let Ok(v) = HeaderValue::from_str(&format!("{}-{name}\"", weak.trim_end_matches('"'))) {
            h.insert(header::ETAG, v);
        }
    }
    let (parts, mut inner) = res.into_parts();
    let (tx, body) = Body::channel();
    tokio::spawn(async move {
        let mut enc = enc;
        while let Some(frame) = inner.frame().await {
            let data: Bytes = match frame {
                Ok(f) => match f.into_data() {
                    Ok(d) => d,
                    Err(_) => continue,
                },
                Err(e) => {
                    tx.fail(e).await;
                    return;
                }
            };
            match enc.chunk(&data) {
                Ok(out) => {
                    if !tx.send(out).await {
                        return;
                    }
                }
                Err(e) => {
                    tx.fail(e).await;
                    return;
                }
            }
        }
        if let Ok(out) = enc.finish() {
            let _ = tx.send(out).await;
        }
    });
    hyper::Response::from_parts(parts, body)
}
