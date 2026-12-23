//! Light and dark.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Light,
    Dark,
}

/// What decides: the system, or the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    pub scheme: Scheme,
    pub high_contrast: bool,
    pub system: Scheme,
    pub source: Source,
}

pub async fn get() -> Result<Theme> {
    call("krate/theme.get", ()).await
}

pub async fn set(source: Source) -> Result<()> {
    call("krate/theme.set", (source,)).await
}

pub fn events() -> Subscription<Theme> {
    subscribe("krate/theme.events", ())
}
