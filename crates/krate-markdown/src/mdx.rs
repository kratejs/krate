//! Documents: frontmatter, ESM, directives and JSX around the Markdown.
//!
//! A line pass takes out what Markdown must not see: `import`/`export`
//! statements, `:::` directives (admonitions, `:::component`, cards,
//! steps, tabs, code groups). JSX tags and `{expressions}` are replaced by
//! opaque tokens (`KRMDXE3X`) before the Markdown is rendered, and put
//! back afterwards: a block without tokens stays HTML, a block with them
//! becomes JSX. The result is a list of [`Segment`]s that a page module
//! renders (see [`page_module`]) and that [`Document::html`] turns into
//! static HTML (content collections, search).

use std::borrow::Cow;
use std::fmt::Write as _;

use crate::escape;
use crate::frontmatter::{self, Map, Value};
use crate::render::{
    self, BlockKind, Config, Heading, Host, IdSet, PlainText, aside_title, render_code,
};

/// A part of a compiled document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    /// Rendered Markdown.
    Html(String),
    /// JSX (components, expressions, directives), with the HTML a static
    /// rendering uses instead.
    Jsx { jsx: String, html: String },
    /// A fenced code block.
    Code {
        lang: String,
        meta: String,
        code: String,
    },
    /// An admonition (`:::note`, `> [!TIP]`).
    Aside {
        kind: String,
        title: String,
        html: String,
    },
}

/// A problem found while compiling, with its 1-based position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub col: usize,
    pub warning: bool,
    pub message: String,
    pub hint: String,
}

/// A compiled Markdown or MDX document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub frontmatter: Option<Map>,
    /// The body after the frontmatter, as written.
    pub body: String,
    /// `import` and `export` statements, in order.
    pub esm: Vec<String>,
    pub segments: Vec<Segment>,
    pub headings: Vec<Heading>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Document {
    /// The document as static HTML: JSX segments as their static form,
    /// code highlighted, asides as their markup.
    pub fn html(&self, cfg: &Config, host: &dyn Host) -> String {
        let mut out = String::new();
        for s in &self.segments {
            match s {
                Segment::Html(h) => out.push_str(h),
                Segment::Jsx { html, .. } => out.push_str(html),
                Segment::Code { lang, meta, code } => {
                    out.push_str(&render_code(code, lang, meta, cfg, host))
                }
                Segment::Aside { kind, title, html } => {
                    let _ = write!(
                        out,
                        "<div class=\"krate-aside krate-aside-{kind}\"><div class=\"krate-aside-title\">{}</div><div class=\"krate-aside-content\">{html}</div></div>",
                        escape::html(title)
                    );
                }
            }
        }
        out
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| !d.warning)
    }

    /// A frontmatter value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.frontmatter.as_ref()?.get(key)
    }
}

/// Compiles a document. `mdx` enables JSX and expressions everywhere and
/// turns off indented code blocks.
pub fn compile(src: &str, cfg: &Config, host: &dyn Host, mdx: bool) -> Document {
    compile_located(src, cfg, host, mdx, None)
}

