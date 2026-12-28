//! The session bus, over which the desktop offers what GTK does not.

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use zbus::{Connection, fdo};

use crate::{Error, Result};

/// How long a service may take that does not ask the user.
const PATIENCE: Duration = Duration::from_secs(25);

/// A new connection. `what` needs it.
pub async fn session(what: &str) -> Result<Connection> {
    let none = |why: String| Error::Unsupported(format!("{what} without a session bus ({why})"));
    let made = tokio::time::timeout(PATIENCE, Connection::session()).await;
    made.map_err(|_| none("it does not answer".into()))?
        .map_err(|e| none(e.to_string()))
}

/// Whether nobody offers the service that was called.
pub fn nobody(e: &zbus::Error) -> bool {
    let name = match e {
        zbus::Error::MethodError(name, ..) => name.as_str(),
        zbus::Error::FDO(e) => {
            return matches!(
                **e,
                fdo::Error::ServiceUnknown(_) | fdo::Error::NameHasNoOwner(_)
            );
        }
        _ => return false,
    };
    [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
        "org.freedesktop.DBus.Error.NoReply",
        "org.freedesktop.DBus.Error.Spawn.ServiceNotFound",
    ]
    .contains(&name)
}

/// Whether a service runs or would be started by a call.
pub async fn offers(bus: &Connection, service: &str) -> zbus::Result<bool> {
    let dbus = fdo::DBusProxy::new(bus).await?;
    let name = zbus::names::BusName::try_from(service)?;
    if dbus.name_has_owner(name).await? {
        return Ok(true);
    }
    let names = dbus.list_activatable_names().await?;
    Ok(names.iter().any(|n| n.as_str() == service))
}

/// Whether a service runs now.
pub async fn has_owner(bus: &Connection, service: &'static str) -> bool {
    let ask = async {
        let dbus = fdo::DBusProxy::new(bus).await?;
        let name = zbus::names::BusName::try_from(service)?;
        zbus::Result::Ok(dbus.name_has_owner(name).await?)
    };
    ask.await.unwrap_or(false)
}

/// Gives up on a service that hangs.
pub async fn in_time<T>(who: &str, work: impl Future<Output = Result<T>>) -> Result<T> {
    let done = tokio::time::timeout(PATIENCE, work).await;
    done.unwrap_or_else(|_| Err(Error::failed(format!("{who} does not answer"))))
}

/// Whether the app runs in a Flatpak or a snap, where the portals stand
/// between it and the desktop.
pub fn sandboxed() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    set("FLATPAK_ID") || Path::new("/.flatpak-info").exists() || (set("SNAP") && set("SNAP_NAME"))
}

/// Two tests that play the same service take turns. The connection of the one
/// before may still be on its way out, so this waits until nobody has the names.
#[cfg(test)]
pub async fn portal_turn() -> tokio::sync::MutexGuard<'static, ()> {
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let turn = TURN.lock().await;
    let bus = Connection::session().await.expect("a bus");
    for name in [super::portal::NAME, "org.freedesktop.Notifications"] {
        while has_owner(&bus, name).await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    turn
}
