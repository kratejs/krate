//! Pages of the web in views of an app.
//!
//! Such a view has an engine context of its own without the app's scheme and
//! scripts, so its page reaches neither the app nor the bridge. Every
//! navigation goes through [`Policy::decide`], on every system. The app and
//! the page only talk through messages, which a view has to allow.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use krate_native_proto::transport::constant_time_eq;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::dialog::Answer;
use crate::site::SiteData;
use crate::{AppHandle, Desktop, Error, ORIGIN, Options, Result, ViewRef};

/// The largest message in either direction, in bytes of JSON.
pub const MAX_MESSAGE: usize = 1 << 20;
const MAX_ORIGINS: usize = 64;
const MAX_RULES: usize = 256;
const MAX_PATTERNS: usize = 64;
const MAX_HEADERS: usize = 32;

type Checked<T> = std::result::Result<T, String>;

/// What happens to a page the view may not go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Blocked {
    /// The user's own browser or mail program gets it.
    #[default]
    #[serde(alias = "")]
    External,
    Block,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteOptions {
    pub url: String,
    /// See [`Partition::parse`].
    pub partition: String,
    /// More origins the view may go to, such as `https://example.com` and
    /// `https://*.example.com`.
    pub allow: Vec<String>,
    pub allow_any_https: bool,
    pub blocked: Blocked,
    /// Lets the page and the app send each other messages.
    pub messages: bool,
    /// Instead of the one of the partition.
    pub user_agent: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Allow,
    /// Not here, but the system may open it.
    External,
    Block,
}

/// The rules of one view, which never change.
#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub start: String,
    pub partition: Partition,
    pub messages: bool,
    pub user_agent: String,
    blocked: Blocked,
    any_https: bool,
    exact: BTreeSet<String>,
    /// The scheme, what the host ends with (`.example.com`) and the port.
    wildcards: Vec<(String, String, Option<u16>)>,
}

fn is_web(u: &Url) -> bool {
    matches!(u.scheme(), "http" | "https")
}

fn has_login(u: &Url) -> bool {
    !u.username().is_empty() || u.password().is_some()
}

/// The origin of the app on Windows, which Chromium takes for this machine.
fn is_app(u: &Url) -> bool {
    let host = u.host_str().unwrap_or_default().trim_end_matches('.');
    host == "app.localhost" || host.ends_with(".app.localhost")
}

/// Reads an address strictly. Browsers mend some that are malformed, and two
/// readers must not take one address for two pages.
fn parse(text: &str) -> Option<Url> {
    let odd = |c: char| c == '\\' || c.is_control() || c.is_whitespace();
    if text.contains(odd) {
        return None;
    }
    Url::parse(text).ok()
}

/// `https://example.com` or `http://localhost:8080`, empty for an address
/// without one.
pub fn origin_of(address: &str) -> String {
    let url = parse(address).filter(is_web);
    url.map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}

/// Whether an address is one of the app itself on Windows.
#[cfg(any(windows, test))]
pub(crate) fn is_app_address(address: &str) -> bool {
    Url::parse(address).is_ok_and(|u| is_app(&u))
}

/// The browser profile of a partition on Windows. A profile has a name of 64
/// characters at most, in which case does not count; the names that do not fit
/// are hashed, so that no two partitions share one.
#[cfg(any(windows, test))]
pub(crate) fn profile_name(p: &Partition) -> String {
    use sha2::{Digest, Sha256};
    let kind = if p.persistent { "p" } else { "m" };
    let name = format!("kr-{kind}-{}", p.name);
    if name.len() <= 64 && !p.name.contains(|c: char| c.is_ascii_uppercase()) {
        return name;
    }
    let hash = Sha256::digest(&p.name);
    let hash: String = hash.iter().take(20).map(|b| format!("{b:02x}")).collect();
    // No partition has a name that starts with a dash.
    format!("kr-{kind}--{hash}")
}

/// The number of the data store of a kept partition on macOS, the same that Go
/// gives it.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn data_store_id(name: &str) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(format!("krate-remote-partition:{name}"));
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    id[6] = id[6] & 0x0f | 0x50;
    id[8] = id[8] & 0x3f | 0x80;
    id
}

impl Policy {
    pub fn new(o: &RemoteOptions) -> Checked<Self> {
        let bad = |why| Err(format!("remote URL {:?} {why}", o.url));
        let Some(start) = parse(&o.url).filter(|u| is_web(u) && !has_login(u)) else {
            return bad("must be an http or https URL without credentials");
        };
        if is_app(&start) {
            return bad("is the app's own origin");
        }
        if o.allow.len() > MAX_ORIGINS {
            return Err(format!("at most {MAX_ORIGINS} allowed origins"));
        }
        if o.user_agent.contains(char::is_control) {
            return Err("the user agent cannot contain line breaks".into());
        }
        let mut policy = Self {
            exact: BTreeSet::from([start.origin().ascii_serialization()]),
            start: start.into(),
            partition: Partition::parse(&o.partition)?,
            messages: o.messages,
            user_agent: o.user_agent.clone(),
            blocked: o.blocked,
            any_https: o.allow_any_https,
            wildcards: Vec::new(),
        };
        o.allow.iter().try_for_each(|a| policy.allow(a))?;
        Ok(policy)
    }

