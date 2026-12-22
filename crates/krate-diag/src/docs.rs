//! Generates the diagnostics reference page from the code registry.
//!
//! Port of the generator in `internal/diag/docs_test.go`.

use std::fmt::Write as _;

use crate::CodeInfo;

const RANGE_TITLES: [&str; 9] = [
    "KR1xxx: syntax, imports and project setup",
    "KR2xxx: React effects, dependency arrays and hooks",
    "KR3xxx: class components and error boundaries",
    "KR4xxx: Suspense, lazy, use() and transitions",
    "KR5xxx: events, forms and refs",
    "KR6xxx: lists and keys",
    "KR7xxx: React 19 actions and server actions",
    "KR8xxx: islands, compiled packages and general React compatibility",
    "KR9xxx: routing, segment pages and rendering errors",
];

/// Reports whether `s` starts with an HTML entity such as `&amp;` or `&#39;`.
fn starts_with_entity(s: &[u8]) -> bool {
    if s.first() != Some(&b'&') {
        return false;
    }
    let rest = &s[1..];
    let name_len = if rest.first() == Some(&b'#') {
        let r = &rest[1..];
        if matches!(r.first(), Some(b'x' | b'X')) {
            let n = r[1..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
            if n == 0 {
                return false;
            }
            2 + n
        } else {
            let n = r.iter().take_while(|c| c.is_ascii_digit()).count();
            if n == 0 {
                return false;
            }
            1 + n
        }
    } else if rest.first().is_some_and(|c| c.is_ascii_alphabetic()) {
        rest.iter()
            .take_while(|c| c.is_ascii_alphanumeric())
            .count()
    } else {
        return false;
    };
    rest.get(name_len) == Some(&b';')
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Escapes `<`, `>` and bare `&` outside backtick code spans.
pub fn escape_prose(s: &str) -> String {
    let s = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == b'`' {
            let mut n = 1;
            while i + n < s.len() && s[i + n] == b'`' {
                n += 1;
            }
            let fence = &s[i..i + n];
            if let Some(end) = find(&s[i + n..], fence) {
                out.extend_from_slice(&s[i..i + n + end + n]);
                i += n + end + n;
                continue;
            }
            out.extend_from_slice(fence);
            i += n;
            continue;
        }
        match c {
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b'&' if !starts_with_entity(&s[i..]) => out.extend_from_slice(b"&amp;"),
            _ => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).expect("only ASCII bytes are rewritten")
}

/// Returns the markdown for the diagnostics reference page.
pub fn render_diagnostics_doc(codes: &[CodeInfo]) -> String {
    let mut b = String::from(
        "---\n\
title: Diagnostic Codes\n\
description: Every stable KRxxxx diagnostic code the Krate compiler reports, with an explanation.\n\
order: 5\n\
---\n\
\n\
<!-- Generated from internal/diag by TestDiagnosticsDocUpToDate. Do not edit by hand; run\n     \
KRATE_DIAG_DOCS_UPDATE=1 go test ./internal/diag from packages/compiler. -->\n\
\n\
# Diagnostic Codes\n\
\n\
Krate diagnostics that point at a known compatibility limit carry a stable\n\
code such as `KR2001`. The code appears in the message\n\
(`file.tsx:3:5: [KR2001] ...`), never changes meaning once released,\n\
and is listed here with the reason it is reported and what to do instead.\n\
\n\
Codes are grouped by area:\n\
\n\
| Range | Area |\n\
|-------|------|\n",
    );
    for title in RANGE_TITLES {
        let (range, area) = title.split_once(": ").expect("range title");
        let _ = writeln!(b, "| `{range}` | {area} |");
    }
    for (idx, title) in RANGE_TITLES.iter().enumerate() {
        let digit = (b'1' + idx as u8) as char;
        let _ = write!(b, "\n## {title}\n\n");
        let list: Vec<&CodeInfo> = codes
            .iter()
            .filter(|c| c.code.len() == 6 && c.code.as_bytes()[2] as char == digit)
            .collect();
        if list.is_empty() {
            b.push_str("No codes are registered in this range yet.\n");
            continue;
        }
        for (i, info) in list.iter().enumerate() {
            if i > 0 {
                b.push('\n');
            }
            let _ = write!(
                b,
                "### {}\n\n**{}**\n\n{}\n",
                info.code,
                escape_prose(info.title),
                escape_prose(info.explanation)
            );
        }
    }
    b.push_str(
        "\n## See also\n\n- [React Compatibility](/docs/guides/react-compatibility/)\n- [Compatibility matrix](/docs/guides/compatibility/)\n",
    );
    b
}

#[cfg(test)]
mod tests {
    use super::escape_prose;

    #[test]
    fn escape_prose_cases() {
        let cases = [
            ("a <Suspense> b", "a &lt;Suspense&gt; b"),
            ("`<img>` and <img>", "`<img>` and &lt;img&gt;"),
            ("x && y &amp; z", "x &amp;&amp; y &amp; z"),
            ("``a ` <b>`` <c>", "``a ` <b>`` &lt;c&gt;"),
            ("this.<name> `unclosed", "this.&lt;name&gt; `unclosed"),
            ("plain text", "plain text"),
        ];
        for (i, w) in cases {
            assert_eq!(escape_prose(i), w);
        }
    }
}
