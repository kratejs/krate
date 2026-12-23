//! What pages may use of the machine: the camera, the microphone, the screen, the
//! location and so on, and what the user decided.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::{Bytes, Date, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Camera,
    Microphone,
    Screen,
    Location,
    Notifications,
    ClipboardRead,
    /// Something of the engine that the others do not name.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    /// Asks the user.
    Prompt,
    Allow,
    Deny,
}

/// A decision that is remembered.
#[derive(Debug, Clone, Deserialize)]
pub struct Decision {
    pub kind: Kind,
    /// `app`, or the id of a view.
    pub scope: String,
    pub allow: bool,
    pub at: Date,
}

/// For how long an answer counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Remember {
    App,
    View,
    None,
}

/// A page that asks for something, or that got its answer.
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub id: u64,
    pub view: String,
    pub origin: String,
    pub kinds: Vec<Kind>,
    /// It waits for [`respond`].
    pub pending: bool,
    pub allowed: bool,
    pub reason: String,
}

/// What the system says of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Consent {
    Granted,
    Denied,
    NotDetermined,
    Restricted,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Screen,
    Window,
}

/// A screen or a window that can be captured.
#[derive(Debug, Clone, Deserialize)]
pub struct Source {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    pub app: String,
    pub width: i32,
    pub height: i32,
    /// A PNG, when one was asked for.
    #[serde(default)]
    pub thumbnail: Option<Bytes>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceOptions {
    thumbnail_width: i64,
}

pub async fn policy() -> Result<BTreeMap<Kind, Policy>> {
    call("krate/media.policy", ()).await
}

pub async fn set_policy(kind: Kind, policy: Policy) -> Result<()> {
    call("krate/media.setPolicy", (kind, policy)).await
}

pub async fn decisions() -> Result<Vec<Decision>> {
    call("krate/media.decisions", ()).await
}

/// Remembers a decision. The scope is `app` or the id of a view.
pub async fn decide(kind: Kind, scope: &str, allow: bool) -> Result<()> {
    call("krate/media.decide", (kind, scope, allow)).await
}

/// Forgets the decisions about one kind, or about all.
pub async fn reset(kind: Option<Kind>) -> Result<()> {
    call("krate/media.reset", (kind,)).await
}

/// Pages that ask. While somebody follows them, the shell asks nobody else:
/// answer each with [`respond`].
pub fn requests() -> Subscription<Request> {
    subscribe("krate/media.requests", ())
}

pub async fn respond(id: u64, allow: bool, remember: Remember) -> Result<()> {
    call("krate/media.respond", (id, allow, remember)).await
}

/// How requests were decided.
pub fn events() -> Subscription<Request> {
    subscribe("krate/media.events", ())
}

pub async fn os_status(kind: Kind) -> Result<Consent> {
    call("krate/media.osStatus", (kind,)).await
}

/// Has the system ask the user, where it does that.
pub async fn os_request(kind: Kind) -> Result<Consent> {
    call("krate/media.osRequest", (kind,)).await
}

/// The screens and windows, with pictures of a width unless that is 0.
pub async fn sources(thumbnail_width: i64) -> Result<Vec<Source>> {
    call("krate/media.sources", (SourceOptions { thumbnail_width },)).await
}

pub async fn choose_source(id: &str) -> Result<()> {
    call("krate/media.chooseSource", (id,)).await
}
