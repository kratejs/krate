//! Compile checks for redirect, rewrite and header rule sources and their
//! has/missing conditions (Go internal/routesource). Only what config
//! validation needs is ported: whether a source or condition compiles, and
//! the error text when it does not.

use crate::json::go_quote;
use crate::model::RouteCondition;

/// Which legacy forms a source may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Redirect,
    Rewrite,
    Header,
}

/// A compile failure. `unsupported` marks Go's UnsupportedError.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteError {
    pub msg: String,
    pub unsupported: bool,
}

fn unsupported(msg: String) -> RouteError {
    RouteError {
        msg,
        unsupported: true,
    }
}

fn plain(msg: String) -> RouteError {
    RouteError {
        msg,
        unsupported: false,
    }
}

const DEFAULT_PATTERN: &str = "[^/#?]+?";

#[derive(Debug, Clone, Default)]
struct Token {
    lit: Option<String>,
    name: String,
    prefix: String,
    suffix: String,
    pattern: String,
    modifier: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LexKind {
    Char,
    Escaped,
    Modifier,
    Open,
    Close,
    Name,
    Pattern,
    End,
}

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn lex(s: &str) -> Result<Vec<(LexKind, String)>, String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'*' | b'+' | b'?' => {
                out.push((LexKind::Modifier, (c as char).to_string()));
                i += 1;
            }
            b'\\' => {
                if i + 1 >= b.len() {
                    return Err(format!("a trailing backslash at {i}"));
                }
                out.push((
                    LexKind::Escaped,
                    s[i + 1..]
                        .chars()
                        .next()
                        .map(String::from)
                        .unwrap_or_default(),
                ));
                i += 1 + s[i + 1..].chars().next().map_or(1, char::len_utf8);
            }
            b'{' => {
                out.push((LexKind::Open, "{".into()));
                i += 1;
            }
            b'}' => {
                out.push((LexKind::Close, "}".into()));
                i += 1;
            }
            b':' => {
                let mut j = i + 1;
                while j < b.len() && is_word_byte(b[j]) {
                    j += 1;
                }
                if j == i + 1 {
                    return Err(format!("missing parameter name at {i}"));
                }
                out.push((LexKind::Name, s[i + 1..j].to_string()));
                i = j;
            }
            b'(' => {
                let mut count = 1;
                let mut j = i + 1;
                if j < b.len() && b[j] == b'?' {
                    return Err(format!(
                        "a pattern cannot start with \"?\" at {j} (a lookahead belongs inside a parameter: :name((?!x$)[^/]+))"
                    ));
                }
                let mut pat: Vec<u8> = Vec::new();
                while j < b.len() {
                    if b[j] == b'\\' {
                        if j + 1 >= b.len() {
                            break;
                        }
                        pat.push(b[j]);
                        pat.push(b[j + 1]);
                        j += 2;
                        continue;
                    }
                    if b[j] == b')' {
                        count -= 1;
                        if count == 0 {
                            j += 1;
                            break;
                        }
                    } else if b[j] == b'(' {
                        count += 1;
                        if j + 1 >= b.len() || b[j + 1] != b'?' {
                            return Err(format!("capturing groups are not allowed at {j}"));
                        }
                    }
                    pat.push(b[j]);
                    j += 1;
                }
                if count != 0 {
                    return Err(format!("unbalanced pattern at {i}"));
                }
                if pat.is_empty() {
                    return Err(format!("missing pattern at {i}"));
                }
                out.push((LexKind::Pattern, String::from_utf8_lossy(&pat).into_owned()));
                i = j;
            }
            _ => {
                let ch = s[i..].chars().next().unwrap_or('\0');
                out.push((LexKind::Char, ch.to_string()));
                i += ch.len_utf8();
            }
        }
    }
    out.push((LexKind::End, String::new()));
    Ok(out)
}

