//! Keys that the app gets while another one is in front.

use serde::Deserialize;

use super::{Subscription, call, subscribe};
use crate::Result;

/// Takes keys such as `CmdOrCtrl+Shift+K`. `handle` names them in [`events`].
pub async fn register(handle: &str, accelerator: &str) -> Result<()> {
    call("krate/shortcut.register", (handle, accelerator)).await
}

pub async fn unregister(handle: &str) -> Result<()> {
    call("krate/shortcut.unregister", (handle,)).await
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pressed {
    /// The handle.
    pub id: String,
}

pub fn events() -> Subscription<Pressed> {
    subscribe("krate/shortcut.events", ())
}
