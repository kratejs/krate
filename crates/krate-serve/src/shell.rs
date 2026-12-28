//! The HTML shell of a request-time page and the holes rendered into it.
//!
//! The build writes the whole document with each request-time part between
//! markers: `<!--krate:hole:ID-->fallback<!--/krate:hole:ID-->`. The page
//! hole (`page`) is the whole page body (SSR and ISR pages); other holes
//! are runtime components. A deferred hole (`<!--krate:hole:ID:defer-->`,
//! a runtime component inside `<Suspense>`) keeps its fallback in the
//! first flush and is swapped in when it finishes. The fallback is the
//! build-time render, so the file still reads as a page on a static host.
//!
//! The document's `<head>` takes the `<Head>` content of request-time
//! renders (async pages read their title from awaited data): the rules are
//! the runtime's (`head-tags.ts`).

use std::ops::Range;

/// One part of a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(Range<usize>),
    Hole {
        id: String,
        defer: bool,
        /// The build-time content between the markers.
        fallback: Range<usize>,
    },
}

#[derive(Debug)]
pub struct Shell {
    text: String,
    pub parts: Vec<Part>,
    /// Offset of `</head>`.
    head_end: Option<usize>,
}

const OPEN: &str = "<!--krate:hole:";
const CLOSE: &str = "<!--/krate:hole:";

