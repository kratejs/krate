//! Component inspector markers (dev builds only), the protocol of Go's
//! renderer/devmarks.go and build/devcomponents.go that
//! packages/runtime/src/dev/inspect.ts reads.
//!
//! While a dev page renders, every component instance marks the top-level
//! elements of its output with a `data-kd` attribute holding an encoded
//! [`DevComponent`] (outer components first when several share a root
//! element). An instance without an element of its own (a runtime
//! component, rendered per request) leaves a `<!--kd:...-->` comment
//! instead. [`finish_document`] then numbers the instances of the final
//! document, rewrites `data-kd` to those numbers, drops the comments and
//! appends the table the overlay reads:
//!
//! ```text
//! <script type="application/json" id="__krate_dev_components">[...]</script>
//! ```
//!
//! Attributes do not change the DOM structure hydration walks, so the
//! markers never change what a page does. Production builds write none.

use krate_ir::ir::Instance;

/// The attribute that marks a component's root elements.
pub const DEV_ATTR: &str = "data-kd";
/// The comment prefix of an instance without an element.
pub const DEV_COMMENT_PREFIX: &str = "kd:";
/// The id of the table's script element.
pub const TABLE_ID: &str = "__krate_dev_components";

/// One component instance in the inspector table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevComponent {
    /// Identifies the instance within the document.
    pub key: String,
    pub name: String,
    /// static, server, client, runtime or island.
    pub tier: String,
    pub file: String,
    pub line: u32,
    /// The key of the enclosing instance, "" at the top.
    pub parent: String,
    pub island: String,
    /// The hole id of a runtime component.
    pub region: String,
}

impl DevComponent {
    /// The inspector's view of an IR instance under `parent`.
    pub fn of(i: &Instance<'_>, parent: Option<&str>) -> DevComponent {
        // Go's devBuildTimeTier: a build-time component in a `*.server.*`
        // file is "server".
        let base = i.source.0.rsplit(['/', '\\']).next().unwrap_or("");
        let tier = match i.tier {
            krate_ir::Tier::Static if base.contains(".server.") => "server",
            t => t.as_str(),
        };
        DevComponent {
            key: i.id.to_string(),
            name: if i.name.is_empty() {
                "Anonymous".into()
            } else {
                i.name.to_owned()
            },
            tier: tier.to_owned(),
            file: i.source.0.to_owned(),
            line: i.source.1,
            parent: parent.unwrap_or("").to_owned(),
            ..DevComponent::default()
        }
    }

    /// Packs the component into one token without spaces (Go
    /// EncodeDevComponent).
    pub fn encode(&self) -> String {
        let line = self.line.to_string();
        [
            &self.key,
            &self.name,
            &self.tier,
            &self.file,
            &line,
            &self.parent,
            &self.island,
            &self.region,
        ]
        .iter()
        .map(|f| encode_field(f))
        .collect::<Vec<_>>()
        .join(",")
    }

    /// Unpacks a token of [`DevComponent::encode`].
    pub fn decode(s: &str) -> Option<DevComponent> {
        let parts: Vec<String> = s.split(',').map(decode_field).collect::<Option<Vec<_>>>()?;
        let [key, name, tier, file, line, parent, island, region] =
            <[String; 8]>::try_from(parts).ok()?;
        (!key.is_empty()).then(|| DevComponent {
            line: line.parse().unwrap_or(0),
            key,
            name,
            tier,
            file,
            parent,
            island,
            region,
        })
    }

    /// The comment of an instance without an element.
    pub fn comment(&self) -> String {
        format!("<!--{DEV_COMMENT_PREFIX}{}-->", self.encode())
    }
}

/// Every byte outside a small safe set becomes `*XX` (hex), so an encoded
/// value is valid in a quoted attribute and in a comment.
fn encode_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"._/:@$~+".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("*{b:02X}"));
        }
    }
    out
}

