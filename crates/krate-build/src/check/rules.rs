//! The built-in rules over a page's final HTML and its weights.

use std::collections::{BTreeMap, BTreeSet};

use scraper::{ElementRef, Html, Node};

use super::{Finding, Page, Severity};
use krate_config::checks::CheckConfig;

/// A parsed page document.
pub struct Doc {
    html: Html,
}

impl Doc {
    pub fn parse(src: &str) -> Doc {
        Doc {
            html: Html::parse_document(src),
        }
    }

    /// Every element in document order.
    fn elements_all(&self) -> impl Iterator<Item = ElementRef<'_>> {
        self.html
            .tree
            .root()
            .descendants()
            .filter_map(ElementRef::wrap)
    }

    /// Elements with the tag name (case-insensitive).
    fn elements<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = ElementRef<'a>> + 'a {
        self.elements_all()
            .filter(move |e| e.value().name().eq_ignore_ascii_case(tag))
    }

    fn first<'a>(&'a self, tag: &'a str) -> Option<ElementRef<'a>> {
        self.elements(tag).next()
    }

    fn meta_by(&self, key: &str, name: &str) -> Option<String> {
        self.elements("meta")
            .find(|m| attr(*m, key).is_some_and(|v| v.eq_ignore_ascii_case(name)))
            .map(|m| attr(m, "content").unwrap_or_default().to_owned())
    }

    pub fn title(&self) -> String {
        self.first("title").map(text).unwrap_or_default()
    }

    pub fn description(&self) -> Option<String> {
        self.meta_by("name", "description")
    }
}

/// An attribute by name (case-insensitive); "" for a bare attribute.
fn attr<'a>(e: ElementRef<'a>, name: &str) -> Option<&'a str> {
    e.value()
        .attrs()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

fn has_non_empty(e: ElementRef<'_>, name: &str) -> bool {
    attr(e, name).is_some_and(|v| !v.trim().is_empty())
}

