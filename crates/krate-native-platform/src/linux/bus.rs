//! The session bus, over which the desktop offers what GTK does not.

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
