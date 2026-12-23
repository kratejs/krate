//! The debugging protocol of the engine, for tests. `native.automation` in the
//! config turns it on.

use serde::Deserialize;
use serde::Serialize;

use super::{Subscription, call, subscribe};
use crate::{Result, Value};

#[derive(Debug, Clone, Deserialize)]
pub struct Endpoint {
    pub enabled: bool,
    pub kind: String,
    pub url: String,
    pub port: u16,
    /// [`cdp`] works here.
    pub cdp: bool,
}

pub async fn endpoint() -> Result<Endpoint> {
    call("krate/automation.endpoint", ()).await
}

/// Calls a method of the protocol, such as `Runtime.evaluate`.
pub async fn cdp(method: &str, params: impl Serialize, view: Option<&str>) -> Result<Value> {
    call("krate/automation.cdp", (method, params, view)).await
}

pub fn cdp_events(event: &str, view: Option<&str>) -> Subscription<Value> {
    subscribe("krate/automation.cdpEvents", (event, view))
}
