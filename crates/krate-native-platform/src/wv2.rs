//! What the WebView2 layer decides without calling it.

use std::path::{Path, PathBuf};

use http::{HeaderMap, StatusCode};
use krate_native_proto::manifest::{Features, MemoryProfile};

use crate::stream::is_framing;

pub(crate) const DOWNLOAD_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";

/// Switches of the browser process for a memory profile. `extra` is what the
/// environment adds: options replace that variable in the runtime.
pub(crate) fn browser_arguments(
    profile: MemoryProfile,
    features: &Features,
    remote_port: Option<u16>,
    extra: Option<&str>,
) -> String {
    let mut args: Vec<&str> = Vec::new();
    if profile != MemoryProfile::Performance {
        args.extend([
            // The app has one origin.
            "--renderer-process-limit=1",
            // A spare renderer, whole pages kept for going back, and
            // processes for surfaces of the browser itself.
            "--disable-features=SpareRendererForSitePerProcess,BackForwardCache,msWebOOUI,msPdfOOUI",
        ]);
        if profile == MemoryProfile::Minimal {
            args.extend([
                // Only a page that runs away needs more.
                "--js-flags=--max-old-space-size=512",
                "--disable-gpu-shader-disk-cache",
            ]);
        }
        if !features.webgl {
            args.extend(["--disable-webgl", "--disable-webgl2"]);
        }
    }
    let remote = remote_port.map(|p| format!("--remote-debugging-port={p}"));
    args.extend(remote.as_deref());
    args.extend(extra.filter(|e| !e.is_empty()));
    args.join(" ")
}

