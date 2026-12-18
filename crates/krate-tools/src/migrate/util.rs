//! Shared helpers for the migrators: Go regular expression semantics, file
//! system probes and string utilities.

use std::collections::BTreeSet;
use std::path::Path;

use regex::Regex;

pub(crate) use krate_config::paths as fp;

/// Compiles a pattern written for Go's RE2 so it matches as Go does: `\w`,
/// `\s`, `\d` and `\b` are ASCII-only in Go, Unicode-aware in the regex
/// crate. Outside a class they become `(?-u:...)`; inside a class they
/// expand to their ASCII ranges.
pub(crate) fn go_re(pat: &str) -> Regex {
    Regex::new(&go_pattern(pat)).unwrap_or_else(|e| panic!("bad migrate regex {pat:?}: {e}"))
}

pub(crate) fn go_pattern(pat: &str) -> String {
    let mut out = String::with_capacity(pat.len() + 16);
    let mut chars = pat.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let Some(n) = chars.next() else {
                    out.push('\\');
                    break;
                };
                match (in_class, n) {
                    (false, 'w') => out.push_str("[0-9A-Za-z_]"),
                    (false, 's') => out.push_str("[\\t\\n\\x0C\\r ]"),
                    (false, 'd') => out.push_str("[0-9]"),
                    // The negations match any other character, non-ASCII
                    // included, as in Go.
                    (false, 'W') => out.push_str("[^0-9A-Za-z_]"),
                    (false, 'S') => out.push_str("[^\\t\\n\\x0C\\r ]"),
                    (false, 'D') => out.push_str("[^0-9]"),
                    (false, 'b') => out.push_str("(?-u:\\b)"),
                    (true, 'w') => out.push_str("0-9A-Za-z_"),
                    (true, 's') => out.push_str("\\t\\n\\x0C\\r "),
                    (true, 'd') => out.push_str("0-9"),
                    _ => {
                        out.push('\\');
                        out.push(n);
                    }
                }
            }
            '[' if !in_class => {
                // Go's `[\s\S]` is any character.
                let ahead: String = chars.clone().take(5).collect();
                if ahead == "\\s\\S]" {
                    out.push_str("(?s:.)");
                    for _ in 0..5 {
                        chars.next();
                    }
                    continue;
                }
                in_class = true;
                out.push('[');
                if chars.peek() == Some(&'^') {
                    out.push(chars.next().unwrap_or('^'));
                }
                if chars.peek() == Some(&']') {
                    out.push_str("\\]");
                    chars.next();
                }
            }
            '[' if in_class => {
                // A POSIX class such as [:alpha:] inside a bracket.
                if chars.peek() == Some(&':') {
                    out.push('[');
                    for d in chars.by_ref() {
                        out.push(d);
                        if d == ']' {
                            break;
                        }
                    }
                } else {
                    out.push_str("\\[");
                }
            }
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            _ => out.push(c),
        }
    }
    out
}

/// A lazily compiled Go-semantics regex in a `static`.
macro_rules! re {
    ($vis:vis $name:ident, $pat:expr) => {
        $vis static $name: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| $crate::migrate::util::go_re($pat));
    };
}
pub(crate) use re;

/// Go's regexp.QuoteMeta.
pub(crate) fn quote_meta(s: &str) -> String {
    regex::escape(s)
}

