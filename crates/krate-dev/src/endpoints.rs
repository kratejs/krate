//! The dev server's own endpoints, the ones the runtime's dev client
//! speaks to:
//!
//! - `GET /__krate/hotreload`: the event stream (SSE). The tab's page is
//!   its Referer; `?since=` or `Last-Event-ID` is the revision its
//!   document was served at.
//! - `POST /__krate/client-error`: an error in the browser, echoed to
//!   every tab and printed.
//! - `GET /__krate/status`, `GET /__krate/state`: build state as JSON.
//! - `GET /__krate/open?file=&line=`: opens a project file in the editor.
//!
//! They answer only requests for a loopback or configured host name, and
//! refuse cross-origin requests (another site cannot drive them).

use std::sync::Arc;
use std::time::Duration;

use http_body_util::BodyExt;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, StatusCode};
use krate_serve::body::{self, Body, Response};

use crate::site::Inner;

const C_RED: &str = "\x1b[31m";
const C_RESET: &str = "\x1b[0m";

pub(crate) async fn handle(inner: Arc<Inner>, req: Request<hyper::body::Incoming>) -> Response {
    if !allowed(&inner, req.headers()) {
        return body::text(StatusCode::FORBIDDEN, "forbidden");
    }
    if crate::devapi::is_endpoint(req.uri().path()) {
        let mut r = crate::devapi::handle(inner, req).await;
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    }
    let mut r = match (req.method(), req.uri().path()) {
        (&Method::GET, "/__krate/hotreload") => return hotreload(inner, req),
        (&Method::POST, "/__krate/client-error") => client_error(&inner, req).await,
        (&Method::GET, "/__krate/status") => {
            let s = inner.state();
            body::json(
                StatusCode::OK,
                &serde_json::json!({ "type": "status", "buildOk": s["buildOk"], "revision": s["revision"] }),
            )
        }
        (&Method::GET, "/__krate/state") => body::json(StatusCode::OK, &inner.state()),
        (&Method::GET, "/__krate/open") => open(&inner, req.uri().query().unwrap_or("")),
        _ => body::text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    };
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// DNS rebinding and cross-site requests: only loopback or configured host
/// names, and no foreign Origin.
fn allowed(inner: &Inner, h: &hyper::HeaderMap) -> bool {
    let host_of = |v: &str| -> String {
        let v = v.trim();
        let v = v
            .strip_prefix("http://")
            .or_else(|| v.strip_prefix("https://"))
            .unwrap_or(v);
        let v = v.split('/').next().unwrap_or("");
        if let Some(rest) = v.strip_prefix('[') {
            return rest.split(']').next().unwrap_or("").to_ascii_lowercase();
        }
        v.rsplit_once(':')
            .map_or(v, |(h, _)| h)
            .to_ascii_lowercase()
    };
    let Some(host) = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(host_of)
    else {
        return false;
    };
    let cfg = inner.session.config();
    let configured = [cfg.dev_server.host.as_str(), cfg.server.host.as_str()];
    let extra_allowed = std::env::var("KRATE_DEV_ALLOWED_HOSTS").unwrap_or_default();
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".ts.net")
        || host == "::1"
        || host.parse::<std::net::IpAddr>().is_ok()
        || configured
            .iter()
            .any(|c| !c.is_empty() && c.eq_ignore_ascii_case(&host))
        || extra_allowed
            .split(',')
            .map(str::trim)
            .any(|c| !c.is_empty() && c.eq_ignore_ascii_case(&host));
    if !local {
        return false;
    }
    match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        Some(o) if o != "null" => host_of(o) == host,
        _ => true,
    }
}

