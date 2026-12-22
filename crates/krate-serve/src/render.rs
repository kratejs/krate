//! Request-time pages: the sidecar renders a page's holes, the host fills
//! them into the shell.
//!
//! - SSR: the page hole is awaited (it decides the status: `notFound()`,
//!   `redirect()`, a render error), then the document is sent.
//! - Streaming: with no page hole the document up to the first hole is
//!   flushed at once; in-order holes follow in document order, deferred
//!   holes (inside `<Suspense>`) keep their fallback and are swapped in as
//!   they finish, before the page's scripts run.
//! - ISR: the assembled page is cached for its window and refreshed in the
//!   background once stale (see [`crate::isr`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, StatusCode};
use serde::Deserialize;

use crate::body::{Body, BodySender, Response};
use crate::isr::{Entry, Lookup};
use crate::server::App;
use crate::shell::{self, Part, Shell};
use crate::sidecar::{Frames, SidecarError};
use crate::site::{Mode, Page, Params};

/// A rendered hole as the sidecar reports it.
#[derive(Debug, Default, Deserialize, Clone)]
pub struct Frame {
    pub id: String,
    #[serde(default)]
    pub html: String,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// Names the error in the log and on the error page.
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub stack: String,
    #[serde(default, rename = "noStore")]
    pub no_store: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub revalidate: u64,
    /// The page's streamed `<Suspense>` boundaries: their fallbacks are in
    /// `html` between `krate:h` markers and their content comes in frames
    /// of their own.
    #[serde(default)]
    pub defer: Vec<String>,
}

impl Frame {
    fn ok(&self) -> bool {
        self.status.is_none_or(|s| s == 200)
    }
}

/// The request a page renders for.
#[derive(Clone, Debug)]
pub struct PageRequest {
    pub method: Method,
    /// The URL path (decoded).
    pub path: String,
    pub query: String,
    /// The absolute URL the page sees.
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The `error` prop, for an error page.
    pub error: Option<serde_json::Value>,
}

/// What an error page may show of a failed render.
#[derive(Clone, Debug, Default)]
pub struct PageError {
    pub message: String,
    pub digest: String,
    pub stack: String,
}

impl PageError {
    /// The `error` prop: the message and stack stay on the server, but in
    /// development.
    fn prop(&self, dev: bool) -> serde_json::Value {
        if dev && !self.message.is_empty() {
            serde_json::json!({ "name": "Error", "message": self.message, "digest": self.digest, "stack": self.stack })
        } else {
            serde_json::json!({ "name": "Error", "message": "Internal Server Error", "digest": self.digest })
        }
    }
}

/// The prerendered error page with the digest of this failure, which its
/// script reads from a data block.
pub(crate) fn with_digest(html: Bytes, digest: &str) -> Bytes {
    let Ok(text) = std::str::from_utf8(&html) else {
        return html;
    };
    // Digests come from application errors too.
    let mut out = text.replace(
        krate_diag::ERROR_DIGEST,
        &krate_diag::escape::html(digest),
    );
    if !digest.is_empty()
        && let Some(at) = out.find("<script type=\"module\"")
    {
        let json = serde_json::json!({ "digest": digest })
            .to_string()
            .replace('<', "\\u003c");
        out.insert_str(
            at,
            &format!("<script type=\"application/json\" id=\"__krate_error\">{json}</script>"),
        );
    }
    out.into()
}

impl PageRequest {
    /// Whether a browser asked for a document.
    pub(crate) fn wants_html(&self) -> bool {
        self.headers
            .iter()
            .any(|(k, v)| k == "accept" && v.contains("text/html"))
    }

