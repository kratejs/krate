//! URL path helpers.

/// Percent-decodes a path or query component (`+` stays `+`).
pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decodes a query value (`+` is a space).
pub fn decode_query(s: &str) -> String {
    decode(&s.replace('+', " "))
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// The decoded request path with `.` and `..` segments resolved and
/// repeated slashes collapsed; `None` when it escapes the root or holds a
/// NUL. A trailing slash is kept.
pub fn clean_path(raw: &str) -> Option<String> {
    let decoded = decode(raw);
    if decoded.contains('\0') {
        return None;
    }
    let trailing = decoded.ends_with('/') && decoded.len() > 1;
    let mut segs: Vec<&str> = Vec::new();
    for s in decoded.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop()?;
            }
            s => segs.push(s),
        }
    }
    let mut out = String::from("/");
    out.push_str(&segs.join("/"));
    if trailing && !segs.is_empty() {
        out.push('/');
    }
    Some(out)
}

/// A decoded path (see [`clean_path`]) as part of a URL that parses back to
/// that same path. Characters a URL parser would act on are encoded; it
/// encodes the others itself.
pub fn path_in_url(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            '\\' => out.push_str("%5C"),
            // Dropped or trimmed by URL parsers.
            c if c <= ' ' => out.push_str(&format!("%{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// The path and query of a request line for a decoded path: ASCII only.
pub fn request_target(path: &str, query: &str) -> String {
    let mut out = path
        .split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    if !query.is_empty() {
        out.push('?');
        for b in query.bytes() {
            if b.is_ascii_graphic() && b != b'#' {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// Whether a Host header is only a host and port, so that a URL built with
/// it has the path the request has.
pub fn is_host(h: &str) -> bool {
    !h.is_empty()
        && !h
            .bytes()
            .any(|b| b <= b' ' || b == 0x7f || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@'))
}

/// Percent-encodes a path segment (unreserved characters stay).
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
            )
        {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether the last segment looks like a file name (has an extension).
pub fn is_file_like(path: &str) -> bool {
    let last = path.rsplit('/').next().unwrap_or("");
    last.rfind('.').is_some_and(|i| i > 0 && i + 1 < last.len())
}

/// Query pairs, decoded; the first value of a repeated key wins.
pub fn query_pairs(q: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for kv in q.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        let k = decode_query(k);
        if out.iter().any(|(e, _)| *e == k) {
            continue;
        }
        out.push((k, decode_query(v)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans() {
        assert_eq!(clean_path("/a/./b//c/").as_deref(), Some("/a/b/c/"));
        assert_eq!(clean_path("/a/%2e%2e/b").as_deref(), Some("/b"));
        assert_eq!(clean_path("/../x"), None);
        assert_eq!(clean_path("/%00"), None);
        assert_eq!(clean_path("/").as_deref(), Some("/"));
        assert_eq!(decode("%E2%9C%93"), "\u{2713}");
        assert_eq!(decode("%zz%4"), "%zz%4");
    }
}
