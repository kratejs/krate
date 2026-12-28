//! Notifications of the desktop: the notification service or the portal on
//! Linux, UserNotifications on macOS and toasts on Windows. They need no
//! window and no app.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::Result;

#[cfg(target_os = "linux")]
use crate::linux::notify as os;
#[cfg(target_os = "macos")]
use crate::mac::notify as os;
#[cfg(windows)]
use crate::win::notify as os;

/// Who sends the notifications.
#[derive(Debug, Clone)]
pub struct Sender {
    pub id: String,
    /// The name the user sees.
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Notification {
    /// The same id again replaces the notification. Events carry it.
    pub id: String,
    pub title: String,
    pub body: String,
    /// A name of the icon theme or an absolute path.
    pub icon: String,
    pub actions: Vec<Action>,
    /// 0 is low, 1 normal and 2 critical.
    pub urgency: i64,
    /// How long to show it. 0 leaves that to the system, and a negative time
    /// has no end.
    pub timeout_ms: i64,
    pub silent: bool,
}

/// A button.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Action {
    pub id: String,
    pub label: String,
}

/// What the user did with a notification.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct NotifyEvent {
    pub id: String,
    /// The button, or nothing for a click on the notification itself.
    pub action: String,
    /// It went away without an action.
    pub closed: bool,
}

/// Runs on any thread and must not block.
pub type OnNotify = Arc<dyn Fn(NotifyEvent) + Send + Sync>;

impl Notification {
    /// Checks a notification of the app. A button without a label is called
    /// by its id, because a screen reader has to say something.
    pub fn validate(&mut self) -> std::result::Result<(), String> {
        if self.title.is_empty() {
            return Err("title is required".into());
        }
        for action in &mut self.actions {
            if action.id.is_empty() {
                return Err("notification action needs an id".into());
            }
            if action.label.trim().is_empty() {
                action.label.clone_from(&action.id);
            }
        }
        Ok(())
    }
}

/// Sends the notifications of an app.
pub struct Notifier(os::Notifier);

impl Notifier {
    /// Create it before the app runs: a click may have started it.
    pub fn new(sender: Sender, on_event: OnNotify) -> Self {
        Self(os::Notifier::new(sender, on_event))
    }

    /// Whether notifications can be shown here at all.
    pub async fn available(&self) -> bool {
        self.0.available().await
    }

    /// Shows a notification. This may wait for the user to allow it.
    pub async fn send(&self, notification: Notification) -> Result<()> {
        self.0.send(notification).await
    }

    /// Takes a notification back. One that is gone already is fine.
    pub async fn close(&self, id: &str) -> Result<()> {
        self.0.close(id).await
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod os {
    use super::{Notification, OnNotify, Result, Sender};
    use crate::Error;

    pub struct Notifier;

    fn none() -> Error {
        Error::Unsupported("a notification".into())
    }

    impl Notifier {
        pub fn new(_: Sender, _: OnNotify) -> Self {
            Self
        }

        pub async fn available(&self) -> bool {
            false
        }

        pub async fn send(&self, _: Notification) -> Result<()> {
            Err(none())
        }

        pub async fn close(&self, _: &str) -> Result<()> {
            Err(none())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_are_checked() {
        let action = |id: &str, label: &str| Action {
            id: id.into(),
            label: label.into(),
        };
        let mut n = Notification::default();
        assert_eq!(n.validate(), Err("title is required".into()));
        n.title = "T".into();
        n.actions = vec![action("open", "Open"), action("later", " ")];
        assert_eq!(n.validate(), Ok(()));
        assert_eq!(n.actions[1].label, "later");
        n.actions.push(action("", "x"));
        assert!(n.validate().is_err());
    }
}
