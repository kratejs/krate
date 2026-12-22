//! Cookies and the other data the engine keeps for a site.

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SameSite {
    None,
    Lax,
    Strict,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Empty for the host of the address. One that starts with a dot is for
    /// the hosts below it too.
    pub domain: String,
    pub path: String,
    /// Milliseconds since 1970; `None` ends with the session.
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<SameSite>,
}

/// What to remove. Nothing chosen means everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct SiteData {
    pub cookies: bool,
    /// What was loaded over HTTP.
    pub cache: bool,
    /// `localStorage`, `sessionStorage`, IndexedDB and service workers.
    pub storage: bool,
}

impl SiteData {
    pub fn chosen(self) -> Self {
        if self.cookies || self.cache || self.storage {
            return self;
        }
        Self {
            cookies: true,
            cache: true,
            storage: true,
        }
    }
}

/// The host of an address with a scheme and a host, but no user.
pub fn host_of(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    let named = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    if !named || authority.contains('@') || authority.contains(char::is_whitespace) {
        return None;
    }
    let host = if authority.starts_with('[') {
        &authority[..=authority.find(']')?]
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

/// The address and the host of the site whose cookies a call is about. No engine
/// keeps any for other schemes, and that of the app is one on Linux and macOS.
pub(crate) fn cookie_site(url: &str) -> Result<(String, String)> {
    let scheme = url.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
    let scheme = scheme.filter(|s| s == "http" || s == "https");
    match (scheme, host_of(url)) {
        (Some(scheme), Some(host)) => {
            let rest = &url[scheme.len() + 3..];
            let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
            let host = host.trim_matches(['[', ']']).to_owned();
            Ok((format!("{scheme}://{authority}/"), host))
        }
        _ => Err(Error::Unsupported(format!(
            "a cookie of {url} (web engines keep them for http and https addresses only)"
        ))),
    }
}

/// Whether a cookie of `domain` is sent to `host`.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn is_sent_to(domain: &str, host: &str) -> bool {
    let (domain, host) = (domain.to_ascii_lowercase(), host.to_ascii_lowercase());
    let bare = domain.strip_prefix('.').unwrap_or(&domain);
    if bare.is_empty() || host.is_empty() {
        return false;
    }
    bare == host || (domain.starts_with('.') && host.ends_with(&domain))
}

impl Cookie {
    /// Checks what would break the header it travels in. libsoup does not look
    /// at the value; the other engines do.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if self.name.is_empty() || self.name.contains(['=', ';', ',', ' ', '\t', '\r', '\n']) {
            return Err(format!("cookie name {:?} is not valid", self.name));
        }
        if cfg!(target_os = "linux") && self.value.contains([';', '\r', '\n']) {
            return Err("cookie value cannot contain ';' or line breaks".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_have_a_host() {
        for (url, host) in [
            ("https://api.example.com/x?y", Some("api.example.com")),
            ("http://localhost:3000", Some("localhost")),
            ("http://[::1]:80/", Some("[::1]")),
            ("https://user@example.com", None),
            ("https://", None),
            ("example.com", None),
            ("1x://a", None),
        ] {
            assert_eq!(host_of(url), host, "{url}");
        }
        for (url, address, host) in [
            ("HTTPS://a.example/x?y#z", "https://a.example/", "a.example"),
            (
                "http://localhost:3000",
                "http://localhost:3000/",
                "localhost",
            ),
            ("http://[::1]:80/", "http://[::1]:80/", "::1"),
        ] {
            let site = cookie_site(url).expect("a site");
            assert_eq!(site, (address.into(), host.into()), "{url}");
        }
        assert!(cookie_site("krate://app/").is_err());
        assert!(cookie_site("https://user@a.example/").is_err());
    }

    #[test]
    fn cookies_go_to_their_hosts() {
        assert!(is_sent_to("a.example", "A.example"));
        assert!(is_sent_to(".example.com", "api.example.com"));
        assert!(is_sent_to(".example.com", "example.com"));
        assert!(!is_sent_to("example.com", "api.example.com"));
        assert!(!is_sent_to(".example.com", "badexample.com"));
        assert!(!is_sent_to("", "a") && !is_sent_to(".", "a"));
    }

    #[test]
    fn a_cookie_fits_its_header() {
        let cookie = |name: &str, value: &str| Cookie {
            name: name.into(),
            value: value.into(),
            ..Cookie::default()
        };
        assert_eq!(cookie("a", "b=c d").validate(), Ok(()));
        for name in ["", "a=b", "a b", "a\nb", "a,b"] {
            assert!(cookie(name, "x").validate().is_err(), "{name:?}");
        }
        for value in ["x;y", "x\ny"] {
            let refused = cookie("a", value).validate().is_err();
            assert_eq!(refused, cfg!(target_os = "linux"), "{value:?}");
        }
        let all = SiteData::default().chosen();
        assert!(all.cookies && all.cache && all.storage);
        let one = SiteData {
            cache: true,
            ..SiteData::default()
        };
        assert_eq!(one.chosen(), one);
    }
}
