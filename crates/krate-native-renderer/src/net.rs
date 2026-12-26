//! The requests of a page. Each goes to the handler of the app as a value, and
//! the parts of its answer come back the same way.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;

use bytes::Bytes;
use http::header::{ACCEPT, CONTENT_DISPOSITION, LOCATION};
use http::{HeaderName, HeaderValue, Method, StatusCode};
use krate_doc::editing::transfer::Format;
use krate_native_platform::download::is_attachment;
use krate_native_platform::{Handler, ORIGIN, Request, ViewRef};
use krate_native_proto::scripts;
use tokio::runtime::Handle;
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

use crate::script::{ConsoleEntry, FetchRequest, FetchSink, Host, Level};
use crate::window::Waker;

/// How many redirects of the document are followed.
const REDIRECTS: usize = 6;
/// Chunks of an answer that may wait for the page. A producer of more waits.
const AHEAD: usize = 8;

/// An address of a document or its parts, as the app and the shell know it.
/// `krate_doc` has an origin of its own, which is one a URL parser knows.
pub fn outside(url: &str) -> String {
    match url.strip_prefix(krate_doc::ORIGIN) {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '?', '#']) => {
            format!("{ORIGIN}{rest}")
        }
        _ => url.to_owned(),
    }
}

/// The way back. `None` for an address that is not of the app.
pub fn inside(url: &str) -> Option<String> {
    [ORIGIN, krate_doc::ORIGIN].iter().find_map(|origin| {
        let rest = url.strip_prefix(origin)?;
        match rest.chars().next() {
            None => Some(format!("{}/", krate_doc::ORIGIN)),
            Some('/') => Some(format!("{}{rest}", krate_doc::ORIGIN)),
            Some('?' | '#') => Some(format!("{}/{rest}", krate_doc::ORIGIN)),
            Some(_) => None,
        }
    })
}

/// Who answers the requests of a view.
#[derive(Clone)]
pub struct Server {
    pub view: ViewRef,
    pub handler: Arc<dyn Handler>,
    pub runtime: Handle,
}

/// A whole answer.
pub struct Loaded {
    pub status: StatusCode,
    pub body: Vec<u8>,
    /// The address that answered, after redirects.
    pub url: String,
    /// Set when the answer is a file to keep and no page.
    pub attachment: Option<HeaderValue>,
}

impl Server {
    /// `url` is one of the inside.
    fn request(&self, method: Method, url: &str) -> Option<Request> {
        let target = url.strip_prefix(krate_doc::ORIGIN)?;
        let mut request = Request::new(method, target);
        request.view = Some(self.view);
        Some(request)
    }

    /// Loads all of an address, and follows redirects inside the app.
    pub async fn load(self, mut url: String, accept: &'static str) -> Option<Loaded> {
        for _ in 0..REDIRECTS {
            let mut request = self.request(Method::GET, &url)?;
            request
                .headers
                .insert(ACCEPT, HeaderValue::from_static(accept));
            let answer = self.handler.clone().handle(request).await;
            if !answer.status.is_redirection() {
                let named = answer.headers.get(CONTENT_DISPOSITION).filter(|v| {
                    is_attachment(&String::from_utf8_lossy(v.as_bytes()))
                });
                return Some(Loaded {
                    attachment: named.cloned(),
                    status: answer.status,
                    body: answer.body.collect().await,
                    url,
                });
            }
            let to = answer.headers.get(LOCATION)?.to_str().ok()?;
            url = if to.starts_with('/') && !to.starts_with("//") {
                format!("{}{to}", krate_doc::ORIGIN)
            } else {
                inside(to)?
            };
        }
        None
    }
}

impl krate_doc::Source for Server {
    /// What a document names (style sheets, fonts, images, scripts) is needed
    /// before it can go on. The main thread waits here, and does the work of other
    /// pages and of the app meanwhile.
    fn read(&self, url: &str) -> Option<Vec<u8>> {
        let (done, wait) = sync_channel(1);
        let load = self.clone().load(url.to_owned(), "*/*");
        let task = self.runtime.spawn(async move {
            let _ = done.send(load.await);
        });
        let loaded = crate::native::wait_for(&wait).flatten();
        task.abort();
        loaded.filter(|l| l.status.is_success()).map(|l| l.body)
    }

    fn compiled(&self, url: &str, source: &[u8], engine: &str) -> Option<Vec<u8>> {
        let file = self.handler.compiled(&scripts::file(url, source))?;
        scripts::open(&file, engine).map(<[u8]>::to_vec)
    }
}

/// What a page asks of its window outside of a call, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    Close,
    /// An address that is not of the app.
    Leave(String),
}

