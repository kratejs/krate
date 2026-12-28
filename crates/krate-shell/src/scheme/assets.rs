use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderValue, Method, StatusCode, header};
use krate_native_platform::{Body, Request, Response};
use krate_native_proto::manifest::is_local;
use krate_native_proto::route::Params;
use tokio::sync::mpsc;

use super::{Server, not_found};

/// Files up to this size are read before the response starts.
const SMALL: u64 = 1 << 20;
const CHUNK: usize = 256 << 10;

/// A file of the built UI.
pub struct Asset {
    pub len: u64,
    pub reader: Box<dyn Read + Send>,
}

/// The files of the built UI. Names are relative, use `/` and never leave the
/// root; [`Server`] checks that before it asks.
pub trait Assets: Send + Sync + 'static {
    /// Opens a regular file, or returns `None` when there is none.
    fn open(&self, name: &str) -> Option<Asset>;
}

/// A directory on disk.
pub struct DirAssets(PathBuf);

impl DirAssets {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self(root.into())
    }
}

impl Assets for DirAssets {
    fn open(&self, name: &str) -> Option<Asset> {
        let path = name.split('/').fold(self.0.clone(), |p, part| p.join(part));
        let file = File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        meta.is_file().then(|| Asset {
            len: meta.len(),
            reader: Box::new(file),
        })
    }
}

/// Fixed, because the system's own table differs from machine to machine.
fn content_type(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// The file names a path may stand for, or `None` for a path that tries to
/// leave the root.
fn candidates(path: &str) -> Option<Vec<String>> {
    if !path.starts_with('/') || path.contains(['\\', '\0']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            ".." => return None,
            "" | "." => {}
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return Some(vec!["index.html".into()]);
    }
    let name = parts.join("/");
    let (index, page) = (format!("{name}/index.html"), format!("{name}.html"));
    Some(vec![name, index, page])
}

impl Server {
    pub(super) async fn serve_static(&self, r: &Request) -> Response {
        if r.method != Method::GET && r.method != Method::HEAD {
            return Response::wrong_method("GET, HEAD");
        }
        let Some(names) = r.path.as_deref().and_then(candidates) else {
            return Response::text(StatusCode::BAD_REQUEST, "bad path\n");
        };
        let Some(assets) = &self.options.assets else {
            return not_found();
        };
        let fallback = self.options.fallbacks.find(r.path());
        let pages = names
            .iter()
            .map(String::as_str)
            .map(|n| (n, StatusCode::OK, None))
            .chain(fallback.map(|(n, params)| (n, StatusCode::OK, Some(params))))
            .chain([("404.html", StatusCode::NOT_FOUND, None)]);
        for (name, status, params) in pages {
            let head = r.method == Method::HEAD;
            if let Some(r) = serve_file(assets.clone(), name, status, params, head).await {
                return r;
            }
        }
        not_found()
    }
}

async fn serve_file(
    assets: Arc<dyn Assets>,
    name: &str,
    status: StatusCode,
    params: Option<Params>,
    head: bool,
) -> Option<Response> {
    if !is_local(name) {
        return None;
    }
    let (tx, rx) = mpsc::channel(2);
    let owned = name.to_owned();
    let (len, small, rest) = tokio::task::spawn_blocking(move || {
        let mut asset = assets.open(&owned)?;
        if let Some(params) = params {
            let mut page = String::new();
            asset.reader.read_to_string(&mut page).ok()?;
            let page = krate_diag::params::fill(&page, &params).into_bytes();
            let len = page.len() as u64;
            return Some((len, if head { Vec::new() } else { page }, None));
        }
        if head || asset.len > SMALL {
            return Some((asset.len, Vec::new(), Some(asset.reader)));
        }
        let mut data = Vec::with_capacity(usize::try_from(asset.len).unwrap_or(0));
        asset.reader.read_to_end(&mut data).ok()?;
        Some((data.len() as u64, data, None))
    })
    .await
    .ok()??;
    let mut r = Response::full(status, content_type(name), small)
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))
        .header(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let (Some(reader), false) = (rest, head) {
        tokio::task::spawn_blocking(move || send_file(reader, &tx));
        r.body = Body::Stream(rx);
    }
    Some(r)
}

/// Reads a large file as fast as the webview takes it.
fn send_file(mut reader: Box<dyn Read + Send>, tx: &mpsc::Sender<Bytes>) {
    loop {
        let mut chunk = vec![0; CHUNK];
        match reader.read(&mut chunk) {
            Ok(n) if n > 0 => {
                chunk.truncate(n);
                if tx.blocking_send(chunk.into()).is_err() {
                    return;
                }
            }
            _ => return,
        }
    }
}