fn parse_pattern(s: &str) -> Result<Vec<Token>, String> {
    let lt = lex(s)?;
    let mut i = 0;
    let try_kind = |i: &mut usize, k: LexKind| -> Option<String> {
        if lt[*i].0 == k {
            let v = lt[*i].1.clone();
            *i += 1;
            Some(v)
        } else {
            None
        }
    };
    let text = |i: &mut usize| -> String {
        let mut sb = String::new();
        loop {
            if let Some(v) = try_kind(i, LexKind::Char) {
                sb.push_str(&v);
            } else if let Some(v) = try_kind(i, LexKind::Escaped) {
                sb.push_str(&v);
            } else {
                return sb;
            }
        }
    };
    let mut toks: Vec<Token> = Vec::new();
    let mut lit = String::new();
    let flush = |lit: &mut String, toks: &mut Vec<Token>| {
        if !lit.is_empty() {
            toks.push(Token {
                lit: Some(std::mem::take(lit)),
                ..Default::default()
            });
        }
    };
    while lt[i].0 != LexKind::End {
        let ch = try_kind(&mut i, LexKind::Char);
        let name = try_kind(&mut i, LexKind::Name);
        let pat = try_kind(&mut i, LexKind::Pattern);
        if name.is_some() || pat.is_some() {
            let mut prefix = ch.unwrap_or_default();
            if prefix != "." && prefix != "/" {
                lit.push_str(&prefix);
                prefix = String::new();
            }
            flush(&mut lit, &mut toks);
            let mut t = Token {
                name: name.unwrap_or_default(),
                prefix,
                pattern: pat.clone().unwrap_or_else(|| DEFAULT_PATTERN.into()),
                ..Default::default()
            };
            if let Some(m) = try_kind(&mut i, LexKind::Modifier) {
                t.modifier = m.as_bytes()[0];
            }
            toks.push(t);
            continue;
        }
        if let Some(c) = ch {
            lit.push_str(&c);
            continue;
        }
        if let Some(v) = try_kind(&mut i, LexKind::Escaped) {
            lit.push_str(&v);
            continue;
        }
        flush(&mut lit, &mut toks);
        if try_kind(&mut i, LexKind::Open).is_some() {
            let mut t = Token {
                prefix: text(&mut i),
                ..Default::default()
            };
            let name = try_kind(&mut i, LexKind::Name);
            let pat = try_kind(&mut i, LexKind::Pattern);
            t.suffix = text(&mut i);
            if try_kind(&mut i, LexKind::Close).is_none() {
                return Err("expected \"}\"".into());
            }
            t.pattern = match (&name, &pat) {
                (_, Some(p)) => p.clone(),
                (Some(_), None) => DEFAULT_PATTERN.into(),
                (None, None) => String::new(),
            };
            t.name = name.unwrap_or_default();
            if let Some(m) = try_kind(&mut i, LexKind::Modifier) {
                t.modifier = m.as_bytes()[0];
            }
            toks.push(t);
            continue;
        }
        let kind = format!("{:?}", lt[i].0).to_lowercase();
        return Err(format!(
            "unexpected {kind} {} (a bare * is not valid here: use :name* or a trailing /*)",
            go_quote(&lt[i].1)
        ));
    }
    flush(&mut lit, &mut toks);
    Ok(toks)
}

fn split_lookaheads(p: &str) -> Result<(Vec<String>, String), String> {
    let mut bodies = Vec::new();
    let mut p = p.to_string();
    while p.starts_with("(?!") {
        let b = p.as_bytes();
        let mut depth = 1;
        let mut i = 3;
        let mut in_class = false;
        while i < b.len() {
            let c = b[i];
            if c == b'\\' {
                i += 1;
            } else if in_class {
                if c == b']' {
                    in_class = false;
                }
            } else if c == b'[' {
                in_class = true;
            } else if c == b'(' {
                depth += 1;
            } else if c == b')' {
                depth -= 1;
            }
            if depth == 0 {
                break;
            }
            i += 1;
        }
        if depth != 0 {
            return Err(format!("unbalanced lookahead in {}", go_quote(&p)));
        }
        bodies.push(p[3..i].to_string());
        p = p[i + 1..].to_string();
    }
    if !bodies.is_empty() && p.is_empty() {
        return Err("a lookahead needs a pattern after it, for example (?!compare$)[^/]+".into());
    }
    Ok((bodies, p))
}

