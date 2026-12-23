//! The battery, sleep and whether somebody is there.

use serde::Deserialize;

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub on_battery: bool,
    /// Without input. -1 when it is not known.
    pub idle_seconds: f64,
    pub locked: bool,
}

pub async fn state() -> Result<State> {
    call("krate/power.state", ()).await
}

/// The seconds without input. -1 when that is not known.
pub async fn idle_time() -> Result<f64> {
    call("krate/power.idleTime", ()).await
}

/// After how many seconds without input [`events`] tells of it. 0 is never.
pub async fn set_idle_threshold(seconds: f64) -> Result<()> {
    call("krate/power.setIdleThreshold", (seconds,)).await
}

/// Keeps the machine awake, and the display too when that is asked. Gives the
/// id for [`allow_sleep`].
pub async fn prevent_sleep(reason: &str, display: bool) -> Result<String> {
    call("krate/power.preventSleep", (reason, display)).await
}

pub async fn allow_sleep(id: &str) -> Result<()> {
    call("krate/power.allowSleep", (id,)).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Suspend,
    Resume,
    Lock,
    Unlock,
    Ac,
    Battery,
    Idle,
    Active,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    pub kind: Kind,
}

pub fn events() -> Subscription<Event> {
    subscribe("krate/power.events", ())
}
