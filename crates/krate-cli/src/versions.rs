//! Versions and dist-tags, and what the npm registry says about them.

use std::cmp::Ordering;
use std::time::Duration;

pub const CORE: &str = "@krate/core";

/// A version, ordered as semver orders them (build metadata is ignored).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    release: [u64; 3],
    /// The prerelease identifiers, empty for a release.
    pre: Vec<String>,
}

impl Version {
    /// "0.5.1", "v0.6.0-alpha.3", "1.0.0+build".
    pub fn parse(v: &str) -> Option<Version> {
        let v = v.trim();
        let v = v.strip_prefix('v').unwrap_or(v);
        let word = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        };
        let (v, build) = v.split_once('+').map_or((v, None), |(v, b)| (v, Some(b)));
        let (release, pre) = v.split_once('-').map_or((v, None), |(v, p)| (v, Some(p)));
        if build.is_some_and(|b| !word(b)) || pre.is_some_and(|p| !word(p)) {
            return None;
        }
        let mut parts = release.split('.').map(|n| {
            n.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| n.parse::<u64>().ok())
                .flatten()
        });
        let release = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then(|| Version {
            release,
            pre: pre
                .map(|p| p.split('.').map(str::to_owned).collect())
                .unwrap_or_default(),
        })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let pre = || match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                let mut pairs = self.pre.iter().zip(&other.pre).map(|(a, b)| {
                    match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(a), Ok(b)) => a.cmp(&b),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        (Err(_), Err(_)) => a.cmp(b),
                    }
                });
                pairs
                    .find(|o| o.is_ne())
                    .unwrap_or_else(|| self.pre.len().cmp(&other.pre.len()))
            }
        };
        self.release.cmp(&other.release).then_with(pre)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// How two versions compare, None when either is not one.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(Version::parse(a)?.cmp(&Version::parse(b)?))
}

/// The version argument of `krate upgrade`: a version (with or without a
/// leading v) or a dist-tag such as latest or next.
pub fn parse_target(arg: &str) -> Result<String, String> {
    let arg = arg.trim();
    if arg.is_empty() {
        return Ok("latest".into());
    }
    if Version::parse(arg).is_some() {
        return Ok(arg.strip_prefix('v').unwrap_or(arg).to_owned());
    }
    let tag = arg.starts_with(|c: char| c.is_ascii_lowercase())
        && arg
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if tag {
        return Ok(arg.to_owned());
    }
    Err(format!(
        "{arg:?} is not a version or a dist-tag (expected 0.5.1, latest, next, ...)"
    ))
}

/// The npm registry of the lookups: the one the package manager is
/// configured with, else the public one.
pub fn registry() -> String {
    ["npm_config_registry", "NPM_CONFIG_REGISTRY"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .map_or_else(
            || "https://registry.npmjs.org".into(),
            |v| v.trim_end_matches('/').to_owned(),
        )
}

/// The version a dist-tag of @krate/core points at.
pub fn lookup(registry: &str, tag: &str, timeout: Duration) -> Result<String, String> {
    let url = format!("{registry}/{}/{tag}", CORE.replace('/', "%2F"));
    let agent = concat!("krate/", env!("CARGO_PKG_VERSION"));
    let (status, body) = krate_build::net::get(&url, agent, timeout, 1 << 20)?;
    if status != 200 {
        return Err(format!("registry answered {status} for {CORE}@{tag}"));
    }
    serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("version")?.as_str().map(str::to_owned))
        .filter(|v| Version::parse(v).is_some())
        .ok_or_else(|| format!("registry returned no usable version for {CORE}@{tag}"))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    /// A registry that gives every request the same answer. Returns its URL
    /// and the paths asked for.
    pub fn stub(status: u16, body: &str) -> (String, std::sync::mpsc::Receiver<String>) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let (tx, asked) = std::sync::mpsc::channel();
        let answer = format!(
            "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut buf = [0; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let _ = tx.send(head.split(' ').nth(1).unwrap_or("").to_owned());
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        (url, asked)
    }

    #[test]
    fn versions_are_ordered_as_semver_does() {
        let order = [
            "0.5.0-alpha",
            "0.5.0-alpha.2",
            "0.5.0-alpha.10",
            "0.5.0-beta.1",
            "v0.5.0",
            "0.5.1",
            "0.10.0",
        ];
        for w in order.windows(2) {
            assert_eq!(compare(w[0], w[1]), Some(Ordering::Less), "{w:?}");
            assert_eq!(compare(w[1], w[0]), Some(Ordering::Greater), "{w:?}");
        }
        assert_eq!(compare("1.0.0+a", "1.0.0+b"), Some(Ordering::Equal));
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "^1.2.3", "1.2.3-", "+1.2.3"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn upgrade_targets() {
        for (arg, want) in [
            ("", "latest"),
            ("v0.5.1", "0.5.1"),
            ("0.6.0-rc.1", "0.6.0-rc.1"),
            (" next ", "next"),
        ] {
            assert_eq!(parse_target(arg).as_deref(), Ok(want), "{arg}");
        }
        for bad in ["^0.5.0", "../x", "Next", "0.5"] {
            assert!(parse_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_registry_is_asked_for_the_tag() {
        let ask = |url: &str| lookup(url, "next", Duration::from_secs(10));
        let (url, asked) = stub(200, r#"{"name":"@krate/core","version":"0.7.0-alpha.3"}"#);
        assert_eq!(ask(&url).as_deref(), Ok("0.7.0-alpha.3"));
        assert_eq!(asked.recv().unwrap(), "/@krate%2Fcore/next");
        let (url, _asked) = stub(404, "{}");
        let e = ask(&url).unwrap_err();
        assert!(e.contains("404 for @krate/core@next"), "{e}");
        for body in ["{}", "<html>", r#"{"version":"soon"}"#] {
            let (url, _asked) = stub(200, body);
            assert!(
                ask(&url).unwrap_err().contains("no usable version"),
                "{body}"
            );
        }
    }
}
