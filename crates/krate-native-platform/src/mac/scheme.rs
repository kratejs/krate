//! Answers requests for `krate://app`.
//!
//! WebKit may stop a task at any time, and raises an exception when a stopped
//! task hears another word. So the tasks live in a table of the main thread,
//! by a number that is never used again, and every word looks its task up.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use http::header::CONTENT_DISPOSITION;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSHTTPURLResponse, NSInputStream, NSObject, NSObjectProtocol,
    NSString, NSURLErrorDomain, NSURLErrorNetworkConnectionLost, NSURLRequest,
};
use objc2_web_kit::{WKURLSchemeHandler, WKURLSchemeTask, WKWebView};
use tokio::task::AbortHandle;

use super::{Mac, callback};
use crate::download::is_attachment;
use crate::toolkit::{Core, Native};
use crate::{AppHandle, Body, Request, Response, ViewRef, origin};

/// WebKit can hold back the end of a burst until more data arrives.
const QUIET_FLUSH: Duration = Duration::from_millis(25);
const MAX_BODY: usize = 256 << 20;

type Task = ProtocolObject<dyn WKURLSchemeTask>;

struct Open {
    task: Retained<Task>,
    view: ViewRef,
    answer: Option<AbortHandle>,
}

#[derive(Default)]
pub struct Tasks {
    open: RefCell<HashMap<u64, Open>>,
    next: Cell<u64>,
    /// The answers that want to be files. WebKit shows the headers only of
    /// addresses it knows, and so not of this scheme.
    files: RefCell<HashSet<(ViewRef, String)>>,
}

impl Tasks {
    /// Forgets a task and stops who makes its answer. Dropping that drops the
    /// body, which is how the producer learns of it.
    fn end(&self, number: u64) -> Option<Retained<Task>> {
        let open = self.open.borrow_mut().remove(&number)?;
        if let Some(answer) = open.answer {
            answer.abort();
        }
        Some(open.task)
    }

    fn end_where(&self, wanted: impl Fn(&Open) -> bool) {
        let numbers: Vec<u64> = {
            let open = self.open.borrow();
            let found = open.iter().filter(|(_, o)| wanted(o));
            found.map(|(n, _)| *n).collect()
        };
        for number in numbers {
            self.end(number);
        }
    }

    /// WebKit does not stop the tasks of a webview that goes away.
    pub fn end_all(&self, view: ViewRef) {
        self.end_where(|o| o.view == view);
        self.files.borrow_mut().retain(|(v, _)| *v != view);
    }

    fn note_file(&self, number: u64, headers: &HeaderMap, url: String) {
        let Some(view) = self.open.borrow().get(&number).map(|o| o.view) else {
            return;
        };
        let sent = headers.get(CONTENT_DISPOSITION);
        let mut files = self.files.borrow_mut();
        if sent.is_some_and(|d| is_attachment(&String::from_utf8_lossy(d.as_bytes()))) {
            files.insert((view, url));
        } else {
            files.remove(&(view, url));
        }
    }

    /// Whether the last answer for this address is a file and not a page.
    pub fn is_file(&self, view: ViewRef, url: &str) -> bool {
        self.files.borrow().contains(&(view, url.to_owned()))
    }

    fn get(&self, number: u64) -> Option<Retained<Task>> {
        self.open.borrow().get(&number).map(|o| o.task.clone())
    }
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateSchemeHandler"]
    #[ivars = ViewRef]
    /// Serves one webview, so a request is known by its webview and not by
    /// anything a page can write.
    pub struct SchemeHandler;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for SchemeHandler {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl WKURLSchemeHandler for SchemeHandler {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _: &WKWebView, task: &Task) {
            callback((), |core| start(core, *self.ivars(), task));
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _: &WKWebView, task: &Task) {
            callback((), |core| {
                let same = |o: &Open| std::ptr::eq::<Task>(&*o.task, task);
                core.native.tasks.end_where(same);
            });
        }
    }
);

impl SchemeHandler {
    pub fn new(mtm: MainThreadMarker, view: ViewRef) -> Retained<Self> {
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(view)), init] }
    }
}

fn read_headers(request: &NSURLRequest) -> HeaderMap {
    let mut map = HeaderMap::new();
    if let Some(fields) = request.allHTTPHeaderFields() {
        let (names, values) = fields.to_vecs();
        for (name, value) in names.iter().zip(&values) {
            let (name, value) = (name.to_string(), value.to_string());
            if let (Ok(n), Ok(v)) = (name.parse::<HeaderName>(), HeaderValue::from_str(&value)) {
                map.append(n, v);
            }
        }
    }
    map
}

/// The body, or `None` when it is too large. `fetch` sends it as a stream
/// whose data is in this process already.
fn read_body(request: &NSURLRequest) -> Option<Bytes> {
    if let Some(data) = request.HTTPBody() {
        return Some(Bytes::from(data.to_vec()));
    }
    let Some(stream): Option<Retained<NSInputStream>> = request.HTTPBodyStream() else {
        return Some(Bytes::new());
    };
    let mut body = BytesMut::new();
    let mut chunk = vec![0u8; 256 << 10];
    stream.open();
    let whole = loop {
        let start = std::ptr::NonNull::from(&mut chunk[0]);
        // SAFETY: the buffer has the length given.
        let n = unsafe { stream.read_maxLength(start, chunk.len()) };
        // Zero is the end and less an error.
        let Some(n) = usize::try_from(n).ok().filter(|n| *n > 0) else {
            break true;
        };
        body.extend_from_slice(&chunk[..n]);
        if body.len() > MAX_BODY {
            break false;
        }
    };
    stream.close();
    whole.then(|| body.freeze())
}

