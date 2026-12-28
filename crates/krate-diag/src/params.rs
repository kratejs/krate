//! Route params in the fallback page of a dynamic route.

use crate::escape;

/// Fills a dynamic route's fallback template: every `__KRATE_PARAM_<name>__`
/// placeholder becomes the URL's value, HTML-escaped (they are in text and
/// attribute values). The build marks those inside a JSON string
/// (`__KRATE_PARAMJSON_<name>__`) and in a URL's path (`__KRATE_PARAMURL_`),
/// whose value is escaped for that first. One pass: a value that looks like
/// a placeholder stays a value.
pub fn fill(html: &str, params: &[(String, String)]) -> String {
    const START: &str = "__KRATE_PARAM";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(START) {
        out.push_str(&rest[..at]);
        let after = &rest[at + START.len()..];
        let kind = ["_", "JSON_", "URL_"]
            .into_iter()
            .find(|k| after.starts_with(k))
            .unwrap_or("");
        let named = &after[kind.len()..];
        let param = params.iter().find_map(|(name, value)| {
            let end = named.strip_prefix(name.as_str())?.strip_prefix("__")?;
            Some((value, end))
        });
        match param {
            Some((value, end)) if !kind.is_empty() => {
                let text = match kind {
                    "JSON_" => {
                        let quoted = serde_json::Value::from(value.as_str()).to_string();
                        quoted[1..quoted.len() - 1].to_owned()
                    }
                    "URL_" => path_text(value),
                    _ => value.clone(),
                };
                out.push_str(&escape::html(&text));
                rest = end;
            }
            _ => {
                out.push_str(START);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A decoded path as a browser writes it (and a literal `%` encoded).
fn path_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b <= b' ' || b >= 0x7f || b"\"#%<>?\\^`{}".contains(&b) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(char::from(b));
        }
    }
    out
}