    pub fn new(method: &Method, path: &str, query: &str, headers: &HeaderMap) -> PageRequest {
        let host = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("localhost");
        let scheme = headers
            .get("x-forwarded-proto")
            .and_then(|h| h.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(str::trim)
            .filter(|s| s.eq_ignore_ascii_case("https"))
            .map_or("http", |_| "https");
        let url = if query.is_empty() {
            format!("{scheme}://{host}{path}")
        } else {
            format!("{scheme}://{host}{path}?{query}")
        };
        PageRequest {
            method: method.clone(),
            path: path.to_owned(),
            query: query.to_owned(),
            url,
            headers: headers
                .iter()
                .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
                .collect(),
            error: None,
        }
    }
}

/// Frames of one render, in completion order, with the ones read ahead.
struct Pending {
    frames: Option<Frames>,
    got: HashMap<String, Frame>,
    /// Where rendered holes are cached (PPR).
    cache: Option<HoleCache>,
}

/// Caches the runtime holes of one page render (`ppr`).
struct HoleCache {
    app: Arc<App>,
    route: String,
    path: String,
    prefix: String,
    window: Duration,
    epoch: u64,
}

impl HoleCache {
    fn new(app: &Arc<App>, page: &Page, params: &Params, path: &str) -> Option<HoleCache> {
        let window = app.ppr?;
        Some(HoleCache {
            app: app.clone(),
            route: page.route.clone(),
            path: normalize(path),
            prefix: format!("hole\0{}", isr_key(page, params)),
            window,
            epoch: app.isr.epoch(),
        })
    }

    fn key(&self, id: &str) -> String {
        format!("{}\0{id}", self.prefix)
    }

    fn store(&self, f: &Frame) {
        if !f.ok() || f.no_store || f.error.is_some() {
            return;
        }
        let window = if f.revalidate > 0 {
            Duration::from_secs(f.revalidate)
        } else {
            self.window
        };
        self.app.isr.put(
            self.key(&f.id),
            Entry {
                body: Bytes::from(f.html.clone()),
                route: self.route.clone(),
                path: self.path.clone(),
                tags: f.tags.clone(),
                created: std::time::Instant::now(),
                revalidate: window,
            },
            self.epoch,
        );
    }
}

impl Pending {
    async fn pull(&mut self) -> Option<Frame> {
        let f = self.frames.as_mut()?;
        let frame: Option<Frame> = match f.next().await {
            Ok(Some(v)) => serde_json::from_value(v).ok(),
            Ok(None) => {
                self.frames = None;
                None
            }
            Err(e) => {
                krate_diag::errln!("  [krate] {e}");
                self.frames = None;
                None
            }
        };
        if let (Some(c), Some(f)) = (&self.cache, &frame) {
            c.store(f);
        }
        frame
    }

    async fn wait_for(&mut self, id: &str) -> Option<Frame> {
        loop {
            if let Some(f) = self.got.remove(id) {
                return Some(f);
            }
            let f = self.pull().await?;
            if f.id == id {
                return Some(f);
            }
            self.got.insert(f.id.clone(), f);
        }
    }

