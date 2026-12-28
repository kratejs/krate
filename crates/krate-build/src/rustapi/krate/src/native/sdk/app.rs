//! The app as a whole.

use serde::Deserialize;

use super::{Subscription, call, subscribe};
use crate::Result;

/// Ends the app.
pub async fn quit() -> Result<()> {
    call("krate/app.quit", ()).await
}

/// Ends the app and starts it again.
pub async fn relaunch() -> Result<()> {
    call("krate/app.relaunch", ()).await
}

/// Whether this system has something, such as `tray` or `badge`.
pub async fn supports(capability: &str) -> Result<bool> {
    call("krate/app.supports", (capability,)).await
}

/// The files that the app was opened with.
pub async fn opened_files() -> Result<Vec<String>> {
    call("krate/app.openedFiles", ()).await
}

/// Another start of an app that has one instance.
#[derive(Debug, Clone, Deserialize)]
pub struct Launch {
    pub args: Vec<String>,
    /// The directory it was started in.
    pub dir: String,
    /// The arguments that are links, such as `myapp://task/7`.
    pub urls: Vec<String>,
}

pub fn events() -> Subscription<Launch> {
    subscribe("krate/app.events", ())
}

/// Files that the running app is asked to open.
#[derive(Debug, Clone, Deserialize)]
pub struct Opened {
    pub paths: Vec<String>,
    /// The place of the first one in [`opened_files`].
    pub index: usize,
    /// `second-instance` or `system`.
    pub source: String,
}

pub fn open_file_events() -> Subscription<Opened> {
    subscribe("krate/app.openFileEvents", ())
}
