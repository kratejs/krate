//! User-agent documents (`compat.userAgent` with `compat.mode: "hybrid"`,
//! Go's compat_serve.go): HTML document requests vary on the user agent,
//! and a visitor gets the `index.modern.html` or `index.legacy.html`
//! sibling of the page when the build wrote one. Only confidently modern
//! engines (`:has()` support) get the modern document.

use std::path::{Path, PathBuf};

/// Whether a request path names an HTML document.
pub fn is_html_doc(path: &str) -> bool {
    path.is_empty() || path.ends_with('/') || path.ends_with(".html")
}

fn leading_int(s: &str) -> Option<u32> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    s[..end].parse().ok()
}

fn ua_major(ua: &str, token: &str) -> Option<u32> {
    leading_int(&ua[ua.find(token)? + token.len()..])
}

fn ch_brand(sec_ch_ua: &str, brand: &str) -> Option<u32> {
    let needle = format!("{brand}\";v=\"");
    leading_int(&sec_ch_ua[sec_ch_ua.find(&needle)? + needle.len()..])
}

/// Go's uaPrefersLegacyDoc.
pub fn prefers_legacy(ua: &str, sec_ch_ua: &str) -> bool {
    let chromium = ["Chromium", "Google Chrome", "Microsoft Edge", "Opera"]
        .iter()
        .find_map(|b| ch_brand(sec_ch_ua, b))
        .or_else(|| {
            ["Chrome/", "Chromium/", "CriOS/", "Edg/", "EdgiOS/", "OPR/"]
                .iter()
                .find_map(|t| ua_major(ua, t))
        });
    if let Some(v) = chromium {
        return v < 105;
    }
    if let Some(v) = ua_major(ua, "Firefox/").or_else(|| ua_major(ua, "FxiOS/")) {
        return v < 121;
    }
    if ua.contains("Safari/")
        && let Some(i) = ua.find("Version/")
    {
        let rest = &ua[i + "Version/".len()..];
        if let Some((maj, min)) = rest.split_once('.')
            && let (Some(maj), Some(min)) = (leading_int(maj), leading_int(min))
        {
            return maj < 15 || (maj == 15 && min < 4);
        }
    }
    true
}

/// The `index.<kind>.html` sibling of a document path in `root`.
pub fn sibling(root: &Path, url_path: &str, kind: &str) -> Option<PathBuf> {
    let rel = if url_path.is_empty() || url_path.ends_with('/') {
        format!("{}index.{kind}.html", url_path.trim_start_matches('/'))
    } else {
        format!(
            "{}.{kind}.html",
            url_path.strip_suffix(".html")?.trim_start_matches('/')
        )
    };
    if rel
        .split('/')
        .any(|s| s == ".." || (s.starts_with('.') && s != ".well-known"))
    {
        return None;
    }
    let p = root.join(rel);
    p.is_file().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_follows_go() {
        let chrome = |v| format!("Mozilla/5.0 AppleWebKit/537.36 Chrome/{v}.0.0.0 Safari/537.36");
        assert!(!prefers_legacy(&chrome(120), ""));
        assert!(prefers_legacy(&chrome(100), ""));
        assert!(!prefers_legacy(
            "x",
            "\"Chromium\";v=\"126\", \"Not.A/Brand\";v=\"24\""
        ));
        assert!(prefers_legacy(
            "Mozilla/5.0 Gecko/20100101 Firefox/115.0",
            ""
        ));
        assert!(!prefers_legacy(
            "Mozilla/5.0 Gecko/20100101 Firefox/125.0",
            ""
        ));
        assert!(prefers_legacy(
            "Mozilla/5.0 Version/15.3 Safari/605.1.15",
            ""
        ));
        assert!(!prefers_legacy(
            "Mozilla/5.0 Version/16.1 Safari/605.1.15",
            ""
        ));
        assert!(prefers_legacy("curl/8.0", ""));
        assert!(is_html_doc("/a/") && is_html_doc("/a.html") && !is_html_doc("/a.js"));
    }
}
