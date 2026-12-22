//! Answers requests for `krate://app`.
//!
//! The request and its body stream are touched on the main thread only:
//! WebKit shares the body's data with the request without locking. The
//! handler runs on the async runtime in between.

use std::ffi::c_void;
use std::os::fd::{IntoRawFd, OwnedFd};
use std::ptr::null;
use std::rc::Rc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use http::{HeaderMap, HeaderName, HeaderValue, Method, header};
use tokio::io::{AsyncWriteExt, Interest};
use tokio::net::unix::pipe;
use tokio::sync::mpsc;

use super::ffi::{NULL, Ptr, Str, cstr, text};
use super::{Gtk, MainOnly, Owned, api, callback};
use crate::{AppHandle, Body, ORIGIN, Request, Response};

/// WebKitGTK can hold back the end of a burst until more data arrives.
const QUIET_FLUSH: Duration = Duration::from_millis(25);
/// How much of a request body is read before the main loop gets a turn.
const BODY_TURN: usize = 1 << 20;
const MAX_BODY: usize = 256 << 20;
const PIPE: usize = 1 << 20;
const RESPONSE_HEADERS: i32 = 1;

pub fn register(context: Ptr) {
    let w = &api().webkit;
    let scheme = cstr("krate");
    // SAFETY: the context is alive, and the callback has the right type.
    unsafe {
        (w.webkit_web_context_register_uri_scheme)(
            context,
            scheme.as_ptr(),
            on_request,
            NULL,
            None,
        );
        let security = (w.webkit_web_context_get_security_manager)(context);
        (w.webkit_security_manager_register_uri_scheme_as_secure)(security, scheme.as_ptr());
        (w.webkit_security_manager_register_uri_scheme_as_cors_enabled)(security, scheme.as_ptr());
    }
}

unsafe extern "C" fn on_request(request: Ptr, _: Ptr) {
    callback((), |gtk| {
        let w = &api().webkit;
        // SAFETY: WebKit passes a live request and owns the strings.
        let (owned, url, method, view, headers, body) = unsafe {
            (
                Owned::share(request),
                text((w.webkit_uri_scheme_request_get_uri)(request)),
                text((w.webkit_uri_scheme_request_get_http_method)(request)),
                (w.webkit_uri_scheme_request_get_web_view)(request),
                read_headers((w.webkit_uri_scheme_request_get_http_headers)(request)),
                Owned::new((w.webkit_uri_scheme_request_get_http_body)(request)),
            )
        };
        let Some(target) = url.strip_prefix(ORIGIN).filter(|t| t.starts_with('/')) else {
            refuse(&owned, "bad request address");
            return;
        };
        let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
        let mut r = Request::new(method, target);
        r.headers = headers;
        r.view = gtk.find_view(|v| v.widget() == view).map(|(_, v)| v.id);
        r.quiet_flush = Some(QUIET_FLUSH);
        let pending = Pending {
            request: owned,
            built: r,
            read: BytesMut::new(),
        };
        match body {
            Some(stream) => read_body(gtk, pending, stream),
            None => start(gtk, pending),
        }
    });
}

unsafe extern "C" fn add_header(name: Str, value: Str, map: Ptr) {
    // SAFETY: read_headers passes the map, and libsoup the strings.
    let (name, value, map) = unsafe { (text(name), text(value), &mut *map.cast::<HeaderMap>()) };
    if let (Ok(n), Ok(v)) = (name.parse::<HeaderName>(), HeaderValue::from_str(&value)) {
        map.append(n, v);
    }
}

unsafe fn read_headers(headers: Ptr) -> HeaderMap {
    let mut map = HeaderMap::new();
    if !headers.is_null() {
        // SAFETY: the callback runs before the call returns.
        unsafe {
            (api().soup.soup_message_headers_foreach)(
                headers,
                add_header,
                (&raw mut map).cast::<c_void>(),
            );
        }
    }
    map
}

struct Pending {
    request: Owned,
    built: Request,
    read: BytesMut,
}

/// Reads a part of the body and comes back for the rest, so that a large
/// upload does not freeze the window.
fn read_body(gtk: &Rc<Gtk>, mut pending: Pending, stream: Owned) {
    let mut turn = 0;
    let mut chunk = vec![0u8; 64 << 10];
    loop {
        let mut error = NULL;
        // SAFETY: the stream is ours, and the buffer has the length given.
        let n = unsafe {
            (api().gio.g_input_stream_read)(
                stream.0,
                chunk.as_mut_ptr(),
                chunk.len(),
                NULL,
                &raw mut error,
            )
        };
        if !error.is_null() {
            // SAFETY: the error is ours.
            unsafe { (api().glib.g_error_free)(error) };
        }
        match usize::try_from(n) {
            Err(_) => return refuse(&pending.request, "reading the request body failed"),
            Ok(0) => break,
            Ok(n) => {
                pending.read.extend_from_slice(&chunk[..n]);
                turn += n;
            }
        }
        if pending.read.len() > MAX_BODY {
            return refuse(&pending.request, "the request body is too large");
        }
        if turn >= BODY_TURN {
            let rest = MainOnly::new((pending, stream), gtk.handle.clone());
            gtk.handle.post(move |_| {
                if let Some((pending, stream)) = rest.take() {
                    read_body(&super::current(), pending, stream);
                }
            });
            return;
        }
    }
    // SAFETY: the stream is ours.
    unsafe { (api().gio.g_input_stream_close)(stream.0, NULL, std::ptr::null_mut()) };
    start(gtk, pending);
}

