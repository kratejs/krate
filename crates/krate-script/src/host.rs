//! What a script engine asks of its embedder, and the state that outlives
//! one document: the session history, the storage areas and the cookies.

use krate_doc::editing::transfer::{Format, TEXT};
use krate_doc::DirProvider;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug = 0,
    Log = 1,
    Warn = 2,
    Error = 3,
}

/// One line of console output. An uncaught exception is an `Error` entry
/// whose message starts with `Uncaught`.
#[derive(Clone, Debug)]
pub struct ConsoleEntry {
    pub level: Level,
    pub message: String,
    /// The engine's stack trace, when the entry came from an exception.
    pub stack: String,
    /// The script and line of the first stack frame.
    pub file: String,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct FetchRequest {
    pub id: u64,
    pub method: String,
    pub url: String,
    /// Names are lower case.
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

pub(crate) enum FetchEvent {
    Head(u16, String, Vec<(String, String)>),
    /// The bytes, and what the producer waits for.
    Chunk(Vec<u8>, Option<Box<dyn Send>>),
    End,
    Error(String),
}

pub(crate) type FetchQueue = Arc<Mutex<VecDeque<(u64, FetchEvent)>>>;

/// Where the answer to one request goes. It can be moved to another thread
/// and fed over time: the head once, then any number of chunks, then the
/// end. The page sees each part in a task of its own.
#[derive(Clone)]
pub struct FetchSink {
    pub(crate) id: u64,
    pub(crate) queue: FetchQueue,
    pub(crate) wake: Arc<dyn Fn() + Send + Sync>,
}

impl FetchSink {
    fn push(&self, event: FetchEvent) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back((self.id, event));
        (self.wake)();
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn head(&self, status: u16, status_text: &str, headers: Vec<(String, String)>) {
        self.push(FetchEvent::Head(status, status_text.to_string(), headers));
    }

    pub fn chunk(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.push(FetchEvent::Chunk(bytes, None));
        }
    }

    /// A chunk with something that is dropped once the page has the chunk,
    /// so that a producer can wait for its reader.
    pub fn chunk_held(&self, bytes: Vec<u8>, held: Box<dyn Send>) {
        if !bytes.is_empty() {
            self.push(FetchEvent::Chunk(bytes, Some(held)));
        }
    }

    pub fn end(&self) {
        self.push(FetchEvent::End);
    }

    /// A network error: the page's `fetch` rejects, or its body stream
    /// fails when the head was already sent.
    pub fn error(&self, message: &str) {
        self.push(FetchEvent::Error(message.to_string()));
    }
}

/// The embedder of a script engine. Every request a page makes leaves
/// through `fetch`; a viewer answers from the site directory, an app host
/// routes `/__krate/*` to its own code.
pub trait Host {
    /// Whether the page's window is hidden or minimized.
    fn page_hidden(&self) -> bool {
        false
    }
    fn fetch(&self, request: FetchRequest, sink: FetchSink);
    /// The page gave up on a request (`AbortController`).
    fn fetch_abort(&self, _id: u64) {}
    fn console(&self, _entry: &ConsoleEntry) {}
    fn clipboard_write(&self, _text: &str) {}
    fn clipboard_read(&self) -> Option<String> {
        None
    }
    /// The same with every format, by MIME type.
    fn clipboard_write_formats(&self, formats: Vec<Format>) {
        if let Some(text) = formats.iter().find(|f| f.name == TEXT) {
            self.clipboard_write(&text.text());
        }
    }
    /// Whether a script may write to it without a press or a key.
    fn clipboard_may_write(&self) -> bool {
        true
    }
    /// What is on the clipboard; `None` when the page may not know.
    fn clipboard_formats(&self) -> Option<Vec<String>> {
        self.clipboard_read().map(|_| vec![TEXT.to_string()])
    }
    fn clipboard_read_format(&self, format: &str) -> Option<Vec<u8>> {
        (format == TEXT).then(|| self.clipboard_read().map(String::into_bytes)).flatten()
    }
    /// A link with `download` was followed. `body` has the bytes of a `data:`
    /// or `blob:` URL; any other URL is of the site.
    fn download(&self, _url: &str, _name: &str, _body: Option<Vec<u8>>) {}
    /// A link that leaves the site, or `window.open`.
    fn open_external(&self, _url: &str) {}
    /// `window.close()`.
    fn close(&self) {}
    /// A task or a frame was scheduled: call `Script::pump` soon.
    fn wake(&self) {}
    /// Whether the embedder pumps the page by itself when a part of an answer
    /// arrives. Without that, [`crate::Embed::tick`] asks to look again soon.
    fn announces_answers(&self) -> bool {
        false
    }
    /// `alert` (kind 0), `confirm` (1) or `prompt` (2) of the page: shows
    /// the dialog and waits for its answer. `Some((accepted, text))`, or
    /// `None` when the embedder shows no dialogs: the call is then logged
    /// and answered as dismissed.
    fn dialog(&self, _kind: u8, _message: &str, _default: &str) -> Option<(bool, String)> {
        None
    }
}

fn content_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Answers requests the way a static file server over the site directory
/// does. Nothing leaves the machine: any other origin is a network error.
pub struct DirHost {
    net: Arc<DirProvider>,
    /// Bytes per chunk of a body; zero sends it whole.
    pub chunk: usize,
    /// A clipboard of its own, for a page without a window.
    clipboard: std::cell::RefCell<Vec<Format>>,
}

impl DirHost {
    pub fn new(net: Arc<DirProvider>) -> Self {
        Self {
            net,
            chunk: 0,
            clipboard: std::cell::RefCell::default(),
        }
    }