    fn allow(&mut self, text: &str) -> Checked<()> {
        let bad = |why: &str| Err(format!("allowed origin {text:?} {why}"));
        // The parser has no word for a star in a host.
        let (star, plain) = match text.split_once("://*.") {
            Some((scheme, rest)) => (true, format!("{scheme}://{rest}")),
            None => (false, text.to_owned()),
        };
        let url = parse(&plain).filter(|u| {
            is_web(u)
                && !has_login(u)
                && u.path() == "/"
                && u.query().is_none()
                && u.fragment().is_none()
        });
        let Some(url) = url.filter(|_| !plain.contains('*')) else {
            return bad("must look like https://example.com or https://*.example.com");
        };
        if is_app(&url) {
            return bad("is the app's own origin");
        }
        if !star {
            self.exact.insert(url.origin().ascii_serialization());
            return Ok(());
        }
        match url.host() {
            Some(Host::Domain(host)) if host.trim_end_matches('.').contains('.') => {
                let port = url.port_or_known_default();
                self.wildcards
                    .push((url.scheme().to_owned(), format!(".{host}"), port));
                Ok(())
            }
            _ => bad("needs a registrable domain after its star"),
        }
    }

    /// Whether the view may go to an address: by a link, a redirect, a script
    /// or `window.open`. Only web pages of an allowed origin and
    /// `about:blank` ever load.
    pub fn decide(&self, address: &str) -> Verdict {
        if address == "about:blank" {
            return Verdict::Allow;
        }
        let Some(url) = parse(address) else {
            return Verdict::Block;
        };
        let refused = match self.blocked {
            Blocked::External => Verdict::External,
            Blocked::Block => Verdict::Block,
        };
        match url.scheme() {
            "http" | "https" if has_login(&url) || is_app(&url) => Verdict::Block,
            "http" | "https" if self.has(&url) => Verdict::Allow,
            "http" | "https" | "mailto" | "tel" => refused,
            _ => Verdict::Block,
        }
    }

    fn has(&self, url: &Url) -> bool {
        let host = url.host_str().unwrap_or_default();
        (self.any_https && url.scheme() == "https")
            || self.exact.contains(&url.origin().ascii_serialization())
            || self.wildcards.iter().any(|(scheme, end, port)| {
                scheme == url.scheme()
                    && *port == url.port_or_known_default()
                    && host.len() > end.len()
                    && host.ends_with(end)
            })
    }
}

/// Where views keep cookies, caches and the rest. No partition sees another
/// one, and none is the app's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Partition {
    pub name: String,
    /// Kept on disk, and not only until the app ends.
    pub persistent: bool,
}

impl Partition {
    /// `persist:name`, `name` for one in memory, or nothing for the one that
    /// views have without a word about it.
    pub fn parse(text: &str) -> Checked<Self> {
        let (name, persistent) = match text.strip_prefix("persist:") {
            _ if text.is_empty() => ("default", true),
            Some(name) => (name, true),
            None => (text, false),
        };
        let first = name.starts_with(|c: char| c.is_ascii_alphanumeric());
        let clean = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        if !first || name.len() > 64 || !name.chars().all(clean) {
            return Err(format!(
                "partition name {name:?} must be 1 to 64 letters, digits, dot, dash or underscore"
            ));
        }
        Ok(Self {
            name: name.to_owned(),
            persistent,
        })
    }
}

/// What happens to requests whose address fits one of the patterns.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Rule {
    /// `<all_urls>`, or `scheme://host/path` with stars.
    pub urls: Vec<String>,
    #[serde(default)]
    action: String,
    #[serde(default)]
    redirect: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Block,
    Redirect(String),
    Headers(BTreeMap<String, String>),
}

#[derive(Debug, Clone, PartialEq)]
struct Pattern {
    /// `None` for both of the web.
    scheme: Option<&'static str>,
    host: HostPattern,
    /// With stars; begins with a slash.
    path: String,
}

#[derive(Debug, Clone, PartialEq)]
enum HostPattern {
    Any,
    /// Begins with a dot.
    Below(String),
    /// With a port when it has one.
    Is(String),
}

impl Pattern {
    fn parse(text: &str) -> Checked<Self> {
        let bad = |why: &str| Err(format!("url pattern {text:?}: {why}"));
        if text == "<all_urls>" {
            return Ok(Self {
                scheme: None,
                host: HostPattern::Any,
                path: "/*".into(),
            });
        }
        let Some((scheme, rest)) = text.split_once("://") else {
            return bad("must be <all_urls> or scheme://host/path");
        };
        let scheme = match scheme {
            "*" => None,
            "http" => Some("http"),
            "https" => Some("https"),
            _ => return bad("the scheme must be *, http or https"),
        };
        let Some(slash) = rest.find('/') else {
            return bad("it needs a path (end it with /*)");
        };
        let (host, path) = (rest[..slash].to_lowercase(), rest[slash..].to_owned());
        let host = match host.strip_prefix('*') {
            Some("") => HostPattern::Any,
            Some(end) if end.len() > 1 && end.starts_with('.') && !end.contains('*') => {
                HostPattern::Below(end.to_owned())
            }
            None if !host.is_empty() && !host.contains('*') => HostPattern::Is(host),
            _ => return bad("a host is a name, * or *.name"),
        };
        Ok(Self { scheme, host, path })
    }

    fn fits(&self, url: &Url) -> bool {
        let name = url.host_str().unwrap_or_default();
        let host = match &self.host {
            HostPattern::Any => true,
            HostPattern::Below(end) => name.len() > end.len() && name.ends_with(end),
            HostPattern::Is(host) => {
                host == name
                    || url
                        .port_or_known_default()
                        .is_some_and(|port| *host == format!("{name}:{port}"))
            }
        };
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        host && is_web(url)
            && self.scheme.is_none_or(|s| s == url.scheme())
            && glob(&self.path, path)
    }