    /// The next finished frame among `ids`.
    async fn next_of(&mut self, ids: &mut Vec<String>) -> Option<Frame> {
        loop {
            if let Some(i) = ids.iter().position(|id| self.got.contains_key(id)) {
                let id = ids.remove(i);
                return self.got.remove(&id);
            }
            if ids.is_empty() {
                return None;
            }
            match self.pull().await {
                Some(f) => {
                    self.got.insert(f.id.clone(), f);
                }
                None => return None,
            }
        }
    }
}

async fn start(
    app: &App,
    page: &Page,
    params: &Params,
    req: &PageRequest,
    holes: &[String],
) -> Result<Pending, SidecarError> {
    let sidecar = app
        .sidecar
        .get()
        .ok_or_else(|| SidecarError::Unavailable("no sidecar runs".into()))?;
    let search: serde_json::Map<String, serde_json::Value> = crate::url::query_pairs(&req.query)
        .into_iter()
        .map(|(k, v)| (k, v.into()))
        .collect();
    let params: serde_json::Map<String, serde_json::Value> = params
        .iter()
        .map(|(k, v)| (k.clone(), v.clone().into()))
        .collect();
    let mut body = serde_json::json!({
        "bundle": page.bundle,
        "route": page.route,
        "holes": holes,
        "url": req.url,
        "method": req.method.as_str(),
        "headers": req.headers,
        "params": params,
        "searchParams": search,
    });
    if let Some(e) = &req.error {
        body["error"] = e.clone();
    }
    let res = sidecar.post_json("/render", &body).await?;
    if res.status() != StatusCode::OK {
        return Err(SidecarError::Unavailable(format!(
            "the sidecar answered {}",
            res.status()
        )));
    }
    Ok(Pending {
        frames: Some(Frames::new(res.into_body())),
        got: HashMap::new(),
        cache: None,
    })
}

/// Where assembled HTML goes.
trait Out {
    async fn write(&mut self, s: &str) -> bool;
}

struct Buffer(Vec<u8>);

impl Out for Buffer {
    async fn write(&mut self, s: &str) -> bool {
        self.0.extend_from_slice(s.as_bytes());
        true
    }
}

struct Stream(BodySender);

impl Out for Stream {
    async fn write(&mut self, s: &str) -> bool {
        self.0.send(Bytes::copy_from_slice(s.as_bytes())).await
    }
}

/// What the holes of a render reported.
#[derive(Debug, Default)]
struct Meta {
    no_store: bool,
    tags: Vec<String>,
    revalidate: u64,
    errors: Vec<String>,
    /// The first of the errors, for the error page.
    failure: Option<PageError>,
}

impl Meta {
    fn add(&mut self, f: &Frame) {
        self.no_store |= f.no_store;
        self.tags.extend(f.tags.iter().cloned());
        if f.revalidate > 0 && (self.revalidate == 0 || f.revalidate < self.revalidate) {
            self.revalidate = f.revalidate;
        }
        if let Some(e) = &f.error {
            self.errors.push(format!("{}: {e}", f.id));
            self.failure.get_or_insert_with(|| PageError {
                message: e.clone(),
                digest: f.digest.clone(),
                stack: f.stack.clone(),
            });
        }
    }
}

const SWAP: &str = "<script>function $kh(i){var t=document.querySelector('template[data-krate-hole=\"'+i+'\"]'),w=document.createTreeWalker(document.body,128),s,e,n;while(n=w.nextNode()){if(n.data==='krate:h:'+i)s=n;else if(n.data==='/krate:h:'+i){e=n;break}}if(!t||!s||!e)return;while(s.nextSibling&&s.nextSibling!==e)s.parentNode.removeChild(s.nextSibling);e.parentNode.insertBefore(t.content,e);t.remove();if(i.indexOf('ks')===0){s.data='k:'+i;e.data='/k:'+i}}</script>";

/// Writes the document: the shell with every hole filled. `page` is the
/// page hole's frame when it was awaited before the response started.
async fn assemble(
    shell: &Shell,
    pending: &mut Pending,
    page: Option<&Frame>,
    out: &mut impl Out,
) -> Meta {
    let mut meta = Meta::default();
    let text = shell.text();
    let mut page_body = None;
    let mut body_attrs = std::collections::BTreeMap::new();
    let mut skip_to = 0;
    if let Some(f) = page {
        meta.add(f);
        let (split, body) = shell::take_head(&f.html);
        page_body = Some(body);
        if let Some(h) = shell.head_end() {
            let (_, _, b_attrs) = shell::split_doc_tags(&split.head);
            body_attrs = b_attrs;
            if !out.write(&shell::merge_head(&text[..h], &split)).await {
                return meta;
            }
            skip_to = h;
        }
    }
    let mut deferred: Vec<String> = page.map(|f| f.defer.clone()).unwrap_or_default();
    let has_deferred = !deferred.is_empty() || shell.holes().any(|(_, d)| d);
    let scripts_at = if has_deferred {
        shell.scripts_at()
    } else {
        text.len()
    };
    for part in &shell.parts {
        let ok = match part {
            Part::Text(r) => {
                let start = r.start.max(skip_to);
                let end = r.end.min(scripts_at);
                if start >= end {
                    true
                } else if !body_attrs.is_empty() {
                    let chunk = shell::set_start_tag_attrs(&text[start..end], "body", &body_attrs);
                    body_attrs.clear();
                    out.write(&chunk).await
                } else {
                    out.write(&text[start..end]).await
                }
            }
            Part::Hole {
                id,
                defer: false,
                fallback,
            } => {
                let html = if id == "page" {
                    page_body.take()
                } else {
                    match pending.wait_for(id).await {
                        Some(f) => {
                            meta.add(&f);
                            f.ok().then(|| shell::take_head(&f.html).1)
                        }
                        None => None,
                    }
                };
                let html = html.unwrap_or_else(|| shell.slice(fallback).to_owned());
                if id == "page" {
                    out.write(&html).await
                } else {
                    // The client keeps a runtime component's markup by
                    // these delimiters.
                    out.write(&format!("<!--krate:h:{id}-->{html}<!--/krate:h:{id}-->"))
                        .await
                }
            }
            Part::Hole {
                id,
                defer: true,
                fallback,
            } => {
                deferred.push(id.clone());
                out.write(&format!(
                    "<!--krate:h:{id}-->{}<!--/krate:h:{id}-->",
                    shell.slice(fallback)
                ))
                .await
            }
        };
        if !ok {
            return meta;
        }
    }
    let mut swap_written = false;
    while let Some(f) = pending.next_of(&mut deferred).await {
        meta.add(&f);
        if !f.ok() {
            continue;
        }
        let body = shell::take_head(&f.html).1;
        let mut chunk = String::new();
        if !swap_written {
            chunk.push_str(SWAP);
            swap_written = true;
        }
        let id: String =
            f.id.chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
        chunk.push_str(&format!(
            "<template data-krate-hole=\"{id}\">{body}</template><script>$kh(\"{id}\")</script>"
        ));
        if !out.write(&chunk).await {
            return meta;
        }
    }
    if scripts_at < text.len() {
        out.write(&text[scripts_at..]).await;
    }
    meta
}

/// A finished render of a whole page.
struct Rendered {
    status: u16,
    location: Option<String>,
    body: Bytes,
    meta: Meta,
}

async fn render_buffered(
    app: &App,
    page: &Page,
    params: &Params,
    req: &PageRequest,
    shell: &Shell,
) -> Result<Rendered, SidecarError> {
    let holes: Vec<String> = shell.holes().map(|(id, _)| id.to_owned()).collect();
    let mut pending = start(app, page, params, req, &holes).await?;
    let page_frame = if holes.iter().any(|h| h == "page") {
        match pending.wait_for("page").await {
            Some(f) => Some(f),
            None => {
                return Err(SidecarError::Unavailable(
                    "the render ended without the page".into(),
                ));
            }
        }
    } else {
        None
    };
    if let Some(f) = &page_frame
        && !f.ok()
    {
        let mut meta = Meta::default();
        meta.add(f);
        return Ok(Rendered {
            status: f.status.unwrap_or(500),
            location: f.location.clone(),
            body: Bytes::new(),
            meta,
        });
    }
    let mut buf = Buffer(Vec::with_capacity(shell.text().len() + 4096));
    let meta = assemble(shell, &mut pending, page_frame.as_ref(), &mut buf).await;
    let status = if page_frame.is_some() && !meta.errors.is_empty() {
        500
    } else {
        200
    };
    Ok(Rendered {
        status,
        location: None,
        body: Bytes::from(buf.0),
        meta,
    })
}

/// Renders a status page under an async layout for the request and stamps it
/// with `code`. None when the renderer has no answer: the caller sends the
/// prerendered file. An error when a layout of a page other than the error
/// page fails.
pub async fn render_status(
    app: &App,
    page: &Page,
    code: StatusCode,
    req: &PageRequest,
    error: Option<&PageError>,
) -> Result<Option<Response>, PageError> {
    let Ok(shell) = app.site.shell(page) else {
        return Ok(None);
    };
    let mut req = req.clone();
    let of_error = code == StatusCode::INTERNAL_SERVER_ERROR;
    if of_error {
        let none = PageError::default();
        req.error = Some(error.unwrap_or(&none).prop(app.dev()));
    }
    let r = match render_buffered(app, page, &Params::new(), &req, &shell).await {
        Ok(r) => r,
        Err(e) => {
            krate_diag::errln!("  [krate] rendering {}: {e}", page.route);
            return Ok(None);
        }
    };
    match r.status {
        200 => Ok(Some(html_response(code, "no-store", Body::full(r.body)))),
        // The layout sends the visitor elsewhere (to sign in).
        307 | 308 => Ok(Some(redirect_response(&r))),
        _ if of_error => Ok(None),
        500.. => Err(r.meta.failure.unwrap_or_default()),
        _ => Ok(None),
    }
}

fn redirect_response(r: &Rendered) -> Response {
    let code = StatusCode::from_u16(r.status).unwrap_or(StatusCode::TEMPORARY_REDIRECT);
    let mut res = crate::body::redirect(code, r.location.as_deref().unwrap_or("/"));
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn html_response(status: StatusCode, cache: &str, body: Body) -> Response {
    hyper::Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, cache)
        .body(body)
        .expect("valid response")
}

fn unavailable(e: &SidecarError, route: &str) -> Response {
    krate_diag::errln!("  [krate] SSR renderer unavailable ({route}): {e}");
    let mut r = html_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "no-store",
        Body::full("<!doctype html><title>503</title><h1>Service Unavailable</h1>"),
    );
    r.headers_mut().insert(
        "x-krate-error",
        HeaderValue::from_static("renderer-unavailable"),
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    r
}

/// The response for a non-200 page render (not found, denied, redirect,
/// error).
async fn status_response(app: &App, r: &Rendered, req: &PageRequest, route: &str) -> Response {
    match r.status {
        307 | 308 => redirect_response(r),
        401 | 403 | 404 => {
            let code = StatusCode::from_u16(r.status).unwrap_or(StatusCode::NOT_FOUND);
            app.status_page(code, req, None).await
        }
        _ => {
            for e in &r.meta.errors {
                krate_diag::errln!("  [krate] render error ({route}): {e}");
            }
            let mut res = app
                .status_page(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    req,
                    r.meta.failure.as_ref(),
                )
                .await;
            res.headers_mut()
                .insert("x-krate-error", HeaderValue::from_static("render"));
            res
        }
    }
}

fn isr_key(page: &Page, params: &Params) -> String {
    let mut k = page.route.clone();
    for (n, v) in params {
        k.push('\0');
        k.push_str(n);
        k.push('=');
        k.push_str(v);
    }
    k
}

fn isr_cache_control(secs: u64) -> String {
    format!(
        "public, s-maxage={secs}, stale-while-revalidate={}",
        secs * 2
    )
}

fn isr_hit(entry: &Entry, status: &'static str) -> Response {
    let mut r = html_response(
        StatusCode::OK,
        &isr_cache_control(entry.revalidate.as_secs()),
        Body::full(entry.body.clone()),
    );
    r.headers_mut()
        .insert("x-krate-cache", HeaderValue::from_static(status));
    r
}

/// Renders an ISR page and stores it; the window it was cached for, when
/// it was.
async fn isr_render(
    app: &App,
    page: &Page,
    params: &Params,
    req: &PageRequest,
    shell: &Shell,
    key: &str,
) -> Result<(Rendered, Option<Duration>), SidecarError> {
    let epoch = app.isr.epoch();
    let r = render_buffered(app, page, params, req, shell).await?;
    if r.status != 200 || r.meta.no_store || !r.meta.errors.is_empty() {
        return Ok((r, None));
    }
    let mut window = page.revalidate;
    if r.meta.revalidate > 0 {
        window = window.min(r.meta.revalidate);
    }
    let window = Duration::from_secs(window);
    let stored = app.isr.put(
        key.to_owned(),
        Entry {
            body: r.body.clone(),
            route: page.route.clone(),
            path: normalize(&req.path),
            tags: r.meta.tags.clone(),
            created: std::time::Instant::now(),
            revalidate: window,
        },
        epoch,
    );
    Ok((r, stored.then_some(window)))
}

/// A path without its trailing slash ("/" stays).
pub fn normalize(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        "/".into()
    } else {
        t.to_owned()
    }
}

