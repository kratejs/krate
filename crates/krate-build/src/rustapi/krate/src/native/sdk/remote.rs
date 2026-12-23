//! Pages of the web in windows and views of the app. They have no access to the
//! app. A partition keeps the data of pages apart from others.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::{Result, Value};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Blocked {
    /// Opens the link in the browser of the user.
    #[default]
    External,
    Block,
}

/// A page of the web, and where it may go.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Web {
    pub url: String,
    pub partition: String,
    /// Patterns of addresses besides its own origin.
    pub allow: Vec<String>,
    pub allow_any_https: bool,
    pub blocked: Blocked,
    /// The page may send [`messages`].
    pub messages: bool,
    pub user_agent: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Window {
    #[serde(flatten)]
    pub web: Web,
    /// Empty has one made.
    pub id: String,
    pub title: String,
    pub width: i32,
    pub height: i32,
    /// It cannot be resized.
    pub fixed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// A view that is split off from another one.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    #[serde(flatten)]
    pub web: Web,
    pub id: String,
    /// The view to split. Empty is the first one of the window.
    pub beside: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    pub size: f64,
    pub min_width: i32,
    pub min_height: i32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Message {
    pub view: String,
    pub origin: String,
    pub data: Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    pub view: String,
    /// `loaded` or `navBlocked`.
    pub kind: String,
    pub url: String,
    /// `allow`, `external` or `block`.
    pub verdict: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub view: String,
    pub url: String,
    pub method: String,
    /// What a rule did: `block`, `redirect`, `headers`, or empty.
    pub action: String,
}

/// How much of the traffic the engine lets the app see or change: empty,
/// `navigation` or `all`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub observe: String,
    pub block: String,
    pub redirect: String,
    pub request_headers: String,
    pub user_agent: bool,
    pub proxy: bool,
    pub certificate_errors: bool,
    pub client_certificates: bool,
    pub auth: bool,
    pub in_memory: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Rule {
    pub urls: Vec<String>,
    /// `block`, `redirect` or `headers`.
    pub action: String,
    pub redirect: String,
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase", tag = "mode")]
pub enum Proxy {
    System,
    Direct,
    Fixed { url: String, bypass: Vec<String> },
}

/// A certificate that the engine does not trust.
#[derive(Debug, Clone, Deserialize)]
pub struct Certificate {
    pub id: u64,
    pub view: String,
    pub url: String,
    pub host: String,
    pub errors: Vec<String>,
}

/// A server or a proxy that asks for a password.
#[derive(Debug, Clone, Deserialize)]
pub struct Login {
    pub id: u64,
    pub view: String,
    pub host: String,
    pub realm: String,
    pub scheme: String,
    pub proxy: bool,
    /// The last answer was wrong.
    pub retry: bool,
}

/// Answers a [`Login`] with a name and a password, or with nothing.
pub async fn answer_auth(id: u64, credentials: Option<(&str, &str)>) -> Result<()> {
    let (user, password) = credentials.unwrap_or_default();
    let ok = credentials.is_some();
    call("krate/remote.answerAuth", (id, user, password, ok)).await
}

/// Opens a window and gives its id.
pub async fn open(window: Window) -> Result<String> {
    call("krate/remote.open", (window,)).await
}

/// Adds a view to a window and gives its id.
pub async fn add_view(window: &str, view: View) -> Result<String> {
    call("krate/remote.addView", (window, view)).await
}

pub async fn navigate(view: &str, url: &str) -> Result<()> {
    call("krate/remote.navigate", (view, url)).await
}

/// Sends a message to a page of this origin.
pub async fn post(view: &str, target_origin: &str, message: impl Serialize) -> Result<()> {
    call("krate/remote.post", (view, target_origin, message)).await
}

pub fn messages() -> Subscription<Message> {
    subscribe("krate/remote.messages", ())
}

pub fn events() -> Subscription<Event> {
    subscribe("krate/remote.events", ())
}

pub async fn capabilities() -> Result<Capabilities> {
    call("krate/remote.capabilities", ()).await
}

pub async fn set_rules(partition: &str, rules: &[Rule]) -> Result<()> {
    call("krate/remote.setRules", (partition, rules)).await
}

pub fn requests() -> Subscription<Request> {
    subscribe("krate/remote.requests", ())
}

pub async fn set_user_agent(partition: &str, user_agent: &str) -> Result<()> {
    call("krate/remote.setUserAgent", (partition, user_agent)).await
}

pub async fn set_proxy(partition: &str, proxy: Proxy) -> Result<()> {
    call("krate/remote.setProxy", (partition, proxy)).await
}

/// Uses a certificate for a host. Both files are PEM.
pub async fn set_client_certificate(
    partition: &str,
    host: &str,
    cert_file: &str,
    key_file: &str,
) -> Result<()> {
    call(
        "krate/remote.setClientCertificate",
        (partition, host, cert_file, key_file),
    )
    .await
}

pub async fn clear_data(partition: &str, what: super::cookies::Clear) -> Result<()> {
    call("krate/remote.clearData", (partition, what)).await
}

/// Certificates that are refused unless [`answer_certificate`] allows them.
pub fn certificates() -> Subscription<Certificate> {
    subscribe("krate/remote.certificates", ())
}

pub async fn answer_certificate(id: u64, allow: bool) -> Result<()> {
    call("krate/remote.answerCertificate", (id, allow)).await
}

pub fn auth() -> Subscription<Login> {
    subscribe("krate/remote.auth", ())
}