impl Shell {
    pub fn parse(text: String) -> Shell {
        let mut parts = Vec::new();
        let mut at = 0;
        let mut text_start = 0;
        while let Some(rel) = text[at..].find(OPEN) {
            let open = at + rel;
            let Some(end_rel) = text[open..].find("-->") else {
                break;
            };
            let label = &text[open + OPEN.len()..open + end_rel];
            let (id, defer) = match label.strip_suffix(":defer") {
                Some(id) => (id, true),
                None => (label, false),
            };
            let body_start = open + end_rel + 3;
            let close_marker = format!("{CLOSE}{id}-->");
            let Some(close_rel) = text[body_start..].find(&close_marker) else {
                at = body_start;
                continue;
            };
            let body_end = body_start + close_rel;
            if text_start < open {
                parts.push(Part::Text(text_start..open));
            }
            parts.push(Part::Hole {
                id: id.to_owned(),
                defer,
                fallback: body_start..body_end,
            });
            at = body_end + close_marker.len();
            text_start = at;
        }
        if text_start < text.len() {
            parts.push(Part::Text(text_start..text.len()));
        }
        let head_end = find_ci(&text, "</head>");
        Shell {
            text,
            parts,
            head_end,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn slice(&self, r: &Range<usize>) -> &str {
        &self.text[r.clone()]
    }

    pub fn holes(&self) -> impl Iterator<Item = (&str, bool)> {
        self.parts.iter().filter_map(|p| match p {
            Part::Hole { id, defer, .. } => Some((id.as_str(), *defer)),
            Part::Text(_) => None,
        })
    }

    /// The build-time document: each hole's build-time content, a runtime
    /// hole's inside the delimiters the client keeps its markup by.
    pub fn baked_page(&self) -> String {
        let mut out = String::with_capacity(self.text.len());
        for p in &self.parts {
            match p {
                Part::Text(r) => out.push_str(&self.text[r.clone()]),
                Part::Hole { id, fallback, .. } if id == "page" => {
                    out.push_str(&self.text[fallback.clone()]);
                }
                Part::Hole { id, fallback, .. } => {
                    out.push_str(&format!(
                        "<!--krate:h:{id}-->{}<!--/krate:h:{id}-->",
                        &self.text[fallback.clone()]
                    ));
                }
            }
        }
        out
    }

    pub fn has_holes(&self) -> bool {
        self.holes().next().is_some()
    }

    /// Whether the shell has non-empty build-time fallback markup inside its
    /// `page` hole (or has no `page` hole at all). An async page whose
    /// `page` hole fallback is empty (or contains only HTML comments/markers)
    /// has no baked body to fall back to on a 500 render error.
    pub fn has_baked_page(&self) -> bool {
        let Some(fallback) = self.parts.iter().find_map(|p| match p {
            Part::Hole { id, fallback, .. } if id == "page" => Some(&self.text[fallback.clone()]),
            _ => None,
        }) else {
            return true;
        };
        let mut s = fallback;
        while let Some(i) = s.find("<!--") {
            if !s[..i].trim().is_empty() {
                return true;
            }
            match s[i + 4..].find("-->") {
                Some(end) => s = &s[i + 4 + end + 3..],
                None => return true,
            }
        }
        !s.trim().is_empty()
    }

    /// Offset of `</head>`, when it comes before every hole.
    pub fn head_end(&self) -> Option<usize> {
        let first_hole = self.parts.iter().find_map(|p| match p {
            Part::Hole { fallback, .. } => Some(fallback.start),
            Part::Text(_) => None,
        });
        self.head_end.filter(|h| first_hole.is_none_or(|f| *h < f))
    }

    /// Offset where the body's scripts start (they are held back until
    /// every deferred hole has been swapped in), else `</body>`.
    pub fn scripts_at(&self) -> usize {
        let lower_body = find_ci(&self.text, "<body").unwrap_or(0);
        let last_hole_end = self
            .parts
            .iter()
            .rev()
            .find_map(|p| match p {
                Part::Hole { fallback, .. } => Some(fallback.end),
                Part::Text(_) => None,
            })
            .unwrap_or(lower_body);
        let from = lower_body.max(last_hole_end);
        find_ci(&self.text[from..], "<script")
            .or_else(|| find_ci(&self.text[from..], "</body>"))
            .map_or(self.text.len(), |i| from + i)
    }
}

/// Link header values for a shell's stylesheets, fonts and module scripts,
/// at most six. A module needs `modulepreload` here too: browsers fetch
/// `rel=preload; as=script` in another mode and load the module again.
pub fn early_hints(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let head = &text[..find_ci(text, "</head").unwrap_or(text.len())];
    let mut rest = head;
    while let Some(i) = rest.find("<link") {
        let tag_end = rest[i..].find('>').map_or(rest.len(), |e| i + e);
        let tag = &rest[i..tag_end];
        rest = &rest[tag_end..];
        let attr = |name: &str| {
            let at = tag.find(&format!("{name}="))? + name.len() + 1;
            let v = tag[at..].trim_start_matches(['"', '\'']);
            Some(
                v.split(['"', '\'', ' ', '>'])
                    .next()
                    .unwrap_or("")
                    .to_owned(),
            )
        };
        let kind = match attr("rel").as_deref() {
            Some("stylesheet") => "rel=preload; as=style",
            Some("modulepreload") => "rel=modulepreload",
            Some("preload") if attr("as").as_deref() == Some("font") => {
                "rel=preload; as=font; crossorigin"
            }
            _ => continue,
        };
        let Some(href) = attr("href") else { continue };
        if !href.starts_with('/')
            || href.starts_with("//")
            || out.iter().any(|h| h.contains(&format!("<{href}>")))
        {
            continue;
        }
        out.push(format!("<{href}>; {kind}"));
        if out.len() >= 6 {
            break;
        }
    }
    out
}

pub fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// `<Head>` content lifted out of rendered HTML.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HeadSplit {
    pub title: Option<String>,
    pub head: String,
}

const HEAD_OPEN: &str = "<!--krate-head-->";
const HEAD_CLOSE: &str = "<!--/krate-head-->";

/// Splits `<Head>` blocks and the last `<title>` (outside `<svg>`) out of
/// rendered HTML, returning the body without them.
pub fn take_head(html: &str) -> (HeadSplit, String) {
    let mut split = HeadSplit::default();
    let mut body = String::with_capacity(html.len());
    let mut i = 0;
    while let Some(rel) = html[i..].find(HEAD_OPEN) {
        let open = i + rel;
        body.push_str(&html[i..open]);
        let mut depth = 1;
        let mut j = open + HEAD_OPEN.len();
        let inner_start = j;
        let mut inner_end = html.len();
        while depth > 0 {
            let next_open = html[j..].find(HEAD_OPEN).map(|r| j + r);
            let next_close = html[j..].find(HEAD_CLOSE).map(|r| j + r);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    depth += 1;
                    j = o + HEAD_OPEN.len();
                }
                (_, Some(c)) => {
                    depth -= 1;
                    if depth == 0 {
                        inner_end = c;
                    }
                    j = c + HEAD_CLOSE.len();
                }
                (_, None) => {
                    j = html.len();
                    break;
                }
            }
        }
        let inner = html[inner_start..inner_end]
            .replace(HEAD_OPEN, "")
            .replace(HEAD_CLOSE, "");
        let (title, rest) = take_titles(&inner);
        if title.is_some() {
            split.title = title;
        }
        split.head.push_str(&keep_head_tags(&rest));
        i = j;
    }
    body.push_str(&html[i..]);
    let (title, body) = take_titles(&body);
    if title.is_some() {
        split.title = title;
    }
    (split, body)
}

