//! The displays.

use serde::Deserialize;

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// What docks, taskbars and menu bars leave free.
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: i32,
    pub work_height: i32,
    pub scale: f64,
    pub primary: bool,
    /// 0 when it is not known.
    pub refresh_hz: f64,
}

pub async fn list() -> Result<Vec<Display>> {
    call("krate/screen.list", ()).await
}

pub async fn primary() -> Result<Display> {
    call("krate/screen.primary", ()).await
}

/// The display that a window is on.
pub async fn of_window(window: &str) -> Result<Display> {
    call("krate/screen.ofWindow", (window,)).await
}

pub async fn center_window(window: &str) -> Result<()> {
    call("krate/screen.centerWindow", (window,)).await
}

#[derive(Debug, Clone, Deserialize)]
pub struct Changed {
    pub displays: Vec<Display>,
}

/// Displays that came, went or changed.
pub fn events() -> Subscription<Changed> {
    subscribe("krate/screen.events", ())
}
