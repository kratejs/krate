//! Pages of the web in views of an app.
//!
//! Such a view has an engine context of its own without the app's scheme and
//! scripts, so its page reaches neither the app nor the bridge. Every
//! navigation goes through [`Policy::decide`], on every system. The app and
//! the page only talk through messages, which a view has to allow.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

/// The largest message in either direction, in bytes of JSON.
pub const MAX_MESSAGE: usize = 1 << 20;
const MAX_ORIGINS: usize = 64;
const MAX_RULES: usize = 256;
const MAX_PATTERNS: usize = 64;
const MAX_HEADERS: usize = 32;

type Checked<T> = Result<T, String>;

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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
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
}