/// Removes `<title>` elements outside `<svg>`; returns the last one's text.
fn take_titles(html: &str) -> (Option<String>, String) {
    let mut out = String::with_capacity(html.len());
    let mut title = None;
    let mut i = 0;
    let mut svg_depth = 0usize;
    let lower = html.to_ascii_lowercase();
    while i < html.len() {
        let next_title = lower[i..].find("<title").map(|r| i + r);
        let next_svg = lower[i..].find("<svg").map(|r| i + r);
        let next_svg_end = lower[i..].find("</svg").map(|r| i + r);
        let next = [next_title, next_svg, next_svg_end]
            .into_iter()
            .flatten()
            .min();
        let Some(at) = next else { break };
        if Some(at) == next_svg {
            svg_depth += 1;
            out.push_str(&html[i..at + 4]);
            i = at + 4;
            continue;
        }
        if Some(at) == next_svg_end {
            svg_depth = svg_depth.saturating_sub(1);
            out.push_str(&html[i..at + 5]);
            i = at + 5;
            continue;
        }
        let tag_ok = lower[at + 6..].starts_with(['>', ' ', '\t', '\n', '/']);
        if svg_depth > 0 || !tag_ok {
            out.push_str(&html[i..at + 6]);
            i = at + 6;
            continue;
        }
        let Some(gt) = html[at..].find('>').map(|r| at + r + 1) else {
            break;
        };
        let Some(end) = lower[gt..].find("</title>").map(|r| gt + r) else {
            break;
        };
        out.push_str(&html[i..at]);
        title = Some(html[gt..end].to_owned());
        i = end + "</title>".len();
    }
    out.push_str(&html[i..]);
    (title, out)
}

/// Keeps only head content (meta, link, base, script, style, noscript, plus
/// html/body whose attributes are hoisted onto the document tags).
fn keep_head_tags(html: &str) -> String {
    let mut out = String::new();
    for (tag, start, end) in elements(html) {
        if matches!(
            tag.as_str(),
            "meta" | "link" | "base" | "script" | "style" | "noscript" | "html" | "body"
        ) {
            out.push_str(&html[start..end]);
        }
    }
    out
}

