//! Route protection without JavaScript (packages/auth/src/middleware.ts).
//!
//! The gate stands in for a middleware module that is nothing but
//! `auth.middleware`. For each request it gives the package's answer, or
//! says that only the package can. It never answers "allowed" for a case it
//! does not fully understand.

use std::sync::Arc;

use hyper::StatusCode;
use hyper::header::{HeaderMap, HeaderValue};
use ring::hmac;
use serde_json::Value;
use url::Url;

use super::describe::{Descriptor, Rule, deny};
use super::token::{self, Keys, Opened};
use crate::body::Response;

/// The largest session header sent on. Node refuses requests whose headers
/// exceed 16 KB; without the header the package decrypts the cookie.
const MAX_SESSION_HEADER: usize = 4096;
const MAX_HEADERS: usize = 14 * 1024;

pub struct Gate {
    d: Arc<Descriptor>,
    /// Keys for the `__Secure-` cookie name and for the plain one.
    secure: Keys,
    plain: Keys,
    header_key: hmac::Key,
}

/// A request as the gate sees it.
pub struct GateRequest<'a> {
    /// The URL the package would see.
    pub url: &'a Url,
    /// The decoded path below the base path: what is dispatched.
    pub path: &'a str,
    pub headers: &'a HeaderMap,
}

pub enum Verdict {
    /// The package's middleware would let it through unchanged.
    Pass,
    /// The package's middleware would answer it like this.
    Answer(Response),
    /// Only the package can decide: run the middleware.
    Script,
}

pub struct Checked {
    pub verdict: Verdict,
    /// A rule covers the path.
    pub protected: bool,
    /// The session header for the sidecar.
    pub session: Option<HeaderValue>,
}

impl Gate {
    pub fn new(d: Arc<Descriptor>, sidecar_secret: &str) -> Gate {
        Gate {
            secure: Keys::new(&d.secrets, &d.cookie_names.secure),
            plain: Keys::new(&d.secrets, &d.cookie_names.plain),
            header_key: token::header_key(sidecar_secret),
            d,
        }
    }

    pub fn descriptor(&self) -> &Arc<Descriptor> {
        &self.d
    }

    /// The first rule covering a path, under any spelling of it. The
    /// package compares the encoded path; the decoded one is what gets
    /// served, and `/x.html` may serve the page `/x`.
    fn rule(&self, req: &GateRequest<'_>) -> Option<&Rule> {
        let page = req.path.strip_suffix(".html");
        self.d.rules.iter().find(|r| {
            r.matches(req.url.path()) || r.matches(req.path) || page.is_some_and(|p| r.matches(p))
        })
    }

    /// Whether this is an auth endpoint, which rules never cover. Both
    /// spellings must agree.
    fn exempt(&self, req: &GateRequest<'_>) -> bool {
        let base = self.d.base_path();
        let below = |p: &str| {
            p.strip_prefix(base)
                .is_some_and(|r| r.is_empty() || r.starts_with('/'))
        };
        below(req.url.path()) && below(req.path)
    }

    /// `now` is in Unix milliseconds.
    pub fn check(&self, req: &GateRequest<'_>, now: i64) -> Checked {
        let d = &*self.d;
        let done = |verdict, protected, session| Checked {
            verdict,
            protected,
            session,
        };
        if !d.enabled {
            return done(Verdict::Pass, false, None);
        }
        let rule = if self.exempt(req) {
            None
        } else {
            self.rule(req)
        };
        let protected = rule.is_some();
        let session = self.session(req, now);
        let header = session
            .as_ref()
            .and_then(|(name, raw, s)| self.header(req.headers, name, raw, s));
        if d.authorized {
            return done(Verdict::Script, protected, header);
        }
        let Some(rule) = rule else {
            return done(Verdict::Pass, false, header);
        };
        if let Some(why) = &d.unavailable {
            let r = deny(req.url, req.headers, StatusCode::SERVICE_UNAVAILABLE, why);
            return done(Verdict::Answer(r), true, None);
        }
        let Some((_, _, session)) = session else {
            // An opaque or custom token is the package's to judge; without
            // a cookie there is nothing to judge.
            if !d.tokens && self.cookie(req.headers).is_some() {
                return done(Verdict::Script, true, None);
            }
            let r = d.unauthenticated(rule, req.url, req.headers);
            return done(Verdict::Answer(r), true, None);
        };
        // A session callback or event runs first, and a session due for a
        // refresh gets its new cookie from the package.
        let issued = session.claims.get("iat").and_then(Value::as_f64);
        let stale = now as f64 - issued.unwrap_or(0.0) * 1000.0 > d.update_age * 1000.0;
        if !d.admit || stale {
            return done(Verdict::Script, true, header);
        }
        if !rule.roles.is_empty() {
            let role = session.claims.get("role").and_then(Value::as_str);
            if !role.is_some_and(|r| !r.is_empty() && rule.roles.iter().any(|x| x == r)) {
                let r = Descriptor::wrong_role(rule, req.url, req.headers);
                return done(Verdict::Answer(r), true, None);
            }
        }
        done(Verdict::Pass, true, header)
    }

