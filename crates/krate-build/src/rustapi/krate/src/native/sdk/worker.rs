//! The programs that `native.workers` of the config declares.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::{Result, Value};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Start {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Starting,
    Running,
    Restarting,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worker {
    pub id: String,
    /// Its name in the config.
    pub name: String,
    pub state: State,
    /// 0 when no process runs.
    pub pid: u32,
    pub restarts: u32,
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub error: String,
}

/// A worker as the config declares it.
#[derive(Debug, Clone, Deserialize)]
pub struct Spec {
    pub name: String,
    pub runtime: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub autostart: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Started,
    Exit,
    Crash,
    Restarting,
    Stopped,
    Failed,
    /// The worker sent `data`.
    Message,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub error: String,
    pub attempt: Option<u32>,
    pub delay_ms: Option<u64>,
    #[serde(default)]
    pub data: Value,
}

/// Starts a worker by its name and gives the id of the process.
pub async fn start(name: &str, options: Start) -> Result<String> {
    call("krate/worker.start", (name, options)).await
}

pub async fn stop(id: &str) -> Result<()> {
    call("krate/worker.stop", (id,)).await
}

pub async fn list() -> Result<Vec<Worker>> {
    call("krate/worker.list", ()).await
}

pub async fn specs() -> Result<Vec<Spec>> {
    call("krate/worker.specs", ()).await
}

pub async fn post(id: &str, data: impl Serialize) -> Result<()> {
    call("krate/worker.post", (id, data)).await
}

/// What happens to one worker, or to all without an id, and what they send.
pub fn events(id: Option<&str>) -> Subscription<Event> {
    subscribe("krate/worker.events", (id,))
}
