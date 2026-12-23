//! Channels between views, workers and host code. Each has two ends, and one that
//! was handed on belongs to whoever got it.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::Result;

/// The ids of the two ends.
#[derive(Debug, Clone, Deserialize)]
pub struct Channel {
    pub a: String,
    pub b: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Message<T> {
    /// Nothing in the last message, which says that the channel is closed.
    pub data: Option<T>,
    #[serde(default)]
    pub closed: bool,
}

/// The messages that come to an end.
pub fn listen<T: serde::de::DeserializeOwned>(port: &str) -> Subscription<Message<T>> {
    subscribe("krate/port.listen", (port,))
}

pub async fn channel() -> Result<Channel> {
    call("krate/port.channel", ()).await
}

/// Hands an end to a view, or to a worker as `worker:<id>`.
pub async fn transfer(port: &str, to: &str) -> Result<()> {
    call("krate/port.transfer", (port, to)).await
}

pub async fn post(port: &str, data: impl Serialize) -> Result<()> {
    call("krate/port.post", (port, data)).await
}

pub async fn close(port: &str) -> Result<()> {
    call("krate/port.close", (port,)).await
}
