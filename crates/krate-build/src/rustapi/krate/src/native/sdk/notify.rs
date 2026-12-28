//! Notifications of the desktop.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::Result;

/// A button of a notification.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Action {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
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
    /// How long to show it. 0 leaves that to the system.
    pub timeout_ms: i64,
    pub silent: bool,
}

pub async fn send(notification: Notification) -> Result<()> {
    call("krate/notify.send", (notification,)).await
}

/// Shows a title and a text.
pub async fn show(title: &str, body: &str) -> Result<()> {
    let notification = Notification {
        title: title.into(),
        body: body.into(),
        urgency: 1,
        ..Notification::default()
    };
    send(notification).await
}

pub async fn close(id: &str) -> Result<()> {
    call("krate/notify.close", (id,)).await
}

#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    pub id: String,
    /// The button, or empty for a click on the notification itself.
    pub action: String,
    /// It went away without an action.
    pub closed: bool,
}

pub fn events() -> Subscription<Event> {
    subscribe("krate/notify.events", ())
}
