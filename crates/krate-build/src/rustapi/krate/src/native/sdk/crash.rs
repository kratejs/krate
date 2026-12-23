//! Reports of crashes. They stay on the machine.

use serde::Deserialize;

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Deserialize)]
pub struct Summary {
    pub id: String,
    /// `panic`, `fatal` or `webview`.
    pub kind: String,
    /// RFC 3339.
    pub time: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub id: String,
    pub kind: String,
    pub time: String,
    pub reason: String,
    pub app_id: String,
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub os_version: String,
    pub shell_version: String,
    /// `shell`, `host` or `webview`.
    pub process: String,
    pub window: String,
    pub view: String,
    pub stack: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Crashed {
    pub kind: String,
    pub reason: String,
    pub window: String,
    pub view: String,
    pub report_id: String,
    pub reloaded: bool,
}

/// The newest first.
pub async fn list() -> Result<Vec<Summary>> {
    call("krate/crash.list", ()).await
}

pub async fn read(id: &str) -> Result<Report> {
    call("krate/crash.read", (id,)).await
}

pub async fn delete(id: &str) -> Result<()> {
    call("krate/crash.delete", (id,)).await
}

/// Whether a page that crashed is loaded again.
pub async fn set_auto_reload(on: bool) -> Result<()> {
    call("krate/crash.setAutoReload", (on,)).await
}

pub fn events() -> Subscription<Crashed> {
    subscribe("krate/crash.events", ())
}