/// What the scripts of a view ask for.
pub struct PageNet {
    server: Server,
    /// Shared by the scripts of this view, across navigations.
    pub hidden: Cell<bool>,
    /// The requests that run, by the number the engine gave them.
    running: Rc<RefCell<HashMap<u64, AbortHandle>>>,
    woken: Arc<AtomicBool>,
    waker: Waker,
    debug: bool,
    pub wishes: RefCell<Vec<Wish>>,
    peak: Cell<usize>,
}

impl PageNet {
    pub fn new(server: Server, waker: Waker, debug: bool) -> Self {
        Self {
            server,
            hidden: Cell::new(false),
            running: Rc::default(),
            woken: Arc::default(),
            waker,
            debug,
            wishes: RefCell::default(),
            peak: Cell::new(64),
        }
    }

    pub fn debug(&self) -> bool {
        self.debug
    }

    pub fn server(&self) -> &Server {
        &self.server
    }

    /// Whether the page has work since this was asked last.
    pub fn take_woken(&self) -> bool {
        self.woken.swap(false, Ordering::AcqRel)
    }

    pub fn wake(&self) {
        wake(&self.woken, &self.waker);
    }

    /// Ends every request. The app hears of it, because what it sends into goes
    /// away.
    pub fn cancel_all(&self) {
        for (_, task) in self.running.borrow_mut().drain() {
            task.abort();
        }
    }
}

/// Takes the parts of an answer: the engine's sink, or that of compiled pages.
pub trait Parts: Send + 'static {
    fn head(&self, status: u16, status_text: &str, headers: Vec<(String, String)>);
    /// `held` is dropped once the page has the chunk, so the producer waits.
    fn chunk_held(&self, bytes: Vec<u8>, held: Box<dyn Send>);
    fn end(&self);
    fn error(&self, message: &str);
}

impl Parts for FetchSink {
    fn head(&self, status: u16, status_text: &str, headers: Vec<(String, String)>) {
        FetchSink::head(self, status, status_text, headers);
    }
    fn chunk_held(&self, bytes: Vec<u8>, held: Box<dyn Send>) {
        FetchSink::chunk_held(self, bytes, held);
    }
    fn end(&self) {
        FetchSink::end(self);
    }
    fn error(&self, message: &str) {
        FetchSink::error(self, message);
    }
}

impl PageNet {
    /// A function that wakes the view from any thread.
    pub fn wake_from_thread(&self) -> impl Fn() + Send + 'static {
        let (woken, waker) = (self.woken.clone(), self.waker.clone());
        move || wake(&woken, &waker)
    }

    /// Answers a request into `sink`, and wakes the view for each part.
    pub fn start(&self, request: FetchRequest, sink: impl Parts) {
        let method = Method::from_bytes(request.method.as_bytes()).ok();
        let made = method.and_then(|m| self.server.request(m, &request.url));
        let Some(mut asked) = made else {
            sink.error("the page can only reach its app");
            self.wake();
            return;
        };
        for (name, value) in &request.headers {
            let name = HeaderName::from_bytes(name.as_bytes());
            if let (Ok(name), Ok(value)) = (name, HeaderValue::from_str(value)) {
                asked.headers.append(name, value);
            }
        }
        asked.body = request.body.map(Bytes::from).unwrap_or_default();
        let handler = self.server.handler.clone();
        let (woken, waker) = (self.woken.clone(), self.waker.clone());
        let task = self.server.runtime.spawn(async move {
            let answer = handler.handle(asked).await;
            let text = |v: &HeaderValue| String::from_utf8_lossy(v.as_bytes()).into_owned();
            let headers = answer.headers.iter();
            sink.head(
                answer.status.as_u16(),
                answer.status.canonical_reason().unwrap_or_default(),
                headers.map(|(k, v)| (k.to_string(), text(v))).collect(),
            );
            wake(&woken, &waker);
            let room = Arc::new(Semaphore::new(AHEAD));
            let mut body = answer.body;
            while let Some(chunk) = body.chunk().await {
                let Ok(held) = room.clone().acquire_owned().await else {
                    return;
                };
                sink.chunk_held(chunk.into(), Box::new(held));
                wake(&woken, &waker);
            }
            sink.end();
            wake(&woken, &waker);
        });
        let mut running = self.running.borrow_mut();
        if running.len() >= self.peak.get() {
            running.retain(|_, task| !task.is_finished());
            self.peak.set((running.len() * 2).max(64));
        }
        running.insert(request.id, task.abort_handle());
    }
}

fn wake(woken: &AtomicBool, waker: &Waker) {
    if !woken.swap(true, Ordering::AcqRel) {
        waker();
    }
}