    /// The same in the small language of WebKit's content blockers.
    fn blocker(&self) -> String {
        let literal = |text: &str| -> String {
            let special = |c| r"\.+*?()[]{}^$|".contains(c);
            text.chars()
                .flat_map(|c| special(c).then_some('\\').into_iter().chain([c]))
                .collect()
        };
        const PORT: &str = "(:[0-9]*)?";
        let host = match &self.host {
            HostPattern::Any => "[^/]*".to_owned(),
            HostPattern::Below(end) => format!("[^/]*{}{PORT}", literal(end)),
            HostPattern::Is(host) if host.contains(':') => literal(host),
            HostPattern::Is(host) => format!("{}{PORT}", literal(host)),
        };
        let parts: Vec<String> = self.path.split('*').map(literal).collect();
        let end = if self.path.ends_with('*') { "" } else { "$" };
        let scheme = self.scheme.unwrap_or("https?");
        format!("^{scheme}://{host}{}{end}", parts.join(".*"))
    }
}

/// Whether the text fits a pattern in which a star is any text.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        // The first place leaves the most for those that follow.
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

impl Rule {
    fn check(&self) -> Checked<(Vec<Pattern>, Action)> {
        if self.urls.is_empty() || self.urls.len() > MAX_PATTERNS {
            return Err(format!("it needs 1 to {MAX_PATTERNS} url patterns"));
        }
        let patterns = self.urls.iter().map(|p| Pattern::parse(p));
        let patterns = patterns.collect::<Checked<Vec<_>>>()?;
        let action = match &*self.action {
            "block" => Action::Block,
            "redirect" => match parse(&self.redirect).filter(is_web) {
                Some(to) => Action::Redirect(to.into()),
                None => {
                    let to = &self.redirect;
                    return Err(format!(
                        "redirect target {to:?} must be an http or https URL"
                    ));
                }
            },
            "headers" => {
                if self.headers.is_empty() || self.headers.len() > MAX_HEADERS {
                    return Err(format!("it needs 1 to {MAX_HEADERS} headers"));
                }
                for (name, value) in &self.headers {
                    let clean = |c: char| c.is_ascii_alphanumeric() || c == '-';
                    let ok = (1..=128).contains(&name.len()) && name.chars().all(clean);
                    if !ok || value.contains(['\r', '\n', '\0']) {
                        return Err(format!("header {name:?} is not valid"));
                    }
                    let own = ["host", "content-length", "connection", "transfer-encoding"];
                    if own.contains(&&*name.to_ascii_lowercase()) {
                        return Err(format!("header {name:?} cannot be set"));
                    }
                }
                Action::Headers(self.headers.clone())
            }
            other => {
                return Err(format!(
                    "action {other:?} must be block, redirect or headers"
                ));
            }
        };
        Ok((patterns, action))
    }
}

/// The checked rules of a partition.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rules(Vec<(Vec<Pattern>, Action)>);

/// What the rules do to one request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Effect {
    pub block: bool,
    pub redirect: Option<String>,
    pub headers: BTreeMap<String, String>,
}

impl Rules {
    pub fn new(rules: &[Rule]) -> Checked<Self> {
        if rules.len() > MAX_RULES {
            return Err(format!("at most {MAX_RULES} request rules"));
        }
        let checked = rules.iter().enumerate().map(|(n, rule)| {
            let checked = rule.check();
            checked.map_err(|e| format!("rule {n}: {e}"))
        });
        checked.collect::<Checked<Vec<_>>>().map(Self)
    }

    /// A block wins over everything and the first redirect over later ones;
    /// of a header the last value counts.
    pub fn effect(&self, address: &str) -> Effect {
        let mut effect = Effect::default();
        let Ok(url) = Url::parse(address) else {
            return effect;
        };
        for (patterns, action) in &self.0 {
            if !patterns.iter().any(|p| p.fits(&url)) {
                continue;
            }
            match action {
                Action::Block => effect.block = true,
                Action::Redirect(to) => {
                    effect.redirect.get_or_insert_with(|| to.clone());
                }
                Action::Headers(headers) => effect.headers.extend(headers.clone()),
            }
        }
        effect
    }

    /// The blocking rules for `WebKitUserContentFilter` and
    /// `WKContentRuleList`, which cannot do the others.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn content_blocker(&self) -> Option<String> {
        let blocks = self.0.iter().filter(|(_, action)| *action == Action::Block);
        let rules: Vec<_> = blocks
            .flat_map(|(patterns, _)| patterns)
            .map(|p| {
                serde_json::json!({
                    "trigger": { "url-filter": p.blocker() },
                    "action": { "type": "block" },
                })
            })
            .collect();
        (!rules.is_empty()).then(|| serde_json::Value::from(rules).to_string())
    }
}

/// Which requests a feature reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    #[serde(rename = "")]
    None,
    Navigation,
    All,
}

/// What the engine can do for pages of the web.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub observe: Level,
    pub block: Level,
    pub redirect: Level,
    pub request_headers: Level,
    pub user_agent: bool,
    pub proxy: bool,
    pub certificate_errors: bool,
    pub client_certificates: bool,
    pub auth: bool,
    pub in_memory: bool,
}

/// How a partition reaches the network.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase", tag = "mode")]
pub enum Proxy {
    System,
    Direct,
    Fixed {
        /// `http://`, `https://` or `socks5://` with a host.
        url: String,
        /// Hosts that are reached without it.
        #[serde(default)]
        bypass: Vec<String>,
    },
}