/// [`compile`]; with `path` the rendered headings, paragraphs, lists, list
/// items and tables name their line in the file, as
/// `data-krate-src="<path>:<line>:1"` (dev source locations). A document
/// whose JSX or expressions span several lines gets none.
pub fn compile_located(
    src: &str,
    cfg: &Config,
    host: &dyn Host,
    mdx: bool,
    path: Option<&str>,
) -> Document {
    let (fm, body) = frontmatter::parse(src);
    let mut doc = Document {
        frontmatter: fm,
        body: body.to_owned(),
        ..Default::default()
    };
    for issue in frontmatter::check(src) {
        doc.diagnostics.push(Diagnostic {
            line: issue.line,
            col: issue.col,
            warning: issue.warning,
            message: issue.message,
            hint: issue.hint.to_owned(),
        });
    }
    let line_off = src.matches('\n').count() - body.matches('\n').count();
    let lines: Vec<&str> = body.split('\n').collect();

    // The line pass.
    let mut markers: Vec<Marker> = Vec::new();
    let mut out: Vec<Cow<'_, str>> = Vec::with_capacity(lines.len());
    // The line in the file of each line of `out`.
    let mut from: Vec<usize> = Vec::with_capacity(lines.len());
    let mut at = 0;
    let mut fence = Fence::default();
    let mut i = 0;
    while i < lines.len() {
        from.resize(out.len(), at);
        at = i + line_off + 1;
        let line = lines[i];
        let t = line.trim();
        if fence.feed(line) {
            out.push(Cow::Borrowed(line));
            i += 1;
            continue;
        }
        if let Some((stmts, next)) = scan_esm(&lines, i) {
            if stmts.iter().any(|s| s.contains("export default")) {
                doc.diagnostics.push(Diagnostic {
                    line: i + 1 + line_off,
                    col: 1,
                    warning: false,
                    message: "MDX `export default` is not supported".into(),
                    hint: "Wrap the page in a layout component instead of exporting a default from MDX.".into(),
                });
            }
            doc.esm.extend(stmts);
            out.extend((i..next).map(|_| Cow::Borrowed("")));
            i = next;
            continue;
        }
        let directive = container_directive(t)
            .map(|(kind, arg)| {
                let (inner, last) = collect_until(&lines, i, ":::");
                let (jsx, html) = render_container(kind, arg, &inner, cfg, host);
                (Marker::Jsx { jsx, html }, last)
            })
            .or_else(|| {
                component_directive(t).map(|(name, attrs)| {
                    let (inner, last) = collect_until(&lines, i, ":::");
                    let html = render::render(&inner.join("\n"), cfg, host).html;
                    let mut jsx = format!("<{name}");
                    if !attrs.is_empty() {
                        jsx.push(' ');
                        jsx.push_str(attrs);
                    }
                    let _ = write!(jsx, ">{}</{name}>", directive_inner(&html));
                    (Marker::Jsx { jsx, html }, last)
                })
            })
            .or_else(|| {
                admonition(t)
                    .filter(|_| cfg.admonitions)
                    .map(|(colons, kind, title)| {
                        let closer = ":".repeat(colons);
                        let (inner, last) = collect_until(&lines, i, &closer);
                        let html = render::render(&inner.join("\n"), cfg, host).html;
                        let title = aside_title(&kind, title);
                        (Marker::Aside { kind, title, html }, last)
                    })
            });
        if let Some((marker, last)) = directive {
            out.push(Cow::Borrowed(""));
            out.push(Cow::Owned(format!("KRMDXD{}X", markers.len())));
            out.push(Cow::Borrowed(""));
            markers.push(marker);
            i = last + 1;
            continue;
        }
        out.push(Cow::Borrowed(line));
        i += 1;
    }

    from.resize(out.len(), at);

    // Protect JSX and expressions outside fences.
    let mut tokens = Tokens::new(doc.frontmatter.as_ref(), &doc.esm);
    let mut text = String::with_capacity(body.len());
    let mut chunk = String::new();
    let mut fence = Fence::default();
    // Where unterminated expressions start: the line of `out` and the column.
    let mut errors: Vec<(usize, usize)> = Vec::new();
    // The line of `out` the chunk starts at.
    let mut first = 0;
    let mut flush = |chunk: &mut String, text: &mut String, tokens: &mut Tokens, first: usize| {
        let mut open = Vec::new();
        text.push_str(&tokens.protect(chunk, mdx, &mut open));
        errors.extend(open.into_iter().map(|at| {
            let before = &chunk[..at];
            let start = before.rfind('\n').map_or(0, |i| i + 1);
            let col = before[start..].encode_utf16().count() + 1;
            (first + before.matches('\n').count(), col)
        }));
        chunk.clear();
    };
    for (n, line) in out.iter().enumerate() {
        let sep = if n + 1 < out.len() { "\n" } else { "" };
        if fence.feed(line) {
            flush(&mut chunk, &mut text, &mut tokens, first);
            text.push_str(line);
            text.push_str(sep);
            first = n + 1;
        } else {
            chunk.push_str(line);
            chunk.push_str(sep);
        }
    }
    flush(&mut chunk, &mut text, &mut tokens, first);
    for (line, col) in errors {
        doc.diagnostics.push(Diagnostic {
            line: from.get(line).copied().unwrap_or(line_off + 1),
            col,
            warning: false,
            message: "unterminated { expression } in MDX".into(),
            hint: "Close the expression with }, or escape the brace as \\{ to print it literally."
                .into(),
        });
    }

    let mut ids = IdSet::default();
    let located = path
        .filter(|_| text.matches('\n').count() + 1 == from.len())
        .map(|path| render::Lines { path, lines: &from });
    let rendered = render::render_with(&text, cfg, host, &tokens, mdx, &mut ids, located.as_ref());
    doc.headings = rendered.headings;

    let mut segs: Vec<Segment> = Vec::new();
    let mut html_buf = String::new();
    let push_html = |segs: &mut Vec<Segment>, buf: &mut String| {
        if !buf.is_empty() {
            segs.push(Segment::Html(std::mem::take(buf)));
        }
    };
    for b in &rendered.blocks {
        let h = &rendered.html[b.range.clone()];
        match &b.kind {
            BlockKind::Text(t) if marker_index(t).is_some_and(|m| m < markers.len()) => {
                push_html(&mut segs, &mut html_buf);
                let m = marker_index(t).unwrap_or(0);
                segs.push(match &markers[m] {
                    Marker::Jsx { jsx, html } => Segment::Jsx {
                        jsx: jsx.clone(),
                        html: html.clone(),
                    },
                    Marker::Aside { kind, title, html } => Segment::Aside {
                        kind: kind.clone(),
                        title: title.clone(),
                        html: html.clone(),
                    },
                });
                continue;
            }
            BlockKind::Code { lang, meta, code } => {
                push_html(&mut segs, &mut html_buf);
                if cfg.mermaid && lang.eq_ignore_ascii_case("mermaid") {
                    segs.push(Segment::Jsx {
                        jsx: format!(
                            "<pre class=\"mermaid\">{{`{}`}}</pre>",
                            escape::template_literal(code)
                        ),
                        html: format!("<pre class=\"mermaid\">{}</pre>\n", escape::html(code)),
                    });
                } else {
                    segs.push(Segment::Code {
                        lang: lang.clone(),
                        meta: meta.clone(),
                        code: tokens.restore_text(code),
                    });
                }
                continue;
            }
            BlockKind::Alert(kind) => {
                push_html(&mut segs, &mut html_buf);
                let inner = h
                    .split_once("<div class=\"krate-aside-content\">\n")
                    .map_or(h, |(_, rest)| rest);
                let inner = inner.strip_suffix("</div></div>\n").unwrap_or(inner);
                let (jsx, html) = tokens.to_jsx(inner);
                if tokens.has(inner) {
                    segs.push(Segment::Jsx {
                        jsx: format!(
                            "<Aside type=\"{kind}\" title=\"{}\">{jsx}</Aside>",
                            aside_title(kind, "")
                        ),
                        html: format!(
                            "<div class=\"krate-aside krate-aside-{kind}\"><div class=\"krate-aside-title\">{}</div><div class=\"krate-aside-content\">{html}</div></div>",
                            aside_title(kind, "")
                        ),
                    });
                } else {
                    segs.push(Segment::Aside {
                        kind: (*kind).to_owned(),
                        title: aside_title(kind, ""),
                        html: inner.to_owned(),
                    });
                }
                continue;
            }
            _ => {}
        }
        let h = unwrap_flow_paragraphs(h);
        let had = tokens.has(&h);
        let h = tokens.resolve_static(&h);
        let h = if had { drop_empty_paragraphs(&h) } else { h };
        if !tokens.has(&h) {
            html_buf.push_str(&h);
            continue;
        }
        push_html(&mut segs, &mut html_buf);
        let (jsx, html) = tokens.to_jsx(&h);
        if jsx.trim().is_empty() {
            continue;
        }
        // Adjacent JSX blocks form one segment.
        if let Some(Segment::Jsx { jsx: j, html: s }) = segs.last_mut() {
            j.push_str(&jsx);
            s.push_str(&html);
        } else {
            segs.push(Segment::Jsx { jsx, html });
        }
    }
    push_html(&mut segs, &mut html_buf);
    doc.segments = segs;
    doc
}

enum Marker {
    Jsx {
        jsx: String,
        html: String,
    },
    Aside {
        kind: String,
        title: String,
        html: String,
    },
}

fn marker_index(t: &str) -> Option<usize> {
    t.strip_prefix("KRMDXD")?.strip_suffix('X')?.parse().ok()
}

/// A fenced code block tracker for the line pass.
#[derive(Default)]
pub(crate) struct Fence {
    open: Option<(u8, usize)>,
}

impl Fence {
    /// Feeds a line; true when the line is part of a fence (its opening,
    /// body or closing line).
    pub(crate) fn feed(&mut self, line: &str) -> bool {
        let t = line.trim_start_matches(' ');
        let indent = line.len() - t.len();
        if let Some((ch, n)) = self.open {
            if indent <= 3 {
                let run = t.bytes().take_while(|b| *b == ch).count();
                if run >= n && t[run..].trim().is_empty() {
                    self.open = None;
                }
            }
            return true;
        }
        if indent > 3 {
            return false;
        }
        let Some(&ch) = t.as_bytes().first() else {
            return false;
        };
        if ch != b'`' && ch != b'~' {
            return false;
        }
        let run = t.bytes().take_while(|b| *b == ch).count();
        if run < 3 || (ch == b'`' && t[run..].contains('`')) {
            return false;
        }
        self.open = Some((ch, run));
        true
    }
}