fn hotreload(inner: Arc<Inner>, req: Request<hyper::body::Incoming>) -> Response {
    let page = inner.tab_of(req.uri().query().unwrap_or(""), req.headers());
    let since = req
        .headers()
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            req.uri().query().and_then(|q| {
                q.split('&')
                    .filter_map(|kv| kv.split_once('='))
                    .find(|(k, _)| *k == "since")
                    .map(|(_, v)| v.to_owned())
            })
        })
        .unwrap_or_default();
    let (id, queue, revision) = inner.hub.subscribe(page.clone());
    // The tab's document predates a rebuild it was not subscribed for.
    let missed = !since.is_empty() && since != revision;
    let mut first = String::new();
    if !missed {
        first.push_str(&format!("id: {revision}\n"));
    }
    first.push_str("event: connected\ndata: {\"resume\":true}\n\n");
    if let Some(err) = inner.sse_catch_up(&page) {
        first.push_str(&format!("id: {revision}\n"));
        first.push_str(&err);
    } else if missed {
        first.push_str(&format!("id: {revision}\nevent: reload\ndata: {{}}\n\n"));
    }
    for e in inner.hub.server_errors() {
        first.push_str(&format!(
            "event: client-error\ndata: {}\n\n",
            serde_json::json!({ "type": "client-error", "clientError": e })
        ));
    }
    let (tx, stream) = Body::channel();
    let hub = inner.hub.clone();
    let hub2 = inner.hub.clone();
    tokio::spawn(async move {
        struct Leave(Arc<crate::hub::Hub>, u64);
        impl Drop for Leave {
            fn drop(&mut self) {
                self.0.unsubscribe(self.1);
            }
        }
        let _leave = Leave(hub, id);
        if !tx.send(first).await {
            return;
        }
        loop {
            tokio::select! {
                ev = queue.next() => {
                    if !tx.send(ev.wire()).await {
                        return;
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(25)) => {
                    if !tx.send(": ping\n\n").await {
                        return;
                    }
                }
                _ = tx.closed() => return,
                _ = hub2.closing() => return,
            }
        }
    });
    hyper::Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(stream)
        .expect("valid response")
}

async fn client_error(inner: &Inner, req: Request<hyper::body::Incoming>) -> Response {
    let Ok(b) = http_body_util::Limited::new(req.into_body(), 64 << 10)
        .collect()
        .await
    else {
        return body::text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b.to_bytes()) else {
        return body::text(StatusCode::BAD_REQUEST, "bad request");
    };
    if let Some(msg) = v["message"].as_str().filter(|m| !m.is_empty()) {
        let mut loc = v["url"].as_str().unwrap_or("").to_owned();
        if let Some(l) = v["line"].as_u64().filter(|l| *l > 0) {
            loc = format!("{loc}:{l}:{}", v["col"].as_u64().unwrap_or(0));
        }
        inner.hub.log(
            "browser",
            &format!("{C_RED}[browser]{C_RESET} {msg} {loc}"),
            true,
        );
    }
    inner.hub.client_error(v);
    body::status(StatusCode::NO_CONTENT)
}

fn open(inner: &Inner, query: &str) -> Response {
    let mut file = String::new();
    let mut line = String::new();
    for (k, v) in query.split('&').filter_map(|kv| kv.split_once('=')) {
        let v = krate_serve::url::clean_path(&format!("/{v}"))
            .map(|p| p.trim_start_matches('/').to_owned())
            .unwrap_or_default();
        match k {
            "file" => file = v,
            "line" => line = v,
            _ => {}
        }
    }
    let root = inner.session.root();
    let Some(path) = krate_serve::files::safe_join(root, &format!("/{file}")) else {
        return body::text(StatusCode::BAD_REQUEST, "invalid path");
    };
    if file.is_empty() || !path.is_file() {
        return body::text(StatusCode::BAD_REQUEST, "invalid path");
    }
    let line: u32 = line.parse().unwrap_or(1);
    let editor = {
        let c = &inner.session.config().dev_server.editor;
        if !c.is_empty() {
            c.clone()
        } else {
            std::env::var("KRATE_EDITOR").unwrap_or_else(|_| "code".into())
        }
    };
    let mut words = editor.split_whitespace();
    let Some(prog) = words.next() else {
        return body::text(StatusCode::BAD_REQUEST, "no editor");
    };
    let rest: Vec<&str> = words.collect();
    let name = std::path::Path::new(prog)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let stem = name
        .strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .or_else(|| name.strip_suffix(".bat"))
        .unwrap_or(&name);
    let goto = matches!(
        stem,
        "code" | "code-insiders" | "cursor" | "windsurf" | "codium"
    );
    let build_cmd = |via_cmd: bool| {
        let mut cmd = if via_cmd {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", prog]);
            c
        } else {
            std::process::Command::new(prog)
        };
        cmd.args(&rest);
        if goto {
            cmd.arg("-g").arg(format!("{}:{line}", path.display()));
        } else {
            cmd.arg(&path);
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd
    };
    let spawned = build_cmd(false).spawn().or_else(|e| {
        if cfg!(windows) && e.kind() == std::io::ErrorKind::NotFound {
            build_cmd(true).spawn()
        } else {
            Err(e)
        }
    });
    match spawned {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            body::status(StatusCode::NO_CONTENT)
        }
        Err(e) => body::text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}