impl Proxy {
    pub fn check(&self) -> Checked<()> {
        let Self::Fixed { url, .. } = self else {
            return Ok(());
        };
        let known = |u: &Url| matches!(u.scheme(), "http" | "https" | "socks5");
        match parse(url).filter(|u| known(u) && u.host_str().is_some_and(|h| !h.is_empty())) {
            Some(_) => Ok(()),
            None => Err(format!(
                "proxy URL {url:?} must be http://, https:// or socks5://host:port"
            )),
        }
    }
}

/// What a page of the web did, or what was done to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteEvent {
    /// The page says something to the app.
    Message {
        /// The origin of its document, as the engine knows it.
        origin: String,
        data: serde_json::Value,
    },
    /// The view may not go there.
    Blocked { url: String, verdict: Verdict },
    Request {
        url: String,
        method: String,
        /// What the rules did: nothing, `block`, `redirect` or `headers`.
        action: &'static str,
    },
    /// A page finished loading.
    Loaded { url: String },
}

/// A certificate the engine refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadCertificate {
    pub view: ViewRef,
    pub url: String,
    pub host: String,
    /// `untrusted`, `mismatch`, `notYetValid`, `expired`, `revoked`,
    /// `insecure` or `unknown`.
    pub errors: Vec<&'static str>,
}

/// A server or a proxy that wants a name and a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginRequest {
    pub view: ViewRef,
    /// With the port.
    pub host: String,
    pub realm: String,
    /// `basic`, `digest`, `ntlm` and so on.
    pub scheme: String,
    pub proxy: bool,
    /// The last answer was refused.
    pub retry: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub user: String,
    pub password: String,
}

/// An answer that takes its time.
pub type Later<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Who decides what the engine asks about pages of the web.
#[derive(Clone)]
pub struct Judge {
    /// Whether this host may use that certificate, in this partition.
    pub certificate: Arc<dyn Fn(BadCertificate) -> Later<bool> + Send + Sync>,
    pub login: Arc<dyn Fn(LoginRequest) -> Later<Option<Credentials>> + Send + Sync>,
}

/// One that refuses everything.
impl Default for Judge {
    fn default() -> Self {
        Self {
            certificate: Arc::new(|_| Box::pin(async { false })),
            login: Arc::new(|_| Box::pin(async { None })),
        }
    }
}

/// Waits for an answer and brings it to the main thread. A judge that panics
/// said no.
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn judged<T: Default + Send + 'static>(
    options: &Options,
    handle: &AppHandle,
    question: Later<T>,
    then: impl FnOnce(&dyn Desktop, T) + Send + 'static,
) {
    let handle = handle.clone();
    let asked = options.runtime.spawn(question);
    options.runtime.spawn(async move {
        let answer = asked.await.unwrap_or_default();
        handle.post(move |desktop| then(desktop, answer));
    });
}

/// The part of the desktop that is about pages of the web. Their views come
/// from [`Desktop::open_window`] and [`Desktop::add_view`].
pub trait Remote {
    fn capabilities(&self) -> Capabilities;
    /// Hands a message of JSON to the page of a view that takes messages, if
    /// it is on the origin `to`. A star is any.
    fn post(&self, view: ViewRef, to: &str, message: &str) -> Result<()>;
    /// Replaces the rules of a partition.
    fn set_rules(
        &self,
        partition: &Partition,
        rules: Rules,
        answer: Answer<Result<()>>,
    ) -> Result<()>;
    /// An empty one is that of the engine.
    fn set_user_agent(&self, partition: &Partition, agent: &str) -> Result<()>;
    fn set_proxy(&self, partition: &Partition, proxy: Proxy) -> Result<()>;
    /// Shows a host a certificate from PEM files when it asks for one.
    fn set_client_certificate(
        &self,
        partition: &Partition,
        host: &str,
        certificate: &Path,
        key: &Path,
    ) -> Result<()>;
    fn clear_partition(
        &self,
        partition: &Partition,
        what: SiteData,
        answer: Answer<Result<()>>,
    ) -> Result<()>;
}

/// A partition as the main thread knows it, on every system.
#[derive(Debug)]
pub(crate) struct Store {
    pub partition: Partition,
    pub agent: RefCell<String>,
    pub rules: RefCell<Rules>,
    #[cfg_attr(windows, allow(dead_code))]
    pub proxy: RefCell<Option<Proxy>>,
    /// Rules may take a while to compile; only the last ones count.
    round: Cell<u64>,
}

/// The partitions in use.
#[derive(Debug, Default)]
pub(crate) struct Stores(RefCell<BTreeMap<Partition, Rc<Store>>>);

impl Stores {
    pub fn get(&self, partition: &Partition) -> Rc<Store> {
        let mut all = self.0.borrow_mut();
        let store = all.entry(partition.clone()).or_insert_with(|| {
            Rc::new(Store {
                partition: partition.clone(),
                agent: RefCell::default(),
                rules: RefCell::default(),
                proxy: RefCell::default(),
                round: Cell::new(0),
            })
        });
        store.clone()
    }
}

#[cfg_attr(windows, allow(dead_code))]
impl Store {
    pub fn start_round(&self) -> u64 {
        self.round.set(self.round.get() + 1);
        self.round.get()
    }

    pub fn is_last(&self, round: u64) -> bool {
        self.round.get() == round
    }
}

/// What becomes of a navigation of the whole view.
#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    Go,
    Stop(RemoteEvent),
    /// It stops, and the view loads this instead, which is judged again.
    Load {
        told: Option<RemoteEvent>,
        url: String,
        headers: BTreeMap<String, String>,
    },
}