/// `import`/`export` statements starting at line `i` (column 0), up to
/// the next blank line: the statements and the line after them.
pub(crate) fn scan_esm(lines: &[&str], i: usize) -> Option<(Vec<String>, usize)> {
    let l = lines[i];
    if !(l.starts_with("import") || l.starts_with("export")) {
        return None;
    }
    let mut end = i;
    while end < lines.len() && !lines[end].trim().is_empty() {
        end += 1;
    }
    let mut stmts = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut depth: i32 = 0;
    for ln in &lines[i..end] {
        if depth == 0 && cur.is_empty() {
            let ok = if let Some(rest) = ln.strip_prefix("import") {
                is_import_head(rest)
            } else if let Some(rest) = ln.strip_prefix("export") {
                is_export_head(rest)
            } else {
                false
            };
            if !ok {
                return None;
            }
        }
        cur.push(ln);
        let t = ln.trim();
        depth +=
            t.matches(['{', '(', '[']).count() as i32 - t.matches(['}', ')', ']']).count() as i32;
        if depth <= 0 {
            depth = 0;
            let joined = cur.join("\n");
            if joined.starts_with("import") && !is_complete_import(&joined) {
                return None;
            }
            stmts.push(joined.trim().to_owned());
            cur.clear();
        }
    }
    (!stmts.is_empty() && cur.is_empty()).then_some((stmts, end))
}

fn is_import_head(rest: &str) -> bool {
    let Some(r) = rest.strip_prefix(|c: char| c.is_whitespace()) else {
        return false;
    };
    let r = r.trim_start();
    let r = r.strip_prefix("type ").map_or(r, str::trim_start);
    r.starts_with(['"', '\'', '*', '{', '$', '_']) || r.starts_with(|c: char| c.is_alphabetic())
}

fn is_export_head(rest: &str) -> bool {
    let Some(r) = rest.strip_prefix(|c: char| c.is_whitespace()) else {
        return false;
    };
    let r = r.trim_start();
    [
        "const",
        "let",
        "var",
        "function",
        "async",
        "class",
        "default",
        "type",
        "interface",
        "enum",
        "{",
        "*",
    ]
    .iter()
    .any(|k| r.starts_with(k))
}

/// `import x from "y"` or `import "y"` on one logical line.
fn is_complete_import(s: &str) -> bool {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = flat.trim_end_matches(';').trim_end();
    let quoted_end = flat.ends_with('"') || flat.ends_with('\'');
    if !quoted_end {
        return false;
    }
    let rest = flat.trim_start_matches("import").trim_start();
    rest.starts_with(['"', '\'']) || flat.contains(" from ")
}

/// `:::card Title`, `:::steps`, `:::tabs`, `:::code-group`.
fn container_directive(t: &str) -> Option<(&str, &str)> {
    let rest = t.strip_prefix(":::")?.trim_start();
    for kind in ["card", "steps", "tabs", "code-group"] {
        if let Some(arg) = rest.strip_prefix(kind)
            && (arg.is_empty() || arg.starts_with(char::is_whitespace))
        {
            return Some((kind, arg.trim()));
        }
    }
    None
}

/// `:::component Name attrs`.
fn component_directive(t: &str) -> Option<(&str, &str)> {
    let rest = t.strip_prefix(":::")?.trim_start();
    let rest = rest.strip_prefix("component")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .unwrap_or(rest.len());
    let name = &rest[..end];
    (!name.is_empty() && name.starts_with(|c: char| c.is_alphabetic() || c == '_'))
        .then(|| (name, rest[end..].trim()))
}

/// `:::note Title` (any number of colons, at least three).
fn admonition(t: &str) -> Option<(usize, String, &str)> {
    let colons = t.bytes().take_while(|b| *b == b':').count();
    if colons < 3 {
        return None;
    }
    let rest = &t[colons..];
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    Some((colons, rest[..end].to_ascii_lowercase(), rest[end..].trim()))
}

/// The lines after line `i` up to a line that is `closer`, and the index
/// of that line (or the last line).
fn collect_until<'a>(lines: &[&'a str], i: usize, closer: &str) -> (Vec<&'a str>, usize) {
    let mut j = i + 1;
    let mut inner = Vec::new();
    while j < lines.len() {
        if lines[j].trim() == closer {
            return (inner, j);
        }
        inner.push(lines[j]);
        j += 1;
    }
    (inner, lines.len().saturating_sub(1))
}

fn directive_inner(html: &str) -> String {
    format!(
        "<div class=\"krate-directive-body\" dangerouslySetInnerHTML={{{{__html: `{}`}}}} />",
        escape::template_literal(html)
    )
}

fn jsx_quote(s: &str) -> String {
    format!("\"{}\"", escape::attr(s))
}

/// The JSX and static HTML of a container directive.
fn render_container(
    kind: &str,
    arg: &str,
    lines: &[&str],
    cfg: &Config,
    host: &dyn Host,
) -> (String, String) {
    let md = |lines: &[&str]| render::render(&lines.join("\n"), cfg, host).html;
    match kind {
        "card" => {
            let inner = md(lines);
            let mut jsx = String::from("<Card");
            let mut html = String::from("<div class=\"krate-card\">");
            if !arg.is_empty() {
                let _ = write!(jsx, " title={}", jsx_quote(arg));
                let _ = write!(
                    html,
                    "<div class=\"krate-card-title\">{}</div>",
                    escape::html(arg)
                );
            }
            let _ = write!(jsx, ">{}</Card>", directive_inner(&inner));
            let _ = writeln!(html, "{inner}</div>");
            (jsx, html)
        }
        "steps" => {
            let items = split_items(lines, "step", &md);
            let mut jsx = String::from("<Steps>");
            let mut html = String::from("<ol class=\"krate-steps\">");
            for (title, body) in &items {
                jsx.push_str("<Step");
                html.push_str("<li>");
                if !title.is_empty() {
                    let _ = write!(jsx, " title={}", jsx_quote(title));
                    let _ = write!(html, "<strong>{}</strong>", escape::html(title));
                }
                let _ = write!(jsx, ">{}</Step>", directive_inner(body));
                let _ = write!(html, "{body}</li>");
            }
            jsx.push_str("</Steps>");
            html.push_str("</ol>\n");
            (jsx, html)
        }
        "tabs" => {
            let items = split_items(lines, "tab", &md);
            let mut html = String::from("<div class=\"krate-tabs\">");
            let mut list = Vec::new();
            let mut used = std::collections::BTreeSet::new();
            for (i, (title, body)) in items.iter().enumerate() {
                let label = if title.is_empty() {
                    format!("Tab {}", i + 1)
                } else {
                    title.clone()
                };
                let _ = write!(
                    html,
                    "<section><h4>{}</h4>{body}</section>",
                    escape::html(&label)
                );
                let mut value = tab_slug(&label, i);
                while !used.insert(value.clone()) {
                    value.push('-');
                    value.push(letter(i));
                }
                list.push((label, value, body.clone()));
            }
            html.push_str("</div>\n");
            let mut jsx = format!("<Tabs defaultValue={}>", jsx_quote(&list[0].1));
            jsx.push_str("<TabsList>");
            for (label, value, _) in &list {
                let _ = write!(
                    jsx,
                    "<TabsTrigger value={}>{}</TabsTrigger>",
                    jsx_quote(value),
                    escape::html(label)
                );
            }
            jsx.push_str("</TabsList>");
            for (_, value, body) in &list {
                let _ = write!(
                    jsx,
                    "<TabsContent value={}>{}</TabsContent>",
                    jsx_quote(value),
                    directive_inner(body)
                );
            }
            jsx.push_str("</Tabs>");
            (jsx, html)
        }
        _ => {
            // code-group: one tab per fence.
            let items = code_group(lines);
            let mut html = String::new();
            for (lang, code) in &items {
                html.push_str(&render_code(code, lang, "", cfg, host));
            }
            if items.is_empty() {
                return (String::new(), html);
            }
            let value = |i: usize| {
                let lang = &items[i].0;
                if lang.is_empty() {
                    format!("code-{}", letter(i))
                } else {
                    format!("{lang}-{}", letter(i))
                }
            };
            let mut jsx = format!("<Tabs defaultValue={}><TabsList>", jsx_quote(&value(0)));
            for (i, (lang, _)) in items.iter().enumerate() {
                let label = if lang.is_empty() {
                    format!("Code {}", i + 1)
                } else {
                    lang.clone()
                };
                let _ = write!(
                    jsx,
                    "<TabsTrigger value={}>{}</TabsTrigger>",
                    jsx_quote(&value(i)),
                    escape::html(&label)
                );
            }
            jsx.push_str("</TabsList>");
            for (i, (lang, code)) in items.iter().enumerate() {
                let _ = write!(
                    jsx,
                    "<TabsContent value={}>{}</TabsContent>",
                    jsx_quote(&value(i)),
                    code_jsx(lang, "", code)
                );
            }
            jsx.push_str("</Tabs>");
            (jsx, html)
        }
    }
}

