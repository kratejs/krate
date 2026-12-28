//! Updates of the app itself, from the address in `native.updater`.

use serde::Deserialize;

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    pub size: u64,
    pub critical: bool,
    /// The running version is no longer supported.
    pub required: bool,
    /// Only the difference is downloaded.
    pub delta: bool,
    pub download_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

/// An update that was undone.
#[derive(Debug, Clone, Deserialize)]
pub struct Rollback {
    pub failed: String,
    pub restored: String,
    pub reason: String,
    pub at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Status {
    pub version: String,
    pub channel: String,
    /// The app was just updated and nobody said yet that it works.
    pub unconfirmed: bool,
    pub rollback: Option<Rollback>,
}

/// Looks for a newer version.
pub async fn check() -> Result<Option<Update>> {
    call("krate/updater.check", ()).await
}

/// Downloads the update that [`check`] found. It is complete at the end of the
/// stream.
pub fn download() -> Subscription<Progress> {
    subscribe("krate/updater.download", ())
}

/// Puts the downloaded version in the place of this one.
pub async fn apply() -> Result<()> {
    call("krate/updater.apply", ()).await
}

pub async fn relaunch() -> Result<()> {
    call("krate/updater.relaunch", ()).await
}

/// Says that the new version works, so that it is not undone.
pub async fn mark_healthy() -> Result<()> {
    call("krate/updater.markHealthy", ()).await
}

pub async fn status() -> Result<Status> {
    call("krate/updater.status", ()).await
}

pub async fn ack_rollback() -> Result<()> {
    call("krate/updater.ackRollback", ()).await
}

pub async fn set_channel(channel: &str) -> Result<()> {
    call("krate/updater.setChannel", (channel,)).await
}