/// Answers a request for a request-time page.
pub async fn serve_page(
    app: &Arc<App>,
    page: Arc<Page>,
    params: Params,
    req: PageRequest,
) -> Response {
    let shell = match app.site.shell(&page) {
        Ok(s) => s,
        Err(e) => {
            krate_diag::errln!("  [krate] reading the shell of {}: {e}", page.route);
            return app
                .status_page(StatusCode::INTERNAL_SERVER_ERROR, &req, None)
                .await;
        }
    };
    if !shell.has_holes() {
        return html_response(
            StatusCode::OK,
            "no-cache",
            Body::full(shell.text().to_owned()),
        );
    }
    let head_only = req.method == Method::HEAD;
    match page.mode {
        Mode::Isr => serve_isr(app, page, params, req, shell).await,
        Mode::Ssr | Mode::Streaming if !head_only && shell.holes().any(|(id, _)| id == "page") => {
            serve_page_hole(app, &page, &params, &req, shell).await
        }
        Mode::Ssr | Mode::Streaming if head_only || shell.holes().any(|(id, _)| id == "page") => {
            match render_buffered(app, &page, &params, &req, &shell).await {
                Err(e) => unavailable(&e, &page.route),
                Ok(r) if r.status != 200 => status_response(app, &r, &req, &page.route).await,
                Ok(r) => {
                    for e in &r.meta.errors {
                        krate_diag::errln!("  [krate] render error ({}): {e}", page.route);
                    }
                    let body = if head_only {
                        Body::empty()
                    } else {
                        Body::full(r.body)
                    };
                    html_response(StatusCode::OK, "no-store", body)
                }
            }
        }
        Mode::Ssr | Mode::Streaming => {
            let holes: Vec<String> = shell.holes().map(|(id, _)| id.to_owned()).collect();
            // With PPR, cached holes are filled from the cache; stale ones
            // are refreshed after the response.
            let cache = HoleCache::new(app, &page, &params, &req.path);
            let mut cached = HashMap::new();
            let mut stale = Vec::new();
            if let Some(c) = &cache {
                for id in &holes {
                    match app.isr.get(&c.key(id)) {
                        Lookup::Fresh(e) => {
                            cached.insert(id.clone(), cached_frame(id, &e));
                        }
                        Lookup::Stale(e) => {
                            cached.insert(id.clone(), cached_frame(id, &e));
                            stale.push(id.clone());
                        }
                        Lookup::Miss => {}
                    }
                }
            }
            let missing: Vec<String> = holes
                .iter()
                .filter(|h| !cached.contains_key(*h))
                .cloned()
                .collect();
            let mut pending = if missing.is_empty() {
                Pending {
                    frames: None,
                    got: HashMap::new(),
                    cache: None,
                }
            } else {
                match start(app, &page, &params, &req, &missing).await {
                    Ok(p) => p,
                    Err(e) => return unavailable(&e, &page.route),
                }
            };
            pending.got.extend(cached);
            pending.cache = cache;
            if !stale.is_empty() {
                refresh_holes(app, &page, &params, &req, stale);
            }
            let (tx, body) = Body::channel();
            let route = page.route.clone();
            tokio::spawn(async move {
                let meta = assemble(&shell, &mut pending, None, &mut Stream(tx)).await;
                for e in &meta.errors {
                    krate_diag::errln!("  [krate] render error ({route}): {e}");
                }
            });
            html_response(StatusCode::OK, "no-store", body)
        }
    }
}

