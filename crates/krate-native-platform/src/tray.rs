//! The icon of the app in the system tray, the menu bar of macOS or the
//! notification area of Windows.

use std::sync::Arc;

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::menu::MenuItem;
use crate::notify::Sender;
use crate::{AppHandle, Result, Stopped};

#[cfg(target_os = "linux")]
use crate::linux::tray as os;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayIcon {
    pub title: String,
    pub tooltip: String,
    /// Empty for no image.
    pub png: Bytes,
    pub menu: Vec<MenuItem>,
    /// What it is called without a title and a tooltip: the app. [`Tray`]
    /// fills it in.
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrayEventKind {
    Click,
    DoubleClick,
    MiddleClick,
    RightClick,
    /// An item of the menu was chosen.
    Menu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrayEvent {
    pub kind: TrayEventKind,
    /// The menu item.
    pub id: String,
}

impl TrayEvent {
    pub fn menu(id: impl Into<String>) -> Self {
        Self {
            kind: TrayEventKind::Menu,
            id: id.into(),
        }
    }
}

impl From<TrayEventKind> for TrayEvent {
    fn from(kind: TrayEventKind) -> Self {
        Self {
            kind,
            id: String::new(),
        }
    }
}

impl TrayIcon {
    /// The title and the tooltip, of which neither is empty: a screen reader
    /// calls the icon by them.
    pub fn labels(&self) -> (&str, &str) {
        match (self.title.trim(), self.tooltip.trim()) {
            ("", "") => (&self.name, &self.name),
            ("", tip) => (tip, tip),
            (title, "") => (title, title),
            both => both,
        }
    }
}

/// Runs on any thread and must not block.
pub type OnTray = Arc<dyn Fn(TrayEvent) + Send + Sync>;

/// The one tray icon of an app. What happens to it is told as
/// [`crate::Event::Tray`], or to the function given here when the icon needs
/// no main thread, as over the bus of a Linux desktop.
pub struct Tray {
    name: String,
    os: os::Tray,
}

impl Tray {
    pub fn new(app: Sender, on_event: OnTray) -> Self {
        Self {
            name: app.name.clone(),
            os: os::Tray::new(app, on_event),
        }
    }

    /// Whether there is a place for the icon.
    pub async fn available(&self, app: Option<&AppHandle>) -> bool {
        self.os.available(app).await
    }

    /// Shows or changes the icon. `None` takes it away.
    pub async fn set(&self, app: Option<&AppHandle>, mut icon: Option<TrayIcon>) -> Result<()> {
        if let Some(icon) = &mut icon {
            icon.name.clone_from(&self.name);
        }
        self.os.set(app, icon).await
    }
}

/// Shows the icon with the toolkit of the app.
pub(crate) async fn on_main(app: &AppHandle, icon: Option<TrayIcon>) -> Result<()> {
    app.call(move |d| d.set_tray(icon))
        .await
        .map_err(|e: Stopped| crate::Error::from(e))?
}

#[cfg(not(target_os = "linux"))]
mod os {
    use super::{AppHandle, OnTray, Result, Sender, TrayIcon, on_main};
    use crate::Error;

    pub struct Tray;

    impl Tray {
        pub fn new(_: Sender, _: OnTray) -> Self {
            Self
        }

        pub async fn available(&self, app: Option<&AppHandle>) -> bool {
            cfg!(any(windows, target_os = "macos")) && app.is_some()
        }

        pub async fn set(&self, app: Option<&AppHandle>, icon: Option<TrayIcon>) -> Result<()> {
            match app {
                Some(app) => on_main(app, icon).await,
                None if icon.is_none() => Ok(()),
                None => Err(Error::Unsupported("a tray icon without a window".into())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_always_has_a_name() {
        let labels = |title: &str, tooltip: &str| {
            let icon = TrayIcon {
                title: title.into(),
                tooltip: tooltip.into(),
                name: "App".into(),
                ..TrayIcon::default()
            };
            let (title, tooltip) = icon.labels();
            format!("{title}|{tooltip}")
        };
        assert_eq!(labels("", " "), "App|App");
        assert_eq!(labels("T", ""), "T|T");
        assert_eq!(labels("", "tip"), "tip|tip");
        assert_eq!(labels("T", "tip"), "T|tip");
    }

    #[test]
    fn events_as_pages_see_them() {
        let json = |e: TrayEvent| serde_json::to_string(&e).expect("json");
        assert_eq!(
            json(TrayEventKind::MiddleClick.into()),
            r#"{"kind":"middle-click","id":""}"#
        );
        assert_eq!(json(TrayEvent::menu("a")), r#"{"kind":"menu","id":"a"}"#);
    }
}