fn letter(i: usize) -> char {
    if i < 26 {
        (b'a' + i as u8) as char
    } else {
        (b'A' + (i - 26).min(25) as u8) as char
    }
}

fn tab_slug(label: &str, idx: usize) -> String {
    let mut s = String::new();
    let mut prev_dash = false;
    for c in label.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            s.push(c);
            prev_dash = false;
        } else if !prev_dash && !s.is_empty() {
            s.push('-');
            prev_dash = true;
        }
    }
    let s = s.trim_matches('-').to_owned();
    if s.is_empty() {
        format!("tab-{}", letter(idx))
    } else {
        s
    }
}

/// `::step Title` / `::tab Label` items: titles and rendered bodies.
fn split_items(
    lines: &[&str],
    marker: &str,
    md: &dyn Fn(&[&str]) -> String,
) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let mut cur: Option<String> = None;
    let mut body: Vec<&str> = Vec::new();
    for ln in lines {
        let t = ln.trim();
        if let Some(rest) = t.strip_prefix("::").map(str::trim_start)
            && let Some(title) = rest.strip_prefix(marker)
            && (title.is_empty() || title.starts_with(char::is_whitespace))
        {
            if let Some(c) = cur.take() {
                items.push((c, md(&body)));
                body.clear();
            }
            cur = Some(title.trim().to_owned());
            continue;
        }
        if cur.is_some() {
            body.push(ln);
        }
    }
    if let Some(c) = cur {
        items.push((c, md(&body)));
    }
    if items.is_empty() {
        items.push((String::new(), md(lines)));
    }
    items
}

/// The fences of a code group: language and code.
fn code_group(lines: &[&str]) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let mut f = Fence::default();
        if f.feed(lines[i]) {
            let t = lines[i].trim_start();
            let info = t.trim_start_matches(['`', '~']);
            let (lang, _) = render::split_info(info);
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() {
                f.feed(lines[i]);
                if f.open.is_none() {
                    break;
                }
                code.push(lines[i]);
                i += 1;
            }
            items.push((lang, code.join("\n")));
        }
        i += 1;
    }
    items
}

/// `<Code lang title highlight>{`code`}</Code>` for a fence.
pub fn code_jsx(lang: &str, meta: &str, code: &str) -> String {
    let mut s = String::from("<Code");
    if !lang.is_empty() {
        let _ = write!(s, " lang={{{}}}", frontmatter::json_string(lang));
    }
    let (title, hl) = render::code_meta(meta);
    if !title.is_empty() {
        let _ = write!(s, " title={{{}}}", frontmatter::json_string(&title));
    }
    if !hl.is_empty() {
        let _ = write!(s, " highlight={{{}}}", frontmatter::json_string(&hl));
    }
    let _ = write!(s, ">{{`{}`}}</Code>", escape::template_literal(code));
    s
}

/// `<Aside type title>` around the aside's HTML.
pub fn aside_jsx(kind: &str, title: &str, html: &str) -> String {
    format!(
        "<Aside type={{{}}} title={{{}}}><div dangerouslySetInnerHTML={{{{__html:`{}`}}}} /></Aside>",
        frontmatter::json_string(kind),
        frontmatter::json_string(title),
        escape::template_literal(html)
    )
}

/// `<p>KRMDXF3X ...</p>`: a paragraph that starts with a block-level tag
/// is the tag's content, not a paragraph.
/// The first paragraph whose content `is` what is looked for: where its tag
/// (with a source location or without) starts and ends.
fn paragraph(h: &str, is: impl Fn(&str) -> bool) -> Option<(usize, usize)> {
    h.match_indices("<p").find_map(|(p, _)| {
        let rest = &h[p + 2..];
        let end = match rest.strip_prefix(" data-krate-src=\"") {
            Some(value) => rest.len() - value.len() + value.find('"')? + 1,
            None => 0,
        };
        let inner = p + 2 + end + 1;
        (rest[end..].starts_with('>') && is(&h[inner..])).then_some((p, inner))
    })
}

