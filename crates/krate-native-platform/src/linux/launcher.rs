//! `com.canonical.Unity.LauncherEntry`: a signal with what the launcher shows
//! on the icon of an app, which it knows by its desktop file.

use std::collections::HashMap;

use tokio::sync::Mutex;
use zbus::Connection;
use zbus::zvariant::Value;

use super::bus;
use crate::badge::{BadgeChange, Progress};
use crate::{AppHandle, Error, Result};

const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

pub struct Badge {
    uri: String,
    /// Kept: a launcher forgets what a program said that left the bus.
    bus: Mutex<Option<Connection>>,
}

/// The object libunity would use: a hash of the address (FNV-1a).
fn path(uri: &str) -> String {
    let hash = uri.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("/com/canonical/unity/launcherentry/{hash}")
}

/// Only what changes; the launcher keeps the rest.
fn properties(change: &BadgeChange) -> Result<HashMap<&'static str, Value<'static>>> {
    Ok(match change {
        BadgeChange::Text(text) => {
            let count = match text.as_str() {
                "" => 0,
                text => text.parse().ok().filter(|n| *n >= 0).ok_or_else(|| {
                    Error::Unsupported(format!("the badge {text:?}, which is no number,"))
                })?,
            };
            HashMap::from([
                ("count", Value::I64(count)),
                ("count-visible", Value::Bool(count > 0)),
            ])
        }
        BadgeChange::Progress(progress) => HashMap::from([
            ("progress", Value::F64(progress.value)),
            (
                "progress-visible",
                Value::Bool(Progress::has_value(progress)),
            ),
        ]),
        BadgeChange::Urgent(on) => HashMap::from([("urgent", Value::Bool(*on))]),
    })
}

impl Badge {
    pub fn new(app_id: &str) -> Self {
        let id = if app_id.is_empty() { "krate" } else { app_id };
        Self {
            uri: format!("application://{id}.desktop"),
            bus: Mutex::default(),
        }
    }

    async fn bus(&self) -> Result<Connection> {
        let mut held = self.bus.lock().await;
        if let Some(bus) = &*held {
            return Ok(bus.clone());
        }
        let bus = bus::session("a badge on the app icon").await?;
        Ok(held.insert(bus).clone())
    }

    /// Whether a launcher listens cannot be known.
    pub async fn available(&self, _: Option<&AppHandle>) -> bool {
        self.bus().await.is_ok()
    }

    pub async fn change(&self, _: Option<&AppHandle>, change: BadgeChange) -> Result<()> {
        let body = (&self.uri, properties(&change)?);
        let bus = self.bus().await?;
        let sent = bus.emit_signal(None::<&str>, path(&self.uri), INTERFACE, "Update", &body);
        if let Err(e) = sent.await {
            // The next change tries a new connection.
            self.bus.lock().await.take();
            return Err(Error::failed(format!("telling the launcher: {e}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::StreamExt;
    use zbus::zvariant::OwnedValue;

    use super::*;

    #[test]
    fn a_launcher_shows_numbers() {
        // What Go's version, and so a pinned launcher, has for the same app.
        assert_eq!(path(""), "/com/canonical/unity/launcherentry/2166136261");
        assert_eq!(path("a"), "/com/canonical/unity/launcherentry/3826002220");
        for bad in ["new", "-1", "1.5"] {
            let e = properties(&BadgeChange::Text(bad.into())).expect_err(bad);
            assert!(matches!(e, Error::Unsupported(_)), "{bad}: {e:?}");
        }
        let none = properties(&BadgeChange::Text(String::new())).expect("no badge");
        assert_eq!(none["count-visible"], Value::Bool(false));
    }

    /// Plays the launcher, so it only runs on a bus made for it.
    #[tokio::test]
    async fn a_launcher_hears_of_changes() {
        if std::env::var("KRATE_TEST_BUS").as_deref() != Ok("1") {
            eprintln!("skipped: set KRATE_TEST_BUS=1 on a private session bus");
            return;
        }
        let launcher = Connection::session().await.expect("a bus");
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(INTERFACE)
            .expect("an interface")
            .build();
        let mut heard = zbus::MessageStream::for_match_rule(rule, &launcher, None)
            .await
            .expect("listening");
        let badge = Badge::new("a.b");
        let progress = Progress::new("normal", 0.25).expect("progress");
        for (change, name, value) in [
            (BadgeChange::Text("3".into()), "count", Value::I64(3)),
            (
                BadgeChange::Progress(progress),
                "progress",
                Value::F64(0.25),
            ),
            (BadgeChange::Urgent(true), "urgent", Value::Bool(true)),
        ] {
            badge.change(None, change).await.expect("sent");
            let next = tokio::time::timeout(Duration::from_secs(120), heard.next()).await;
            let message = next.expect("in time").expect("open").expect("a signal");
            let body = message.body();
            let (uri, all): (String, HashMap<String, OwnedValue>) =
                body.deserialize().expect("the arguments");
            assert_eq!(uri, "application://a.b.desktop");
            assert_eq!(*all[name], value);
        }
    }
}
