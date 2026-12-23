//! The cookies and other data of pages. An empty address is the app itself, which
//! has none on systems whose engine keeps them for web addresses only (Linux).

use serde::{Deserialize, Serialize};

use super::call;
use crate::Result;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    /// Milliseconds since 1970. Without it the cookie goes with the session.
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
    /// `none`, `lax` or `strict`, or empty.
    pub same_site: String,
}

/// What to clear. Everything when nothing is chosen.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Clear {
    pub cookies: bool,
    pub cache: bool,
    pub storage: bool,
}

pub async fn list(url: &str) -> Result<Vec<Cookie>> {
    call("krate/cookies.list", (url,)).await
}

pub async fn get(url: &str, name: &str) -> Result<Option<Cookie>> {
    call("krate/cookies.get", (name, url)).await
}

pub async fn set(url: &str, cookie: Cookie) -> Result<()> {
    call("krate/cookies.set", (cookie, url)).await
}

pub async fn delete(url: &str, name: &str) -> Result<()> {
    call("krate/cookies.delete", (name, url)).await
}

pub async fn clear_site_data(what: Clear) -> Result<()> {
    call("krate/cookies.clearSiteData", (what,)).await
}