/// Top-level elements of an HTML fragment: name, start and end offsets.
fn elements(html: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while let Some(rel) = html[i..].find('<') {
        let at = i + rel;
        if html[at..].starts_with("<!--") {
            i = html[at..].find("-->").map_or(html.len(), |r| at + r + 3);
            continue;
        }
        let name: String = lower[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        if name.is_empty() {
            i = at + 1;
            continue;
        }
        let Some(gt) = html[at..].find('>').map(|r| at + r + 1) else {
            break;
        };
        let void = matches!(name.as_str(), "meta" | "link" | "base") || html[..gt].ends_with("/>");
        let end = if void {
            gt
        } else {
            let close = format!("</{name}");
            match lower[gt..].find(&close) {
                Some(r) => lower[gt + r..]
                    .find('>')
                    .map_or(html.len(), |e| gt + r + e + 1),
                None => html.len(),
            }
        };
        out.push((name, at, end));
        i = end;
    }
    out
}

/// The identity of a head tag: tags with the same key replace each other.
fn head_key(tag: &str, html: &str) -> Option<(String, bool)> {
    let attr = |name: &str| attr_value(html, name);
    match tag {
        "meta" => {
            if let Some(v) = attr("name") {
                return Some((format!("name:{}", v.to_ascii_lowercase()), false));
            }
            if let Some(v) = attr("http-equiv") {
                return Some((format!("http-equiv:{}", v.to_ascii_lowercase()), false));
            }
            if attr("charset").is_some() {
                return Some(("charset".into(), false));
            }
            // A repeated property keeps every value (og:image).
            attr("property").map(|v| (format!("property:{v}"), true))
        }
        "link" if attr("rel").is_some_and(|r| r.eq_ignore_ascii_case("canonical")) => {
            Some(("canonical".into(), false))
        }
        // A page that preloads one of its fonts itself.
        "link" if attr("rel").is_some_and(|r| r.eq_ignore_ascii_case("preload")) => {
            attr("href").map(|href| (format!("preload:{href}"), false))
        }
        "base" => Some(("base".into(), false)),
        _ => None,
    }
}

fn attr_value(tag_html: &str, name: &str) -> Option<String> {
    let lower = tag_html.to_ascii_lowercase();
    let end = lower.find('>').unwrap_or(lower.len());
    let mut from = 0;
    while let Some(rel) = lower[from..end].find(name) {
        let at = from + rel;
        let before_ok = at > 0 && lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = lower[at + name.len()..end].trim_start();
        if before_ok && rest.starts_with('=') {
            let vstart = end - rest.len() + 1;
            let raw = tag_html[vstart..end].trim_start();
            let v = if let Some(r) = raw.strip_prefix('"') {
                r.split('"').next().unwrap_or("")
            } else if let Some(r) = raw.strip_prefix('\'') {
                r.split('\'').next().unwrap_or("")
            } else {
                raw.split(|c: char| c.is_whitespace() || c == '>' || c == '/')
                    .next()
                    .unwrap_or("")
            };
            return Some(v.to_owned());
        }
        from = at + name.len();
    }
    None
}

/// Merges request-time head content into the shell's `<head>` section
/// (`head_section` is the document up to `</head>`).
pub fn merge_head(head_section: &str, split: &HeadSplit) -> String {
    if split.title.is_none() && split.head.is_empty() {
        return head_section.to_owned();
    }
    let (clean_head, html_attrs, _body_attrs) = split_doc_tags(&split.head);
    let head_section = if html_attrs.is_empty() {
        head_section.to_owned()
    } else {
        set_start_tag_attrs(head_section, "html", &html_attrs)
    };
    let head_section = head_section.as_str();
    let new_tags = elements(&clean_head);
    // Keys the page sets: the last of a repeated non-multi key wins.
    let mut page_keys = std::collections::HashMap::new();
    for (i, (tag, s, e)) in new_tags.iter().enumerate() {
        if let Some((k, multi)) = head_key(tag, &clean_head[*s..*e]) {
            page_keys.insert(k, (i, multi));
        }
    }
    let mut out = String::with_capacity(head_section.len() + clean_head.len());
    let head_open =
        find_ci(head_section, "<head").and_then(|h| head_section[h..].find('>').map(|r| h + r + 1));
    let Some(body_start) = head_open else {
        return head_section.to_owned();
    };
    out.push_str(&head_section[..body_start]);
    let baked = &head_section[body_start..];
    let mut i = 0;
    let mut had_title = false;
    for (tag, s, e) in elements(baked) {
        let html = &baked[s..e];
        let drop = if tag == "title" {
            had_title = true;
            split.title.is_some()
        } else {
            head_key(&tag, html).is_some_and(|(k, _)| page_keys.contains_key(&k))
        };
        out.push_str(&baked[i..s]);
        if drop {
            if tag == "title"
                && let Some(t) = &split.title
            {
                out.push_str(&format!("<title>{t}</title>"));
            }
        } else {
            out.push_str(html);
        }
        i = e;
    }
    out.push_str(&baked[i..]);
    if !had_title && let Some(t) = &split.title {
        out.push_str(&format!("<title>{t}</title>\n"));
    }
    for (idx, (tag, s, e)) in new_tags.iter().enumerate() {
        let html = &clean_head[*s..*e];
        if let Some((k, multi)) = head_key(tag, html)
            && !multi
            && page_keys.get(&k).is_some_and(|(last, _)| *last != idx)
        {
            continue;
        }
        if out.contains(html) {
            continue;
        }
        out.push_str(html);
        out.push('\n');
    }
    out
}

/// Removes `<html>` and `<body>` elements from request-time `<Head>` markup
/// and returns their attributes (later elements override earlier ones).
pub fn split_doc_tags(
    head: &str,
) -> (
    String,
    std::collections::BTreeMap<String, String>,
    std::collections::BTreeMap<String, String>,
) {
    let mut html_attrs = std::collections::BTreeMap::new();
    let mut body_attrs = std::collections::BTreeMap::new();
    let lower = head.to_ascii_lowercase();
    if !lower.contains("<html") && !lower.contains("<body") {
        return (head.to_owned(), html_attrs, body_attrs);
    }
    let bytes = head.as_bytes();
    let mut out = String::with_capacity(head.len());
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = head[i..].find('<') else {
            out.push_str(&head[i..]);
            break;
        };
        let start = i + rel;
        out.push_str(&head[i..start]);
        let end = find_tag_end(head, start);
        let tag = &head[start..end];
        let tag_lower = tag.to_ascii_lowercase();
        if let Some(name) = doc_tag_name(&tag_lower) {
            let parsed = parse_start_tag_attrs(tag);
            let target = if name == "html" {
                &mut html_attrs
            } else {
                &mut body_attrs
            };
            for (k, v) in parsed {
                target.insert(k, v);
            }
        } else if tag_lower.starts_with("</html") || tag_lower.starts_with("</body") {
            // Drop matching close tags from <Head>.
        } else {
            out.push_str(tag);
        }
        i = end;
    }
    (out, html_attrs, body_attrs)
}

