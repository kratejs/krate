//! The menu of the app and menus that pop up.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Normal,
    Check,
    Radio,
    Separator,
    Submenu,
}

impl Serialize for Kind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_u8(*self as u8)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Item {
    /// Names the item in [`events`].
    pub id: String,
    /// `&` marks the letter that chooses it.
    pub label: String,
    pub kind: Kind,
    /// Such as `CmdOrCtrl+Shift+S`.
    pub accelerator: String,
    pub disabled: bool,
    pub checked: bool,
    pub submenu: Vec<Item>,
}

impl Item {
    pub fn new(id: &str, label: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            ..Self::default()
        }
    }

    pub fn separator() -> Self {
        Self {
            kind: Kind::Separator,
            ..Self::default()
        }
    }

    pub fn submenu(label: &str, submenu: Vec<Item>) -> Self {
        Self {
            label: label.into(),
            kind: Kind::Submenu,
            submenu,
            ..Self::default()
        }
    }
}

/// Sets the menu of the app.
pub async fn set_app(items: &[Item]) -> Result<()> {
    call("krate/menu.setApp", (items,)).await
}

/// Shows a menu in a window, at the pointer without a place.
pub async fn popup(window: &str, items: &[Item], at: Option<(i32, i32)>) -> Result<()> {
    let (x, y) = at.unwrap_or((-1, -1));
    call("krate/menu.popup", (window, x, y, items)).await
}

#[derive(Debug, Clone, Deserialize)]
pub struct Clicked {
    pub id: String,
    /// The window it belongs to. Empty for the tray.
    pub window: String,
    pub checked: bool,
}

/// The clicks on items of every menu.
pub fn events() -> Subscription<Clicked> {
    subscribe("krate/menu.events", ())
}
