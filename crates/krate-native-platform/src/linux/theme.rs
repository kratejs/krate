//! The settings of the desktop. GTK 3 does not read them from the portal by
//! itself.

use std::path::PathBuf;

use futures_util::StreamExt;
use tokio::sync::Mutex;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, Proxy};

use super::{bus, portal};
use crate::theme::{Appearance, OnTheme};
use crate::{AppHandle, Error, Result};

const SETTINGS: &str = "org.freedesktop.portal.Settings";
const SPACE: &str = "org.freedesktop.appearance";

pub struct Theme(Mutex<Option<Connection>>);

/// `Read` wraps its answer twice.
fn number(value: &Value<'_>) -> Option<u32> {
    match value {
        Value::Value(inner) => number(inner),
        Value::U32(n) => Some(*n),
        _ => None,
    }
}

/// The theme of GTK and whether it shall be dark, from `settings.ini`.
fn parse(ini: &str) -> (&str, bool) {
    let (mut ours, mut theme, mut dark) = (false, "", false);
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            ours = line == "[Settings]";
        } else if let Some((key, value)) = line.split_once('=').filter(|_| ours) {
            match key.trim() {
                "gtk-theme-name" => theme = value.trim(),
                "gtk-application-prefer-dark-theme" => {
                    dark = matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true");
                }
                _ => {}
            }
        }
    }
    (theme, dark)
}

fn named(theme: &str, dark: bool) -> Appearance {
    let theme = theme.to_lowercase();
    Appearance {
        dark: dark || theme.contains("dark"),
        high_contrast: theme.starts_with("highcontrast"),
    }
}

/// What GTK would use without a portal.
fn from_gtk() -> Appearance {
    let set = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    if let Some(theme) = set("GTK_THEME") {
        return named(&theme, false);
    }
    let config = set("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = config.or_else(|| Some(PathBuf::from(set("HOME")?).join(".config")));
    let ini = config.and_then(|c| std::fs::read_to_string(c.join("gtk-3.0/settings.ini")).ok());
    let ini = ini.unwrap_or_default();
    let (theme, dark) = parse(&ini);
    named(theme, dark)
}

impl Theme {
    pub fn new() -> Self {
        Self(Mutex::default())
    }

    async fn bus(&self) -> Result<Connection> {
        let mut held = self.0.lock().await;
        if let Some(bus) = held.as_ref().filter(|c| !c.is_closed()) {
            return Ok(bus.clone());
        }
        let bus = bus::session("the theme of the desktop").await?;
        Ok(held.insert(bus).clone())
    }

    async fn ask(&self) -> Result<Appearance> {
        let failed = |e: zbus::Error| Error::failed(format!("the settings portal: {e}"));
        let bus = self.bus().await?;
        bus::in_time("the settings portal", async {
            let settings = Proxy::new(&bus, portal::NAME, portal::PATH, SETTINGS).await;
            let settings = settings.map_err(failed)?;
            let read = async |key| {
                let value: OwnedValue = settings.call("Read", &(SPACE, key)).await?;
                zbus::Result::Ok(number(&value))
            };
            // 1 is dark, 2 light, 0 no wish.
            let scheme = read("color-scheme").await.map_err(failed)?;
            Ok(Appearance {
                dark: scheme == Some(1),
                // Newer than the other one.
                high_contrast: matches!(read("contrast").await, Ok(Some(1))),
            })
        })
        .await
    }

    pub async fn read(&self, _: Option<&AppHandle>) -> Result<Appearance> {
        Ok(self.ask().await.unwrap_or_else(|_| from_gtk()))
    }

    pub async fn watch(&self, on_change: OnTheme) -> Box<dyn Send + Sync> {
        let mut tasks = tokio::task::JoinSet::new();
        let heard = async {
            let bus = self.bus().await.ok()?;
            let settings = Proxy::new(&bus, portal::NAME, portal::PATH, SETTINGS).await;
            let changed = settings.ok()?.receive_signal("SettingChanged").await;
            changed.ok()
        };
        // Without a portal nothing changes while the app runs.
        if let Some(mut changed) = heard.await {
            tasks.spawn(async move {
                while let Some(signal) = changed.next().await {
                    let body = signal.body();
                    let what = body.deserialize::<(String, String, Value<'_>)>();
                    if what.is_ok_and(|(space, ..)| space == SPACE) {
                        on_change();
                    }
                }
            });
        }
        Box::new(std::sync::Mutex::new(tasks))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use tokio::sync::mpsc;
    use zbus::fdo;

    use super::*;

    #[test]
    fn settings_of_gtk() {
        let ini = "gtk-theme-name=No\n[Settings]\n gtk-theme-name = Adwaita-dark \n\
                   gtk-application-prefer-dark-theme=0\n[Other]\ngtk-theme-name=No";
        assert_eq!(parse(ini), ("Adwaita-dark", false));
        assert_eq!(
            parse("[Settings]\r\ngtk-application-prefer-dark-theme=TRUE\r\n"),
            ("", true)
        );
        let is = |theme, dark| {
            let a = named(theme, dark);
            (a.dark, a.high_contrast)
        };
        assert_eq!(is("Adwaita:dark", false), (true, false));
        assert_eq!(is("HighContrastInverse", false), (false, true));
        assert_eq!(is("Adwaita", true), (true, false));
        assert_eq!(is("", false), (false, false));
    }

    struct Settings(Arc<AtomicU32>);

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Settings {
        fn read(&self, space: String, key: String) -> fdo::Result<Value<'static>> {
            match (&*space, &*key) {
                (SPACE, "color-scheme") => {
                    let scheme = Value::U32(self.0.load(Ordering::Relaxed));
                    Ok(Value::Value(Box::new(scheme)))
                }
                _ => Err(fdo::Error::Failed("no such setting".into())),
            }
        }
    }

    /// Plays the portal, so it only runs on a bus made for it.
    #[tokio::test]
    async fn the_portal_tells_of_the_theme() {
        if std::env::var("KRATE_TEST_BUS").as_deref() != Ok("1") {
            eprintln!("skipped: set KRATE_TEST_BUS=1 on a private session bus");
            return;
        }
        let _turn = bus::PORTAL_TURN.lock().await;
        let theme = Theme::new();
        assert!(theme.ask().await.is_err(), "no portal");

        let scheme = Arc::new(AtomicU32::new(1));
        let desktop = Connection::session().await.expect("a bus");
        let objects = desktop.object_server();
        let served = objects.at(portal::PATH, Settings(scheme.clone())).await;
        served.expect("served");
        desktop.request_name(portal::NAME).await.expect("the name");
        let dark = theme.read(None).await.expect("an answer");
        assert_eq!((dark.dark, dark.high_contrast), (true, false));

        let (tx, mut heard) = mpsc::unbounded_channel();
        let watch = theme
            .watch(Arc::new(move || {
                let _ = tx.send(());
            }))
            .await;
        scheme.store(2, Ordering::Relaxed);
        for space in ["org.gnome.desktop.interface", SPACE] {
            let what = (space, "color-scheme", Value::U32(2));
            let path = portal::PATH;
            let sent = desktop.emit_signal(None::<&str>, path, SETTINGS, "SettingChanged", &what);
            sent.await.expect("sent");
        }
        let one = tokio::time::timeout(Duration::from_secs(10), heard.recv()).await;
        assert_eq!(one.expect("in time"), Some(()));
        assert!(heard.try_recv().is_err(), "another setting");
        assert!(!theme.read(None).await.expect("an answer").dark);
        drop(watch);
    }
}