impl Drop for PageNet {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

impl Host for PageNet {
    fn page_hidden(&self) -> bool {
        self.hidden.get()
    }

    fn fetch(&self, request: FetchRequest, sink: FetchSink) {
        self.start(request, sink);
    }

    fn fetch_abort(&self, id: u64) {
        if let Some(task) = self.running.borrow_mut().remove(&id) {
            task.abort();
        }
    }

    fn console(&self, entry: &ConsoleEntry) {
        if entry.level != Level::Error && !self.debug {
            return;
        }
        let place = if entry.file.is_empty() {
            String::new()
        } else {
            let file = entry.file.strip_prefix(krate_doc::ORIGIN);
            format!(" ({}:{})", file.unwrap_or(&entry.file), entry.line)
        };
        eprintln!("krate: page: {}{place}", entry.message);
    }

    fn clipboard_write(&self, text: &str) {
        crate::native::write_text(text);
    }

    fn clipboard_read(&self) -> Option<String> {
        let may = crate::native::may_read(self.server.view);
        may.then(crate::native::read_text).flatten()
    }

    fn clipboard_write_formats(&self, formats: Vec<Format>) {
        crate::native::write_formats(formats);
    }

    fn clipboard_formats(&self) -> Option<Vec<String>> {
        crate::native::may_read(self.server.view).then(crate::native::formats)
    }

    fn clipboard_read_format(&self, format: &str) -> Option<Vec<u8>> {
        crate::native::read_format(format).map(|f| f.data)
    }

    fn download(&self, url: &str, name: &str, body: Option<Vec<u8>>) {
        let Some(core) = crate::native::core() else {
            return;
        };
        let (view, name) = (self.server.view, name.to_owned());
        match body {
            Some(bytes) => core.downloads.save(view, url.to_owned(), name, bytes),
            None => {
                if let Some(target) = url.strip_prefix(krate_doc::ORIGIN) {
                    core.downloads.start(view, outside(url), target, name);
                }
            }
        }
    }

    fn open_external(&self, url: &str) {
        self.wishes.borrow_mut().push(Wish::Leave(url.to_owned()));
        self.wake();
    }

    fn close(&self) {
        self.wishes.borrow_mut().push(Wish::Close);
        self.wake();
    }

    fn wake(&self) {
        PageNet::wake(self);
    }

    fn announces_answers(&self) -> bool {
        true
    }

    fn dialog(&self, kind: u8, message: &str, default: &str) -> Option<(bool, String)> {
        crate::dialog::of_page(self.server.view, kind, message, default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_scripts_are_named_by_the_origin_of_pages() {
        assert_eq!(scripts::ORIGIN, krate_doc::ORIGIN);
    }

    /// Answers `/export` with a file and everything else with a page.
    struct Exports;

    impl Handler for Exports {
        fn handle(self: Arc<Self>, r: Request) -> krate_native_platform::ResponseFuture {
            Box::pin(async move {
                let answer = krate_native_platform::Response::text(StatusCode::OK, "rows");
                if r.path() != "/export" {
                    return answer;
                }
                let named = HeaderValue::from_static("attachment; filename=a.csv");
                answer.header(CONTENT_DISPOSITION, named)
            })
        }
    }

    #[test]
    fn an_answer_that_is_a_file_is_told_apart_from_a_page() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let server = Server {
            view: ViewRef(1),
            handler: Arc::new(Exports),
            runtime: runtime.handle().clone(),
        };
        let load = |path: &str| {
            let url = format!("{}{path}", krate_doc::ORIGIN);
            runtime.block_on(server.clone().load(url, "text/html"))
        };
        let file = load("/export").unwrap().attachment;
        assert_eq!(file.unwrap(), "attachment; filename=a.csv");
        assert!(load("/").unwrap().attachment.is_none());
    }

    #[test]
    fn addresses_change_their_origin_at_the_border() {
        let of = |path: &str| format!("{}{path}", krate_doc::ORIGIN);
        for path in ["/", "/a?b=1#c"] {
            assert_eq!(outside(&of(path)), format!("{ORIGIN}{path}"));
            assert_eq!(inside(&format!("{ORIGIN}{path}")), Some(of(path)));
            assert_eq!(inside(&of(path)), Some(of(path)));
        }
        assert_eq!(inside(ORIGIN), Some(of("/")));
        assert_eq!(inside(&format!("{ORIGIN}?a")), Some(of("/?a")));
        for foreign in [
            "https://example.com/",
            "mailto:a@b",
            &format!("{ORIGIN}.evil/"),
            &format!("{}.evil/", krate_doc::ORIGIN),
        ] {
            assert_eq!(inside(foreign), None, "{foreign}");
            assert_eq!(outside(foreign), foreign);
        }
    }
}