/// What a view with a page of the web keeps, for as long as the view exists.
#[derive(Debug)]
pub(crate) struct Page {
    pub policy: Policy,
    pub store: Rc<Store>,
    /// Only the script of this view knows it; empty without messages.
    token: String,
    /// The address of the document that runs, not of one that is on its way.
    committed: RefCell<String>,
}

// The systems share it, and each uses its part.
#[allow(dead_code)]
impl Page {
    pub fn new(policy: Policy, stores: &Stores) -> Result<Rc<Self>> {
        let mut token = String::new();
        if policy.messages {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random)
                .map_err(|e| Error::failed(format!("no random token: {e}")))?;
            token = random.iter().map(|b| format!("{b:02x}")).collect();
        }
        Ok(Rc::new(Self {
            store: stores.get(&policy.partition),
            policy,
            token,
            committed: RefCell::default(),
        }))
    }

    pub fn commit(&self, url: &str) {
        self.committed.replace(url.to_owned());
    }

    /// The origin of the document that runs, empty before there is one.
    pub fn origin(&self) -> String {
        origin_of(&self.committed.borrow())
    }

    /// Where the view is. `shown` is what the engine says, which may already
    /// be the next page or have moved within this one.
    pub fn address(&self, shown: &str) -> String {
        let committed = self.committed.borrow();
        if !shown.is_empty() && origin_of(shown) == origin_of(&committed) {
            return shown.to_owned();
        }
        committed.clone()
    }

    /// The page to load for a view that starts, or comes back.
    pub fn first(&self) -> String {
        let last = self.committed.borrow();
        let good = !origin_of(&last).is_empty() && self.policy.decide(&last) == Verdict::Allow;
        if good {
            last.clone()
        } else {
            self.policy.start.clone()
        }
    }

    /// Whether the app may send the view there.
    pub fn check(&self, url: &str) -> Result<()> {
        if url != "about:blank" && self.policy.decide(url) == Verdict::Allow {
            return Ok(());
        }
        Err(Error::Denied(format!("the view may not go to {url:?}")))
    }

    pub fn agent(&self) -> String {
        if self.policy.user_agent.is_empty() {
            self.store.agent.borrow().clone()
        } else {
            self.policy.user_agent.clone()
        }
    }

    /// Judges a navigation. One that `opens` wants a window of its own, and
    /// gets this view if it may go there at all. `has` tells whether the
    /// request has headers already.
    pub fn step(
        &self,
        url: &str,
        method: &str,
        opens: bool,
        has: impl FnOnce(&BTreeMap<String, String>) -> bool,
    ) -> Step {
        let url = url.to_owned();
        let verdict = match self.policy.decide(&url) {
            // An empty window would only take the page away.
            Verdict::Allow if opens && url == "about:blank" => Verdict::Block,
            verdict => verdict,
        };
        if verdict != Verdict::Allow {
            return Step::Stop(RemoteEvent::Blocked { url, verdict });
        }
        let effect = self.store.rules.borrow().effect(&url);
        let told = |action| RemoteEvent::Request {
            url: url.clone(),
            method: method.to_owned(),
            action,
        };
        if effect.block {
            return Step::Stop(told("block"));
        }
        // A rule may fit its own target.
        if let Some(to) = effect.redirect.filter(|to| *to != url) {
            return Step::Load {
                told: Some(told("redirect")),
                url: to,
                headers: BTreeMap::new(),
            };
        }
        // Another request would lose the body of a form.
        let get = method.is_empty() || method == "GET";
        if get && !effect.headers.is_empty() && !has(&effect.headers) {
            return Step::Load {
                told: Some(told("headers")),
                headers: effect.headers,
                url,
            };
        }
        if opens {
            return Step::Load {
                told: None,
                headers: BTreeMap::new(),
                url,
            };
        }
        Step::Go
    }

    /// The event of a request the view started, which the rules may stop.
    pub fn requested(&self, url: String, method: String) -> RemoteEvent {
        let blocked = self.store.rules.borrow().effect(&url).block;
        RemoteEvent::Request {
            action: if blocked { "block" } else { "" },
            url,
            method,
        }
    }

    /// The script that gives a page `krateRemote.postMessage`, or nothing for
    /// a view without messages. `send` is an expression for a function that
    /// hands text to the shell.
    ///
    /// It has to run before any script of the page. It takes what it needs at
    /// once, so the page can replace `window.webkit` or `JSON` and still not
    /// see the token, which it could give to a frame of another origin.
    pub fn script(&self, send: &str) -> Option<String> {
        if self.token.is_empty() {
            return None;
        }
        let token = &self.token;
        Some(format!(
            r#"(function(){{"use strict";if(window.top!==window)return;var s={send},t=JSON.stringify,k="{token}\n"+location.origin+"\n";Object.defineProperty(window,"krateRemote",{{value:Object.freeze({{postMessage:function(d){{var j=t(d);if(j===undefined)throw new TypeError("not JSON");s(k+j)}}}})}})}})();"#
        ))
    }

    /// Reads what [`Self::script`] sent. `origin` is that of the sender as the
    /// engine tells it; the script has to agree.
    pub fn message(&self, text: &str, origin: &str) -> Option<RemoteEvent> {
        let (token, rest) = text.split_once('\n')?;
        let (claimed, json) = rest.split_once('\n')?;
        let known = !self.token.is_empty()
            && constant_time_eq(token.as_bytes(), self.token.as_bytes())
            && !origin.is_empty()
            && claimed == origin;
        if !known || json.len() > MAX_MESSAGE {
            return None;
        }
        Some(RemoteEvent::Message {
            origin: origin.to_owned(),
            data: serde_json::from_str(json).ok()?,
        })
    }

    /// The script that hands a message to the page: an event with the origin
    /// of the app. The page looks again where it is, since it may have moved.
    pub fn delivery(&self, to: &str, message: &str) -> Result<String> {
        if message.len() > MAX_MESSAGE {
            return Err(Error::failed(format!(
                "the message has {} bytes; the limit is {MAX_MESSAGE}",
                message.len()
            )));
        }
        if self.token.is_empty() {
            return Err(Error::Denied("the view takes no messages".into()));
        }
        let origin = self.origin();
        if origin.is_empty() || (to != "*" && to != origin) {
            return Err(Error::Denied(format!(
                "the page is on {origin:?}, not on {to:?}"
            )));
        }
        let quoted = |text: &str| serde_json::Value::from(text).to_string();
        let (to, message, from) = (quoted(to), quoted(message), quoted(ORIGIN));
        Ok(format!(
            r#"(function(){{var t={to};if(t!=="*"&&location.origin!==t)return;try{{window.dispatchEvent(new MessageEvent("message",{{data:JSON.parse({message}),origin:{from}}}))}}catch(e){{}}}})();"#
        ))
    }
}

