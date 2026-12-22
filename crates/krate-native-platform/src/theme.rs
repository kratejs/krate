//! Whether the system is light or dark: the settings portal or GTK's own
//! settings on Linux, the defaults of the user on macOS, and the registry on
//! Windows.

use std::sync::Arc;

use serde::Serialize;

use crate::{AppHandle, Result};

#[cfg(target_os = "linux")]
use crate::linux::theme as os;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Appearance {
    pub dark: bool,
    pub high_contrast: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    System,
    Light,
    Dark,
}

impl Source {
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "" | "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn is_dark(self, system: Appearance) -> bool {
        match self {
            Self::System => system.dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

/// Runs on any thread and must not block.
pub type OnTheme = Arc<dyn Fn() + Send + Sync>;

pub struct Theme(os::Theme);

/// Tells of changes until it is dropped.
pub struct Watch(#[allow(dead_code)] Box<dyn Send + Sync>);

impl Theme {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(os::Theme::new())
    }

    pub fn available(&self, app: Option<&AppHandle>) -> bool {
        cfg!(target_os = "linux") || (cfg!(any(windows, target_os = "macos")) && app.is_some())
    }

    pub async fn read(&self, app: Option<&AppHandle>) -> Result<Appearance> {
        self.0.read(app).await
    }

    /// Tells when it may have changed. Windows and macOS tell of it as
    /// [`crate::Event::ThemeChanged`] instead.
    pub async fn watch(&self, on_change: OnTheme) -> Watch {
        Watch(self.0.watch(on_change).await)
    }
}

#[cfg(not(target_os = "linux"))]
mod os {
    use super::{AppHandle, Appearance, OnTheme, Result};
    use crate::Error;

    pub struct Theme;

    impl Theme {
        pub fn new() -> Self {
            Self
        }

        pub async fn read(&self, app: Option<&AppHandle>) -> Result<Appearance> {
            let app = app.ok_or_else(|| Error::Unsupported("the theme without a window".into()))?;
            app.call(|d| d.appearance()).await?
        }

        pub async fn watch(&self, _: OnTheme) -> Box<dyn Send + Sync> {
            Box::new(())
        }
    }
}
