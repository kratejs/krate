//! Directories, facts about the machine, and links that open elsewhere.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use krate_native_platform::secrets;
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Serialize;
use url::Url;

use super::desk::platform_error;
use super::dirs::{AppDirs, AppInfo, ensure_private};
use super::{blocking, encode, func};
use crate::registry::Registration;

const MAX_URL: usize = 8192;
const MAX_SECRET_KEY: usize = 256;
const MAX_SECRET: usize = 1 << 20;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    os: &'static str,
    arch: &'static str,
    os_version: String,
    hostname: String,
    locale: String,
    app_id: String,
    app_version: String,
}

/// A BCP 47 tag from the POSIX variables. "C" and "POSIX" say nothing.
fn locale_from(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| {
        let value = var(name)?;
        let tag = value.split(['.', '@']).next()?;
        (!["", "C", "POSIX"].contains(&tag)).then(|| tag.replace('_', "-"))
    })
}

fn info(app: &AppInfo) -> Info {
    let system = krate_native_platform::system_info();
    Info {
        os: system.os,
        arch: system.arch,
        os_version: system.version,
        hostname: system.hostname,
        locale: system
            .locale
            .or_else(|| locale_from(|name| std::env::var(name).ok()))
            .unwrap_or_else(|| "en-US".into()),
        app_id: app.id.clone(),
        app_version: app.version.clone(),
    }
}

/// Lets through what a browser or a mail program should get, and nothing that
/// a handler could take for a file, a flag or a command.
fn check_url(raw: &str) -> HostResult<()> {
    let bad = |why: String| Err(HostError::bad_args(format!("openExternal: {why}")));
    if raw.is_empty() || raw.len() > MAX_URL {
        return bad("the URL is empty or too long".into());
    }
    if raw.chars().any(|c| c == ' ' || c.is_ascii_control()) {
        return bad("the URL contains whitespace or control characters".into());
    }
    let url = match Url::parse(raw) {
        Ok(url) => url,
        Err(e) => return bad(e.to_string()),
    };
    match url.scheme() {
        "mailto" => Ok(()),
        // "https:evil" and "https:///x" are repaired by the parser; other
        // programs may read them in another way.
        "http" | "https"
            if raw
                .get(url.scheme().len()..)
                .is_some_and(|r| r.starts_with("://") && !r.starts_with(":///")) =>
        {
            Ok(())
        }
        "http" | "https" => bad(format!("{raw:?} has no host")),
        scheme => bad(format!(
            "scheme {scheme:?} is not allowed (allowed: http, https, mailto)"
        )),
    }
}

/// Starts the system's handler and does not wait for it.
pub(super) fn open_external(url: &str) -> HostResult<()> {
    check_url(url)?;
    let (program, args): (_, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    let mut child = Command::new(program)
        .args(args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                HostError::unsupported(format!("no program opens links ({program})"))
            }
            _ => HostError::internal(format!("starting {program}: {e}")),
        })?;
    // Somebody has to collect it when it ends.
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn check_key(key: &str) -> HostResult<()> {
    if key.is_empty() || key.len() > MAX_SECRET_KEY {
        return Err(HostError::bad_args(format!(
            "secret key must be 1 to {MAX_SECRET_KEY} bytes"
        )));
    }
    if key.contains('\0') {
        return Err(HostError::bad_args("secret key contains a NUL byte"));
    }
    Ok(())
}

/// Secrets of the app. Its id is the service they belong to.
fn secrets(app: &AppInfo) -> Vec<Registration> {
    let service: Arc<str> = app.id.as_str().into();
    let (set, get, remove) = (service.clone(), service.clone(), service);
    vec![
        func("krate/os.secretSet", move |_, mut args| {
            let service = set.clone();
            async move {
                let key: String = args.required("key")?;
                let value: String = args.required("value")?;
                args.done()?;
                check_key(&key)?;
                if value.len() > MAX_SECRET {
                    return Err(HostError::bad_args(format!(
                        "secret value is larger than {MAX_SECRET} bytes"
                    )));
                }
                let done = secrets::set(&service, &key, &value).await;
                done.map(|()| Payload::null()).map_err(platform_error)
            }
        }),
        func("krate/os.secretGet", move |_, mut args| {
            let service = get.clone();
            async move {
                let key: String = args.required("key")?;
                args.done()?;
                check_key(&key)?;
                let found = secrets::get(&service, &key).await;
                encode(&found.map_err(platform_error)?)
            }
        }),
        func("krate/os.secretDelete", move |_, mut args| {
            let service = remove.clone();
            async move {
                let key: String = args.required("key")?;
                args.done()?;
                check_key(&key)?;
                let done = secrets::remove(&service, &key).await;
                done.map(|()| Payload::null()).map_err(platform_error)
            }
        }),
    ]
}

pub fn area(app: &AppInfo, dirs: &Arc<AppDirs>) -> Vec<Registration> {
    let dir = |id: &'static str, pick: fn(&AppDirs) -> &PathBuf| {
        let dirs = dirs.clone();
        blocking(id, move |args| {
            args.done()?;
            let dir = pick(&dirs);
            ensure_private(dir)
                .map_err(|e| HostError::internal(format!("creating {}: {e}", dir.display())))?;
            encode(&*dir.to_string_lossy())
        })
    };
    let mut all = secrets(app);
    let app = app.clone();
    all.extend([
        dir("krate/os.appDataDir", |d| &d.data),
        dir("krate/os.cacheDir", |d| &d.cache),
        dir("krate/os.configDir", |d| &d.config),
        dir("krate/os.logDir", |d| &d.log),
        dir("krate/os.tempDir", |d| &d.temp),
        blocking("krate/os.info", move |args| {
            args.done()?;
            encode(&info(&app))
        }),
        blocking("krate/os.openExternal", |mut args| {
            let url: String = args.required("url")?;
            args.done()?;
            open_external(&url).map(|()| Payload::null())
        }),
    ]);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_mail_links_leave_the_app() {
        for good in [
            "https://example.com/a?b=1#c",
            "http://localhost:3000",
            "mailto:a@example.com?subject=x",
            "HTTPS://EXAMPLE.COM",
        ] {
            assert_eq!(check_url(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
            "tel:123",
            "https:///x",
            "https:evil",
            "https://",
            "https://a b",
            "https://a\nb",
            "--help",
            "/usr/bin/true",
            "smb://host/share",
            "ms-settings:x",
        ] {
            assert_eq!(check_url(bad).expect_err(bad).code, "bad_args", "{bad}");
        }
        assert!(check_url(&format!("https://a/{}", "x".repeat(MAX_URL))).is_err());
    }

    #[test]
    fn locales() {
        let with = |list: &'static [(&str, &str)]| {
            locale_from(|n| {
                list.iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, v)| (*v).to_owned())
            })
        };
        assert_eq!(with(&[("LANG", "de_AT.UTF-8")]).as_deref(), Some("de-AT"));
        assert_eq!(
            with(&[("LC_ALL", "C.UTF-8"), ("LANG", "sr_RS@latin")]).as_deref(),
            Some("sr-RS")
        );
        assert_eq!(with(&[("LANG", "POSIX"), ("LC_ALL", "")]), None);
    }
}