fn start(gtk: &Rc<Gtk>, pending: Pending) {
    let Pending {
        request,
        mut built,
        read,
    } = pending;
    built.body = read.freeze();
    let head = built.method == Method::HEAD;
    let handle = gtk.handle.clone();
    let request = MainOnly::new(request, handle.clone());
    let answer = gtk.options.handler.clone().handle(built);
    gtk.options.runtime.spawn(async move {
        // When the handler panics, dropping the request leaves it without an
        // answer; WebKit then reports a failed load.
        let mut response = answer.await;
        if head {
            response.body = Body::Full(Bytes::new());
        }
        respond(&handle, request, response).await;
    });
}

/// Fails a request that gets no response.
fn refuse(request: &Owned, message: &str) {
    let api = api();
    // SAFETY: the request is alive; WebKit copies the error.
    unsafe {
        let quark = (api.glib.g_quark_from_string)(cstr("krate-scheme-error").as_ptr());
        let error = (api.glib.g_error_new_literal)(quark, 1, cstr(message).as_ptr());
        (api.webkit.webkit_uri_scheme_request_finish_error)(request.0, error);
        (api.glib.g_error_free)(error);
    }
}

/// What the webview reads the response from.
enum Source {
    Memory(Bytes),
    Pipe(OwnedFd),
}

async fn respond(handle: &AppHandle, request: MainOnly<Owned>, response: Response) {
    let Response {
        status,
        headers,
        body,
    } = response;
    let (source, stream) = match body {
        Body::Full(data) => (Source::Memory(data), None),
        Body::Stream(chunks) => match new_pipe() {
            Ok((read, write)) => (Source::Pipe(read), Some((write, chunks))),
            Err(e) => {
                handle.post(move |_| {
                    if let Some(request) = request.take() {
                        refuse(&request, &format!("creating a pipe: {e}"));
                    }
                });
                return;
            }
        },
    };
    handle.post(move |_| {
        if let Some(request) = request.take() {
            finish(&request, status.as_u16(), &headers, source);
        }
    });
    if let Some((write, chunks)) = stream {
        copy(write, chunks).await;
    }
}

/// A pipe whose read end blocks, as GIO expects, and whose write end belongs
/// to the runtime.
fn new_pipe() -> std::io::Result<(OwnedFd, pipe::Sender)> {
    let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
    // Lets a fast handler run ahead of the webview. The limit may be lower.
    let _ = rustix::pipe::fcntl_setpipe_size(&write, PIPE);
    rustix::fs::fcntl_setfl(&write, rustix::fs::OFlags::NONBLOCK)?;
    Ok((read, pipe::Sender::from_owned_fd(write)?))
}

/// Writes a body until it ends or the webview closes its end. Returning drops
/// the receiver, which tells the producer.
async fn copy(mut write: pipe::Sender, mut chunks: mpsc::Receiver<Bytes>) {
    loop {
        let chunk = tokio::select! {
            chunk = chunks.recv() => chunk,
            // The write end reports an error once nobody can read.
            _ = write.ready(Interest::ERROR) => None,
        };
        let Some(chunk) = chunk else { return };
        if write.write_all(&chunk).await.is_err() {
            return;
        }
    }
}

unsafe extern "C" fn drop_bytes(data: Ptr) {
    // SAFETY: finish made it from a Box.
    drop(unsafe { Box::from_raw(data.cast::<Bytes>()) });
}

fn finish(request: &Owned, status: u16, headers: &HeaderMap, source: Source) {
    let api = api();
    // SAFETY: every object is created here and handed over or released. The
    // memory stream keeps the boxed bytes until it calls drop_bytes.
    unsafe {
        let (stream, len) = match source {
            Source::Memory(data) => {
                let len = data.len();
                let data = Box::new(data);
                let start = data.as_ptr().cast();
                let bytes = (api.glib.g_bytes_new_with_free_func)(
                    start,
                    len,
                    drop_bytes,
                    Box::into_raw(data).cast(),
                );
                let stream = (api.gio.g_memory_input_stream_new_from_bytes)(bytes);
                (api.glib.g_bytes_unref)(bytes);
                (stream, i64::try_from(len).unwrap_or(-1))
            }
            Source::Pipe(fd) => ((api.gio.g_unix_input_stream_new)(fd.into_raw_fd(), 1), -1),
        };
        let stream = Owned(stream);
        let w = &api.webkit;
        let response = Owned((w.webkit_uri_scheme_response_new)(stream.0, len));
        (w.webkit_uri_scheme_response_set_status)(response.0, status.into(), null());
        let list = (api.soup.soup_message_headers_new)(RESPONSE_HEADERS);
        for (name, value) in headers {
            // WebKit frames the body itself.
            if [
                header::CONTENT_LENGTH,
                header::TRANSFER_ENCODING,
                header::CONNECTION,
            ]
            .contains(name)
            {
                continue;
            }
            let Ok(value) = value.to_str() else { continue };
            let value_c = cstr(value);
            if name == header::CONTENT_TYPE {
                let media = value.split(';').next().unwrap_or_default().trim();
                (w.webkit_uri_scheme_response_set_content_type)(response.0, cstr(media).as_ptr());
            }
            (api.soup.soup_message_headers_append)(
                list,
                cstr(name.as_str()).as_ptr(),
                value_c.as_ptr(),
            );
        }
        // Takes over the list.
        (w.webkit_uri_scheme_response_set_http_headers)(response.0, list);
        (w.webkit_uri_scheme_request_finish_with_response)(request.0, response.0);
    }
}