    /// The session cookie's name and value.
    fn cookie(&self, headers: &HeaderMap) -> Option<(&str, String)> {
        let name = self.cookie_name(headers);
        let raw = token::read_chunked(&token::cookies(headers), name)?;
        Some((name, raw))
    }

    fn is_secure(&self, headers: &HeaderMap) -> bool {
        self.d
            .secure
            .unwrap_or_else(|| crate::cors::scheme(headers) == "https")
    }

    fn cookie_name(&self, headers: &HeaderMap) -> &str {
        if self.is_secure(headers) {
            &self.d.cookie_names.secure
        } else {
            &self.d.cookie_names.plain
        }
    }

    /// The verified session of a request. None without one, and whenever
    /// sessions are not the built-in tokens.
    fn session(&self, req: &GateRequest<'_>, now: i64) -> Option<(&str, String, Opened)> {
        if !self.d.tokens || self.d.unavailable.is_some() {
            return None;
        }
        let (name, raw) = self.cookie(req.headers)?;
        let keys = if self.is_secure(req.headers) {
            &self.secure
        } else {
            &self.plain
        };
        let opened = keys.open(&raw, now.div_euclid(1000))?;
        // A token without a subject is nobody's session.
        let known = match opened.claims.get("sub") {
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
            _ => false,
        };
        known.then_some((name, raw, opened))
    }