fn decode_field(s: &str) -> Option<String> {
    if !s.contains('*') {
        return Some(s.to_owned());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'*' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Elements a component root never marks: document and head elements, raw
/// text elements, templates and island placeholders.
fn unmarked(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "meta"
            | "link"
            | "title"
            | "script"
            | "style"
            | "base"
            | "noscript"
            | "template"
            | "slot"
            | "krate-head"
    )
}

fn is_void(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw_text(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "textarea"
            | "title"
            | "xmp"
            | "iframe"
            | "noembed"
            | "noframes"
            | "plaintext"
    )
}

/// One piece of an HTML fragment, as the marker passes see it.
enum Piece<'h> {
    /// Text, comments, doctypes and end tags, copied as they are.
    Other(&'h str),
    Comment(&'h str),
    End(&'h str, String),
    /// A start tag, its lowercase name and whether it has no end tag.
    Start(&'h str, String, bool),
}

/// Splits HTML into pieces; raw text element content is one `Other`.
fn pieces(html: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let b = html.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let Some(lt) = html[i..].find('<') else {
            out.push(Piece::Other(&html[i..]));
            break;
        };
        if lt > 0 {
            out.push(Piece::Other(&html[i..i + lt]));
        }
        i += lt;
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            let end = rest[4..].find("-->").map_or(rest.len(), |e| 4 + e + 3);
            out.push(Piece::Comment(&rest[..end]));
            i += end;
            continue;
        }
        if rest.starts_with("</") || rest.starts_with("<!") || rest.starts_with("<?") {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let name = rest[2..end.saturating_sub(1).max(2)]
                .trim()
                .to_ascii_lowercase();
            if rest.starts_with("</") {
                out.push(Piece::End(&rest[..end], name));
            } else {
                out.push(Piece::Other(&rest[..end]));
            }
            i += end;
            continue;
        }
        let rb = rest.as_bytes();
        if rb.len() < 2 || !rb[1].is_ascii_alphabetic() {
            out.push(Piece::Other(&rest[..1]));
            i += 1;
            continue;
        }
        let name_end = rest[1..]
            .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .map_or(rest.len(), |e| e + 1);
        let name = rest[1..name_end].to_ascii_lowercase();
        // The '>' closing the tag, skipping quoted values.
        let mut quote = 0u8;
        let mut end = rest.len();
        for (j, &c) in rb.iter().enumerate().skip(1) {
            if quote != 0 {
                if c == quote {
                    quote = 0;
                }
            } else if c == b'"' || c == b'\'' {
                quote = c;
            } else if c == b'>' {
                end = j + 1;
                break;
            }
        }
        let tag = &rest[..end];
        let closed = tag.ends_with("/>") || is_void(&name);
        i += end;
        let raw = !closed && is_raw_text(&name);
        out.push(Piece::Start(tag, name.clone(), closed));
        if raw {
            let lower = html[i..].to_ascii_lowercase();
            let close = lower
                .find(&format!("</{name}"))
                .map_or(html.len() - i, |c| c);
            if close > 0 {
                out.push(Piece::Other(&html[i..i + close]));
            }
            i += close;
        }
    }
    out
}

/// The value of an attribute in a start tag.
fn attr_value<'t>(tag: &'t str, name: &str) -> Option<&'t str> {
    let pat = format!(" {name}=\"");
    let at = tag.find(&pat)? + pat.len();
    let end = tag[at..].find('"')? + at;
    Some(&tag[at..end])
}

/// Adds the token `enc` to the `data-kd` attribute of every top-level
/// element of the fragment, before the tokens it already holds (Go
/// MarkDevRoots).
pub fn mark_roots(html: &str, enc: &str) -> String {
    each_root(html, enc, DEV_ATTR, ' ')
}

/// Adds the call site `token` ([`krate_frontend::jsxsrc::call_site`]) to the
/// `data-krate-comp` attribute of every top-level element of the fragment,
/// before the call sites it already holds.
pub fn mark_call(html: &str, token: &str) -> String {
    use krate_frontend::jsxsrc::{ATTR_COMP, COMP_SEP};
    each_root(html, &krate_diag::escape::html(token), ATTR_COMP, COMP_SEP)
}

/// Puts `enc` first in the attribute `name` of every top-level element.
fn each_root(html: &str, enc: &str, name: &str, sep: char) -> String {
    if enc.is_empty() || !html.contains('<') {
        return html.to_owned();
    }
    let mut out = String::with_capacity(html.len() + 64);
    let mut depth = 0usize;
    for p in pieces(html) {
        match p {
            Piece::Other(s) | Piece::Comment(s) => out.push_str(s),
            Piece::End(s, _) => {
                out.push_str(s);
                depth = depth.saturating_sub(1);
            }
            Piece::Start(tag, el, closed) => {
                if depth == 0 && !unmarked(&el) && !tag.contains("data-krate-island=") {
                    out.push_str(&add_token(tag, enc, name, sep));
                } else {
                    out.push_str(tag);
                }
                if !closed {
                    depth += 1;
                }
            }
        }
    }
    out
}

