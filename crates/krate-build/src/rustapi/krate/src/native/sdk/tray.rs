//! The icon of the app in the tray.

use serde::{Deserialize, Serialize};

use super::menu::Item;
use super::{Subscription, call, subscribe};
use crate::{Bytes, Result};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Tray {
    pub title: String,
    pub tooltip: String,
    /// A PNG. Without one it is the icon of the app.
    pub icon: Option<Bytes>,
    pub menu: Vec<Item>,
}

/// Shows the icon, or changes it.
pub async fn set(tray: Tray) -> Result<()> {
    call("krate/tray.set", (tray,)).await
}

pub async fn remove() -> Result<()> {
    call("krate/tray.remove", ()).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Click,
    DoubleClick,
    MiddleClick,
    RightClick,
    /// An item of its menu was chosen.
    Menu,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    pub kind: Kind,
    /// The item of the menu.
    pub id: String,
}

pub fn events() -> Subscription<Event> {
    subscribe("krate/tray.events", ())
}
