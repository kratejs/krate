//! Go `parts.go`: per-source part markers in assembled page CSS.

/// The text that opens a part marker comment.
pub const PART_MARKER_OPEN: &str = "/*krate:css-part ";

/// PartMarker returns the marker that starts the CSS of source key. An empty
/// key marks CSS that belongs to the page itself.
pub fn part_marker(key: &str) -> String {
    format!("{PART_MARKER_OPEN}{}*/\n", key.replace("*/", "*_/"))
}

/// StartsWithPart reports whether text begins (after whitespace) with a part
/// marker.
pub fn starts_with_part(text: &str) -> bool {
    text.trim_start_matches([' ', '\t', '\r', '\n'])
        .starts_with(PART_MARKER_OPEN)
}

/// The CSS of one source, in cascade order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub key: String,
    pub css: String,
}

/// SplitParts splits text at its part markers. Text before the first marker
/// belongs to the page itself (key ""). Parts whose CSS is only whitespace
/// are dropped.
pub fn split_parts(text: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut add = |key: &str, body: &str| {
        if !body.trim().is_empty() {
            out.push(Part {
                key: key.to_string(),
                css: body.to_string(),
            });
        }
    };
    let mut key = "";
    let mut text = text;
    loop {
        let Some(i) = text.find(PART_MARKER_OPEN) else {
            add(key, text);
            return out;
        };
        add(key, &text[..i]);
        let rest = &text[i + PART_MARKER_OPEN.len()..];
        let Some(end) = rest.find("*/") else {
            add(key, &text[i..]);
            return out;
        };
        key = &rest[..end];
        let after = &rest[end + 2..];
        text = after.strip_prefix('\n').unwrap_or(after);
    }
}

/// StripPartMarkers removes every part marker from text.
pub fn strip_part_markers(text: &str) -> String {
    if !text.contains(PART_MARKER_OPEN) {
        return text.to_string();
    }
    split_parts(text).into_iter().map(|p| p.css).collect()
}

/// MapParts applies f to the CSS of every part and keeps the markers.
pub fn map_parts(text: &str, mut f: impl FnMut(&str) -> String) -> String {
    if !text.contains(PART_MARKER_OPEN) {
        return f(text);
    }
    let mut sb = String::with_capacity(text.len());
    for p in split_parts(text) {
        sb.push_str(&part_marker(&p.key));
        sb.push_str(&f(&p.css));
    }
    sb
}