/// What the app may not do to a page of the web.
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn no_scripts() -> Error {
    Error::Denied("the view shows a page of the web, which only takes messages".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(url: &str, allow: &[&str]) -> RemoteOptions {
        RemoteOptions {
            url: url.into(),
            allow: allow.iter().map(|a| (*a).to_owned()).collect(),
            ..RemoteOptions::default()
        }
    }

    /// The cases of Go's `TestRemoteDecide`.
    #[test]
    fn a_view_stays_on_its_origins() {
        use Verdict::{Allow, Block, External};
        let allow = ["https://*.cdn.example.net", "http://127.0.0.1:8080"];
        let mut o = options("https://example.com/a", &allow);
        let policy = Policy::new(&o).expect("a policy");
        for (address, verdict) in [
            ("https://example.com/other", Allow),
            ("https://EXAMPLE.com:443/x", Allow),
            ("https://example.com:444/x", External),
            ("http://example.com/", External),
            ("https://a.cdn.example.net/", Allow),
            ("https://cdn.example.net/", External),
            ("https://evilcdn.example.net/", External),
            ("https://a.cdn.example.net.evil/", External),
            ("http://127.0.0.1:8080/x", Allow),
            ("http://127.0.0.1:8081/x", External),
            ("https://example.com@evil.com/", Block),
            ("https://evil.com/", External),
            ("mailto:a@b.c", External),
            ("krate://app/", Block),
            ("krate://app/__krate/call", Block),
            ("file:///etc/passwd", Block),
            ("data:text/html,<b>x", Block),
            ("blob:https://example.com/uuid", Block),
            ("javascript:alert(1)", Block),
            ("about:blank", Allow),
            ("about:srcdoc", Block),
            ("https://app.localhost/", Block),
            ("https://APP.localhost./", Block),
            ("", Block),
            ("https://", Block),
            ("ftp://example.com/", Block),
            ("HTTPS://example.com/", Allow),
            ("https://example.com\\@evil.com/", Block),
            (" https://example.com/", Block),
        ] {
            assert_eq!(policy.decide(address), verdict, "{address}");
        }
        o.blocked = Blocked::Block;
        o.allow_any_https = true;
        let policy = Policy::new(&o).expect("a policy");
        assert_eq!(policy.decide("https://evil.com/"), Allow);
        assert_eq!(policy.decide("http://evil.com/"), Block);
        assert_eq!(policy.decide("mailto:a@b.c"), Block);
        assert_eq!(policy.decide("https://x.app.localhost/"), Block);
    }

    /// The cases of Go's `TestRemoteResolveErrors`.
    #[test]
    fn options_that_make_no_sense() {
        for url in [
            "",
            "krate://app/",
            "file:///x",
            "https://u:p@a.test/",
            "javascript:1",
            "https://app.localhost/",
        ] {
            Policy::new(&options(url, &[])).expect_err(url);
        }
        for allow in [
            "https://*",
            "https://*.com",
            "https://a.*.test",
            "https://*.*.test",
            "https://b.test/path",
            "krate://app",
            "https://app.localhost",
            "https://*.app.localhost",
            "https://*.127.0.0.1",
        ] {
            Policy::new(&options("https://a.test/", &[allow])).expect_err(allow);
        }
        for name in ["../x", "persist:", ".x", &"x".repeat(65)] {
            Partition::parse(name).expect_err(name);
        }
        let read = |json| serde_json::from_str::<RemoteOptions>(json);
        read(r#"{"url":"https://a.test/","blocked":"maybe"}"#).expect_err("a mode");
        let o = read(r#"{"allowAnyHttps":true,"blocked":"block"}"#).expect("options");
        assert!(o.allow_any_https && o.blocked == Blocked::Block);
    }

    #[test]
    fn partitions() {
        let is = |text| {
            let p = Partition::parse(text).expect(text);
            (p.name, p.persistent)
        };
        assert_eq!(is(""), ("default".into(), true));
        assert_eq!(is("persist:shop"), ("shop".into(), true));
        assert_eq!(is("shop"), ("shop".into(), false));
    }

    #[test]
    fn partitions_have_places_of_their_own() {
        let kept = |name: &str| Partition {
            name: name.into(),
            persistent: true,
        };
        let long = "x".repeat(64);
        let names = ["shop", "Shop", "SHOP", &long, "default"].map(|n| profile_name(&kept(n)));
        assert_eq!((&*names[0], &*names[4]), ("kr-p-shop", "kr-p-default"));
        let mut folded = names.map(|n| n.to_lowercase()).to_vec();
        assert!(folded.iter().all(|n| n.len() <= 64));
        folded.sort_unstable();
        folded.dedup();
        assert_eq!(folded.len(), 5);
        let short = Partition {
            persistent: false,
            ..kept("shop")
        };
        assert_eq!(profile_name(&short), "kr-m-shop");

        // What Go's partitionUUID gives.
        let id = data_store_id("shop").map(|b| format!("{b:02x}")).concat();
        assert_eq!(id, "b2c4dab473ba5cb8b6fda6fecf7d5442");
        assert!(is_app_address("https://app.localhost/x"));
        assert!(!is_app_address("https://app.localhost.test/x"));
    }

    #[test]
    fn patterns_fit_addresses() {
        for (pattern, address, fits) in [
            ("<all_urls>", "http://a.test/", true),
            ("<all_urls>", "file:///x", false),
            ("*://*/*", "https://a.test/x?y", true),
            ("https://a.test/*", "http://a.test/", false),
            ("*://*.a.test/*", "https://b.a.test/", true),
            ("*://*.a.test/*", "https://a.test/", false),
            ("*://a.test/ads/*.js", "https://a.test/ads/x/y.js", true),
            ("*://a.test/ads/*.js", "https://a.test/ads/x.js?v=1", false),
            ("*://a.test/a*b*b", "https://a.test/ab", false),
            ("*://a.test/a*b*b", "https://a.test/abb", true),
            ("*://a.test:81/*", "http://a.test:81/", true),
            ("*://a.test:81/*", "http://a.test/", false),
            ("*://a.test/x", "http://a.test:81/x", true),
        ] {
            let p = Pattern::parse(pattern).expect(pattern);
            let url = Url::parse(address).expect(address);
            assert_eq!(p.fits(&url), fits, "{pattern} and {address}");
        }
        for bad in [
            "a.test",
            "ftp://a/",
            "*://a.test",
            "*:///x",
            "*://a*/",
            "*://*.*.a/",
        ] {
            Pattern::parse(bad).expect_err(bad);
        }
    }

    fn rules(json: &str) -> Checked<Rules> {
        Rules::new(&serde_json::from_str::<Vec<Rule>>(json).expect("json"))
    }

    #[test]
    fn rules_act_on_requests() {
        let all = rules(
            r#"[{"urls":["*://a.test/*"],"action":"headers","headers":{"X-A":"1","X-B":"1"}},
                {"urls":["*://a.test/*"],"action":"headers","headers":{"X-B":"2"}},
                {"urls":["*://a.test/old"],"action":"redirect","redirect":"https://a.test/new"},
                {"urls":["*://a.test/old"],"action":"redirect","redirect":"https://b.test/"},
                {"urls":["*://*.ads.test/*","https://x.test:8443/a.b"],"action":"block"}]"#,
        )
        .expect("rules");
        let effect = all.effect("https://a.test/old");
        assert_eq!(effect.redirect.as_deref(), Some("https://a.test/new"));
        let headers: Vec<_> = effect.headers.values().map(String::as_str).collect();
        assert_eq!(headers, ["1", "2"]);
        assert!(all.effect("http://x.ads.test/").block);
        assert_eq!(all.effect("https://c.test/"), Effect::default());

        let json = all.content_blocker().expect("blocks");
        let filters: serde_json::Value = serde_json::from_str(&json).expect("json");
        let filter = |n: usize| filters[n]["trigger"]["url-filter"].as_str().expect("text");
        assert_eq!(filter(0), r"^https?://[^/]*\.ads\.test(:[0-9]*)?/.*");
        assert_eq!(filter(1), r"^https://x\.test:8443/a\.b$");
        assert_eq!(rules("[]").expect("none").content_blocker(), None);
    }

    #[test]
    fn rules_are_checked() {
        for bad in [
            r#"[{"urls":[],"action":"block"}]"#,
            r#"[{"urls":["*://a/*"],"action":"drop"}]"#,
            r#"[{"urls":["*://a/*"],"action":"redirect","redirect":"file:///x"}]"#,
            r#"[{"urls":["*://a/*"],"action":"headers"}]"#,
            r#"[{"urls":["*://a/*"],"action":"headers","headers":{"Host":"x"}}]"#,
            r#"[{"urls":["*://a/*"],"action":"headers","headers":{"X-A":"a\r\nb"}}]"#,
        ] {
            let e = rules(bad).expect_err(bad);
            assert!(e.starts_with("rule 0: "), "{e}");
        }
    }

    fn page(o: &RemoteOptions) -> (Stores, Rc<Page>) {
        let stores = Stores::default();
        let page = Page::new(Policy::new(o).expect("a policy"), &stores).expect("a page");
        (stores, page)
    }

    #[test]
    fn navigations_go_through_the_policy_and_the_rules() {
        let o = options("https://a.test/", &["https://b.test"]);
        let (stores, page) = page(&o);
        let none = |_: &BTreeMap<String, String>| false;
        let step = |url: &str, opens| page.step(url, "GET", opens, none);
        let loads = |url: &str| Step::Load {
            told: None,
            url: url.into(),
            headers: BTreeMap::new(),
        };
        let blocked = |url: &str, verdict| {
            Step::Stop(RemoteEvent::Blocked {
                url: url.into(),
                verdict,
            })
        };
        assert_eq!(step("https://b.test/x", false), Step::Go);
        assert_eq!(step("https://b.test/x", true), loads("https://b.test/x"));
        assert_eq!(step("about:blank", false), Step::Go);
        assert_eq!(
            step("about:blank", true),
            blocked("about:blank", Verdict::Block)
        );
        for url in ["krate://app/", "https://app.localhost/", "file:///x", ""] {
            assert_eq!(step(url, true), blocked(url, Verdict::Block));
            assert_eq!(step(url, false), blocked(url, Verdict::Block));
            page.check(url).expect_err(url);
        }
        page.check("about:blank")
            .expect_err("the app has no use for it");
        page.check("https://b.test/").expect("allowed");

        let set = rules(
            r#"[{"urls":["*://a.test/old"],"action":"redirect","redirect":"https://a.test/new"},
                {"urls":["*://b.test/*"],"action":"redirect","redirect":"https://b.test/"},
                {"urls":["*://a.test/h"],"action":"headers","headers":{"X-A":"1"}},
                {"urls":["*://a.test/no"],"action":"block"}]"#,
        );
        stores
            .get(&page.policy.partition)
            .rules
            .replace(set.expect("rules"));
        let told = |step: Step| match step {
            Step::Stop(RemoteEvent::Request { action, .. }) => (action, String::new()),
            Step::Load {
                told: Some(RemoteEvent::Request { action, .. }),
                url,
                ..
            } => (action, url),
            other => panic!("{other:?}"),
        };
        assert_eq!(told(step("https://a.test/no", true)).0, "block");
        assert_eq!(
            told(step("https://a.test/old", false)),
            ("redirect", "https://a.test/new".into())
        );
        assert_eq!(step("https://b.test/", false), Step::Go, "its own target");
        assert_eq!(told(step("https://a.test/h", false)).0, "headers");
        let has = page.step("https://a.test/h", "GET", false, |h| h["X-A"] == "1");
        assert_eq!(has, Step::Go);
        let form = page.step("https://a.test/h", "POST", false, none);
        assert_eq!(form, Step::Go, "the body of a form is not lost");
    }

    #[test]
    fn a_message_needs_the_token_and_the_origin_of_the_engine() {
        let mut o = options("https://a.test/", &[]);
        o.messages = true;
        let (_, first) = page(&o);
        let (_, other) = page(&o);
        let token = first.token.clone();
        assert_eq!(token.len(), 32);
        assert_ne!(token, other.token);
        let text = |token: &str, origin: &str, json: &str| format!("{token}\n{origin}\n{json}");
        let good = text(&token, "https://a.test", r#"{"$b":5}"#);
        assert_eq!(
            first.message(&good, "https://a.test"),
            Some(RemoteEvent::Message {
                origin: "https://a.test".into(),
                data: serde_json::json!({ "$b": 5 }),
            })
        );
        // The document that runs is another one than the engine tells of.
        assert_eq!(first.message(&good, "https://b.test"), None);
        assert_eq!(first.message(&good, ""), None);
        assert_eq!(other.message(&good, "https://a.test"), None);
        let large = format!("\"{}\"", "x".repeat(MAX_MESSAGE));
        for bad in [
            String::new(),
            "1".into(),
            text("", "https://a.test", "1"),
            text(&token[1..], "https://a.test", "1"),
            text(&token, "https://a.test", "{"),
            text(&token, "https://a.test", &large),
        ] {
            assert_eq!(first.message(&bad, "https://a.test"), None);
        }
        o.messages = false;
        let (_, silent) = page(&o);
        assert_eq!(silent.script("f"), None);
        let empty = text("", "https://a.test", "1");
        assert_eq!(silent.message(&empty, "https://a.test"), None);
        silent.commit("https://a.test/");
        silent.delivery("*", "1").expect_err("no messages");
    }

    #[test]
    fn a_message_reaches_the_document_that_runs() {
        let mut o = options("https://a.test/", &[]);
        o.messages = true;
        let (_, page) = page(&o);
        page.delivery("*", "1").expect_err("no document yet");
        page.commit("https://a.test/x");
        page.delivery("https://b.test", "1").expect_err("elsewhere");
        let js = page
            .delivery("https://a.test", r#"{"a":"</script>'"}"#)
            .expect("a script");
        assert!(
            js.contains(r#"JSON.parse("{\"a\":\"</script>'\"}")"#),
            "{js}"
        );
        let large = "1".repeat(MAX_MESSAGE + 1);
        page.delivery("*", &large).expect_err("too large");

        // A page on its way has not taken over, one that moved within the
        // site has.
        assert_eq!(page.address("https://b.test/"), "https://a.test/x");
        assert_eq!(page.address("https://a.test/y"), "https://a.test/y");
        assert_eq!(page.first(), "https://a.test/x");
        page.commit("https://b.test/");
        assert_eq!(page.first(), "https://a.test/", "never where it may not go");
    }

    #[test]
    fn proxies_are_checked() {
        let read = |json| serde_json::from_str::<Proxy>(json);
        let fixed = read(r#"{"mode":"fixed","url":"socks5://127.0.0.1:9","bypass":["x"]}"#);
        fixed.expect("a proxy").check().expect("good");
        let system = read(r#"{"mode":"system","url":"","bypass":[]}"#).expect("a proxy");
        assert_eq!(system, Proxy::System);
        read(r#"{"mode":"auto"}"#).expect_err("no such mode");
        for url in ["", "ftp://a", "socks5://", "a:80"] {
            let fixed = Proxy::Fixed {
                url: url.into(),
                bypass: Vec::new(),
            };
            fixed.check().expect_err(url);
        }
    }
}
