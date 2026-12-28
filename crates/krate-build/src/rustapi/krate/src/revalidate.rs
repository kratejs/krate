use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{Error, Result};

/// What a revalidation did.
#[derive(Clone, Debug, Default, Deserialize)]
#[non_exhaustive]
pub struct Revalidated {
    #[serde(default)]
    pub revalidated: Vec<Target>,
    /// Pages that are static, unknown routes, and why.
    #[serde(default)]
    pub skipped: Vec<Skipped>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[non_exhaustive]
pub struct Target {
    pub target: String,
    /// `path` or `tag`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub routes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[non_exhaustive]
pub struct Skipped {
    pub target: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Serialize)]
struct PathRequest<'a> {
    path: &'a str,
    r#type: &'static str,
}

/// Drops the cached render of a page, like `revalidatePath` in JavaScript.
/// The page is fresh for every request after this returns.
pub async fn revalidate_path(path: &str) -> Result<Revalidated> {
    send(
        &[PathRequest {
            path,
            r#type: "page",
        }],
        &[],
    )
    .await
}

/// Drops the cached render of every page under `path`.
pub async fn revalidate_layout(path: &str) -> Result<Revalidated> {
    let paths = [PathRequest {
        path,
        r#type: "layout",
    }];
    send(&paths, &[]).await
}

/// Drops every page and cached value that read `tag`.
pub async fn revalidate_tag(tag: &str) -> Result<Revalidated> {
    send(&[], &[tag]).await
}

/// Several pages and tags at once.
pub async fn revalidate(paths: &[&str], tags: &[&str]) -> Result<Revalidated> {
    let paths: Vec<_> = paths
        .iter()
        .map(|path| PathRequest {
            path,
            r#type: "page",
        })
        .collect();
    send(&paths, tags).await
}

async fn send(paths: &[PathRequest<'_>], tags: &[&str]) -> Result<Revalidated> {
    if let Some(p) = paths.iter().find(|p| !p.path.starts_with('/')) {
        return Err(Error::internal(format!(
            "a path to revalidate starts with \"/\", got {:?}",
            p.path
        )));
    }
    if tags.contains(&"") {
        return Err(Error::internal("a tag to revalidate is empty"));
    }
    let (Ok(host), Ok(secret)) = (
        std::env::var("KRATE_HOST_URL"),
        std::env::var("KRATE_INTERNAL_SECRET"),
    ) else {
        return Err(Error::internal(
            "revalidation needs the Krate server: call it from a route krate serves",
        ));
    };
    let addr = host.trim_start_matches("http://").trim_end_matches('/');
    let body = serde_json::json!({ "paths": paths, "tags": tags }).to_string();
    let reply = tokio::time::timeout(Duration::from_secs(30), post(addr, &secret, &body))
        .await
        .map_err(|_| Error::internal("the revalidation took over 30 s"))?
        .map_err(|e| Error::internal(format!("the revalidation failed: {e}")))?;
    let (head, body) = reply.split_once("\r\n\r\n").unwrap_or((&reply, ""));
    if head.split(' ').nth(1) != Some("200") {
        return Err(Error::internal(format!(
            "the revalidation was refused: {} {body}",
            head.lines().next().unwrap_or("")
        )));
    }
    let done: Revalidated = serde_json::from_str(body)?;
    for s in &done.skipped {
        eprintln!("  [krate] {} was not revalidated: {}", s.target, s.reason);
    }
    Ok(done)
}

/// The host answers with one whole body and closes the connection.
async fn post(addr: &str, secret: &str, body: &str) -> std::io::Result<String> {
    let mut s = TcpStream::connect(addr).await?;
    let request = format!(
        "POST /__krate/internal/revalidate HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\ncontent-type: application/json\r\nx-krate-internal: {secret}\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(request.as_bytes()).await?;
    let mut reply = String::new();
    s.read_to_string(&mut reply).await?;
    Ok(reply)
}