/// The trimmed text of an element and its descendants.
fn text(e: ElementRef<'_>) -> String {
    e.descendants()
        .filter_map(|n| match n.value() {
            Node::Text(t) => Some(&**t),
            _ => None,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn tag(e: ElementRef<'_>) -> String {
    e.value().name().to_lowercase()
}

fn finding(message: impl Into<String>, hint: &str) -> Finding {
    Finding {
        message: message.into(),
        hint: hint.to_owned(),
        ..Finding::default()
    }
}

pub fn img_alt(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    d.elements("img")
        .filter(|i| attr(*i, "alt").is_none())
        .map(|_| {
            finding(
                "`<img>` is missing an `alt` attribute",
                "Add alt text, or alt=\"\" if the image is purely decorative.",
            )
        })
        .collect()
}

pub fn heading_order(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let levels: Vec<u32> = d
        .elements_all()
        .filter_map(|e| {
            let n = e.value().name().as_bytes();
            (n.len() == 2 && (n[0] == b'h' || n[0] == b'H'))
                .then(|| u32::from(n[1].wrapping_sub(b'0')))
                .filter(|l| (1..=6).contains(l))
        })
        .collect();
    if levels.is_empty() {
        return vec![finding(
            "page has no headings",
            "Add an <h1> describing the page.",
        )];
    }
    let mut out = Vec::new();
    let mut prev = 0;
    let mut h1 = 0;
    for l in levels {
        if l == 1 {
            h1 += 1;
        }
        if prev != 0 && l > prev + 1 {
            out.push(finding(
                format!("heading level jumps from h{prev} to h{l}"),
                "Use sequential heading levels so assistive tech can navigate.",
            ));
        }
        prev = l;
    }
    if h1 == 0 {
        out.push(finding("page has no <h1>", "Add a single top-level <h1>."));
    } else if h1 > 1 {
        out.push(finding(
            format!("page has {h1} <h1> elements"),
            "Keep a single <h1> per page; use h2+ for sections.",
        ));
    }
    out
}

pub fn accessible_name(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let mut out = Vec::new();
    for t in ["a", "button"] {
        for e in d.elements(t) {
            if has_non_empty(e, "aria-label")
                || has_non_empty(e, "aria-labelledby")
                || has_non_empty(e, "title")
                || !text(e).is_empty()
            {
                continue;
            }
            let named_img = e.children().filter_map(ElementRef::wrap).any(|c| {
                c.value().name().eq_ignore_ascii_case("img")
                    && attr(c, "alt").is_some_and(|v| !v.trim().is_empty())
            });
            if named_img {
                continue;
            }
            out.push(finding(
                format!("<{t}> has no accessible name"),
                "Add visible text, aria-label, or aria-labelledby.",
            ));
        }
    }
    out
}

pub fn duplicate_id(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for e in d.elements_all() {
        if let Some(v) = attr(e, "id").filter(|v| !v.trim().is_empty()) {
            *seen.entry(v).or_default() += 1;
        }
    }
    seen.into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(id, n)| {
            finding(
                format!("duplicate id {} appears {n} times", go_quote(id)),
                "IDs must be unique; use a class or data attribute for repeated styling.",
            )
        })
        .collect()
}

pub fn landmark(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let found = d.elements_all().any(|e| {
        matches!(
            tag(e).as_str(),
            "main" | "nav" | "header" | "footer" | "aside"
        ) || has_non_empty(e, "role")
            && matches!(
                attr(e, "role").unwrap_or_default().to_lowercase().as_str(),
                "main" | "navigation" | "banner" | "contentinfo" | "complementary" | "search"
            )
    });
    if found {
        return Vec::new();
    }
    vec![finding(
        "page has no landmark region",
        "Wrap primary content in <main> (and navigation in <nav>) so assistive tech can skip around.",
    )]
}

fn is_control(e: ElementRef<'_>) -> bool {
    matches!(tag(e).as_str(), "input" | "select" | "textarea")
}

pub fn form_label(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let mut label_for = BTreeSet::new();
    let mut in_label = BTreeSet::new();
    for l in d.elements("label") {
        if let Some(v) = attr(l, "for") {
            label_for.insert(v.to_owned());
        }
        for c in l.descendants().skip(1).filter_map(ElementRef::wrap) {
            if is_control(c) {
                in_label.insert(c.id());
            }
        }
    }
    let mut out = Vec::new();
    for t in ["input", "select", "textarea"] {
        for c in d.elements(t) {
            let typ = attr(c, "type").unwrap_or_default().to_lowercase();
            if matches!(
                typ.as_str(),
                "hidden" | "submit" | "button" | "reset" | "image"
            ) {
                continue;
            }
            if has_non_empty(c, "aria-label")
                || has_non_empty(c, "aria-labelledby")
                || has_non_empty(c, "title")
                || attr(c, "id").is_some_and(|id| label_for.contains(id))
                || in_label.contains(&c.id())
            {
                continue;
            }
            out.push(finding(
                format!("<{t}> has no associated label"),
                "Wrap the control in <label>, use label[for=id], or add aria-label.",
            ));
        }
    }
    out
}

/// Go's strconv.Atoi: an optional sign and decimal digits.
fn atoi(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

pub fn positive_tabindex(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    d.elements_all()
        .filter_map(|e| {
            let i = atoi(attr(e, "tabindex")?.trim())?;
            (i > 0).then(|| {
                finding(
                    format!("positive tabindex={i} on <{}>", tag(e)),
                    "Use tabindex=\"0\" or \"-1\"; positive values break the natural focus order.",
                )
            })
        })
        .collect()
}

const ARIA_ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "application",
    "article",
    "banner",
    "button",
    "cell",
    "checkbox",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "definition",
    "dialog",
    "directory",
    "document",
    "feed",
    "figure",
    "form",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "marquee",
    "math",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "navigation",
    "none",
    "note",
    "option",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "term",
    "textbox",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treegrid",
    "treeitem",
];

pub fn aria_role(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    d.elements_all()
        .filter_map(|e| {
            let v = attr(e, "role")?.to_lowercase();
            let bad = v
                .split_whitespace()
                .find(|r| !ARIA_ROLES.contains(r))?
                .to_owned();
            Some(finding(
                format!("unknown ARIA role {} on <{}>", go_quote(&bad), tag(e)),
                "Use a valid ARIA role or remove the attribute (a <div> maps to no role).",
            ))
        })
        .collect()
}

fn css_hex_color(style: &str, prop: &str) -> Option<[u8; 3]> {
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        if k.to_lowercase().trim() != prop {
            continue;
        }
        return parse_hex(v.trim());
    }
    None
}

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#')?;
    let byte = |s: &str| u8::from_str_radix(s, 16).ok();
    match h.len() {
        3 if h.is_ascii() => {
            let mut c = [0; 3];
            for (i, ch) in h.chars().enumerate() {
                c[i] = byte(&format!("{ch}{ch}"))?;
            }
            Some(c)
        }
        6 if h.is_ascii() => Some([byte(&h[0..2])?, byte(&h[2..4])?, byte(&h[4..6])?]),
        _ => None,
    }
}