/// Where the webview keeps its data. The id becomes one folder name.
pub(crate) fn data_dir(local: &Path, app_id: &str) -> PathBuf {
    let name: String = app_id
        .chars()
        .map(|c| {
            if c < ' ' || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    local.join(name).join("WebView2")
}

/// Response headers as `CreateWebResourceResponse` takes them. Each value has
/// its own line, because `Set-Cookie` must not be joined.
pub(crate) fn header_text(headers: &HeaderMap) -> String {
    let mut out = String::new();
    for (name, value) in headers {
        // A header value holds no line breaks, so none can be smuggled in.
        if let (false, Ok(value)) = (is_framing(name), value.to_str()) {
            out.push_str(name.as_str());
            out.push_str(": ");
            out.push_str(value);
            out.push_str("\r\n");
        }
    }
    out
}

pub(crate) fn reason(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or("Unknown")
}

/// What to tell the user when the runtime does not start, and its caption.
pub(crate) fn failure_text(app: &str, missing: bool, detail: &str) -> String {
    if missing {
        return format!(
            "{app} needs the Microsoft Edge WebView2 Runtime, which is not installed on this computer.\n\nIt is free and installs in a minute. Download it from:\n{DOWNLOAD_PAGE}\n\nOpen the download page now?"
        );
    }
    format!(
        "{app} could not start the Microsoft Edge WebView2 Runtime.\n\nReinstalling the runtime usually fixes this. Download it from:\n{DOWNLOAD_PAGE}\n\nOpen the download page now?\n\nDetails: {detail}"
    )
}

/// `CF_DIBV5`: a bitmap header for 32 bit colours with alpha, then the rows
/// from the bottom up. `pixels` are blue, green, red and alpha, top row first.
pub(crate) fn bitmap(width: u32, height: u32, pixels: &[u8]) -> Option<Vec<u8>> {
    const HEADER: u32 = 124;
    let row = usize::try_from(width).ok()?.checked_mul(4)?;
    if row == 0 || pixels.len() != row.checked_mul(usize::try_from(height).ok()?)? {
        return None;
    }
    let mut out = Vec::with_capacity(pixels.len() + 124);
    let size = u32::try_from(pixels.len()).ok()?;
    // One plane of 32 bits, with masks (BI_BITFIELDS).
    for n in [HEADER, width, height, 1 | 32 << 16, 3, size, 0, 0, 0, 0] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    // The masks of red, green, blue and alpha, and the sRGB colour space.
    for n in [0x00ff_0000, 0xff00, 0xff, 0xff00_0000, 0x7352_4742_u32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    // No end points or gamma; the intent is that of images.
    out.resize(108, 0);
    out.extend_from_slice(&4u32.to_le_bytes());
    out.resize(124, 0);
    for line in pixels.chunks_exact(row).rev() {
        out.extend_from_slice(line);
    }
    Some(out)
}

/// `COREWEBVIEW2_WEB_ERROR_STATUS` of a certificate, by the names of
/// `BadCertificate::errors`.
pub(crate) fn certificate_problem(status: i32) -> &'static str {
    match status {
        1 => "mismatch",
        2 => "expired",
        4 => "revoked",
        5 => "untrusted",
        _ => "unknown",
    }
}

/// The scheme and the realm of a challenge such as `Basic realm="x"`.
pub(crate) fn challenge(text: &str) -> (String, String) {
    let (scheme, rest) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
    let scheme = if scheme.is_empty() {
        "other".into()
    } else {
        scheme.to_ascii_lowercase()
    };
    let at = rest.to_ascii_lowercase().find("realm=");
    let realm = at.map_or("", |at| rest[at + "realm=".len()..].trim_start());
    let realm = match realm.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => realm.split([',', ' ']).next(),
    };
    (scheme, realm.unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    #[test]
    fn challenges_and_certificates_have_words() {
        for (text, scheme, realm) in [
            (
                r#"Basic realm="the vault", charset="UTF-8""#,
                "basic",
                "the vault",
            ),
            (r#"Digest qop="auth", Realm=a, nonce="x""#, "digest", "a"),
            ("NTLM", "ntlm", ""),
            ("", "other", ""),
            (r#"Basic realm="open"#, "basic", "open"),
        ] {
            assert_eq!(challenge(text), (scheme.into(), realm.into()), "{text}");
        }
        assert_eq!(certificate_problem(2), "expired");
        assert_eq!(certificate_problem(99), "unknown");
    }

    #[test]
    fn a_profile_becomes_switches() {
        let all = Features {
            webgl: true,
            ..Features::default()
        };
        let performance = MemoryProfile::Performance;
        assert_eq!(browser_arguments(performance, &all, None, None), "");
        assert_eq!(
            browser_arguments(performance, &all, Some(9222), Some("--x")),
            "--remote-debugging-port=9222 --x"
        );
        let args = browser_arguments(MemoryProfile::Balanced, &all, None, Some(""));
        assert!(args.contains("BackForwardCache") && !args.contains("webgl"));
        assert!(!args.ends_with(' '), "{args}");
        let none = Features {
            webgl: false,
            ..Features::default()
        };
        let args = browser_arguments(MemoryProfile::Minimal, &none, None, Some("--y"));
        assert!(args.contains("--disable-webgl2") && args.contains("=512"));
        assert!(args.ends_with(" --y"));
    }

    #[test]
    fn an_id_is_one_folder() {
        let dir = data_dir(Path::new("base"), r"dev\..\a:b");
        assert_eq!(dir, Path::new("base").join(r"dev_.._a_b").join("WebView2"));
    }

    #[test]
    fn every_header_has_its_line() {
        let mut h = HeaderMap::new();
        h.append("set-cookie", HeaderValue::from_static("a=1"));
        h.append("set-cookie", HeaderValue::from_static("b=2"));
        h.append("content-length", HeaderValue::from_static("3"));
        assert_eq!(header_text(&h), "set-cookie: a=1\r\nset-cookie: b=2\r\n");
    }

    #[test]
    fn a_bitmap_starts_at_the_bottom() {
        let dib = bitmap(1, 2, &[1, 2, 3, 4, 5, 6, 7, 8]).expect("a bitmap");
        assert_eq!(dib.len(), 124 + 8);
        assert_eq!(dib[124..], [5, 6, 7, 8, 1, 2, 3, 4]);
        assert_eq!(dib[14], 32, "bits of a pixel");
        assert_eq!(bitmap(1, 1, &[0; 3]), None);
        assert_eq!(bitmap(0, 0, &[]), None);
    }
}