fn unwrap_flow_paragraphs(h: &str) -> String {
    let mut out = String::with_capacity(h.len());
    let mut rest = h;
    while let Some((p, inner_start)) = paragraph(rest, |inner| inner.starts_with("KRMDXF")) {
        out.push_str(&rest[..p]);
        match rest[inner_start..].find("</p>") {
            Some(end) => {
                out.push_str(&rest[inner_start..inner_start + end]);
                let mut after = inner_start + end + 4;
                if rest[after..].starts_with('\n') {
                    after += 1;
                }
                rest = &rest[after..];
            }
            None => {
                out.push_str(&rest[p..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn drop_empty_paragraphs(h: &str) -> String {
    let mut out = String::with_capacity(h.len());
    let mut rest = h;
    while let Some((p, inner)) = paragraph(rest, |inner| inner.trim_start().starts_with("</p>")) {
        out.push_str(&rest[..p]);
        let after = rest[inner..].trim_start();
        let after = after.strip_prefix("</p>").unwrap_or(after);
        rest = after.strip_prefix('\n').unwrap_or(after);
    }
    out.push_str(rest);
    out
}

/// JSX tags and expressions replaced by tokens.
struct Tokens {
    toks: Vec<Token>,
    /// Frontmatter values and literal `export const`s, for expressions
    /// that are static.
    statics: std::collections::BTreeMap<String, String>,
    frontmatter: std::collections::BTreeMap<String, String>,
}

struct Token {
    kind: u8,
    src: String,
}

impl Tokens {
    fn new(fm: Option<&Map>, esm: &[String]) -> Self {
        let mut statics = std::collections::BTreeMap::new();
        for s in esm {
            let Some(rest) = s.strip_prefix("export const ") else {
                continue;
            };
            let Some((name, value)) = rest.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let v = value.trim().trim_end_matches(';').trim();
            if !is_ident(name) {
                continue;
            }
            let lit = if v == "true"
                || v == "false"
                || (!v.is_empty()
                    && v.trim_start_matches('-')
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.'))
            {
                Some(v.to_owned())
            } else if v.len() >= 2
                && ((v.starts_with('"') && v.ends_with('"'))
                    || (v.starts_with('\'') && v.ends_with('\'')))
                && !v[1..v.len() - 1].contains(['\\', '\n'])
            {
                Some(v[1..v.len() - 1].to_owned())
            } else {
                None
            };
            if let Some(l) = lit {
                statics.insert(name.to_owned(), l);
            }
        }
        let mut frontmatter = std::collections::BTreeMap::new();
        if let Some(fm) = fm {
            for (k, v) in fm {
                if matches!(
                    v,
                    Value::Str(_) | Value::Bool(_) | Value::Int(_) | Value::Float(_)
                ) {
                    frontmatter.insert(k.clone(), v.to_text());
                }
            }
        }
        Self {
            toks: Vec::new(),
            statics,
            frontmatter,
        }
    }

    fn add(&mut self, kind: u8, src: &str) -> String {
        self.toks.push(Token {
            kind,
            src: src.to_owned(),
        });
        format!("KRMDX{}{}X", kind as char, self.toks.len() - 1)
    }

    fn has(&self, h: &str) -> bool {
        find_token(h, 0).is_some()
    }

    /// The text of a static expression (`{frontmatter.title}`, a literal
    /// export, a comment).
    fn static_value(&self, expr: &str) -> Option<String> {
        let e = expr.trim();
        if e.starts_with("/*") && e.ends_with("*/") && !e[2..e.len() - 2].contains("*/") {
            return Some(String::new());
        }
        if let Some(key) = e.strip_prefix("frontmatter.").map(str::trim)
            && is_ident(key)
        {
            return self.frontmatter.get(key).cloned();
        }
        is_ident(e).then(|| self.statics.get(e).cloned()).flatten()
    }

    fn token(&self, kind: u8, n: usize) -> Option<&Token> {
        self.toks.get(n).filter(|t| t.kind == kind)
    }

    /// Static expressions replaced by their escaped text.
    fn resolve_static(&self, h: &str) -> String {
        replace_tokens(h, |kind, n| {
            let t = self.token(kind, n)?;
            if kind != b'E' {
                return None;
            }
            self.static_value(expr_body(&t.src))
                .map(|v| escape::html(&v))
        })
    }

    /// Code text with tokens put back (a fence never holds tokens, but an
    /// inline code span written inside JSX can).
    fn restore_text(&self, s: &str) -> String {
        replace_tokens(s, |kind, n| self.token(kind, n).map(|t| t.src.clone()))
    }

    /// Protects JSX tags (components, tags with expression attributes) and
    /// `{expressions}` (MDX) in a chunk of Markdown outside fences. `open`
    /// gets the offsets of expressions without an end.
    fn protect(&mut self, text: &str, mdx: bool, open: &mut Vec<usize>) -> String {
        let b = text.as_bytes();
        let mut out = String::with_capacity(text.len());
        let mut md_open: Vec<String> = Vec::new();
        let mut i = 0;
        let mut last = 0;
        while i < b.len() {
            match b[i] {
                b'\\' if i + 1 < b.len() => i += 2,
                b'`' => {
                    let run = b[i..].iter().take_while(|c| **c == b'`').count();
                    i = code_span_end(b, i, run).unwrap_or(i + run);
                }
                b'<' => {
                    let Some(tag) = parse_tag(text, i) else {
                        i += 1;
                        continue;
                    };
                    let flow = at_line_start(b, i);
                    let protect = if mdx {
                        tag.component || tag.has_expr || tag.fragment
                    } else if tag.component {
                        if tag.closing {
                            if md_open.last() == Some(&tag.name) {
                                md_open.pop();
                                true
                            } else {
                                false
                            }
                        } else if flow
                            && (tag.self_close
                                || text[tag.end..].contains(&format!("</{}>", tag.name)))
                        {
                            if !tag.self_close {
                                md_open.push(tag.name.clone());
                            }
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if !protect {
                        i += 1;
                        continue;
                    }
                    out.push_str(&text[last..i]);
                    // A block-level tag alone on its line is separated from
                    // the Markdown around it, so it is not part of a
                    // paragraph or a list item.
                    let alone = flow
                        && text[tag.end..]
                            .split('\n')
                            .next()
                            .is_some_and(|r| r.trim().is_empty());
                    if alone && !out.is_empty() && !out.ends_with("\n\n") && out.ends_with('\n') {
                        out.push('\n');
                    }
                    // A component alone on its line whose closing tag comes
                    // before a blank line is one HTML block, as in
                    // CommonMark (and Go): its content is JSX children,
                    // not Markdown (`<Code lang="ts">` code `</Code>`).
                    if alone
                        && tag.component
                        && !tag.self_close
                        && !tag.closing
                        && let Some(end) = html_block_end(text, &tag)
                    {
                        if md_open.last() == Some(&tag.name) {
                            md_open.pop();
                        }
                        let tok = self.add(b'F', &text[i..end]);
                        out.push_str(&tok);
                        i = end;
                        last = i;
                        continue;
                    }
                    let kind = if flow { b'F' } else { b'T' };
                    let tok = self.add(kind, &text[i..tag.end]);
                    out.push_str(&tok);
                    if alone
                        && text[tag.end..].starts_with('\n')
                        && !text[tag.end + 1..].starts_with('\n')
                    {
                        out.push('\n');
                    }
                    i = tag.end;
                    last = i;
                }
                b'{' if mdx => match scan_braces(b, i) {
                    Some(end) => {
                        out.push_str(&text[last..i]);
                        let tok = self.add(b'E', &text[i..end]);
                        out.push_str(&tok);
                        i = end;
                        last = i;
                    }
                    None => {
                        open.push(i);
                        i += 1;
                    }
                },
                _ => i += 1,
            }
        }
        out.push_str(&text[last..]);
        out
    }

    /// The JSX of rendered HTML that holds tokens, and its static HTML.
    fn to_jsx(&self, h: &str) -> (String, String) {
        let mut jsx = String::with_capacity(h.len() + 32);
        let mut html = String::with_capacity(h.len());
        let b = h.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'<' {
                if h[i..].starts_with("<!--") {
                    let end = h[i..].find("-->").map_or(h.len(), |e| i + e + 3);
                    html.push_str(&h[i..end]);
                    i = end;
                    continue;
                }
                let end = tag_end(b, i);
                let tag = &h[i..end];
                jsx.push_str(&self.tag_jsx(tag));
                html.push_str(&self.tag_static(tag));
                i = end;
                continue;
            }
            let next = h[i..].find('<').map_or(h.len(), |n| i + n);
            let text = &h[i..next];
            self.text_jsx(text, &mut jsx, &mut html);
            i = next;
        }
        (jsx, html)
    }

    fn text_jsx(&self, text: &str, jsx: &mut String, html: &mut String) {
        let mut pos = 0;
        while let Some((start, end, kind, n)) = find_token(text, pos) {
            push_jsx_text(jsx, &text[pos..start]);
            html.push_str(&text[pos..start]);
            match self.toks.get(n) {
                Some(t) if t.kind == kind => {
                    jsx.push_str(&t.src);
                    if kind == b'E'
                        && let Some(v) = self.static_value(expr_body(&t.src))
                    {
                        html.push_str(&escape::html(&v));
                    }
                }
                _ => {
                    push_jsx_text(jsx, &text[start..end]);
                    html.push_str(&text[start..end]);
                }
            }
            pos = end;
        }
        push_jsx_text(jsx, &text[pos..]);
        html.push_str(&text[pos..]);
    }

    /// An HTML tag as JSX: void elements closed, token attributes as
    /// expressions.
    fn tag_jsx(&self, tag: &str) -> String {
        let mut t = replace_tokens(tag, |kind, n| self.token(kind, n).map(|t| t.src.clone()));
        // ="{expr}" written by the renderer for an attribute token.
        t = t.replace("=\"{", "={").replace("}\"", "}");
        let name: String = t[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if is_void(&name) && !t.ends_with("/>") {
            let body = t.trim_end_matches('>').trim_end();
            return format!("{body} />");
        }
        t
    }

    fn tag_static(&self, tag: &str) -> String {
        replace_tokens(tag, |kind, n| {
            let t = self.token(kind, n)?;
            match kind {
                b'E' => Some(
                    self.static_value(expr_body(&t.src))
                        .map(|v| escape::attr(&v))
                        .unwrap_or_default(),
                ),
                _ => Some(String::new()),
            }
        })
    }
}

impl PlainText for Tokens {
    fn plain<'s>(&self, s: &'s str) -> Cow<'s, str> {
        if !self.has(s) {
            return Cow::Borrowed(s);
        }
        Cow::Owned(replace_tokens(s, |kind, n| {
            let t = self.token(kind, n)?;
            Some(if kind == b'E' {
                self.static_value(expr_body(&t.src)).unwrap_or_default()
            } else {
                String::new()
            })
        }))
    }
}

fn expr_body(src: &str) -> &str {
    let s = src.strip_prefix('{').unwrap_or(src);
    s.strip_suffix('}').unwrap_or(s)
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_' || f == '$')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
}

/// The next `KRMDX<kind><n>X` token at or after `from`: start, end, kind,
/// index.
fn find_token(s: &str, from: usize) -> Option<(usize, usize, u8, usize)> {
    let mut pos = from;
    while let Some(p) = s[pos..].find("KRMDX") {
        let start = pos + p;
        let b = s.as_bytes();
        let k = start + 5;
        if k < b.len() && matches!(b[k], b'T' | b'F' | b'E' | b'D') {
            let digits = b[k + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            let x = k + 1 + digits;
            if digits > 0 && x < b.len() && b[x] == b'X' {
                let n = s[k + 1..x].parse().unwrap_or(usize::MAX);
                return Some((start, x + 1, b[k], n));
            }
        }
        pos = start + 5;
    }
    None
}

/// Replaces each token for which `f` returns Some.
fn replace_tokens(s: &str, f: impl Fn(u8, usize) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    while let Some((start, end, kind, n)) = find_token(s, pos) {
        out.push_str(&s[pos..start]);
        match f(kind, n) {
            Some(r) => out.push_str(&r),
            None => out.push_str(&s[start..end]),
        }
        pos = end;
    }
    out.push_str(&s[pos..]);
    out
}

/// Text as a JSX child: braces escaped.
fn push_jsx_text(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '{' => out.push_str("{\"{\"}"),
            '}' => out.push_str("{\"}\"}"),
            c => out.push(c),
        }
    }
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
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

/// The end of the HTML tag at `i` (after its `>`), quotes respected.
fn tag_end(b: &[u8], i: usize) -> usize {
    let mut k = i + 1;
    let mut q = 0u8;
    while k < b.len() {
        let c = b[k];
        if q != 0 {
            if c == q {
                q = 0;
            }
        } else if c == b'"' || c == b'\'' {
            q = c;
        } else if c == b'>' {
            return k + 1;
        }
        k += 1;
    }
    b.len()
}

fn at_line_start(b: &[u8], pos: usize) -> bool {
    b[..pos]
        .iter()
        .rev()
        .take_while(|c| **c != b'\n')
        .all(|c| *c == b' ' || *c == b'\t')
}

/// The end of a code span opened by `run` backticks at `open`.
fn code_span_end(b: &[u8], open: usize, run: usize) -> Option<usize> {
    let mut k = open + run;
    while k < b.len() {
        if b[k] == b'`' {
            let n = b[k..].iter().take_while(|c| **c == b'`').count();
            if n == run {
                return Some(k + n);
            }
            k += n;
        } else if b[k] == b'\n' && b.get(k + 1) == Some(&b'\n') {
            return None;
        } else {
            k += 1;
        }
    }
    None
}

/// The end of a `{...}` expression at `i`, strings, template literals
/// and comments respected.
fn scan_braces(b: &[u8], i: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut k = i;
    while k < b.len() {
        match b[k] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(k + 1);
                }
            }
            q @ (b'"' | b'\'') => {
                k += 1;
                while k < b.len() && b[k] != q && b[k] != b'\n' {
                    if b[k] == b'\\' {
                        k += 1;
                    }
                    k += 1;
                }
            }
            b'`' => {
                k += 1;
                while k < b.len() && b[k] != b'`' {
                    if b[k] == b'\\' {
                        k += 1;
                    } else if b[k] == b'$' && b.get(k + 1) == Some(&b'{') {
                        let end = scan_braces(b, k + 1)?;
                        k = end;
                        continue;
                    }
                    k += 1;
                }
            }
            b'/' if b.get(k + 1) == Some(&b'*') => {
                let end = b[k + 2..].windows(2).position(|w| w == b"*/")?;
                k += 2 + end + 1;
            }
            _ => {}
        }
        k += 1;
    }
    None
}

struct ParsedTag {
    name: String,
    end: usize,
    closing: bool,
    self_close: bool,
    component: bool,
    fragment: bool,
    has_expr: bool,
}

/// The end of the element `open` starts when its closing tag comes before
/// a blank line (the end of a CommonMark HTML block), else None.
fn html_block_end(text: &str, open: &ParsedTag) -> Option<usize> {
    let b = text.as_bytes();
    let mut depth = 1usize;
    let mut i = open.end;
    let mut line_blank = false;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                if line_blank {
                    return None;
                }
                line_blank = true;
                i += 1;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b'<' => {
                line_blank = false;
                match parse_tag(text, i) {
                    Some(t) if t.name == open.name && !t.self_close => {
                        if t.closing {
                            depth -= 1;
                            if depth == 0 {
                                return Some(t.end);
                            }
                        } else {
                            depth += 1;
                        }
                        i = t.end;
                    }
                    Some(t) => i = t.end,
                    None => i += 1,
                }
            }
            _ => {
                line_blank = false;
                i += 1;
            }
        }
    }
    None
}

/// A JSX/HTML tag at `i`: `<Name attrs>`, `</Name>`, `<Name />`, `<>`.
fn parse_tag(text: &str, i: usize) -> Option<ParsedTag> {
    let b = text.as_bytes();
    let mut k = i + 1;
    let closing = b.get(k) == Some(&b'/');
    if closing {
        k += 1;
    }
    let name_start = k;
    while k < b.len()
        && (b[k].is_ascii_alphanumeric() || matches!(b[k], b'.' | b'_' | b'-' | b':' | b'$'))
    {
        k += 1;
    }
    let name = &text[name_start..k];
    if name.is_empty() {
        // A fragment.
        if b.get(k) == Some(&b'>') {
            return Some(ParsedTag {
                name: String::new(),
                end: k + 1,
                closing,
                self_close: false,
                component: false,
                fragment: true,
                has_expr: false,
            });
        }
        return None;
    }
    if !name.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let mut has_expr = false;
    let mut self_close = false;
    while k < b.len() {
        match b[k] {
            b'>' => {
                return Some(ParsedTag {
                    component: name.as_bytes()[0].is_ascii_uppercase() || name.contains('.'),
                    name: name.to_owned(),
                    end: k + 1,
                    closing,
                    self_close,
                    fragment: false,
                    has_expr,
                });
            }
            b'/' if b.get(k + 1) == Some(&b'>') => {
                self_close = true;
                k += 1;
            }
            b'"' | b'\'' => {
                let q = b[k];
                k += 1;
                while k < b.len() && b[k] != q {
                    k += 1;
                }
                if k >= b.len() {
                    return None;
                }
                k += 1;
            }
            b'{' => {
                has_expr = true;
                k = scan_braces(b, k)?;
            }
            b'<' => return None,
            b'\n' if b.get(k + 1) == Some(&b'\n') => return None,
            _ => k += 1,
        }
    }
    None
}

/// A page module (TSX) for a Markdown or MDX document: its ESM, a
/// `frontmatter` export, and a default component rendering the segments.
/// Code fences are static HTML; asides use @krate/components.
pub fn page_module(doc: &Document, cfg: &Config, host: &dyn Host) -> String {
    let mut s = String::new();
    for stmt in &doc.esm {
        s.push_str(stmt);
        s.push('\n');
    }
    let declares_frontmatter = doc.esm.iter().any(|e| {
        let e = e.trim_start_matches("export").trim_start();
        ["const", "let", "var"].iter().any(|k| {
            e.strip_prefix(k)
                .is_some_and(|r| r.trim_start().starts_with("frontmatter"))
        })
    });
    if !declares_frontmatter {
        let fm = doc.frontmatter.clone().unwrap_or_default();
        let _ = writeln!(
            s,
            "export const frontmatter = {};",
            Value::Map(fm).to_json()
        );
    }
    let asides = doc.segments.iter().any(|seg| {
        matches!(seg, Segment::Aside { .. })
            || matches!(seg, Segment::Jsx { jsx, .. } if jsx.contains("<Aside "))
    });
    if asides && !esm_declares(&doc.esm, "Aside") {
        s.push_str("import { Aside } from \"@krate/components/aside\";\n");
    }
    s.push_str("\nexport default function MDXContent() {\n  return (\n    <>\n");
    let title = doc.get("title").and_then(Value::as_str).unwrap_or("");
    let desc = doc.get("description").and_then(Value::as_str).unwrap_or("");
    if !title.is_empty() || !desc.is_empty() {
        s.push_str("      <Head>\n");
        if !title.is_empty() {
            let _ = writeln!(
                s,
                "        <title>{{{}}}</title>",
                frontmatter::json_string(title)
            );
        }
        if !desc.is_empty() {
            let _ = writeln!(
                s,
                "        <meta name=\"description\" content={{{}}} />",
                frontmatter::json_string(desc)
            );
        }
        s.push_str("      </Head>\n");
    }
    s.push_str("    <div class=\"md-content\">\n");
    for seg in &doc.segments {
        match seg {
            Segment::Html(h) => {
                let _ = writeln!(s, "      {}", inner_html_div(h));
            }
            Segment::Jsx { jsx, .. } => {
                let _ = writeln!(s, "      {jsx}");
            }
            Segment::Code { lang, meta, code } => {
                let _ = writeln!(
                    s,
                    "      {}",
                    inner_html_div(&render_code(code, lang, meta, cfg, host))
                );
            }
            Segment::Aside { kind, title, html } => {
                let _ = writeln!(s, "      {}", aside_jsx(kind, title, html));
            }
        }
    }
    s.push_str("    </div>\n    </>\n  );\n}\n");
    s
}

/// Whether ESM statements declare `name` (an import binding or an exported
/// declaration).
pub fn esm_declares(esm: &[String], name: &str) -> bool {
    esm.iter().any(|stmt| {
        let mut rest = stmt.as_str();
        while let Some(i) = rest.find(name) {
            let before = rest[..i].chars().next_back();
            let after = rest[i + name.len()..].chars().next();
            let boundary =
                |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$');
            if boundary(before) && boundary(after) {
                return true;
            }
            rest = &rest[i + name.len()..];
        }
        false
    })
}

/// `<div dangerouslySetInnerHTML={{__html: `...`}} />`.
pub fn inner_html_div(html: &str) -> String {
    format!(
        "<div dangerouslySetInnerHTML={{{{__html: `{}`}}}} />",
        escape::template_literal(html)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::NoHost;

    fn mdx(s: &str) -> Document {
        compile(s, &Config::default(), &NoHost, true)
    }

    #[test]
    fn an_open_expression_is_reported_where_it_starts() {
        let at = |src: &str| {
            let doc = mdx(src);
            doc.diagnostics
                .iter()
                .map(|d| (d.line, d.col))
                .collect::<Vec<_>>()
        };
        assert_eq!(at("a {b\n"), [(1, 3)]);
        let front = "---\ntitle: T\ntags: [a]\n---\n";
        assert_eq!(
            at(&format!("{front}\n# Head\n\n<Broken a={{ />\n")),
            [(8, 11)]
        );
        // After statements, a fence and a directive, which take lines of
        // their own; columns are UTF-16 units.
        let src =
            "import A from './a';\n\n```js\n{\n```\n\n:::note\none\ntwo\n:::\n\n\u{1f600} {x\n";
        assert_eq!(at(src), [(12, 4)]);
    }

    #[test]
    fn blocks_name_their_line() {
        let src = "---\ntitle: T\n---\n# Head\n\nA *b* c.\n\n> quote\n\n1. one\n2. two\n\n:::note\ninside\n:::\n\n| a |\n| - |\n| 1 |\n\nlast\n";
        let cfg = Config::default();
        let at = |mdx: bool| {
            compile_located(src, &cfg, &NoHost, mdx, Some("src/a.md")).html(&cfg, &NoHost)
        };
        let html = at(false);
        for want in [
            "<h1 id=\"head\" data-krate-src=\"src/a.md:4:1\">Head</h1>",
            "<p data-krate-src=\"src/a.md:6:1\">A <em>b</em> c.</p>",
            "<p data-krate-src=\"src/a.md:8:1\">quote</p>",
            "<ol data-krate-src=\"src/a.md:10:1\">",
            "<li data-krate-src=\"src/a.md:11:1\">two</li>",
            "<table data-krate-src=\"src/a.md:17:1\">",
            "<p data-krate-src=\"src/a.md:21:1\">last</p>",
        ] {
            assert!(html.contains(want), "missing {want} in\n{html}");
        }
        assert_eq!(at(true), html);
        // The marks are all that differs.
        let mut plain = String::new();
        let mut rest = html.as_str();
        while let Some(i) = rest.find(" data-krate-src=\"") {
            plain.push_str(&rest[..i]);
            let value = &rest[i + 17..];
            rest = &value[value.find('"').unwrap() + 1..];
        }
        plain.push_str(rest);
        assert_eq!(
            plain,
            compile(src, &cfg, &NoHost, false).html(&cfg, &NoHost)
        );
    }

    #[test]
    fn located_mdx_keeps_its_structure() {
        let cfg = Config::default();
        let one = "{/* c */}\n\n<Card />\n\ntext {1 + 1}\n";
        let doc = compile_located(one, &cfg, &NoHost, true, Some("a.mdx"));
        let module = page_module(&doc, &cfg, &NoHost);
        assert!(
            !module.contains("><Card"),
            "the tag stays out of a paragraph: {module}"
        );
        assert!(module.contains("a.mdx:5:1"), "{module}");
        // Lines are not known past JSX of several lines.
        let two = "<Card\n  a=\"b\"\n/>\n\ntext\n";
        let html = compile_located(two, &cfg, &NoHost, true, Some("a.mdx")).html(&cfg, &NoHost);
        assert!(!html.contains("data-krate-src"), "{html}");
    }

    #[test]
    fn esm_jsx_and_expressions_become_segments() {
        let d = mdx(
            "---\ntitle: Hi\n---\nimport { Card } from './card';\nexport const n = 3;\n\n# {frontmatter.title}\n\nSome *text* {n} items.\n\n<Card title=\"x\">\n\nInner **md**\n\n</Card>\n\nAfter {props.x}\n",
        );
        assert_eq!(
            d.esm,
            vec![
                "import { Card } from './card';".to_owned(),
                "export const n = 3;".to_owned()
            ]
        );
        assert_eq!(d.headings[0].text, "Hi");
        let html = d.html(&Config::default(), &NoHost);
        assert!(html.contains("<h1 id=\"hi\">Hi</h1>"), "{html}");
        assert!(html.contains("Some <em>text</em> 3 items."), "{html}");
        let jsx: Vec<&str> = d
            .segments
            .iter()
            .filter_map(|s| match s {
                Segment::Jsx { jsx, .. } => Some(jsx.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            jsx.iter().any(|j| j.contains("<Card title=\"x\">")),
            "{:?}",
            d.segments
        );
        assert!(
            jsx.iter().any(|j| j.contains("{props.x}")),
            "{:?}",
            d.segments
        );
        assert!(!d.has_errors(), "{:?}", d.diagnostics);
    }

    #[test]
    fn directives_and_admonitions() {
        let d = mdx(
            ":::note Heads up\nBody **b**\n:::\n\n:::steps\n::step One\nFirst\n::step Two\nSecond\n:::\n\n:::tabs\n::tab npm\nA\n::tab pnpm\nB\n:::\n",
        );
        assert!(
            matches!(&d.segments[0], Segment::Aside { kind, title, .. } if kind == "note" && title == "Heads up"),
            "{:?}",
            d.segments
        );
        assert!(
            matches!(&d.segments[1], Segment::Jsx { jsx, .. } if jsx.starts_with("<Steps><Step title=\"One\">"))
        );
        assert!(
            matches!(&d.segments[2], Segment::Jsx { jsx, .. } if jsx.contains("<TabsTrigger value=\"pnpm\">pnpm</TabsTrigger>"))
        );
    }

    #[test]
    fn markdown_keeps_html_and_components_only_at_line_start() {
        let d = compile(
            "Inline <kbd>Ctrl</kbd> and {braces}.\n\n<Note>\nx\n</Note>\n",
            &Config::default(),
            &NoHost,
            false,
        );
        let html = d.html(&Config::default(), &NoHost);
        assert!(html.contains("<kbd>Ctrl</kbd> and {braces}."), "{html}");
        assert!(
            d.segments
                .iter()
                .any(|s| matches!(s, Segment::Jsx { jsx, .. } if jsx.contains("<Note>"))),
            "{:?}",
            d.segments
        );
    }

    #[test]
    fn page_module_is_tsx() {
        let d = mdx(
            "---\ntitle: T\ndescription: D\n---\n# A\n\n```js\nlet x = `y`;\n```\n\n> [!TIP]\n> tip\n",
        );
        let m = page_module(&d, &Config::default(), &NoHost);
        assert!(
            m.contains("export const frontmatter = {\"description\":\"D\",\"title\":\"T\"};"),
            "{m}"
        );
        assert!(m.contains("<title>{\"T\"}</title>"), "{m}");
        assert!(
            m.contains("import { Aside } from \"@krate/components/aside\";"),
            "{m}"
        );
        assert!(m.contains("let x = \\`y\\`;"), "{m}");
    }
}