/// A page rendered per request: the page frame decides the status; then the
/// document goes out in one write, or, when the page streams `<Suspense>`
/// boundaries, at once with their fallbacks and each boundary as it
/// finishes (scripts last, so hydration sees the final markup).
async fn serve_page_hole(
    app: &Arc<App>,
    page: &Page,
    params: &Params,
    req: &PageRequest,
    shell: Arc<Shell>,
) -> Response {
    let holes: Vec<String> = shell.holes().map(|(id, _)| id.to_owned()).collect();
    let mut pending = match start(app, page, params, req, &holes).await {
        Ok(p) => p,
        Err(e) => return unavailable(&e, &page.route),
    };
    let Some(f) = pending.wait_for("page").await else {
        let e = SidecarError::Unavailable("the render ended without the page".into());
        return unavailable(&e, &page.route);
    };
    if !f.ok() {
        let mut meta = Meta::default();
        meta.add(&f);
        let r = Rendered {
            status: f.status.unwrap_or(500),
            location: f.location.clone(),
            body: Bytes::new(),
            meta,
        };
        return status_response(app, &r, req, &page.route).await;
    }
    if f.defer.is_empty() {
        let mut buf = Buffer(Vec::with_capacity(shell.text().len() + 4096));
        let meta = assemble(&shell, &mut pending, Some(&f), &mut buf).await;
        for e in &meta.errors {
            krate_diag::errln!("  [krate] render error ({}): {e}", page.route);
        }
        return html_response(StatusCode::OK, "no-store", Body::full(buf.0));
    }
    let (tx, body) = Body::channel();
    let route = page.route.clone();
    tokio::spawn(async move {
        let meta = assemble(&shell, &mut pending, Some(&f), &mut Stream(tx)).await;
        for e in &meta.errors {
            krate_diag::errln!("  [krate] render error ({route}): {e}");
        }
    });
    html_response(StatusCode::OK, "no-store", body)
}

