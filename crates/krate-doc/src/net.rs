//! Resource loading from a site directory. No network: only URLs on the
//! document's own origin and `data:` URLs resolve.

use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The origin every page is loaded under. Site-root paths such as
/// `/assets/app.css` resolve against it and map back to the directory. Scripts
/// see it too: it is the one an app has on Windows, which the SDK knows as a
/// native one, and a scheme URL parsers know.
pub const ORIGIN: &str = "https://app.localhost";

/// What happened to the requests of one document.
#[derive(Clone, Debug, Default)]
pub struct NetLog {
    pub loaded: Vec<String>,
    pub missing: Vec<String>,
    pub blocked: Vec<String>,
}

/// Where the bytes of the site come from when it is not a directory: an
/// embedder that serves the site itself (an app shell). `read` gets the
/// whole URL, with its query, and answers the body of a successful
/// response. It is called on the thread that owns the document and may
/// block.
pub trait Source: Send + Sync {
    fn read(&self, url: &str) -> Option<Vec<u8>>;

    /// The module behind a URL as the engine of this version compiled it from
    /// `source`, when a build did.
    fn compiled(&self, _url: &str, _source: &[u8], _engine: &str) -> Option<Vec<u8>> {
        None
    }
}

pub struct DirProvider {
    root: PathBuf,
    source: Option<Arc<dyn Source>>,
    log: Mutex<NetLog>,
    /// What `URL.createObjectURL` named, with its media type.
    blobs: Mutex<HashMap<String, (String, Bytes)>>,
}

impl DirProvider {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            source: None,
            log: Mutex::new(NetLog::default()),
            blobs: Mutex::default(),
        }
    }

    /// A provider that asks `source` instead of reading a directory.
    pub fn with_source(source: Arc<dyn Source>) -> Self {
        Self {
            root: PathBuf::new(),
            source: Some(source),
            log: Mutex::new(NetLog::default()),
            blobs: Mutex::default(),
        }
    }

    /// Names bytes by a `blob:` URL until [`DirProvider::drop_blob`].
    pub fn put_blob(&self, url: String, media: String, bytes: Vec<u8>) {
        let mut blobs = self.blobs.lock().unwrap();
        blobs.insert(url, (media, Bytes::from(bytes)));
    }

    pub fn drop_blob(&self, url: &str) {
        self.blobs.lock().unwrap().remove(url);
    }

    /// The media type and bytes of a `data:` or `blob:` URL, which need no
    /// request.
    pub fn local(&self, url: &str) -> Option<(String, Bytes)> {
        let url = url.split('#').next().unwrap_or_default();
        if let Some(rest) = url.strip_prefix("data:") {
            let media = rest.split([',', ';']).next().unwrap_or_default();
            let media = if media.is_empty() { "text/plain" } else { media };
            return Some((media.to_owned(), Bytes::from(decode_data_url(rest)?)));
        }
        self.blobs.lock().unwrap().get(url).cloned()
    }

    pub fn source(&self) -> Option<Arc<dyn Source>> {
        self.source.clone()
    }

    pub fn log(&self) -> NetLog {
        self.log.lock().unwrap().clone()
    }

    /// How many answers came so far.
    pub fn loaded(&self) -> usize {
        self.log.lock().unwrap().loaded.len()
    }

    /// The bytes behind a URL of the site (`ORIGIN` or a site-root path),
    /// as a static server would answer: the file, or a directory's
    /// `index.html`. The query and the fragment are ignored.
    pub fn read_url(&self, url: &str) -> Option<Vec<u8>> {
        let path = url.strip_prefix(ORIGIN).unwrap_or(url);
        if !path.starts_with('/') {
            return None;
        }
        if let Some(source) = &self.source {
            let path = path.split('#').next().unwrap_or("");
            return source.read(&format!("{ORIGIN}{path}"));
        }
        let path = path.split(['#', '?']).next().unwrap_or("");
        self.read(path)
    }

    fn read(&self, url_path: &str) -> Option<Vec<u8>> {
        let decoded = percent_decode(url_path);
        let rel = Path::new(std::str::from_utf8(&decoded).ok()?.trim_start_matches('/'));
        // Content decides this path, so it must stay inside the root.
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        let mut file = self.root.join(rel);
        if file.is_dir() {
            file.push("index.html");
        }
        std::fs::read(file).ok()
    }
}

impl NetProvider for DirProvider {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url;
        let text = url.to_string();
        if url.scheme() == "data" {
            match decode_data_url(url.path()) {
                Some(bytes) => handler.bytes(text, Bytes::from(bytes)),
                None => handler.error(text, "malformed data URL".into()),
            }
            return;
        }
        if url.scheme() == "blob" {
            match self.local(&text) {
                Some((_, bytes)) => handler.bytes(text, bytes),
                None => handler.error(text, "no such blob".into()),
            }
            return;
        }
        if url.origin().ascii_serialization() != ORIGIN {
            self.log.lock().unwrap().blocked.push(text.clone());
            handler.error(text, "network access is disabled".into());
            return;
        }
        let bytes = match &self.source {
            Some(source) => {
                let mut whole = url.clone();
                whole.set_fragment(None);
                source.read(whole.as_str())
            }
            None => self.read(url.path()),
        };
        match bytes {
            Some(bytes) => {
                self.log.lock().unwrap().loaded.push(text.clone());
                handler.bytes(text, Bytes::from(bytes));
            }
            None => {
                self.log.lock().unwrap().missing.push(text.clone());
                handler.error(text, "not found".into());
            }
        }
    }
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Decodes the part of a `data:` URL after the scheme.
fn decode_data_url(rest: &str) -> Option<Vec<u8>> {
    let (meta, payload) = rest.split_once(',')?;
    let bytes = percent_decode(payload);
    if meta.rsplit(';').next().map(str::trim) == Some("base64") {
        base64_decode(&bytes)
    } else {
        Some(bytes)
    }
}

fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for &c in input {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls() {
        assert_eq!(decode_data_url("text/plain,a%20b").unwrap(), b"a b");
        assert_eq!(
            decode_data_url("text/plain;base64,aGVsbG8=").unwrap(),
            b"hello"
        );
        assert_eq!(percent_decode("%zz%4"), b"%zz%4");
    }

    #[test]
    fn stays_inside_the_root() {
        let p = DirProvider::new("/nonexistent-root");
        assert!(p.read("/../etc/passwd").is_none());
        assert!(p.read("/a/%2e%2e/%2e%2e/etc/passwd").is_none());
    }
}