/// Go's regexp.QuoteMeta.
fn quote_meta(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn mod_str(m: u8) -> String {
    if m == 0 {
        String::new()
    } else {
        (m as char).to_string()
    }
}

/// Compiles a pattern with Go's RE2 rules, returning the number of capture
/// groups or Go's error text (without "error parsing regexp: ").
pub fn go_regexp_compile(p: &str) -> Result<usize, String> {
    go_syntax_check(p)?;
    // Go accepts \Q...\E, which the regex crate does not; quote it first.
    let translated = translate_quote_escapes(p);
    match regex::Regex::new(&translated) {
        Ok(re) => Ok(re.captures_len() - 1),
        Err(_) => Err(format!("invalid regular expression: `{p}`")),
    }
}

fn translate_quote_escapes(p: &str) -> String {
    let mut out = String::new();
    let mut rest = p;
    while let Some(i) = rest.find("\\Q") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let (lit, tail) = match after.find("\\E") {
            Some(j) => (&after[..j], &after[j + 2..]),
            None => (after, ""),
        };
        out.push_str(&regex::escape(lit));
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// The parts of Go's regexp/syntax parser that reject what RE2 cannot run,
/// with Go's messages.
fn go_syntax_check(p: &str) -> Result<(), String> {
    let b = p.as_bytes();
    let mut i = 0;
    let mut depth: i32 = 0;
    let mut in_class = false;
    while i < b.len() {
        let c = b[i];
        if c == b'\\' {
            if i + 1 >= b.len() {
                return Err("trailing backslash at end of expression: ``".into());
            }
            let n = b[i + 1];
            if !in_class && (b'1'..=b'9').contains(&n) {
                return Err(format!("invalid escape sequence: `\\{}`", n as char));
            }
            if n == b'Q' {
                match p[i + 2..].find("\\E") {
                    Some(j) => i += 2 + j + 2,
                    None => i = b.len(),
                }
                continue;
            }
            i += 2;
            continue;
        }
        if in_class {
            if c == b']' {
                in_class = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'[' => {
                in_class = true;
                i += 1;
                if i < b.len() && b[i] == b'^' {
                    i += 1;
                }
                if i < b.len() && b[i] == b']' {
                    i += 1;
                }
                continue;
            }
            b'(' => {
                if p[i..].starts_with("(?") {
                    let t = &p[i..];
                    let named = if t.len() > 4 && t.as_bytes()[2] == b'P' && t.as_bytes()[3] == b'<'
                    {
                        Some(4)
                    } else if t.len() > 3 && t.as_bytes()[2] == b'<' {
                        Some(3)
                    } else {
                        None
                    };
                    if let Some(begin) = named {
                        let Some(end) = t.find('>') else {
                            return Err(format!("invalid named capture: `{t}`"));
                        };
                        let capture = &t[..end + 1];
                        let name = &t[begin..end];
                        if name.is_empty() || !name.bytes().all(is_word_byte) {
                            return Err(format!("invalid named capture: `{capture}`"));
                        }
                        depth += 1;
                        i += end + 1;
                        continue;
                    }
                    // Flags: (?flags) or (?flags:...).
                    let mut j = 2;
                    let tb = t.as_bytes();
                    loop {
                        if j >= tb.len() {
                            return Err(format!("missing closing ): `{p}`"));
                        }
                        let f = tb[j];
                        j += 1;
                        match f {
                            b'i' | b'm' | b's' | b'U' | b'-' => continue,
                            b':' => {
                                depth += 1;
                                break;
                            }
                            b')' => break,
                            _ => {
                                let end = t[..j].len();
                                let mut cut = end;
                                while !t.is_char_boundary(cut) {
                                    cut += 1;
                                }
                                return Err(format!(
                                    "invalid or unsupported Perl syntax: `{}`",
                                    &t[..cut]
                                ));
                            }
                        }
                    }
                    i += j;
                    continue;
                }
                depth += 1;
            }
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!("unexpected ): `{p}`"));
                }
            }
            _ => {}
        }
        i += 1;
    }
    if in_class {
        return Err(format!(
            "missing closing ]: `{}`",
            &p[p.rfind('[').unwrap_or(0)..]
        ));
    }
    if depth > 0 {
        return Err(format!("missing closing ): `{p}`"));
    }
    Ok(())
}

fn unsupported_regex(p: &str, msg: &str) -> RouteError {
    unsupported(format!(
        "the regex {} uses a feature Go's RE2 engine cannot run ({msg}); only a leading negative lookahead such as (?!compare$) is supported",
        go_quote(p)
    ))
}