    fn header(
        &self,
        headers: &HeaderMap,
        name: &str,
        raw: &str,
        session: &Opened,
    ) -> Option<HeaderValue> {
        // The claims are never larger than the cookie that held them.
        if raw.len() > MAX_SESSION_HEADER {
            return None;
        }
        let v = token::session_header(&self.header_key, name, raw, session);
        let others: usize = headers
            .iter()
            .map(|(k, v)| k.as_str().len() + v.len() + 4)
            .sum();
        if v.len() > MAX_SESSION_HEADER || others + v.len() > MAX_HEADERS {
            return None;
        }
        HeaderValue::from_str(&v).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::super::token::tests::vectors;
    use super::*;
    use hyper::header::{ACCEPT, COOKIE, LOCATION};

    fn gate(edit: impl FnOnce(&mut Value)) -> Gate {
        let mut v = vectors()["descriptor"].clone();
        edit(&mut v);
        Gate::new(Arc::new(Descriptor::parse(&v).unwrap()), "sidecar-secret")
    }

    struct Req(Url, String, HeaderMap);

    fn req(path: &str, cookie: Option<&str>) -> Req {
        let mut h = HeaderMap::new();
        if let Some(c) = cookie {
            let c = format!("krate-auth.session-token={c}");
            h.insert(COOKIE, HeaderValue::from_str(&c).unwrap());
        }
        let url = Url::parse(&format!("http://app.test{path}")).unwrap();
        let path = crate::url::clean_path(url.path()).unwrap();
        Req(url, path, h)
    }

    fn check(g: &Gate, r: &Req, now: i64) -> Checked {
        g.check(
            &GateRequest {
                url: &r.0,
                path: &r.1,
                headers: &r.2,
            },
            now * 1000,
        )
    }

    /// (status, location or "") of an answer; 0 for Pass, 1 for Script.
    fn outcome(c: &Checked) -> (u16, String) {
        match &c.verdict {
            Verdict::Pass => (0, String::new()),
            Verdict::Script => (1, String::new()),
            Verdict::Answer(r) => (
                r.status().as_u16(),
                r.headers()
                    .get(LOCATION)
                    .map_or(String::new(), |v| v.to_str().unwrap().to_owned()),
            ),
        }
    }

    fn token(name: &str) -> (String, i64) {
        let v = vectors();
        let c = v["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap()
            .clone();
        (
            c["token"].as_str().unwrap().to_owned(),
            c["now"].as_i64().unwrap(),
        )
    }

    /// The package's own middleware responses for the same requests.
    #[test]
    fn answers_are_the_packages_answers() {
        let v = vectors();
        let g = gate(|_| {});
        let cases = v["middleware"].as_array().unwrap();
        assert!(cases.len() > 30);
        for c in cases {
            let mut r = req(c["path"].as_str().unwrap(), c["token"].as_str());
            if let Some(a) = c["accept"].as_str() {
                r.2.insert(ACCEPT, HeaderValue::from_str(a).unwrap());
            }
            let got = check(&g, &r, c["now"].as_i64().unwrap());
            let want = (
                c["status"].as_u64().unwrap() as u16,
                c["location"].as_str().unwrap_or("").to_owned(),
            );
            assert_eq!(outcome(&got), want, "{c}");
        }
    }

    #[test]
    fn a_bad_cookie_is_no_session() {
        let g = gate(|_| {});
        let (_, now) = token("minted");
        for name in ["wrong secret", "expired", "not yet valid", "other cookie"] {
            let (t, now) = token(name);
            let c = check(&g, &req("/dashboard", Some(&t)), now);
            assert_eq!(outcome(&c).0, 302, "{name}");
            assert!(c.session.is_none(), "{name}");
        }
        for bad in ["", "x", "a.b.c.d.e", "....", "\"\""] {
            assert_eq!(
                outcome(&check(&g, &req("/dashboard", Some(bad)), now)).0,
                302
            );
        }
    }

    #[test]
    fn an_unusable_configuration_refuses_everything_protected() {
        let (t, now) = token("minted");
        let g = gate(|v| {
            v["secrets"] = Value::Array(Vec::new());
            v["unavailable"] = "authentication is not configured".into();
        });
        for cookie in [None, Some(t.as_str())] {
            let c = check(&g, &req("/dashboard", cookie), now);
            assert_eq!(outcome(&c).0, 503);
        }
        // Even when the package failed to say why.
        let g = gate(|v| v["secrets"] = Value::Array(Vec::new()));
        assert_eq!(
            outcome(&check(&g, &req("/dashboard", Some(&t)), now)).0,
            302
        );
    }

    #[test]
    fn what_needs_javascript_goes_to_javascript() {
        let (t, now) = token("minted");
        let anon = req("/dashboard", None);
        let user = req("/dashboard", Some(&t));
        let run = |g: &Gate, r: &Req| outcome(&check(g, r, now)).0;

        let authorized = gate(|v| v["authorized"] = true.into());
        assert_eq!((run(&authorized, &anon), run(&authorized, &user)), (1, 1));
        assert_eq!(run(&authorized, &req("/public", None)), 1);

        // Database sessions: no cookie is no session, any other needs a look.
        let database = gate(|v| v["tokens"] = false.into());
        assert_eq!((run(&database, &anon), run(&database, &user)), (302, 1));

        let callback = gate(|v| v["admit"] = false.into());
        assert_eq!((run(&callback, &anon), run(&callback, &user)), (302, 1));

        // Due for a refresh: the package sets the new cookie.
        let g = gate(|v| v["updateAge"] = 60.into());
        let c = check(&g, &user, now + 61);
        assert_eq!(outcome(&c).0, 1);
        assert!(c.session.is_some());
    }

    #[test]
    fn no_spelling_of_a_path_avoids_its_rule() {
        let g = gate(|_| {});
        for p in [
            "/dashboard",
            "/dashboard/",
            "/dashboard/x",
            "/dashboard.html",
            "/dashboard/index.html",
            "/%64ashboard",
            "/x/%2e%2e/dashboard",
            "//dashboard",
            "/dashboard%2Fx",
            "/dashboard/a%0Ab",
        ] {
            assert_eq!(outcome(&check(&g, &req(p, None), 0)).0, 302, "{p}");
        }
        // The two spellings disagree: the exemption needs both.
        let url = Url::parse("http://app.test/api/auth/x").unwrap();
        let c = g.check(
            &GateRequest {
                url: &url,
                path: "/dashboard",
                headers: &HeaderMap::new(),
            },
            0,
        );
        assert_eq!(outcome(&c).0, 401);
    }

    #[test]
    fn the_scheme_picks_the_cookie() {
        let (t, now) = token("minted");
        let g = gate(|_| {});
        let mut r = req("/dashboard", Some(&t));
        r.2.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        // A token for the plain name does not count as the secure cookie.
        assert_eq!(outcome(&check(&g, &r, now)).0, 302);
        let (secure, now) = token("secure cookie");
        let c = format!("__Secure-krate-auth.session-token={secure}");
        r.2.insert(COOKIE, HeaderValue::from_str(&c).unwrap());
        assert_eq!(outcome(&check(&g, &r, now)).0, 0);
    }

    #[test]
    fn a_large_session_gets_no_header() {
        let (t, now) = token("large");
        let c = check(&gate(|_| {}), &req("/dashboard", Some(&t)), now);
        assert_eq!(outcome(&c).0, 0);
        assert!(c.session.is_none());
    }
}
