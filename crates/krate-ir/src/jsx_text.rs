//! JSX text and attribute strings as the JSX transform produces them.

use oxc_syntax::xml_entities::decode_entity;

/// The string a JSX text child contributes: lines are trimmed, lines that
/// are only whitespace are dropped, the rest are joined with one space and
/// HTML entities are decoded. None when nothing is left.
pub fn clean_jsx_text(raw: &str) -> Option<String> {
    let normalized = raw.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .collect();
    // JavaScript WhiteSpace (line terminators split lines above).
    let is_space = |c: char| {
        matches!(c, '\t' | '\u{b}' | '\u{c}' | ' ' | '\u{a0}' | '\u{feff}')
            || (c > '\u{ff}' && c.is_whitespace())
    };
    let last_non_empty = lines
        .iter()
        .rposition(|l| l.chars().any(|c| !is_space(c)))
        .unwrap_or(0);
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let mut t: &str = line;
        if i != 0 {
            t = t.trim_start_matches(is_space);
        }
        if i != lines.len() - 1 {
            t = t.trim_end_matches(is_space);
        }
        if t.is_empty() {
            continue;
        }
        out.push_str(t);
        if i != last_non_empty {
            out.push(' ');
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(decode_entities(&out))
}

/// Decodes `&name;`, `&#123;` and `&#x1F;` references the way JSX does
/// (the XHTML entity set; unknown references stay as written).
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        match after.find(';') {
            Some(semi) if !after[..semi].contains('&') => {
                let word = &after[..semi];
                match decode_entity(word).and_then(|c| c.to_char()) {
                    Some(c) => {
                        out.push(c);
                        rest = &after[semi + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = after;
                    }
                }
            }
            _ => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_rules() {
        assert_eq!(clean_jsx_text("\n    \n  "), None);
        assert_eq!(clean_jsx_text("  a  ").as_deref(), Some("  a  "));
        assert_eq!(
            clean_jsx_text("\n  hello\n  world\n").as_deref(),
            Some("hello world")
        );
        assert_eq!(clean_jsx_text("a \n b").as_deref(), Some("a b"));
        assert_eq!(clean_jsx_text("\r\n  x\r\n  y  ").as_deref(), Some("x y  "));
        assert_eq!(
            clean_jsx_text("a&nbsp;&amp;&#65;&#x42;&bogus;").as_deref(),
            Some("a\u{a0}&AB&bogus;")
        );
    }
}