    /// Serves one request from the directory.
    pub fn serve(net: &DirProvider, chunk: usize, request: &FetchRequest, sink: &FetchSink) {
        let url = &request.url;
        if !url.starts_with(krate_doc::ORIGIN) {
            sink.error("network access is disabled");
            return;
        }
        // Like the static servers the pages are tested with, the method is
        // not looked at: a POST to a path without a file is a 404.
        let path = url[krate_doc::ORIGIN.len()..]
            .split(['#', '?'])
            .next()
            .unwrap_or("");
        match net.read_url(url) {
            Some(bytes) => {
                let kind = if path.ends_with('/')
                    || !path.rsplit('/').next().unwrap_or("").contains('.')
                {
                    "text/html; charset=utf-8"
                } else {
                    content_type(path)
                };
                sink.head(
                    200,
                    "OK",
                    vec![
                        ("content-type".to_string(), kind.to_string()),
                        ("content-length".to_string(), bytes.len().to_string()),
                    ],
                );
                if request.method != "HEAD" {
                    if chunk == 0 {
                        sink.chunk(bytes);
                    } else {
                        for part in bytes.chunks(chunk) {
                            sink.chunk(part.to_vec());
                        }
                    }
                }
                sink.end();
            }
            None => {
                sink.head(404, "Not Found", Vec::new());
                sink.end();
            }
        }
    }
}

impl Host for DirHost {
    fn clipboard_write(&self, text: &str) {
        self.clipboard_write_formats(vec![Format::new(TEXT, text)]);
    }

    fn clipboard_read(&self) -> Option<String> {
        let all = self.clipboard.borrow();
        all.iter().find(|f| f.name == TEXT).map(Format::text)
    }

    fn clipboard_write_formats(&self, formats: Vec<Format>) {
        self.clipboard.replace(formats);
    }

    fn clipboard_formats(&self) -> Option<Vec<String>> {
        Some(self.clipboard.borrow().iter().map(|f| f.name.clone()).collect())
    }

    fn clipboard_read_format(&self, format: &str) -> Option<Vec<u8>> {
        let all = self.clipboard.borrow();
        all.iter().find(|f| f.name == format).map(|f| f.data.clone())
    }

    fn fetch(&self, request: FetchRequest, sink: FetchSink) {
        Self::serve(&self.net, self.chunk, &request, &sink);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub url: String,
    /// The state object as JSON.
    pub state: String,
    /// Which document the entry belongs to.
    pub doc: u64,
    pub scroll: (f64, f64),
}

#[derive(Default)]
pub(crate) struct History {
    pub entries: Vec<Entry>,
    pub index: usize,
}

/// What survives a document: a tab's worth of state. Share one between the
/// script engines of the documents a window shows one after another.
pub struct Session {
    pub(crate) history: RefCell<History>,
    pub(crate) docs: Cell<u64>,
    pub(crate) local: Rc<LocalStore>,
    pub(crate) session: RefCell<Vec<(String, String)>>,
    pub(crate) cookies: RefCell<Vec<(String, String)>>,
}

/// `localStorage` of the origin, which every view of an app shares. A document
/// sees what others wrote before it was loaded.
#[derive(Default)]
pub struct LocalStore {
    entries: RefCell<Vec<(String, String)>>,
    file: Option<PathBuf>,
}

impl LocalStore {
    /// `dir` is where it is kept between runs; without one it lasts as long
    /// as this value.
    pub fn new(dir: Option<PathBuf>) -> Self {
        let file = dir.map(|d| d.join("localStorage.json"));
        let entries = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|text| parse_pairs(&text))
            .unwrap_or_default();
        Self {
            entries: RefCell::new(entries),
            file,
        }
    }
}

impl LocalStore {
    /// Forgets everything, on disk too.
    pub fn clear(&self) {
        self.entries.borrow_mut().clear();
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
    }
}

impl Session {
    /// `storage_dir` is where `localStorage` is kept between runs; without
    /// one it lasts as long as the session.
    pub fn new(storage_dir: Option<PathBuf>) -> Self {
        Self::sharing(Rc::new(LocalStore::new(storage_dir)))
    }

    pub fn sharing(local: Rc<LocalStore>) -> Self {
        Self {
            history: RefCell::default(),
            docs: Cell::new(0),
            local,
            session: RefCell::default(),
            cookies: RefCell::default(),
        }
    }

    pub(crate) fn area(&self, kind: i32) -> &RefCell<Vec<(String, String)>> {
        if kind == 0 {
            &self.local.entries
        } else {
            &self.session
        }
    }

