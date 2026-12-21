//! Host-side helpers the JS polyfills and node shims call.

use std::path::{Path, PathBuf};

use serde_json::json;
use url::Url;

/// WHATWG URL parsing for url.js (`__go_url_parse`): the JSON of the URL's
/// components, or None when the input does not parse.
pub(crate) fn url_parse(input: &str, base: &str) -> Option<String> {
    let u = if base.is_empty() {
        Url::parse(input).ok()?
    } else {
        Url::parse(base).ok()?.join(input).ok()?
    };
    let hostname = u.host_str().unwrap_or("").to_string();
    let port = u.port().map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    let prefixed = |p: &str, v: Option<&str>| match v {
        Some(v) if !v.is_empty() => format!("{p}{v}"),
        _ => String::new(),
    };
    Some(
        json!({
            "href": u.as_str(),
            "origin": u.origin().ascii_serialization(),
            "protocol": format!("{}:", u.scheme()),
            "username": u.username(),
            "password": u.password().unwrap_or(""),
            "host": host,
            "hostname": hostname,
            "port": port,
            "pathname": u.path(),
            "search": prefixed("?", u.query()),
            "hash": prefixed("#", u.fragment()),
        })
        .to_string(),
    )
}

/// The file:// URL of an absolute path.
pub(crate) fn file_url(path: &Path) -> String {
    Url::from_file_path(path).map_or_else(
        |_| {
            let raw = to_slash(path);
            let p = raw
                .strip_prefix("//?/UNC/")
                .map(|u| format!("//{u}"))
                .or_else(|| raw.strip_prefix("//?/").map(str::to_owned))
                .unwrap_or(raw);
            if p.starts_with('/') {
                format!("file://{p}")
            } else {
                format!("file:///{p}")
            }
        },
        |u| u.to_string(),
    )
}

/// A path with forward slashes (Go's filepath.ToSlash).
pub(crate) fn to_slash(path: &Path) -> String {
    let s = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '\\' {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    }
}

/// Resolves a path a node:fs call received against the project directory.
pub(crate) fn fs_path(cwd: &Path, p: &str) -> PathBuf {
    let path = Path::new(p);
    if p.is_empty() || path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

pub(crate) fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

pub(crate) fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        other => other,
    }
}

pub(crate) fn node_os_type() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows_NT",
        "macos" => "Darwin",
        _ => "Linux",
    }
}

/// The node:os facts, as the `__krateOS` object.
pub(crate) fn os_info() -> serde_json::Value {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    json!({
        "platform": node_platform(),
        "arch": node_arch(),
        "type": node_os_type(),
        "eol": if cfg!(windows) { "\r\n" } else { "\n" },
        "homedir": home,
        "tmpdir": std::env::temp_dir().to_string_lossy(),
        "cpus": std::thread::available_parallelism().map_or(1, |n| n.get()),
    })
}

/// Whether a key can be exported as `export const <key>`.
pub(crate) fn is_export_ident(key: &str) -> bool {
    const RESERVED: &[&str] = &[
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "null",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "typeof",
        "var",
        "void",
        "while",
        "with",
        "yield",
        "arguments",
        "eval",
    ];
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !RESERVED.contains(&key)
}

const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;

/// Reads a trusted config input, including a symlink to a regular file.
pub fn read_regular(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, Read};
    let path = path.as_ref();
    let check = |m: std::fs::Metadata| {
        if !m.is_file() {
            return Err(Error::other("expected a regular file"));
        }
        if m.len() > MAX_READ_BYTES {
            return Err(Error::other("file exceeds 64 MiB read limit"));
        }
        Ok(())
    };
    check(std::fs::metadata(path)?)?;
    let file = std::fs::File::open(path)?;
    check(file.metadata()?)?;
    let mut bytes = Vec::new();
    file.take(MAX_READ_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_READ_BYTES {
        return Err(Error::other("file exceeds 64 MiB read limit"));
    }
    Ok(bytes)
}

pub(crate) fn read_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    String::from_utf8(read_regular(path)?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_components() {
        let v: serde_json::Value =
            serde_json::from_str(&url_parse("https://a.b:8080/p/q?x=1#h", "").unwrap()).unwrap();
        assert_eq!(v["host"], "a.b:8080");
        assert_eq!(v["port"], "8080");
        assert_eq!(v["search"], "?x=1");
        assert_eq!(v["hash"], "#h");
        assert_eq!(v["origin"], "https://a.b:8080");
        let v: serde_json::Value =
            serde_json::from_str(&url_parse("../x", "https://a.b/c/d/e").unwrap()).unwrap();
        assert_eq!(v["href"], "https://a.b/c/x");
        assert!(url_parse("not a url", "").is_none());
    }

    #[test]
    fn export_idents() {
        assert!(is_export_ident("join"));
        assert!(!is_export_ident("default"));
        assert!(!is_export_ident("a-b"));
    }
}
