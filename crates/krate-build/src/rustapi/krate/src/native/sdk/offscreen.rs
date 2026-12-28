//! Windows that nobody sees, for pictures of a page.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::{Bytes, Result};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Open {
    /// The page, such as `/chart`.
    pub path: String,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Png,
    /// Four bytes for each pixel.
    Bgra,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capture {
    pub format: Format,
    pub full_document: bool,
    /// Pictures in a second, for [`frames`].
    pub fps: f64,
    /// 0 has no end.
    pub max_frames: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub seq: u64,
    pub time_ms: u64,
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// How many were left out before this one.
    pub dropped: u64,
    pub data: Bytes,
}

/// Opens a window that is not shown, and gives its id. `window::close` ends it.
pub async fn open(options: Open) -> Result<String> {
    call("krate/offscreen.open", (options,)).await
}

pub async fn capture(window: &str, options: Capture) -> Result<Frame> {
    call("krate/offscreen.capture", (window, options)).await
}

pub fn frames(window: &str, options: Capture) -> Subscription<Frame> {
    subscribe("krate/offscreen.frames", (window, options))
}
