//! The descriptor of a resolved `defineAuth()` instance
//! (packages/auth/src/native.ts), as the sidecar reports it, and the
//! responses the package's middleware and handler would give.

use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, StatusCode};
use regex::Regex;
use serde::Deserialize;
use url::Url;

use crate::body::{self, Response};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Descriptor {
    version: u32,
    pub enabled: bool,
    base_path: String,
    /// AUTH_URL's origin.
    origin: Option<String>,
    /// Why no session can be read.
    pub unavailable: Option<String>,
    pub secure: Option<bool>,
    pub cookie_names: CookieNames,
    pub secrets: Vec<String>,
    pub tokens: bool,
    pub admit: bool,
    pub authorized: bool,
    pub update_age: f64,
    sign_in: String,
    error_page: String,
    protect: Vec<Protect>,
    rate_limit: Option<RateLimit>,
    limits: Vec<LimitRoute>,
    #[serde(skip)]
    pub rules: Vec<Rule>,
}

#[derive(Deserialize)]
pub struct CookieNames {
    pub secure: String,
    pub plain: String,
}

#[derive(Deserialize)]
struct RateLimit {
    window: f64,
}

#[derive(Deserialize)]
pub struct LimitRoute {
    method: String,
    path: String,
    pub action: String,
    pub max: f64,
}

#[derive(Deserialize)]
struct Protect {
    source: String,
    #[serde(default)]
    roles: Option<Vec<String>>,
    #[serde(default)]
    redirect: Option<String>,
    #[serde(default)]
    status: Option<u16>,
}

/// A `protect` rule, compiled.
pub struct Rule {
    /// None matches every path.
    pattern: Option<Regex>,
    pub roles: Vec<String>,
    redirect: Option<String>,
    status: Option<StatusCode>,
}

impl Rule {
    fn new(p: Protect) -> Option<Rule> {
        let status = match p.status {
            None | Some(0) => None,
            Some(s) => Some(StatusCode::from_u16(s).ok()?),
        };
        Some(Rule {
            pattern: compile(&p.source)?,
            roles: p.roles.unwrap_or_default(),
            redirect: p.redirect.filter(|r| !r.is_empty()),
            status,
        })
    }

    /// `matchesPath()`.
    pub fn matches(&self, path: &str) -> bool {
        let trimmed = path.trim_end_matches('/');
        let path = if trimmed.is_empty() { "/" } else { trimmed };
        self.pattern.as_ref().is_none_or(|re| re.is_match(path))
    }
}

/// `compilePattern()`. The outer None is a pattern that does not compile.
#[allow(clippy::option_option)]
fn compile(source: &str) -> Option<Option<Regex>> {
    if source.is_empty() || source == "/" {
        return Some(None);
    }
    let segs: Vec<&str> = source.split('/').filter(|s| !s.is_empty()).collect();
    let is_name = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let (mut re, mut open) = (String::new(), false);
    for (i, seg) in segs.iter().enumerate() {
        let last = i + 1 == segs.len();
        let param = seg.strip_prefix(':');
        let named = |suffix: &str| {
            param
                .and_then(|p| p.strip_suffix(suffix))
                .is_some_and(is_name)
        };
        if *seg == "**" || named("*") {
            re.push_str("(?:/.*)?");
            open = true;
            if !last {
                break;
            }
        } else if *seg == "*" {
            re.push_str("/[^/]+");
            open |= last;
        } else if named("") {
            re.push_str("/[^/]+");
        } else if named("+") {
            re.push_str("/.+");
            open = true;
        } else if named("?") {
            re.push_str("(?:/[^/]+)?");
        } else {
            re.push('/');
            re.push_str(&regex::escape(seg));
        }
    }
    let tail = if open { "" } else { "(?:/.*)?" };
    // `s`: a decoded path may hold a line break.
    Regex::new(&format!("(?s)^{re}{tail}/?$")).ok().map(Some)
}

impl Descriptor {
    /// None when there is none or this server does not understand it, which
    /// leaves every decision to the package.
    pub fn parse(v: &serde_json::Value) -> Option<Descriptor> {
        if v.is_null() {
            return None;
        }
        // serde's message could quote a secret: only the fact is logged.
        let Ok(mut d) = serde_json::from_value::<Descriptor>(v.clone()) else {
            krate_diag::errln!(
                "  [krate] @krate/auth runs in JavaScript only: update it together with Krate"
            );
            return None;
        };
        if d.version != 1 {
            return None;
        }
        for p in std::mem::take(&mut d.protect) {
            d.rules.push(Rule::new(p)?);
        }
        Some(d)
    }

    pub fn base_path(&self) -> &str {
        self.base_path.trim_end_matches('/')
    }

    /// The limit on `rest`, a path below the base path, with its window.
    pub fn limit_for(&self, method: &Method, rest: &str) -> Option<(&LimitRoute, f64)> {
        let window = self.rate_limit.as_ref()?.window;
        // The handler decodes each segment again.
        let rest: Vec<String> = rest
            .split('/')
            .filter(|s| !s.is_empty())
            .map(crate::url::decode)
            .collect();
        let rest = rest.join("/");
        self.limits
            .iter()
            .find(|l| l.path == rest && l.method == method.as_str())
            .map(|l| (l, window))
    }