fn build(toks: &[Token], splat: bool) -> Result<(), RouteError> {
    let mut re = String::from("^");
    for t in toks {
        if let Some(lit) = &t.lit {
            re.push_str(&quote_meta(lit));
            continue;
        }
        let prefix = quote_meta(&t.prefix);
        let suffix = quote_meta(&t.suffix);
        if t.pattern.is_empty() {
            if t.modifier == b'+' || t.modifier == b'*' {
                return Err(plain(
                    "cannot repeat a group without a parameter or pattern".into(),
                ));
            }
            re.push_str(&format!("(?:{prefix}{suffix}){}", mod_str(t.modifier)));
            continue;
        }
        let (negs, pat) = split_lookaheads(&t.pattern).map_err(plain)?;
        match go_regexp_compile(&pat) {
            Err(e) => return Err(unsupported_regex(&pat, &e)),
            Ok(n) if n != 0 => {
                return Err(plain(format!(
                    "pattern {} has a capturing group, which is not allowed in a source",
                    go_quote(&pat)
                )));
            }
            Ok(_) => {}
        }
        for body in &negs {
            if let Err(e) = go_regexp_compile(&format!("^(?:{body})")) {
                return Err(unsupported_regex(body, &e));
            }
        }
        let m = t.modifier;
        if (m == b'+' || m == b'*') && (!prefix.is_empty() || !suffix.is_empty()) {
            let opt = if m == b'*' { "?" } else { "" };
            re.push_str(&format!(
                "(?:{prefix}((?:{pat})(?:{suffix}{prefix}(?:{pat}))*){suffix}){opt}"
            ));
        } else if !prefix.is_empty() || !suffix.is_empty() {
            re.push_str(&format!("(?:{prefix}({pat}){suffix}){}", mod_str(m)));
        } else if m == b'+' || m == b'*' {
            re.push_str(&format!("((?:{pat}){})", m as char));
        } else {
            re.push_str(&format!("({pat}){}", mod_str(m)));
        }
    }
    if splat {
        re.push_str("(?:/((?s:.*)))?$");
    } else {
        re.push_str("/?$");
    }
    if let Err(e) = go_regexp_compile(&re) {
        return Err(unsupported_regex(&re, &e));
    }
    Ok(())
}

/// A source translated to a JavaScript regular expression
/// (routesource.JSSource).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsSource {
    /// The body of a RegExp that matches a request pathname.
    pub pattern: String,
    /// The parameter name of each capture group, in order ("" for an
    /// unnamed group); a trailing "splat" is the legacy /* tail.
    pub names: Vec<String>,
    /// The modifier of each repeated or optional named parameter.
    pub mods: std::collections::BTreeMap<String, String>,
}

/// Translates a source to a JavaScript regular expression
/// (routesource.CompileJS). Patterns are kept as written; only the syntax of
/// the source is checked.
pub fn compile_js(src: &str) -> Result<JsSource, RouteError> {
    let mut out = JsSource::default();
    if !src.contains([':', '(', '{']) {
        if let Some(base) = src.strip_suffix("/*") {
            out.pattern = format!("^{}(?:/([\\s\\S]*))?$", quote_meta(base));
            out.names = vec!["splat".into()];
            return Ok(out);
        }
        out.pattern = format!("^{}$", quote_meta(src));
        return Ok(out);
    }
    let (pat, splat) = match src.strip_suffix("/*") {
        Some(p) => (p, true),
        None => (src, false),
    };
    let toks =
        parse_pattern(pat).map_err(|e| unsupported(format!("source {}: {e}", go_quote(src))))?;
    let mut re = String::from("^");
    for t in &toks {
        if let Some(lit) = &t.lit {
            re.push_str(&quote_meta(lit));
            continue;
        }
        let prefix = quote_meta(&t.prefix);
        let suffix = quote_meta(&t.suffix);
        if t.pattern.is_empty() {
            if t.modifier == b'+' || t.modifier == b'*' {
                return Err(unsupported(format!(
                    "source {}: cannot repeat a group without a parameter or pattern",
                    go_quote(src)
                )));
            }
            re.push_str(&format!("(?:{prefix}{suffix}){}", mod_str(t.modifier)));
            continue;
        }
        let pat = &t.pattern;
        out.names.push(t.name.clone());
        if !t.name.is_empty() && t.modifier != 0 {
            out.mods
                .insert(t.name.clone(), (t.modifier as char).to_string());
        }
        let m = t.modifier;
        if (m == b'+' || m == b'*') && (!prefix.is_empty() || !suffix.is_empty()) {
            let opt = if m == b'*' { "?" } else { "" };
            re.push_str(&format!(
                "(?:{prefix}((?:{pat})(?:{suffix}{prefix}(?:{pat}))*){suffix}){opt}"
            ));
        } else if !prefix.is_empty() || !suffix.is_empty() {
            re.push_str(&format!("(?:{prefix}({pat}){suffix}){}", mod_str(m)));
        } else if m == b'+' || m == b'*' {
            re.push_str(&format!("((?:{pat}){})", m as char));
        } else {
            re.push_str(&format!("({pat}){}", mod_str(m)));
        }
    }
    if splat {
        re.push_str("(?:/([\\s\\S]*))?$");
        out.names.push("splat".into());
    } else {
        re.push_str("/?$");
    }
    out.pattern = re;
    Ok(out)
}