/// Puts `enc` first in the tag's attribute `name`, adding the attribute at
/// the end of the tag when it has none.
fn add_token(tag: &str, enc: &str, name: &str, sep: char) -> String {
    let attr = format!(" {name}=\"");
    if let Some(i) = tag.find(&attr) {
        let at = i + attr.len();
        return format!("{}{enc}{sep}{}", &tag[..at], &tag[at..]);
    }
    let end = if tag.ends_with("/>") {
        tag.len() - 2
    } else {
        tag.len() - 1
    };
    format!("{}{attr}{enc}\"{}", &tag[..end], &tag[end..])
}

/// One row of the inspector table.
#[derive(serde::Serialize)]
struct Row {
    n: usize,
    key: String,
    name: String,
    tier: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    file: String,
    #[serde(skip_serializing_if = "is_zero")]
    line: u32,
    /// The n of the enclosing instance, -1 at the top.
    parent: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    island: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    region: String,
    #[serde(skip)]
    decl_parent: String,
    #[serde(skip)]
    dom_parent: i64,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Numbers the marked instances of a dev document in document order, turns
/// the markers into those numbers, drops the comments and appends the
/// table before `</body>` (Go finishDevComponents). `root` makes the
/// files relative.
pub fn finish_document(html: &str, root: &std::path::Path) -> String {
    let mut rows: Vec<Row> = Vec::new();
    let mut by_key: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let rel = |file: &str| -> String {
        let p = std::path::Path::new(file);
        match p.strip_prefix(root) {
            Ok(r) if p.is_absolute() || file.starts_with('/') => {
                r.to_string_lossy().replace('\\', "/")
            }
            _ => file.replace('\\', "/"),
        }
    };
    let mut add = |c: DevComponent, dom_parent: i64, rows: &mut Vec<Row>| -> usize {
        if let Some(&n) = by_key.get(&c.key) {
            return n;
        }
        let n = rows.len();
        by_key.insert(c.key.clone(), n);
        rows.push(Row {
            n,
            file: if c.file.is_empty() {
                String::new()
            } else {
                rel(&c.file)
            },
            key: c.key,
            name: c.name,
            tier: c.tier,
            line: c.line,
            parent: -1,
            island: c.island,
            region: c.region,
            decl_parent: c.parent,
            dom_parent,
        });
        n
    };
    let mut out = String::with_capacity(html.len() + 512);
    // Open elements: the tag and the innermost instance at or above it.
    let mut stack: Vec<(String, i64)> = Vec::new();
    for p in pieces(html) {
        let innermost = stack.last().map_or(-1, |(_, n)| *n);
        match p {
            Piece::Other(s) => out.push_str(s),
            Piece::Comment(s) => {
                let body = &s[4..s.len().saturating_sub(3).max(4)];
                if let Some(tok) = body.strip_prefix(DEV_COMMENT_PREFIX) {
                    if let Some(c) = DevComponent::decode(tok) {
                        add(c, innermost, &mut rows);
                    }
                    continue;
                }
                out.push_str(s);
            }
            Piece::End(s, name) => {
                if let Some(at) = stack.iter().rposition(|(n, _)| *n == name) {
                    stack.truncate(at);
                }
                out.push_str(s);
            }
            Piece::Start(tag, name, closed) => {
                let mut inner = innermost;
                let tag = match attr_value(tag, DEV_ATTR) {
                    Some(v) => {
                        let mut ns = Vec::new();
                        for tok in v.split(' ').filter(|t| !t.is_empty()) {
                            if let Some(c) = DevComponent::decode(tok) {
                                let n = add(c, inner, &mut rows);
                                ns.push(n.to_string());
                                inner = n as i64;
                            }
                        }
                        let attr = format!(" {DEV_ATTR}=\"{v}\"");
                        if ns.is_empty() {
                            tag.replacen(&attr, "", 1)
                        } else {
                            tag.replacen(&attr, &format!(" {DEV_ATTR}=\"{}\"", ns.join(" ")), 1)
                        }
                    }
                    None => tag.to_owned(),
                };
                out.push_str(&tag);
                if !closed {
                    stack.push((name, inner));
                }
            }
        }
    }
    // The enclosing instance as declared wins over the DOM ancestor.
    let parents: Vec<i64> = rows
        .iter()
        .map(|r| {
            by_key
                .get(&r.decl_parent)
                .filter(|&&p| !r.decl_parent.is_empty() && p != r.n)
                .map_or(r.dom_parent, |&p| p as i64)
        })
        .collect();
    for (r, p) in rows.iter_mut().zip(parents) {
        r.parent = p;
    }
    let json = serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into());
    // `</` and `<!--` cannot end or confuse the script element.
    let json = json.replace("</", "<\\/").replace("<!--", "<\\!--");
    let script = format!("<script type=\"application/json\" id=\"{TABLE_ID}\">{json}</script>");
    match out.rfind("</body>") {
        Some(at) => format!("{}{script}{}", &out[..at], &out[at..]),
        None => out + &script,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(key: &str, name: &str, parent: &str) -> DevComponent {
        DevComponent {
            key: key.into(),
            name: name.into(),
            tier: "client".into(),
            file: "/p/src/a b.tsx".into(),
            line: 3,
            parent: parent.into(),
            ..DevComponent::default()
        }
    }

    #[test]
    fn tokens_round_trip_and_stay_attribute_safe() {
        let c = comp("#1", "Card", "#0");
        let enc = c.encode();
        assert!(!enc.contains([' ', '"', '<', '>', '-']), "{enc}");
        assert_eq!(DevComponent::decode(&enc), Some(c));
    }

    #[test]
    fn roots_are_marked_outer_first() {
        let inner = mark_roots(
            "<p>a<b>b</b></p><br><!--x-->text<template>t</template>",
            "IN",
        );
        assert_eq!(
            inner,
            "<p data-kd=\"IN\">a<b>b</b></p><br data-kd=\"IN\"><!--x-->text<template>t</template>"
        );
        assert_eq!(
            mark_roots(&inner, "OUT"),
            "<p data-kd=\"OUT IN\">a<b>b</b></p><br data-kd=\"OUT IN\"><!--x-->text<template>t</template>"
        );
        assert_eq!(
            mark_roots("<input value=\"a>b\"/>", "X"),
            "<input value=\"a>b\" data-kd=\"X\"/>"
        );
    }

    #[test]
    fn call_sites_are_marked_outer_first() {
        let html = "<p data-krate-src=\"a:1:1\">x</p><!--c--><hr/><template><i></i></template>";
        let inner = mark_call(html, "In@b.tsx:1:1");
        assert_eq!(
            inner,
            "<p data-krate-src=\"a:1:1\" data-krate-comp=\"In@b.tsx:1:1\">x</p><!--c--><hr data-krate-comp=\"In@b.tsx:1:1\"/><template><i></i></template>"
        );
        assert!(
            mark_call(&inner, "Out@a\"b.tsx:4:5")
                .contains("data-krate-comp=\"Out@a&quot;b.tsx:4:5;In@b.tsx:1:1\">x"),
        );
    }

    #[test]
    fn document_is_numbered_and_gets_the_table() {
        let page = comp("#0", "Page", "");
        let card = comp("#1", "Card", "#0");
        let region = DevComponent {
            region: "r3".into(),
            tier: "runtime".into(),
            ..comp("#2", "Clock", "#0")
        };
        let html = format!(
            "<html><body><div id=\"root\"><main data-kd=\"{}\"><p data-kd=\"{}\">x</p>{}</main></div></body></html>",
            page.encode(),
            card.encode(),
            region.comment()
        );
        let out = finish_document(&html, std::path::Path::new("/p"));
        assert!(
            out.contains("<main data-kd=\"0\"><p data-kd=\"1\">x</p></main>"),
            "{out}"
        );
        assert!(!out.contains("kd:"), "{out}");
        let table = out.split("__krate_dev_components\">").nth(1).unwrap();
        let json = table.split("</script>").next().unwrap();
        let rows: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(
            rows,
            serde_json::json!([
                {"n": 0, "key": "#0", "name": "Page", "tier": "client", "file": "src/a b.tsx", "line": 3, "parent": -1},
                {"n": 1, "key": "#1", "name": "Card", "tier": "client", "file": "src/a b.tsx", "line": 3, "parent": 0},
                {"n": 2, "key": "#2", "name": "Clock", "tier": "runtime", "file": "src/a b.tsx", "line": 3, "parent": 0, "region": "r3"}
            ])
        );
    }
}
