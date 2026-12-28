use std::fmt::Write;

use hyper::HeaderMap;
use hyper::header::COOKIE;

/// A cookie to set with [`Response::cookie`](crate::Response::cookie):
/// for the whole site, until the browser closes, unless told otherwise.
#[derive(Clone, Debug)]
pub struct Cookie {
    name: String,
    value: String,
    attributes: String,
    path: String,
}

impl Cookie {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Cookie {
        Cookie {
            name: name.into(),
            value: value.into(),
            attributes: String::new(),
            path: "/".into(),
        }
    }

    /// Removes the cookie from the browser.
    pub fn delete(name: impl Into<String>) -> Cookie {
        Cookie::new(name, "").max_age(0)
    }

    fn with(mut self, attribute: std::fmt::Arguments<'_>) -> Cookie {
        let _ = write!(self.attributes, "; {attribute}");
        self
    }

    pub fn path(mut self, path: impl Into<String>) -> Cookie {
        self.path = path.into();
        self
    }

    pub fn domain(self, domain: &str) -> Cookie {
        self.with(format_args!("Domain={domain}"))
    }

    /// Seconds until it expires.
    pub fn max_age(self, seconds: u64) -> Cookie {
        self.with(format_args!("Max-Age={seconds}"))
    }

    /// Hidden from scripts in the page.
    pub fn http_only(self) -> Cookie {
        self.with(format_args!("HttpOnly"))
    }

    /// Sent over HTTPS only.
    pub fn secure(self) -> Cookie {
        self.with(format_args!("Secure"))
    }

    /// `Lax`, `Strict` or `None`.
    pub fn same_site(self, mode: &str) -> Cookie {
        self.with(format_args!("SameSite={mode}"))
    }

    pub(crate) fn header(&self) -> String {
        format!(
            "{}={}; Path={}{}",
            self.name,
            encode(&self.value),
            self.path,
            self.attributes
        )
    }
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\' | b'%') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The value of a request cookie, unquoted and percent-decoded.
pub(crate) fn find(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| {
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(v);
            crate::values::percent_decode(v)
        })
}