    /// The response to an anonymous request a rule covers.
    pub fn unauthenticated(&self, rule: &Rule, url: &Url, headers: &HeaderMap) -> Response {
        if let Some(to) = &rule.redirect {
            return sign_in_redirect(to, url);
        }
        if let Some(s) = rule.status {
            let msg = match s.as_u16() {
                404 => "not found",
                403 => "forbidden",
                _ => "unauthorized",
            };
            return deny(url, headers, s, msg);
        }
        if wants_json(url, headers) {
            return deny(url, headers, StatusCode::UNAUTHORIZED, "unauthorized");
        }
        sign_in_redirect(&self.sign_in, url)
    }

    /// The response to a session without one of the rule's roles.
    pub fn wrong_role(rule: &Rule, url: &Url, headers: &HeaderMap) -> Response {
        if rule.status == Some(StatusCode::NOT_FOUND) {
            return deny(url, headers, StatusCode::NOT_FOUND, "not found");
        }
        deny(url, headers, StatusCode::FORBIDDEN, "forbidden")
    }

    /// The handler's answer to a refused attempt: 429 for a JSON client,
    /// the error page for a form post.
    pub fn rate_limited(&self, headers: &HeaderMap, retry_after: u64) -> Response {
        let has = |n: &str, want: &str| header_str(headers, n).contains(want);
        let json = header_str(headers, "x-auth-return-redirect") == "1"
            || has("accept", "application/json")
            || has("content-type", "application/json");
        let origin = self.origin.clone().unwrap_or_else(|| {
            let host = header_str(headers, "host");
            format!("{}://{host}", crate::cors::scheme(headers))
        });
        let page = if self.error_page.starts_with("http") {
            self.error_page.clone()
        } else {
            format!("{origin}{}", self.error_page)
        };
        let mut r = match Url::parse(&page).ok().filter(|_| !json) {
            Some(mut to) => {
                set_query(&mut to, "error", "RateLimited");
                no_store(body::redirect(StatusCode::FOUND, to.as_str()))
            }
            None => no_store(body::json(
                StatusCode::TOO_MANY_REQUESTS,
                &serde_json::json!({
                    "error": "RateLimited",
                    "message": format!("too many attempts, retry in {retry_after}s"),
                }),
            )),
        };
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
        r
    }
}

fn header_str<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

fn wants_json(url: &Url, headers: &HeaderMap) -> bool {
    url.path().starts_with("/api/") || header_str(headers, "accept").contains("application/json")
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

pub fn deny(url: &Url, headers: &HeaderMap, status: StatusCode, msg: &str) -> Response {
    no_store(if wants_json(url, headers) {
        body::json(status, &serde_json::json!({ "error": msg }))
    } else {
        body::text(status, msg)
    })
}

/// `URLSearchParams.set()`.
fn set_query(url: &mut Url, name: &str, value: &str) {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut found = false;
    for (k, v) in url.query_pairs() {
        if k != name {
            pairs.push((k.into_owned(), v.into_owned()));
        } else if !found {
            found = true;
            pairs.push((name.to_owned(), value.to_owned()));
        }
    }
    if !found {
        pairs.push((name.to_owned(), value.to_owned()));
    }
    url.query_pairs_mut().clear().extend_pairs(pairs);
}

fn sign_in_redirect(target: &str, url: &Url) -> Response {
    let mut back = url.path().to_owned();
    if let Some(q) = url.query().filter(|q| !q.is_empty()) {
        back.push('?');
        back.push_str(q);
    }
    let Ok(mut to) = url.join("/").and_then(|origin| origin.join(target)) else {
        // Nowhere to send them: still refused.
        return no_store(body::text(StatusCode::UNAUTHORIZED, "unauthorized"));
    };
    set_query(&mut to, "callbackUrl", &back);
    no_store(body::redirect(StatusCode::FOUND, to.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `matchesPath()` over every pattern form, by the package itself.
    #[test]
    fn patterns_match_as_in_the_package() {
        let v = crate::auth::token::tests::vectors();
        let cases = v["patterns"].as_array().unwrap();
        assert!(cases.len() > 100);
        for c in cases {
            let (source, path) = (c[0].as_str().unwrap(), c[1].as_str().unwrap());
            let rule = Rule::new(Protect {
                source: source.to_owned(),
                roles: None,
                redirect: None,
                status: None,
            })
            .unwrap();
            assert_eq!(
                rule.matches(path),
                c[2].as_bool().unwrap(),
                "{source} {path}"
            );
        }
    }

    #[test]
    fn an_unknown_description_is_left_to_the_package() {
        let mut v = crate::auth::token::tests::vectors()["descriptor"].clone();
        assert!(Descriptor::parse(&v).is_some());
        assert!(Descriptor::parse(&serde_json::Value::Null).is_none());
        v["version"] = 2.into();
        assert!(Descriptor::parse(&v).is_none());
        v["version"] = 1.into();
        v["protect"] = "everything".into();
        assert!(Descriptor::parse(&v).is_none());
    }

    #[test]
    fn a_query_value_is_replaced_in_place() {
        let mut u = Url::parse("http://a.test/x?a=1&error=old&b=2&error=again").unwrap();
        set_query(&mut u, "error", "new one");
        assert_eq!(u.as_str(), "http://a.test/x?a=1&error=new+one&b=2");
    }
}