fn cached_frame(id: &str, e: &Entry) -> Frame {
    Frame {
        id: id.to_owned(),
        html: String::from_utf8_lossy(&e.body).into_owned(),
        tags: e.tags.clone(),
        ..Frame::default()
    }
}

/// Renders stale PPR holes again in the background, once per hole.
fn refresh_holes(
    app: &Arc<App>,
    page: &Arc<Page>,
    params: &Params,
    req: &PageRequest,
    ids: Vec<String>,
) {
    let Some(cache) = HoleCache::new(app, page, params, &req.path) else {
        return;
    };
    let guards: Vec<_> = ids
        .into_iter()
        .filter_map(|id| Some((app.isr.flight(&cache.key(&id)).try_lock_owned().ok()?, id)))
        .collect();
    if guards.is_empty() {
        return;
    }
    let (app, page, params, req) = (app.clone(), page.clone(), params.clone(), req.clone());
    tokio::spawn(async move {
        let ids: Vec<String> = guards.iter().map(|(_, id)| id.clone()).collect();
        match start(&app, &page, &params, &req, &ids).await {
            Ok(mut p) => {
                p.cache = Some(cache);
                while p.pull().await.is_some() {}
            }
            Err(e) => krate_diag::errln!("  [krate] PPR refresh of {} failed: {e}", page.route),
        }
        drop(guards);
    });
}

