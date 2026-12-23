//! The cookies an app keeps with `@krate/app/cookies`, by the address they are
//! of. There is no engine that sends them: pages reach their app only.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use krate_native_platform::site::{Cookie, SameSite, cookie_site, is_sent_to};
use krate_native_platform::{Error, Result};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Jar {
    file: Option<PathBuf>,
    all: RefCell<Vec<Cookie>>,
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as i64)
}

fn expired(c: &Cookie) -> bool {
    c.expires.is_some_and(|at| at <= now())
}

/// Scheme, host and path of an address cookies can be of.
fn parts(url: &str) -> Result<(bool, String, String)> {
    let (site, host) = cookie_site(url)?;
    let secure = site.starts_with("https:");
    let rest = url.split_once("://").map_or("", |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let path = rest.find('/').map_or("/", |at| &rest[at..]);
    Ok((secure, host.to_ascii_lowercase(), path.to_owned()))
}

/// RFC 6265, 5.1.4.
fn path_match(path: &str, of: &str) -> bool {
    path == of
        || path
            .strip_prefix(of)
            .is_some_and(|rest| of.ends_with('/') || rest.starts_with('/'))
}

fn of_json(v: &Value) -> Option<Cookie> {
    let text = |k: &str| v.get(k)?.as_str().map(str::to_owned);
    let set = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or_default();
    Some(Cookie {
        name: text("name")?,
        value: text("value")?,
        domain: text("domain")?,
        path: text("path")?,
        expires: v.get("expires").and_then(Value::as_i64),
        secure: set("secure"),
        http_only: set("httpOnly"),
        same_site: match text("sameSite").as_deref() {
            Some("none") => Some(SameSite::None),
            Some("lax") => Some(SameSite::Lax),
            Some("strict") => Some(SameSite::Strict),
            _ => None,
        },
    })
}

impl Jar {
    /// `dir` is where it is kept between runs.
    pub fn new(dir: Option<&std::path::Path>) -> Self {
        let file = dir.map(|d| d.join("cookies.json"));
        let read = file.as_ref().and_then(|f| std::fs::read(f).ok());
        let all: Vec<Value> = read
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            file,
            all: RefCell::new(all.iter().filter_map(of_json).collect()),
        }
    }

    /// Those without an end last as long as the app runs.
    fn save(&self) -> Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let all = self.all.borrow();
        let kept = all.iter().filter(|c| c.expires.is_some() && !expired(c));
        let kept: Vec<Value> = kept
            .map(|c| {
                json!({
                    "name": c.name, "value": c.value, "domain": c.domain,
                    "path": c.path, "expires": c.expires, "secure": c.secure,
                    "httpOnly": c.http_only, "sameSite": c.same_site,
                })
            })
            .collect();
        let failed = |e: std::io::Error| Error::Failed(format!("writing the cookies: {e}"));
        let text = Value::Array(kept).to_string();
        std::fs::write(file, text).map_err(failed)
    }

    pub fn list(&self, url: &str) -> Result<Vec<Cookie>> {
        let (secure, host, path) = parts(url)?;
        let all = self.all.borrow();
        let found = all.iter().filter(|c| {
            !expired(c)
                && (secure || !c.secure)
                && is_sent_to(&c.domain, &host)
                && path_match(&path, &c.path)
        });
        Ok(found.cloned().collect())
    }

    pub fn set(&self, url: &str, cookie: &Cookie) -> Result<()> {
        let (_, host, _) = parts(url)?;
        let mut c = cookie.clone();
        if c.domain.is_empty() {
            c.domain = host;
        } else {
            let bare = c.domain.trim_start_matches('.').to_ascii_lowercase();
            c.domain = format!(".{bare}");
            if !is_sent_to(&c.domain, &host) {
                let why = format!("a cookie of {} set for {host}", c.domain);
                return Err(Error::Unsupported(why));
            }
        }
        if c.path.is_empty() {
            "/".clone_into(&mut c.path);
        }
        {
            let mut all = self.all.borrow_mut();
            all.retain(|o| (&o.name, &o.domain, &o.path) != (&c.name, &c.domain, &c.path));
            if !expired(&c) {
                all.push(c);
            }
        }
        self.save()
    }

    pub fn delete(&self, url: &str, name: &str) -> Result<()> {
        let found = self.list(url)?;
        let gone = found.iter().filter(|c| c.name == name);
        let gone: Vec<&Cookie> = gone.collect();
        self.all.borrow_mut().retain(|c| !gone.contains(&c));
        self.save()
    }

    pub fn clear(&self) -> Result<()> {
        self.all.borrow_mut().clear();
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, expires: Option<i64>) -> Cookie {
        Cookie {
            name: name.into(),
            value: "v".into(),
            expires,
            ..Cookie::default()
        }
    }

    #[test]
    fn cookies_are_of_their_address_and_outlive_the_run_with_an_end() {
        let dir = std::env::temp_dir().join(format!("krate-jar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let jar = Jar::new(Some(&dir));
        let mut kept = cookie("kept", Some(now() + 60_000));
        kept.path = "/a".into();
        jar.set("https://site.example/x", &kept).unwrap();
        jar.set("https://site.example", &cookie("session", None))
            .unwrap();
        jar.set("https://site.example", &cookie("old", Some(1)))
            .unwrap();
        let names = |jar: &Jar, url| {
            let found = jar.list(url).unwrap();
            found.into_iter().map(|c| c.name).collect::<Vec<_>>()
        };
        assert_eq!(names(&jar, "https://site.example/a/b"), ["kept", "session"]);
        assert_eq!(names(&jar, "https://site.example/ab"), ["session"]);
        assert_eq!(names(&jar, "https://other.example/a"), [""; 0]);
        assert!(jar.list("krate://app/").is_err());
        let again = Jar::new(Some(&dir));
        assert_eq!(names(&again, "https://site.example/a"), ["kept"]);
        again.delete("https://site.example/a", "kept").unwrap();
        assert_eq!(names(&Jar::new(Some(&dir)), "https://site.example/a"), [""; 0]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