/// Checks that a source string compiles (routesource.Compile).
pub fn compile(src: &str, kind: Kind) -> Result<(), RouteError> {
    let src = if kind == Kind::Header {
        src.trim()
    } else {
        src
    };
    if !src.contains([':', '(', '{']) {
        return Ok(());
    }
    let (pat, splat) = match src.strip_suffix("/*") {
        Some(p) => (p, true),
        None => (src, false),
    };
    let toks =
        parse_pattern(pat).map_err(|e| unsupported(format!("source {}: {e}", go_quote(src))))?;
    build(&toks, splat).map_err(|e| unsupported(format!("source {}: {}", go_quote(src), e.msg)))
}

fn compile_condition(it: &RouteCondition) -> Result<(), RouteError> {
    match it.type_.as_str() {
        "query" | "header" | "cookie" => {
            if it.key.is_empty() {
                return Err(plain(format!("type {} needs a key", go_quote(&it.type_))));
            }
        }
        "host" => {}
        _ => {
            return Err(plain(format!(
                "type must be \"query\", \"header\", \"cookie\" or \"host\", got {}",
                go_quote(&it.type_)
            )));
        }
    }
    if !it.value.is_empty()
        && let Err(e) = go_regexp_compile(&format!("^(?:{})$", it.value))
    {
        return Err(unsupported_regex(&it.value, &e));
    }
    Ok(())
}

/// Checks has and missing conditions (routesource.CompileConditions).
pub fn compile_conditions(
    has: &[RouteCondition],
    missing: &[RouteCondition],
) -> Result<(), RouteError> {
    for (name, items) in [("has", has), ("missing", missing)] {
        for (i, it) in items.iter().enumerate() {
            if let Err(e) = compile_condition(it) {
                let msg = format!("{name}[{i}]: {}", e.msg);
                return Err(RouteError {
                    msg,
                    unsupported: e.unsupported,
                });
            }
        }
    }
    Ok(())
}

/// `compilePattern()`. The outer None is a pattern that does not compile.
#[allow(clippy::option_option)]
pub fn auth_pattern(source: &str) -> Option<Option<regex::Regex>> {
    if source.is_empty() || source == "/" {
        return Some(None);
    }
    let segs: Vec<&str> = source.split('/').filter(|s| !s.is_empty()).collect();
    let is_name = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let (mut re, mut open) = (String::new(), false);
    for (i, seg) in segs.iter().enumerate() {
        let last = i + 1 == segs.len();
        let param = seg.strip_prefix(':');
        let named = |suffix: &str| {
            param
                .and_then(|p| p.strip_suffix(suffix))
                .is_some_and(is_name)
        };
        if *seg == "**" || named("*") {
            re.push_str("(?:/.*)?");
            open = true;
            if !last {
                break;
            }
        } else if *seg == "*" {
            re.push_str("/[^/]+");
            open |= last;
        } else if named("") {
            re.push_str("/[^/]+");
        } else if named("+") {
            re.push_str("/.+");
            open = true;
        } else if named("?") {
            re.push_str("(?:/[^/]+)?");
        } else {
            re.push('/');
            re.push_str(&regex::escape(seg));
        }
    }
    let tail = if open { "" } else { "(?:/.*)?" };
    // `s`: a decoded path may hold a line break.
    regex::Regex::new(&format!("(?s)^{re}{tail}/?$"))
        .ok()
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_regexp_messages() {
        assert_eq!(
            go_regexp_compile("(?=a)").unwrap_err(),
            "invalid or unsupported Perl syntax: `(?=`"
        );
        assert_eq!(
            go_regexp_compile("(?<=a)b").unwrap_err(),
            "invalid named capture: `(?<=a)b`"
        );
        assert_eq!(
            go_regexp_compile(r"(a)\1").unwrap_err(),
            "invalid escape sequence: `\\1`"
        );
        assert_eq!(go_regexp_compile("(?<n>a)").unwrap(), 1);
        assert_eq!(go_regexp_compile("[^/]+").unwrap(), 0);
    }

    #[test]
    fn sources() {
        assert!(compile("/blog/:slug", Kind::Redirect).is_ok());
        assert!(compile("/:slug((?!compare$)[^/]+)", Kind::Rewrite).is_ok());
        let e = compile("/:slug((?<=x)y)", Kind::Rewrite).unwrap_err();
        assert!(e.unsupported, "{}", e.msg);
        assert!(compile("/docs/*", Kind::Redirect).is_ok());
    }
}