fn luminance(c: [u8; 3]) -> f64 {
    let ch = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la < lb { (lb, la) } else { (la, lb) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn color_contrast(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    d.elements_all()
        .filter_map(|e| {
            let style = attr(e, "style")?;
            let fg = css_hex_color(style, "color")?;
            let bg = css_hex_color(style, "background-color")
                .or_else(|| css_hex_color(style, "background"))?;
            let r = contrast(fg, bg);
            (r < 4.5).then(|| {
                finding(
                    format!("low text contrast ({r:.2}:1) on <{}>", tag(e)),
                    "Increase contrast to at least 4.5:1 for body text (3:1 for large text).",
                )
            })
        })
        .collect()
}

pub fn broken_anchor(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let mut ids = BTreeSet::new();
    for e in d.elements_all() {
        for k in ["id", "name"] {
            if let Some(v) = attr(e, k).filter(|v| !v.is_empty()) {
                ids.insert(v.to_owned());
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for a in d.elements("a") {
        let href = attr(a, "href").unwrap_or_default().trim();
        if !href.starts_with('#') || href.len() < 2 {
            continue;
        }
        let frag = &href[1..];
        if !seen.insert(frag.to_owned()) {
            continue;
        }
        if !ids.contains(&krate_markdown::escape::unescape_html(frag)) {
            out.push(finding(
                format!("broken in-page anchor: {href}"),
                "No element with that id exists on the page.",
            ));
        }
    }
    out
}

pub fn title(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let t = d.title();
    if t.is_empty() {
        return vec![finding(
            "page has no <title>",
            "Export a <Head><title>...</title></Head> or rely on seo.siteName.",
        )];
    }
    let n = t.chars().count();
    if n > 60 {
        // Keep length advice distinct from a missing title. Explicit
        // seo/title severity and failOn still take precedence.
        let mut f = finding(
            format!("<title> is {n} characters (recommended <= 60)"),
            "Shorten the title so it is not truncated in search results.",
        );
        f.severity = Severity::Warning;
        return vec![f];
    }
    Vec::new()
}

pub fn description(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    match d.description() {
        Some(desc) if !desc.trim().is_empty() => {
            let n = desc.chars().count();
            if n > 160 {
                vec![finding(
                    format!("meta description is {n} characters (recommended <= 160)"),
                    "Tighten the description; search engines truncate around 160.",
                )]
            } else {
                Vec::new()
            }
        }
        _ => vec![finding(
            "page has no meta description",
            "Set site.description (or seo.description) in krate.config.ts, or add <meta name=\"description\" content=\"...\"> to the page.",
        )],
    }
}

pub fn canonical(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let has = d
        .elements("link")
        .any(|l| attr(l, "rel").is_some_and(|v| v.eq_ignore_ascii_case("canonical")));
    if has {
        return Vec::new();
    }
    vec![finding(
        "page has no canonical link",
        "Set seo.baseUrl so Krate emits <link rel=\"canonical\">. (custom rule may override)",
    )]
}

pub fn open_graph(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    ["og:title", "og:type", "og:url"]
        .iter()
        .filter(|p| d.meta_by("property", p).is_none())
        .map(|p| {
            finding(
                format!("missing Open Graph tag: {p}"),
                "Set seo.baseUrl/siteName so Krate emits OG tags.",
            )
        })
        .collect()
}

pub fn og_image(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    match d.meta_by("property", "og:image") {
        Some(img) if !img.trim().is_empty() => {
            if img.starts_with("http://") || img.starts_with("https://") {
                Vec::new()
            } else {
                vec![finding(
                    format!("og:image is not an absolute URL: {img}"),
                    "Use an absolute URL (https://...) so crawlers can fetch it.",
                )]
            }
        }
        _ => vec![finding(
            "missing og:image",
            "Set seo.image (absolute URL) or add <meta property=\"og:image\">.",
        )],
    }
}

pub fn lang(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    let Some(h) = d.first("html") else {
        return Vec::new();
    };
    if attr(h, "lang").is_some_and(|v| !v.trim().is_empty()) {
        return Vec::new();
    }
    vec![finding(
        "<html> is missing a lang attribute",
        "Set lang on the document so screen readers pick the right voice.",
    )]
}

pub fn broken_link(d: &Doc, p: &Page, cfg: &CheckConfig) -> Vec<Finding> {
    if cfg.routes.is_empty() {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for a in d.elements("a") {
        let href = attr(a, "href").unwrap_or_default().trim();
        if href.is_empty() || seen.contains(href) || !is_internal_page_link(href) {
            continue;
        }
        seen.insert(href.to_owned());
        let target = href.find(['#', '?']).map_or(href, |i| &href[..i]);
        if target.is_empty() {
            continue;
        }
        let resolved = resolve_href(&p.route, target);
        if resolved.is_empty() || resolved.contains('[') || is_non_page_route(&resolved) {
            continue;
        }
        let trimmed = resolved.trim_end_matches('/');
        let known = [resolved.clone(), trimmed.to_owned(), format!("{trimmed}/")]
            .iter()
            .any(|c| !c.is_empty() && cfg.routes.contains(c));
        if known {
            continue;
        }
        out.push(finding(
            format!("broken internal link: {href}"),
            "Point the link at an existing route, or add the page/redirect.",
        ));
    }
    out
}

fn is_internal_page_link(href: &str) -> bool {
    let lower = href.to_lowercase();
    if href.starts_with("//") {
        return false;
    }
    if [
        "http://",
        "https://",
        "mailto:",
        "tel:",
        "javascript:",
        "data:",
        "krate:",
    ]
    .iter()
    .any(|s| lower.starts_with(s))
    {
        return false;
    }
    let bare = href.find(['#', '?']).map_or(href, |i| &href[..i]);
    path_ext(bare).is_empty()
}

/// Go's path.Ext.
fn path_ext(p: &str) -> &str {
    let base = p.rsplit('/').next().unwrap_or(p);
    base.rfind('.').map_or("", |i| &base[i..])
}

/// Go's path.Clean.
pub fn clean_path(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let rooted = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    match (rooted, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".into(),
        (false, false) => joined,
    }
}

fn resolve_href(route: &str, target: &str) -> String {
    if target.starts_with('/') {
        return clean_path(target);
    }
    let dir = match route.rfind('/') {
        Some(0) => "/",
        Some(i) => &route[..i],
        None => ".",
    };
    let base = if dir == "." || route.is_empty() {
        "/"
    } else {
        dir
    };
    clean_path(&format!("{base}/{target}"))
}

fn is_non_page_route(r: &str) -> bool {
    r == "/api" || r.starts_with("/api/") || r.starts_with("/__krate/")
}

fn human_bytes(n: i64) -> String {
    if n < 1024 {
        format!("{n}B")
    } else {
        format!("{:.1}KB", n as f64 / 1024.0)
    }
}

pub fn js_budget(_: &Doc, p: &Page, cfg: &CheckConfig) -> Vec<Finding> {
    budget(
        cfg.js_budget_bytes,
        p.js_bytes,
        "JS",
        "Move logic to a server component, or raise checks.budget.js.",
    )
}

pub fn hydration_budget(_: &Doc, p: &Page, cfg: &CheckConfig) -> Vec<Finding> {
    budget(
        cfg.hydration_budget_bytes,
        p.hydration_bytes,
        "hydration JS",
        "Reduce the interactive surface, split work into lazy chunks, or raise checks.budget.hydration.",
    )
}

pub fn island_budget(_: &Doc, p: &Page, cfg: &CheckConfig) -> Vec<Finding> {
    budget(
        cfg.island_budget_bytes,
        p.island_bytes,
        "island chunks",
        "Move work to a server component, avoid unnecessary compiled-package islands, or raise checks.budget.islandJS.",
    )
}

pub fn route_budget(_: &Doc, p: &Page, cfg: &CheckConfig) -> Vec<Finding> {
    let total = p.html.len() as i64 + p.css_bytes + p.js_bytes + p.island_bytes;
    budget(
        cfg.route_budget_bytes,
        total,
        "HTML/CSS/JS",
        "Remove unused content or client code, or raise checks.budget.route.",
    )
}

fn budget(limit: i64, n: i64, what: &str, hint: &str) -> Vec<Finding> {
    if limit <= 0 || n <= limit {
        return Vec::new();
    }
    vec![finding(
        format!(
            "route ships {} of {what} (budget {})",
            human_bytes(n),
            human_bytes(limit)
        ),
        hint,
    )]
}

pub fn image_dims(d: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    d.elements("img")
        .filter(|i| attr(*i, "data-krate-no-dims").is_none())
        .filter(|i| attr(*i, "width").is_none() || attr(*i, "height").is_none())
        .map(|_| {
            finding(
                "`<img>` is missing width/height (causes layout shift)",
                "Use <Image width height> so intrinsic dimensions are emitted.",
            )
        })
        .collect()
}

pub fn none(_: &Doc, _: &Page, _: &CheckConfig) -> Vec<Finding> {
    Vec::new()
}

/// Go's %q of a string.
pub fn go_quote(s: &str) -> String {
    krate_config::json::go_quote(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_resolve_like_go() {
        assert_eq!(resolve_href("/docs/guide", "other"), "/docs/other");
        assert_eq!(resolve_href("/", "a/../b"), "/b");
        assert_eq!(resolve_href("/x", "/y/"), "/y");
        assert_eq!(clean_path("/a/./b/../../.."), "/");
        assert!(!is_internal_page_link("/logo.svg"));
        assert!(is_internal_page_link("/about#x"));
        assert!(!is_internal_page_link("//cdn.example.com/x"));
    }

    #[test]
    fn hex_colors_and_contrast() {
        assert_eq!(parse_hex("#fff"), Some([255, 255, 255]));
        assert_eq!(parse_hex("#0d47a1"), Some([13, 71, 161]));
        assert_eq!(parse_hex("red"), None);
        assert!((contrast([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 1e-9);
    }
}