/// Sets `attrs` on the first `<tag_name ...>` start tag in `doc`, preserving
/// any existing attributes not mentioned in `attrs`.
pub fn set_start_tag_attrs(
    doc: &str,
    tag_name: &str,
    attrs: &std::collections::BTreeMap<String, String>,
) -> String {
    if attrs.is_empty() {
        return doc.to_owned();
    }
    let lower = doc.to_ascii_lowercase();
    let needle = format!("<{tag_name}");
    let mut search_from = 0;
    let at = loop {
        let Some(rel) = lower[search_from..].find(&needle) else {
            return doc.to_owned();
        };
        let pos = search_from + rel;
        let after = pos + needle.len();
        if doc
            .as_bytes()
            .get(after)
            .is_some_and(|b| matches!(b, b' ' | b'>' | b'/' | b'\t' | b'\n' | b'\r'))
        {
            break pos;
        }
        search_from = pos + 1;
    };
    let end = find_tag_end(doc, at);
    let mut merged: std::collections::BTreeMap<String, String> =
        parse_start_tag_attrs(&doc[at..end]).into_iter().collect();
    for (k, v) in attrs {
        merged.insert(k.clone(), v.clone());
    }
    let mut rendered = String::with_capacity(end - at + 64);
    rendered.push('<');
    rendered.push_str(tag_name);
    for (k, v) in &merged {
        rendered.push(' ');
        rendered.push_str(k);
        if !v.is_empty() {
            rendered.push_str("=\"");
            rendered.push_str(&escape_html_attr(v));
            rendered.push('"');
        }
    }
    rendered.push('>');
    let mut out = String::with_capacity(doc.len() + rendered.len());
    out.push_str(&doc[..at]);
    out.push_str(&rendered);
    out.push_str(&doc[end..]);
    out
}

fn doc_tag_name(tag_lower: &str) -> Option<&'static str> {
    for name in ["html", "body"] {
        if let Some(rest) = tag_lower
            .strip_prefix('<')
            .and_then(|s| s.strip_prefix(name))
            && rest
                .as_bytes()
                .first()
                .is_some_and(|b| matches!(b, b' ' | b'>' | b'/' | b'\t' | b'\n' | b'\r'))
        {
            return Some(name);
        }
    }
    None
}