fn start(core: &Core<Mac>, view: ViewRef, task: &Task) {
    // SAFETY: the task was just handed over.
    let (request, task) = unsafe {
        let kept = Retained::retain(std::ptr::from_ref(task).cast_mut());
        (task.request(), kept.expect("a borrowed object is not null"))
    };
    let tasks = &core.native.tasks;
    let number = tasks.next.replace(tasks.next.get() + 1);
    let open = Open {
        task,
        view,
        answer: None,
    };
    tasks.open.borrow_mut().insert(number, open);
    let url = request.URL().and_then(|u| u.absoluteString());
    let url = url.map(|u| u.to_string()).unwrap_or_default();
    let method = request.HTTPMethod().map(|m| m.to_string());
    let method = method.and_then(|m| Method::from_bytes(m.as_bytes()).ok());
    let mut r = match origin::route(&url) {
        Some(target) => Request::new(method.unwrap_or(Method::GET), target),
        None => {
            refuse(core, number, StatusCode::BAD_REQUEST);
            return;
        }
    };
    let Some(body) = read_body(&request) else {
        refuse(core, number, StatusCode::PAYLOAD_TOO_LARGE);
        return;
    };
    r.headers = read_headers(&request);
    r.body = body;
    r.view = Some(view);
    r.quiet_flush = Some(QUIET_FLUSH);
    let head = r.method == Method::HEAD;
    let answer = Arc::clone(&core.options.handler).handle(r);
    let guard = Unfinished {
        number,
        handle: core.handle.clone(),
        done: false,
    };
    let running = core.options.runtime.spawn(async move {
        let mut guard = guard;
        let mut response = answer.await;
        if head {
            response.body = Body::Full(Bytes::new());
        }
        respond(&guard.handle, number, response).await;
        guard.done = true;
    });
    if let Some(open) = core.native.tasks.open.borrow_mut().get_mut(&number) {
        open.answer = Some(running.abort_handle());
    }
}

/// Fails the request when the handler panicked. One that WebKit stopped is
/// not in the table any more.
struct Unfinished {
    number: u64,
    handle: AppHandle,
    done: bool,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let number = self.number;
        self.handle.post(move |_| {
            let core = Mac::current();
            let Some(task) = core.native.tasks.end(number) else {
                return;
            };
            // SAFETY: the domain is a constant of the system, and the task
            // was open until now.
            unsafe {
                let error = NSError::errorWithDomain_code_userInfo(
                    NSURLErrorDomain,
                    NSURLErrorNetworkConnectionLost,
                    None,
                );
                task.didFailWithError(&error);
            }
        });
    }
}

fn refuse(core: &Core<Mac>, number: u64, status: StatusCode) {
    if send_head(core, number, status, &HeaderMap::new()) {
        finish(core, number);
    }
}

/// Tells whether the task still listens.
fn send_head(core: &Core<Mac>, number: u64, status: StatusCode, headers: &HeaderMap) -> bool {
    let Some(task) = core.native.tasks.get(number) else {
        return false;
    };
    let mut names: Vec<Retained<NSString>> = Vec::new();
    let mut values: Vec<Retained<NSString>> = Vec::new();
    for name in headers.keys() {
        // A dictionary has one value for a name.
        let all = headers.get_all(name).iter().filter_map(|v| v.to_str().ok());
        let all: Vec<&str> = all.collect();
        names.push(NSString::from_str(name.as_str()));
        values.push(NSString::from_str(&all.join(", ")));
    }
    let names: Vec<&NSString> = names.iter().map(|n| &**n).collect();
    let fields = NSDictionary::from_retained_objects(&names, &values);
    // SAFETY: the task is open.
    unsafe {
        let Some(url) = task.request().URL() else {
            return false;
        };
        if let Some(url) = url.absoluteString() {
            core.native
                .tasks
                .note_file(number, headers, url.to_string());
        }
        let response = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
            NSHTTPURLResponse::alloc(),
            &url,
            status.as_u16() as isize,
            Some(&NSString::from_str("HTTP/1.1")),
            Some(&fields),
        );
        let Some(response) = response else {
            return false;
        };
        task.didReceiveResponse(&response);
    }
    true
}

fn send_data(core: &Core<Mac>, number: u64, data: &[u8]) -> bool {
    let Some(task) = core.native.tasks.get(number) else {
        return false;
    };
    // SAFETY: the task is open, and the data is copied.
    unsafe { task.didReceiveData(&NSData::with_bytes(data)) };
    true
}

fn finish(core: &Core<Mac>, number: u64) {
    // Its number goes first: WebKit may ask for more while it is told.
    if let Some(open) = core
        .native
        .tasks
        .open
        .borrow_mut()
        .remove(&number)
        .map(|o| o.task)
    {
        // SAFETY: the task was open until now.
        unsafe { open.didFinish() };
    }
}

/// Each step waits for the main thread, so a producer is no faster than the
/// webview.
async fn respond(handle: &AppHandle, number: u64, response: Response) {
    let Response {
        status,
        headers,
        mut body,
    } = response;
    if let Body::Full(data) = body {
        // All in one turn.
        handle.post(move |_| {
            let core = Mac::current();
            if send_head(&core, number, status, &headers)
                && (data.is_empty() || send_data(&core, number, &data))
            {
                finish(&core, number);
            }
        });
        return;
    }
    let head = move |_: &dyn crate::Desktop| send_head(&Mac::current(), number, status, &headers);
    if handle.call(head).await != Ok(true) {
        return;
    }
    while let Some(chunk) = body.chunk().await {
        let send = move |_: &dyn crate::Desktop| send_data(&Mac::current(), number, &chunk);
        if handle.call(send).await != Ok(true) {
            return;
        }
    }
    handle.post(move |_| finish(&Mac::current(), number));
}