async fn serve_isr(
    app: &Arc<App>,
    page: Arc<Page>,
    params: Params,
    req: PageRequest,
    shell: Arc<Shell>,
) -> Response {
    let key = isr_key(&page, &params);
    match app.isr.get(&key) {
        Lookup::Fresh(e) => return isr_hit(&e, "HIT"),
        Lookup::Stale(e) => {
            // One background refresh per key; others keep serving stale.
            if let Ok(guard) = app.isr.flight(&key).try_lock_owned() {
                let app = app.clone();
                tokio::spawn(async move {
                    let _guard = guard;
                    if let Err(e) = isr_render(&app, &page, &params, &req, &shell, &key).await {
                        krate_diag::errln!("  [krate] ISR refresh of {} failed: {e}", page.route);
                    }
                });
            }
            return isr_hit(&e, "STALE");
        }
        Lookup::Miss => {}
    }
    let flight = app.isr.flight(&key);
    let _guard = flight.lock().await;
    if let Lookup::Fresh(e) | Lookup::Stale(e) = app.isr.get(&key) {
        return isr_hit(&e, "HIT");
    }
    match isr_render(app, &page, &params, &req, &shell, &key).await {
        Err(e) => unavailable(&e, &page.route),
        // A render that failed keeps the build-time page when it has one
        // (PPR holes or a baked ISR page); an async page with no baked
        // fallback falls through to the 500 status response below.
        Ok((r, _)) if r.status >= 500 && shell.has_baked_page() => {
            for e in &r.meta.errors {
                krate_diag::errln!("  [krate] render error ({}): {e}", page.route);
            }
            let html = shell.baked_page();
            let body = if req.method == Method::HEAD {
                Body::empty()
            } else {
                Body::full(html)
            };
            let mut res = html_response(StatusCode::OK, "private, no-store", body);
            res.headers_mut()
                .insert("x-krate-error", HeaderValue::from_static("render"));
            res
        }
        Ok((r, _)) if r.status != 200 => status_response(app, &r, &req, &page.route).await,
        Ok((r, window)) => {
            let cache = match window {
                Some(w) => isr_cache_control(w.as_secs()),
                None => "private, no-store".to_owned(),
            };
            let body = if req.method == Method::HEAD {
                Body::empty()
            } else {
                Body::full(r.body)
            };
            let mut res = html_response(StatusCode::OK, &cache, body);
            res.headers_mut()
                .insert("x-krate-cache", HeaderValue::from_static("MISS"));
            res
        }
    }
}