fn find_tag_end(s: &str, start: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = start + 1;
    let mut quote = 0u8;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if b == b'>' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn unescape_attr(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn escape_html_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn parse_start_tag_attrs(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut i = 1;
    while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/') {
        i += 1;
    }
    let mut out = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !matches!(bytes[i], b'=' | b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')
        {
            i += 1;
        }
        let name = tag[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = unescape_attr(&tag[v_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let v_start = i;
                while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'>') {
                    i += 1;
                }
                unescape_attr(&tag[v_start..i])
            }
        } else {
            String::new()
        };
        if is_valid_attr_name(&name) {
            out.push((name, value));
        }
    }
    out
}

fn is_valid_attr_name(name: &str) -> bool {
    let mut chars = name.bytes();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_' || first == b':')
        && chars.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_holes() {
        let s = Shell::parse(
            "<html><head><title>x</title></head><body><div id=\"root\"><!--krate:hole:page-->old<!--/krate:hole:page--></div><script src=a.js></script></body></html>".into(),
        );
        let holes: Vec<_> = s.holes().collect();
        assert_eq!(holes, vec![("page", false)]);
        assert!(s.head_end().is_some());
        assert!(s.text()[s.scripts_at()..].starts_with("<script"));
        let Part::Hole { fallback, .. } = &s.parts[1] else {
            panic!()
        };
        assert_eq!(s.slice(fallback), "old");
    }

    #[test]
    fn deferred_holes() {
        let s = Shell::parse("a<!--krate:hole:r1:defer-->wait<!--/krate:hole:r1-->b".into());
        assert_eq!(s.holes().collect::<Vec<_>>(), vec![("r1", true)]);
    }

    #[test]
    fn head_split_and_merge() {
        let (split, body) = take_head(
            "<main><!--krate-head--><title>Post 7</title><meta name=\"description\" content=\"seven\"><p>drop</p><!--/krate-head--><h1>7</h1></main>",
        );
        assert_eq!(split.title.as_deref(), Some("Post 7"));
        assert_eq!(split.head, "<meta name=\"description\" content=\"seven\">");
        assert_eq!(body, "<main><h1>7</h1></main>");
        let merged = merge_head(
            "<html><head>\n<title>Site</title>\n<meta name=\"description\" content=\"site\">\n<link rel=\"stylesheet\" href=\"/a.css\">\n",
            &split,
        );
        assert!(merged.contains("<title>Post 7</title>"), "{merged}");
        assert!(!merged.contains("content=\"site\""), "{merged}");
        assert!(merged.contains("content=\"seven\""), "{merged}");
        assert!(merged.contains("/a.css"));
    }

    #[test]
    fn a_preload_of_the_page_replaces_the_shells() {
        let split = HeadSplit {
            title: None,
            head: "<link href=\"/a.woff2\" rel=\"preload\" as=\"font\" crossorigin>".into(),
        };
        let merged = merge_head(
            "<html><head><link rel=\"preload\" as=\"font\" type=\"font/woff2\" href=\"/a.woff2\" crossorigin><link rel=\"preload\" as=\"font\" type=\"font/woff2\" href=\"/b.woff2\" crossorigin>",
            &split,
        );
        assert_eq!(merged.matches("/a.woff2").count(), 1, "{merged}");
        assert_eq!(merged.matches("/b.woff2").count(), 1, "{merged}");
    }

    #[test]
    fn hints_load_each_file_the_way_the_page_does() {
        assert_eq!(
            early_hints(
                "<head><link rel=\"icon\" href=\"/i.png\"><link rel=\"stylesheet\" href=\"/a.css\"><link rel=\"preload\" as=\"font\" type=\"font/woff2\" href=\"/a.woff2\" crossorigin><link rel=\"modulepreload\" href=\"/a.js\"></head><body><link rel=\"modulepreload\" href=\"/b.js\">"
            ),
            [
                "</a.css>; rel=preload; as=style",
                "</a.woff2>; rel=preload; as=font; crossorigin",
                "</a.js>; rel=modulepreload",
            ]
        );
    }

    #[test]
    fn svg_titles_stay() {
        let (split, body) = take_head("<svg><title>icon</title></svg><title>Page</title>");
        assert_eq!(split.title.as_deref(), Some("Page"));
        assert_eq!(body, "<svg><title>icon</title></svg>");
    }

    #[test]
    fn head_hoists_html_and_body_attrs() {
        let (split, body) = take_head(
            "<!--krate-head--><html lang=\"en\" class=\"dark font-var\"></html><body class=\"min-h-dvh font-sans\"></body><meta name=\"theme-color\" content=\"#070b0c\"><!--/krate-head--><main>hi</main>",
        );
        assert_eq!(body, "<main>hi</main>");
        let merged = merge_head(
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"UTF-8\">\n",
            &split,
        );
        assert!(
            merged.contains("<html class=\"dark font-var\" lang=\"en\">"),
            "expected hoisted html attrs, got:\n{merged}"
        );
        assert!(
            !merged.contains("<body") && !merged.contains("</html>"),
            "doc tags should be stripped from <head>, got:\n{merged}"
        );
        let (_, _, body_attrs) = split_doc_tags(&split.head);
        let body_tag =
            set_start_tag_attrs("</head>\n<body>\n<div id=\"root\">", "body", &body_attrs);
        assert!(
            body_tag.contains("<body class=\"min-h-dvh font-sans\">"),
            "expected hoisted body attrs, got:\n{body_tag}"
        );
    }
}
