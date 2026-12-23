//! Questions to the desktop portal that it answers later, usually after it
//! has asked the user.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, Proxy};

use crate::{Error, Result};

pub const NAME: &str = "org.freedesktop.portal.Desktop";
pub const PATH: &str = "/org/freedesktop/portal/desktop";

pub type Options<'a> = HashMap<&'a str, Value<'a>>;
pub type Answer = HashMap<String, OwnedValue>;

/// A name for the options of a call that no other call has.
pub fn token() -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let n = LAST.fetch_add(1, Ordering::Relaxed);
    format!("krate{}_{n}", std::process::id())
}

fn failed(e: &zbus::Error) -> Error {
    Error::failed(format!("the desktop portal: {e}"))
}

/// Calls a method that answers with a `Request`, and waits for its response:
/// 0 is a yes. `None` when it takes too long. `args` makes the arguments of
/// the options, which get the token.
pub async fn request<'a, A>(
    bus: &Connection,
    interface: &'static str,
    method: &str,
    patience: Duration,
    args: impl FnOnce(Options<'a>) -> A,
) -> zbus::Result<Option<(u32, Answer)>>
where
    A: Serialize + DynamicType,
{
    let token = token();
    let unique = bus.unique_name().map(ToString::to_string);
    let sender = unique.unwrap_or_default();
    let sender = sender.trim_start_matches(':').replace('.', "_");
    let request = format!("{PATH}/request/{sender}/{token}");
    let work = async {
        let request = Proxy::new(bus, NAME, request, "org.freedesktop.portal.Request").await?;
        // Before the call, or a quick answer is missed.
        let mut answers = request.receive_signal("Response").await?;
        let portal = Proxy::new(bus, NAME, PATH, interface).await?;
        let options = HashMap::from([("handle_token", Value::from(token))]);
        let _: OwnedObjectPath = portal.call(method, &args(options)).await?;
        let answer = answers.next().await.ok_or(zbus::Error::InvalidReply)?;
        answer.body().deserialize::<(u32, Answer)>()
    };
    let answered = tokio::time::timeout(patience, work).await;
    answered.map_or(Ok(None), |a| a.map(Some))
}

/// What the portal answers to a [`request`] it grants.
pub async fn ask<'a, A>(
    bus: &Connection,
    interface: &'static str,
    method: &str,
    patience: Duration,
    args: impl FnOnce(Options<'a>) -> A,
) -> Result<Answer>
where
    A: Serialize + DynamicType,
{
    match request(bus, interface, method, patience, args).await {
        Ok(Some((0, answer))) => Ok(answer),
        Ok(Some((code, _))) => Err(Error::failed(format!(
            "the desktop portal refused {method} (response {code})"
        ))),
        Ok(None) => Err(Error::failed(format!(
            "the desktop portal did not answer {method}"
        ))),
        Err(e) => Err(failed(&e)),
    }
}

/// Whether the portal has an interface.
pub async fn offers(bus: &Connection, interface: &'static str) -> bool {
    let ask = async {
        let portal = Proxy::new(bus, NAME, PATH, interface).await?;
        portal.get_property::<u32>("version").await
    };
    matches!(
        tokio::time::timeout(Duration::from_secs(25), ask).await,
        Ok(Ok(_))
    )
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use zbus::message::Header;

    /// Answers a call as the portal does, with a signal of its own.
    pub async fn respond(
        bus: &Connection,
        to: &Header<'_>,
        options: &Answer,
        code: u32,
        results: Answer,
    ) {
        let text = |v: &OwnedValue| String::try_from(v.try_clone().expect("a copy")).expect("text");
        let sender = to
            .sender()
            .expect("a sender")
            .trim_start_matches(':')
            .replace('.', "_");
        let token = text(&options["handle_token"]);
        let path = format!("{}/request/{sender}/{token}", PATH);
        let interface = "org.freedesktop.portal.Request";
        let body = (code, results);
        let sent = bus.emit_signal(None::<&str>, path, interface, "Response", &body);
        sent.await.expect("sent");
    }
}
