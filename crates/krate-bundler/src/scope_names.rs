//! Short class names for CSS signal scopes.
//!
//! Modules are lowered in parallel and cached one by one, so a scope's
//! class is named from its module (`krc` + 8 hex of the module's hash,
//! plus an index): the same in every build, whatever else the app holds.
//! Once every page is compiled, the build numbers the classes app-wide
//! in route order (`krc0`, `krc1`, ... as in Go) and renames them in what
//! it writes: the code the bundler reads (before chunks are hashed), the
//! pages' HTML and the stylesheets. Caches keep the long names.

use std::borrow::Cow;
use std::collections::BTreeMap;

use krate_css::signals::{CLASS_PREFIX, encode_index};

/// The long class names of a build, each with its short name.
#[derive(Debug, Default)]
pub struct ScopeNames {
    short: BTreeMap<String, String>,
    /// Long names in numbering order.
    order: Vec<String>,
}

impl ScopeNames {
    /// Numbers the long names in the order they first appear in `texts`.
    pub fn collect<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut names = ScopeNames::default();
        for text in texts {
            for (start, end) in long_names(text) {
                let long = &text[start..end];
                if !names.short.contains_key(long) {
                    let short = format!("{CLASS_PREFIX}{}", encode_index(names.order.len()));
                    names.short.insert(long.to_owned(), short);
                    names.order.push(long.to_owned());
                }
            }
        }
        names
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The text with every known long name replaced by its short name.
    pub fn apply<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.is_empty() {
            return Cow::Borrowed(text);
        }
        let mut out = String::new();
        let mut pos = 0;
        for (start, end) in long_names(text) {
            if let Some(short) = self.short.get(&text[start..end]) {
                out.push_str(&text[pos..start]);
                out.push_str(short);
                pos = end;
            }
        }
        if pos == 0 {
            return Cow::Borrowed(text);
        }
        out.push_str(&text[pos..]);
        Cow::Owned(out)
    }

    /// The numbering, for cache keys of what is built with it.
    pub fn key(&self) -> String {
        self.order.join(",")
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// The spans of long scope class names: `krc`, 8 lowercase hex digits and
/// an optional base62 index, as one word.
fn long_names(text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let bytes = text.as_bytes();
    let prefix = CLASS_PREFIX.as_bytes();
    let mut from = 0;
    std::iter::from_fn(move || {
        while let Some(i) = text[from..].find(CLASS_PREFIX).map(|i| i + from) {
            from = i + prefix.len();
            if i > 0 && is_word(bytes[i - 1]) {
                continue;
            }
            let hex = &bytes[from..(from + 8).min(bytes.len())];
            if hex.len() < 8 || !hex.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                continue;
            }
            let mut end = from + 8;
            while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
                end += 1;
            }
            if end < bytes.len() && (bytes[end] == b'_' || bytes[end] == b'$') {
                continue;
            }
            from = end;
            return Some((i, end));
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_numbered_in_order_of_appearance() {
        let html = r#"<main class="krc0a1b2c3d1"><input class="krc-h krc0a1b2c3d1-r-a"/><div class="krcffff00002-p-b"></div></main>"#;
        let js = r#"$scope({"c":"krc12345678"}); "krc0a1b2c3d1-t-a"; xkrc87654321; krc1234567 krcabcdefgh"#;
        let names = ScopeNames::collect([html, js]);
        assert_eq!(names.key(), "krc0a1b2c3d1,krcffff00002,krc12345678");
        assert_eq!(
            names.apply(html),
            r#"<main class="krc0"><input class="krc-h krc0-r-a"/><div class="krc1-p-b"></div></main>"#
        );
        assert_eq!(
            names.apply(js),
            r#"$scope({"c":"krc2"}); "krc0-t-a"; xkrc87654321; krc1234567 krcabcdefgh"#
        );
        assert!(matches!(names.apply("no scopes"), Cow::Borrowed(_)));
        assert!(ScopeNames::collect(["krc-live"]).is_empty());
    }
}