pub(crate) fn is_dir(p: impl AsRef<Path>) -> bool {
    std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

pub(crate) fn file_exists(p: impl AsRef<Path>) -> bool {
    std::fs::metadata(p).map(|m| !m.is_dir()).unwrap_or(false)
}

pub(crate) fn exists(p: impl AsRef<Path>) -> bool {
    std::fs::metadata(p).is_ok()
}

pub(crate) fn read_string(p: impl AsRef<Path>) -> Option<String> {
    std::fs::read(p).ok().map(bytes_to_string)
}

/// Bytes as a string the way Go's string(data) keeps them; invalid UTF-8 is
/// replaced (Go would keep the bytes, which no migrator inspects).
pub(crate) fn bytes_to_string(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Joins root with a slash-separated relative path.
pub(crate) fn join(root: &str, rel: &str) -> String {
    fp::join(&[root, rel])
}

pub(crate) fn first_existing(root: &str, names: &[&str]) -> String {
    for n in names {
        let p = join(root, n);
        if file_exists(&p) {
            return p;
        }
    }
    String::new()
}

/// Go's sort.Strings + dedupe, keeping first-seen order like uniqueStrings.
pub(crate) fn unique_strings(input: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for s in input {
        if seen.insert(s.clone()) {
            out.push(s.clone());
        }
    }
    out
}

/// Byte index of `needle` in `s` from `from`, as an absolute offset.
pub(crate) fn index_from(s: &str, from: usize, needle: &str) -> Option<usize> {
    s.get(from..)?.find(needle).map(|i| i + from)
}

pub(crate) fn is_ident_byte(c: u8) -> bool {
    c == b'_' || c == b'$' || c.is_ascii_alphanumeric()
}

/// strings.TrimLeft(s, " \t").
pub(crate) fn trim_left_space_tab(s: &str) -> &str {
    s.trim_start_matches([' ', '\t'])
}

/// Go's strings.TrimSpace (ASCII and Unicode white space).
pub(crate) fn trim(s: &str) -> &str {
    s.trim()
}

/// Slices s at byte offsets that may fall inside a UTF-8 sequence (Go slices
/// strings by byte); the offsets used by the scanners always fall on ASCII
/// delimiters, so this only guards against a panic.
pub(crate) fn slice(s: &str, from: usize, to: usize) -> &str {
    let to = to.min(s.len());
    let from = from.min(to);
    s.get(from..to).unwrap_or("")
}

/// A JS string value as Rust text (lone surrogates become U+FFFD).
pub(crate) fn jss(v: oxc_str::JSStr<'_>) -> String {
    match v.as_str() {
        Some(s) => s.to_string(),
        None => v.display().to_string(),
    }
}

/// Whether an oxc parse produced errors.
pub(crate) fn parse_failed(ret: &oxc_parser::ParserReturn<'_>) -> bool {
    ret.diagnostics.has_errors()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `re!` pattern of the migrators compiles.
    #[test]
    fn every_migrate_regex_compiles() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/migrate");
        let head = Regex::new(r"re!\(\s*(?:pub\(crate\)\s+)?[A-Z_0-9]+,\s*").unwrap();
        let mut n = 0;
        for e in std::fs::read_dir(&dir).unwrap() {
            let path = e.unwrap().path();
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let src = std::fs::read_to_string(path).unwrap();
            for m in head.find_iter(&src) {
                let lit = &src[m.end()..];
                let pat = if let Some(body) = lit.strip_prefix("r#\"") {
                    body.split("\"#").next().unwrap().to_string()
                } else if let Some(body) = lit.strip_prefix("r\"") {
                    body.split('"').next().unwrap().to_string()
                } else if let Some(body) = lit.strip_prefix('"') {
                    let mut out = String::new();
                    let mut chars = body.chars();
                    while let Some(c) = chars.next() {
                        match c {
                            '\\' => out.push(chars.next().unwrap()),
                            '"' => break,
                            c => out.push(c),
                        }
                    }
                    out
                } else {
                    continue;
                };
                let _ = go_re(&pat);
                n += 1;
            }
        }
        assert!(n >= 100, "found {n} patterns");
    }

    #[test]
    fn go_classes_are_ascii() {
        let re = go_re(r"\w+\s\S\b");
        assert!(re.is_match("ab x"));
        assert!(!go_re(r"^\w$").is_match("\u{e9}"));
        assert!(go_re(r"^\S$").is_match("\u{e9}"));
    }
}
