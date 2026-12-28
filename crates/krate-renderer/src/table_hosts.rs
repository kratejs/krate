//! Island hosts in tables.
//!
//! An HTML parser moves an element a table cannot hold in front of it, so a
//! `<krate-island>` around a row, or a `<krate-children>` in a `<tbody>`,
//! would leave its row behind. There they are written as comments, which
//! `js/table-hosts.js` makes elements again before the page mounts:
//! `<!--krate-host krate-island data-island="..."-->` up to
//! `<!--/krate-host-->`. `tableHosts` in `@krate/runtime/server` does the
//! same for pages rendered per request.

const HOSTS: [&str; 2] = ["krate-island", "krate-children"];

/// What an element is to the hosts in it.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Holds only parts of a table.
    Table,
    /// Holds any content.
    Cell,
    Host,
}

fn kind(name: &str) -> Option<Kind> {
    Some(match name {
        "table" | "thead" | "tbody" | "tfoot" | "tr" | "colgroup" => Kind::Table,
        "td" | "th" | "caption" => Kind::Cell,
        n if HOSTS.contains(&n) => Kind::Host,
        _ => return None,
    })
}

/// A tag or comment of the markup.
enum Token<'a> {
    Open(&'a str),
    Close(&'a str),
    Other,
}

/// The token at `s`, which starts with `<`, and its length. The content of
/// a script, style or textarea is part of its token.
fn token(s: &str) -> (Token<'_>, usize) {
    if let Some(rest) = s.strip_prefix("<!--") {
        return (Token::Other, rest.find("-->").map_or(s.len(), |e| e + 7));
    }
    let closing = s[1..].starts_with('/');
    let from = 1 + usize::from(closing);
    let len = s[from..]
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(s.len() - from);
    let name = &s[from..from + len];
    if name.is_empty() {
        return (Token::Other, 1);
    }
    let mut quote = None;
    let end = s[from + len..]
        .bytes()
        .position(|b| {
            match quote {
                Some(q) if q == b => quote = None,
                Some(_) => {}
                None if b == b'"' || b == b'\'' => quote = Some(b),
                None => return b == b'>',
            }
            false
        })
        .map_or(s.len(), |e| from + len + e + 1);
    if closing {
        return (Token::Close(name), end);
    }
    if matches!(name, "script" | "style" | "textarea") {
        let close = format!("</{name}");
        return (
            Token::Other,
            s[end..].find(&close).map_or(s.len(), |e| end + e),
        );
    }
    (Token::Open(name), end)
}

/// Whether the first element in a host is a part of a table: what is around
/// it may come later (the content of a slot, or of a streamed boundary).
fn holds_part(mut s: &str) -> bool {
    loop {
        s = s.trim_start();
        if !s.starts_with('<') {
            return false;
        }
        let (t, len) = token(s);
        match t {
            Token::Open(n) if HOSTS.contains(&n) => {}
            Token::Open(n) => return n != "table" && (kind(n).is_some() || n == "col"),
            Token::Close(_) => return false,
            Token::Other if s.starts_with("<!--") => {}
            Token::Other => return false,
        }
        s = &s[len..];
    }
}

/// `html` with the hosts in its tables written as comments.
pub fn table_hosts(html: String) -> String {
    let parts = ["<table", "<tbody", "<thead", "<tfoot", "<tr", "<td", "<th"];
    if !html.contains("<krate-") || !parts.iter().any(|t| html.contains(t)) {
        return html;
    }
    let mut out = String::with_capacity(html.len() + 256);
    // The open elements that matter: name, kind, written as a comment.
    let mut open: Vec<(&str, Kind, bool)> = Vec::new();
    let mut rest = html.as_str();
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (t, len) = token(rest);
        let (tag, after) = rest.split_at(len);
        rest = after;
        match t {
            Token::Open(name) => {
                let Some(k) = kind(name) else {
                    out.push_str(tag);
                    continue;
                };
                if k != Kind::Host {
                    // The end tags that may be left out.
                    while open.last().is_some_and(|(n, _, _)| match name {
                        "td" | "th" => matches!(*n, "td" | "th"),
                        "tr" => matches!(*n, "td" | "th" | "tr" | "caption" | "colgroup"),
                        "thead" | "tbody" | "tfoot" => kind(n) != Some(Kind::Host) && *n != "table",
                        _ => false,
                    }) {
                        open.pop();
                    }
                }
                let comment = k == Kind::Host
                    && (open
                        .iter()
                        .rev()
                        .find(|(_, k, _)| *k != Kind::Host)
                        .is_some_and(|(_, k, _)| *k == Kind::Table)
                        || holds_part(rest));
                open.push((name, k, comment));
                if comment {
                    out.push_str("<!--krate-host ");
                    out.push_str(&tag[1..tag.len() - 1].replace('>', "&gt;"));
                    out.push_str("-->");
                } else {
                    out.push_str(tag);
                }
            }
            Token::Close(name) => {
                let mut comment = false;
                if kind(name).is_some()
                    && let Some(i) = open.iter().rposition(|(n, _, _)| *n == name)
                {
                    comment = open[i].2;
                    open.truncate(i);
                }
                out.push_str(if comment { "<!--/krate-host-->" } else { tag });
            }
            Token::Other => out.push_str(tag),
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::table_hosts;

    /// The cases `packages/runtime/src/table-hosts.test.ts` runs too.
    #[test]
    fn hosts_in_tables_are_comments() {
        let cases: Vec<[String; 2]> = serde_json::from_str(include_str!(
            "../../../packages/runtime/src/testdata/table-hosts.json"
        ))
        .unwrap();
        assert!(cases.len() > 8);
        for [html, want] in cases {
            assert_eq!(table_hosts(html.clone()), want, "{html}");
            assert_eq!(table_hosts(want.clone()), want, "again: {html}");
        }
    }
}
