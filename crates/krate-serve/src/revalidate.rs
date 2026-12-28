//! On-demand revalidation: `revalidatePath(path, type?)` and
//! `revalidateTag(tag)` from server actions, API routes and server code
//! reach the host at `POST /__krate/internal/revalidate` on a loopback-only
//! port, with the per-process secret (`KRATE_HOST_URL`,
//! `KRATE_INTERNAL_SECRET`). The host drops the cached renders they name
//! and the sidecar's data cache entries for their tags.

use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::{Method, Request, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::auth::host;
use crate::body::{self, Response};
use crate::render::normalize;
use crate::server::App;
use crate::site::Mode;

#[derive(Deserialize, Serialize, Default)]
struct Payload {
    #[serde(default)]
    paths: Vec<PathReq>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct PathReq {
    path: String,
    #[serde(default, rename = "type", skip_serializing_if = "String::is_empty")]
    kind: String,
}

fn secret_ok(got: Option<&str>, want: &str) -> bool {
    let Some(got) = got else { return false };
    let (a, b) = (got.as_bytes(), want.as_bytes());
    if a.len() != b.len() || b.is_empty() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub async fn handle(app: &App, req: Request<Incoming>) -> Response {
    let path = req.uri().path().to_owned();
    let auth_call = path == host::LIMIT_PATH || path == host::CRYPTO_PATH;
    if path != "/__krate/internal/revalidate" && path != "/__krate/internal/image" && !auth_call {
        return body::status(StatusCode::NOT_FOUND);
    }
    let auth = req
        .headers()
        .get("x-krate-internal")
        .and_then(|v| v.to_str().ok());
    if !secret_ok(auth, &app.internal_secret) {
        return body::json(StatusCode::FORBIDDEN, &json!({ "error": "forbidden" }));
    }
    if req.method() != Method::POST {
        return body::json(
            StatusCode::METHOD_NOT_ALLOWED,
            &json!({ "error": "method not allowed" }),
        );
    }
    if auth_call {
        let Ok(b) = http_body_util::Limited::new(req.into_body(), 4 << 20)
            .collect()
            .await
        else {
            return body::status(StatusCode::PAYLOAD_TOO_LARGE);
        };
        let b = b.to_bytes();
        return if path == host::LIMIT_PATH {
            host::limit(app, &b).await
        } else {
            host::crypto(b).await
        };
    }
    if path == "/__krate/internal/image" {
        let Some(renderer) = app.image_renderer.clone() else {
            return body::status(StatusCode::NOT_IMPLEMENTED);
        };
        let bytes = match http_body_util::Limited::new(req.into_body(), 16 << 20)
            .collect()
            .await
        {
            Ok(c) => c.to_bytes(),
            Err(_) => {
                return body::text(
                    StatusCode::BAD_REQUEST,
                    "image spec too large or unreadable",
                );
            }
        };
        return match tokio::task::spawn_blocking(move || renderer(&bytes)).await {
            Ok(Ok(png)) => hyper::Response::builder()
                .status(StatusCode::OK)
                .header(hyper::header::CONTENT_TYPE, "image/png")
                .header(hyper::header::CACHE_CONTROL, "no-store")
                .body(body::Body::full(png))
                .unwrap_or_else(|_| body::status(StatusCode::INTERNAL_SERVER_ERROR)),
            Ok(Err(msg)) => body::text(StatusCode::BAD_REQUEST, &msg),
            Err(e) => body::text(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("image renderer panicked: {e}"),
            ),
        };
    }
    let bytes = match http_body_util::Limited::new(req.into_body(), 1 << 20)
        .collect()
        .await
    {
        Ok(c) => c.to_bytes(),
        Err(_) => return body::json(StatusCode::BAD_REQUEST, &json!({ "error": "bad body" })),
    };
    let payload: Payload = match serde_json::from_slice(&bytes) {
        Ok(p) => p,
        Err(e) => return body::json(StatusCode::BAD_REQUEST, &json!({ "error": e.to_string() })),
    };
    let out = apply(app, &payload).await;
    // Tell the other instances (best effort: the shared stores are purged
    // already; this clears what they keep in memory).
    if let Some(bus) = &app.bus
        && out["revalidated"].as_array().is_some_and(|r| !r.is_empty())
    {
        let msg = json!({ "origin": bus.instance, "paths": payload.paths, "tags": payload.tags });
        if let Err(e) = bus.publish(&msg.to_string()).await {
            krate_diag::errln!("  [krate] cluster revalidation not sent: {e}");
        }
    }
    body::json(StatusCode::OK, &out)
}

/// Applies another instance's revalidation; "*" (messages were lost)
/// drops everything this instance keeps in memory.
pub(crate) async fn on_cluster_message(app: &App, msg: &str) {
    #[derive(Deserialize)]
    struct Message {
        origin: String,
        #[serde(flatten)]
        payload: Payload,
    }
    let payload = if msg == "*" {
        Payload {
            paths: vec![PathReq {
                path: "/".into(),
                kind: "layout".into(),
            }],
            tags: Vec::new(),
        }
    } else {
        let Ok(m) = serde_json::from_str::<Message>(msg) else {
            return;
        };
        if app.bus.as_ref().is_some_and(|b| b.instance == m.origin) {
            return;
        }
        m.payload
    };
    apply(app, &payload).await;
}

async fn apply(app: &App, p: &Payload) -> serde_json::Value {
    let mut revalidated = Vec::new();
    let mut skipped = Vec::new();
    let mut data_tags: Vec<String> = p.tags.clone();
    let pages = app.site.pages();
    for pr in &p.paths {
        let path = normalize(&pr.path);
        let routes: Vec<String> = if pr.kind == "layout" {
            let prefix = if path == "/" {
                "/".to_owned()
            } else {
                format!("{path}/")
            };
            app.isr
                .invalidate(|e| e.path == path || e.path.starts_with(&prefix));
            pages
                .iter()
                .filter(|pg| {
                    let r = normalize(&pg.route);
                    r == path || r.starts_with(&prefix) || path == "/"
                })
                .map(|pg| pg.route.clone())
                .collect()
        } else if path.contains('[') {
            let route = pages
                .iter()
                .find(|pg| normalize(&pg.route) == path)
                .map(|pg| pg.route.clone());
            match route {
                Some(r) => {
                    app.isr.invalidate(|e| e.route == r);
                    vec![r]
                }
                None => Vec::new(),
            }
        } else {
            match app.site.page(&path) {
                Some((pg, _)) => {
                    if pg.mode == Mode::Isr {
                        app.isr.invalidate(|e| e.path == path);
                    }
                    vec![pg.route.clone()]
                }
                None => Vec::new(),
            }
        };
        if routes.is_empty() {
            let reason = if app.site.resolve(&path).is_some()
                || app.site.resolve(&format!("{path}/")).is_some()
            {
                "static page (prerendered at build time); rebuild to change it"
            } else {
                "no request-time page matches this path"
            };
            skipped.push(json!({ "target": pr.path, "reason": reason }));
            continue;
        }
        data_tags.extend(routes.iter().map(|r| format!("_krate_route:{r}")));
        revalidated.push(json!({ "target": pr.path, "kind": "path", "routes": routes }));
    }
    for tag in &p.tags {
        let routes = app.isr.invalidate(|e| e.tags.iter().any(|t| t == tag));
        let mut routes: Vec<String> = routes.into_iter().collect();
        routes.sort();
        revalidated.push(json!({ "target": tag, "kind": "tag", "routes": routes }));
    }
    if !data_tags.is_empty() {
        let body = json!({ "tags": data_tags });
        if let Some(sc) = app.sidecar.get()
            && let Err(e) = sc.post_json("/invalidate", &body).await
        {
            krate_diag::errln!("  [krate] invalidating the sidecar's data cache: {e}");
        }
        if let Some(engines) = app.engines.get() {
            engines.everywhere("/invalidate", &body).await;
        }
    }
    json!({ "revalidated": revalidated, "skipped": skipped })
}

#[cfg(test)]
mod tests {
    #[test]
    fn secret_compare() {
        assert!(super::secret_ok(Some("abc"), "abc"));
        assert!(!super::secret_ok(Some("abd"), "abc"));
        assert!(!super::secret_ok(Some("ab"), "abc"));
        assert!(!super::secret_ok(None, "abc"));
        assert!(!super::secret_ok(Some(""), ""));
    }
}