    /// One storage area as compiled page logic shares it (0 `localStorage`,
    /// 1 `sessionStorage`): the same entries the page's scripts see.
    pub fn storage_area(&self, area: u32) -> &RefCell<Vec<(String, String)>> {
        self.area(if area == 0 { 0 } else { 1 })
    }

    /// Writes `localStorage` to its file, after a change made outside the
    /// engine.
    pub fn persist_local(&self) {
        self.persist();
    }

    pub(crate) fn persist(&self) {
        let Some(file) = &self.local.file else {
            return;
        };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut out = String::from("{");
        for (i, (k, v)) in self.local.entries.borrow().iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            krate_doc::json_str(k, &mut out);
            out.push(':');
            krate_doc::json_str(v, &mut out);
        }
        out.push('}');
        let _ = std::fs::write(file, out);
    }

    /// Starts the entry of a new document. `replace` keeps the position
    /// (a reload, `location.replace`); `traverse` moves to an entry that
    /// exists (back and forward across documents). Returns the document's
    /// number and the scroll offset to restore.
    pub fn enter(
        &self,
        url: &str,
        replace: bool,
        traverse: Option<usize>,
    ) -> (u64, Option<(f64, f64)>) {
        let doc = self.docs.get() + 1;
        self.docs.set(doc);
        let mut h = self.history.borrow_mut();
        if let Some(index) = traverse.filter(|i| *i < h.entries.len()) {
            h.index = index;
            let url = h.entries[index].url.clone();
            // Every entry that named the old document of this URL now names
            // this one.
            let old = h.entries[index].doc;
            for e in h.entries.iter_mut().filter(|e| e.doc == old) {
                e.doc = doc;
            }
            let _ = url;
            return (doc, Some(h.entries[index].scroll));
        }
        let entry = Entry {
            url: url.to_string(),
            state: "null".to_string(),
            doc,
            scroll: (0.0, 0.0),
        };
        if replace && !h.entries.is_empty() {
            let at = h.index;
            h.entries[at] = entry;
        } else {
            if !h.entries.is_empty() {
                let keep = h.index + 1;
                h.entries.truncate(keep);
            }
            h.entries.push(entry);
            h.index = h.entries.len() - 1;
        }
        (doc, None)
    }

    /// The URL of the current entry.
    pub fn url(&self) -> Option<String> {
        let h = self.history.borrow();
        h.entries.get(h.index).map(|e| e.url.clone())
    }

    pub fn history_len(&self) -> usize {
        self.history.borrow().entries.len()
    }
}

/// Reads a JSON object of strings, as `persist` writes it. Anything else
/// yields what could be read.
fn parse_pairs(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    let mut strings = Vec::new();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => s.push('\n'),
                    Some('r') => s.push('\r'),
                    Some('t') => s.push('\t'),
                    Some('b') => s.push('\u{8}'),
                    Some('f') => s.push('\u{c}'),
                    Some('u') => {
                        let unit = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                            let hex: String = chars.by_ref().take(4).collect();
                            u32::from_str_radix(&hex, 16).unwrap_or(0xfffd)
                        };
                        let mut code = unit(&mut chars);
                        if (0xd800..0xdc00).contains(&code) {
                            let mut ahead = chars.clone();
                            if ahead.next() == Some('\\') && ahead.next() == Some('u') {
                                chars.next();
                                chars.next();
                                let low = unit(&mut chars);
                                code = 0x10000
                                    + ((code - 0xd800) << 10)
                                    + (low.wrapping_sub(0xdc00) & 0x3ff);
                            }
                        }
                        s.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    Some(other) => s.push(other),
                    None => break,
                },
                c => s.push(c),
            }
        }
        strings.push(s);
    }
    let mut it = strings.into_iter();
    while let (Some(k), Some(v)) = (it.next(), it.next()) {
        out.push((k, v));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_round_trip() {
        let pairs = parse_pairs("{\"a\":\"1\",\"b \\\"q\\\"\":\"x\\ny \\u00e9 \\ud83d\\ude00\"}");
        assert_eq!(pairs[0], ("a".to_string(), "1".to_string()));
        assert_eq!(pairs[1].0, "b \"q\"");
        assert_eq!(pairs[1].1, "x\ny \u{e9} \u{1f600}");
    }

    #[test]
    fn history_entries() {
        let s = Session::new(None);
        let (a, _) = s.enter("https://app.localhost/", false, None);
        let (b, _) = s.enter("https://app.localhost/b/", false, None);
        assert_ne!(a, b);
        assert_eq!(s.history_len(), 2);
        let (c, scroll) = s.enter("", false, Some(0));
        assert_eq!(scroll, Some((0.0, 0.0)));
        assert_eq!(s.url().as_deref(), Some("https://app.localhost/"));
        assert_eq!(s.history.borrow().entries[0].doc, c);
        // A new document from the first entry drops the forward entry.
        s.enter("https://app.localhost/c/", false, None);
        assert_eq!(s.history_len(), 2);
    }
}
