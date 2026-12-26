//! Web fonts of the stylesheets (the `fonts` config): a default
//! `font-display` for `@font-face` rules that set none, and the files a
//! page preloads.
//!
//! A browser only asks for a font once the stylesheet is there and text
//! that uses it is laid out. The preload link starts that request with the
//! document; `font-display: swap` shows the text in a fallback font until
//! the file arrives.

use std::collections::{BTreeMap, BTreeSet};

use krate_diag::{Diagnostic, Severity};

use crate::app::AppConfig;
use crate::client::ClientCompiler;

/// The `fonts` config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontOptions {
    pub preload: bool,
    /// The `font-display` of faces that set none; None leaves them alone.
    pub display: Option<String>,
    /// The most fonts one page preloads.
    pub limit: usize,
}

impl Default for FontOptions {
    fn default() -> Self {
        FontOptions {
            preload: true,
            display: Some("swap".into()),
            limit: 4,
        }
    }
}

impl From<&krate_config::FontsCfg> for FontOptions {
    fn from(cfg: &krate_config::FontsCfg) -> Self {
        let default = FontOptions::default();
        FontOptions {
            preload: cfg.preload.unwrap_or(default.preload),
            display: match cfg.display.trim() {
                "" => default.display,
                "off" | "none" => None,
                set => Some(set.to_owned()),
            },
            limit: usize::try_from(cfg.preload_limit)
                .ok()
                .filter(|n| *n > 0)
                .unwrap_or(default.limit),
        }
    }
}

/// A font format browsers support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Woff2,
    Woff,
    Ttf,
    Otf,
}

impl Format {
    fn mime(self) -> &'static str {
        match self {
            Format::Woff2 => "font/woff2",
            Format::Woff => "font/woff",
            Format::Ttf => "font/ttf",
            Format::Otf => "font/otf",
        }
    }

    /// The format a `format()` hint names. The older names of variable
    /// fonts end in `-variations`.
    fn from_hint(hint: &str) -> Option<Self> {
        let hint = hint.to_ascii_lowercase();
        match hint.strip_suffix("-variations").unwrap_or(&hint) {
            "woff2" => Some(Format::Woff2),
            "woff" => Some(Format::Woff),
            "truetype" => Some(Format::Ttf),
            "opentype" => Some(Format::Otf),
            _ => None,
        }
    }

    fn from_url(url: &str) -> Option<Self> {
        let (_, ext) = path_of(url).rsplit_once('.')?;
        match ext.to_ascii_lowercase().as_str() {
            "woff2" => Some(Format::Woff2),
            "woff" => Some(Format::Woff),
            "ttf" => Some(Format::Ttf),
            "otf" => Some(Format::Otf),
            _ => None,
        }
    }
}

/// A font file a page may preload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontPreload {
    pub href: String,
    format: Format,
    /// Only for pages that show code.
    pub(crate) mono: bool,
}

impl FontPreload {
    /// The link. `crossorigin` is always needed: browsers load fonts in
    /// CORS mode and would not use a preload made without it.
    pub fn link(&self) -> String {
        format!(
            "<link rel=\"preload\" as=\"font\" type=\"{}\" href=\"{}\" crossorigin>",
            self.format.mime(),
            krate_diag::escape::html_attr(&self.href)
        )
    }
}

/// An `@font-face` worth a preload, its URL as the stylesheet has it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Face {
    url: String,
    format: Format,
    family: String,
}

/// What one stylesheet says about fonts.
#[derive(Clone, Debug, Default)]
pub(crate) struct SheetFonts {
    faces: Vec<Face>,
    /// Lower-case families of the font stacks that name `monospace`.
    mono: BTreeSet<String>,
}

impl SheetFonts {
    /// Reads a stylesheet that still has its comments.
    pub(crate) fn read(css: &str) -> Self {
        SheetFonts {
            faces: face_bodies(css)
                .into_iter()
                .filter_map(|body| read_face(&css[body]))
                .collect(),
            mono: mono_families(css),
        }
    }
}

/// The fonts of a page's stylesheets, in cascade order, each file once.
/// `resolve` gives a URL as the page has to write it, or None for a file
/// the site does not serve.
pub(crate) fn page_fonts(
    sheets: &[&SheetFonts],
    mut resolve: impl FnMut(&str) -> Option<String>,
) -> Vec<FontPreload> {
    let mut out: Vec<FontPreload> = Vec::new();
    for face in sheets.iter().flat_map(|s| &s.faces) {
        let Some(href) = resolve(&face.url) else {
            continue;
        };
        if out.iter().any(|f| f.href == href) {
            continue;
        }
        let mono = ["mono", "code", "courier", "consolas", "menlo"]
            .iter()
            .any(|name| face.family.contains(name))
            || sheets.iter().any(|s| s.mono.contains(&face.family));
        out.push(FontPreload {
            href,
            format: face.format,
            mono,
        });
    }
    out
}

/// The URLs of font files as pages write them, and a warning for each file
/// the site does not serve.
pub(crate) struct FontUrls<'a> {
    cfg: &'a AppConfig,
    /// The URLs of the assets the stylesheets import, without the base path.
    assets: BTreeSet<String>,
    seen: BTreeMap<String, Option<String>>,
    pub(crate) warnings: Vec<Diagnostic>,
}

impl<'a> FontUrls<'a> {
    pub(crate) fn new(cfg: &'a AppConfig, compiler: &ClientCompiler) -> Self {
        FontUrls {
            cfg,
            assets: compiler.assets().into_values().map(|a| a.url).collect(),
            seen: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    pub(crate) fn resolve(&mut self, url: &str) -> Option<String> {
        if let Some(known) = self.seen.get(url) {
            return known.clone();
        }
        let found = self.find(url);
        if found.is_none() {
            self.warnings.push(
                Diagnostic::error(format!(
                    "an @font-face loads {url}, which this site does not serve, so pages do not preload it"
                ))
                .with_severity(Severity::Warning)
                .with_hint(
                    "put the font in public/ at that path, reference it with a relative url() so the build copies it, or mark the @font-face with /* no-preload */",
                ),
            );
        }
        self.seen.insert(url.to_owned(), found.clone());
        found
    }

    /// Follows what `prefix_css_urls` does to the stylesheet: the link and
    /// the `url()` have to name the same file.
    fn find(&self, url: &str) -> Option<String> {
        // Another host's file cannot be checked.
        if url.starts_with("//") || url.contains("://") {
            return Some(url.to_owned());
        }
        if self.serves(url) {
            return Some(self.cfg.url(url));
        }
        let below = url.strip_prefix(&self.cfg.base_path)?;
        self.serves(below).then(|| url.to_owned())
    }

    fn serves(&self, url: &str) -> bool {
        let path = path_of(url);
        let Some(rel) = path.strip_prefix('/') else {
            return false;
        };
        self.assets.contains(path)
            || (!rel.split('/').any(|s| s == "..")
                && self
                    .cfg
                    .public_dir
                    .as_ref()
                    .is_some_and(|dir| dir.join(rel).is_file()))
    }
}

/// Whether HTML has a `<pre>` or `<code>` element.
pub(crate) fn shows_code(html: &str) -> bool {
    let bytes = html.as_bytes();
    html.match_indices('<').any(|(i, _)| {
        ["pre", "code"].iter().any(|tag| {
            let end = i + 1 + tag.len();
            bytes
                .get(i + 1..end)
                .is_some_and(|name| name.eq_ignore_ascii_case(tag.as_bytes()))
                && bytes
                    .get(end)
                    .is_some_and(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'))
        })
    })
}

/// `css` with the configured `font-display` in the faces that set none.
pub(crate) fn with_font_display(cfg: &AppConfig, css: String) -> String {
    match &cfg.fonts.display {
        Some(display) => add_font_display(css, display),
        None => css,
    }
}

/// `css` with `font-display: display` in every `@font-face` without one.
fn add_font_display(css: String, display: &str) -> String {
    let missing: Vec<usize> = face_bodies(&css)
        .into_iter()
        .filter(|body| {
            !declarations(&css[body.clone()])
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("font-display"))
        })
        .map(|body| body.start)
        .collect();
    if missing.is_empty() {
        return css;
    }
    let mut out = String::with_capacity(css.len() + missing.len() * (display.len() + 16));
    let mut from = 0;
    for at in missing {
        out.push_str(&css[from..at]);
        out.push_str("font-display:");
        out.push_str(display);
        out.push(';');
        from = at;
    }
    out.push_str(&css[from..]);
    out
}

/// The URL without its query and fragment.
pub(crate) fn path_of(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or("")
}

/// The end of the comment, string or unquoted `url()` that starts at `i`,
/// or None when none does: the text a scan for CSS syntax skips.
fn skip(css: &str, i: usize) -> Option<usize> {
    let bytes = css.as_bytes();
    match bytes[i] {
        b'/' if bytes.get(i + 1) == Some(&b'*') => {
            Some(css[i + 2..].find("*/").map_or(css.len(), |e| i + e + 4))
        }
        quote @ (b'"' | b'\'') => {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != quote {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            Some((j + 1).min(bytes.len()))
        }
        b'u' | b'U'
            if bytes
                .get(i..i + 4)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"url(")) =>
        {
            let open = i + 4;
            let quoted = css[open..].trim_start().starts_with(['"', '\'']);
            (!quoted).then(|| css[open..].find(')').map_or(css.len(), |e| open + e + 1))
        }
        _ => None,
    }
}

/// The ranges between the braces of the `@font-face` rules.
fn face_bodies(css: &str) -> Vec<std::ops::Range<usize>> {
    const AT: &[u8] = b"@font-face";
    let bytes = css.as_bytes();
    let mut out = Vec::new();
    if !css
        .match_indices('@')
        .any(|(i, _)| starts_with_ci(&bytes[i..], AT))
    {
        return out;
    }
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = skip(css, i) {
            i = end;
        } else if starts_with_ci(&bytes[i..], AT) {
            let Some(open) = find_outside(css, i + AT.len(), b'{') else {
                break;
            };
            let end = find_outside(css, open + 1, b'}').unwrap_or(bytes.len());
            out.push(open + 1..end);
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn starts_with_ci(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes
        .get(..prefix.len())
        .is_some_and(|b| b.eq_ignore_ascii_case(prefix))
}

/// The next `needle` outside comments, strings and URLs.
fn find_outside(css: &str, from: usize, needle: u8) -> Option<usize> {
    let mut i = from;
    while i < css.len() {
        if let Some(end) = skip(css, i) {
            i = end;
        } else if css.as_bytes()[i] == needle {
            return Some(i);
        } else {
            i += 1;
        }
    }
    None
}

/// `text` split at each `separator` outside comments, strings, URLs and
/// parentheses.
fn split_outside(text: &str, separator: u8) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut depth, mut i) = (0, 0_usize, 0);
    while i < text.len() {
        if let Some(end) = skip(text, i) {
            i = end;
            continue;
        }
        match text.as_bytes()[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            c if c == separator && depth == 0 => {
                out.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&text[start..]);
    out
}

/// The declarations of a rule body without nested rules: name and value.
fn declarations(body: &str) -> Vec<(&str, &str)> {
    split_outside(body, b';')
        .into_iter()
        .filter_map(|d| {
            let (name, value) = without_leading_comments(d).split_once(':')?;
            Some((name.trim(), value.trim()))
        })
        .collect()
}

fn without_leading_comments(text: &str) -> &str {
    let mut text = text.trim_start();
    while let Some(rest) = text.strip_prefix("/*") {
        text = rest.split_once("*/").map_or("", |(_, r)| r).trim_start();
    }
    text
}

fn read_face(body: &str) -> Option<Face> {
    if opts_out(body) {
        return None;
    }
    let decls = declarations(body);
    // The last declaration of a name wins, as in the browser.
    let value = |name: &str| {
        decls
            .iter()
            .rev()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| *v)
    };
    if value("unicode-range").is_some_and(|r| !covers_latin(r)) {
        return None;
    }
    let (url, format) = pick_source(value("src")?)?;
    Some(Face {
        url,
        format,
        family: value("font-family").map(family_name).unwrap_or_default(),
    })
}

/// Whether the rule has a `/* no-preload */` comment.
fn opts_out(body: &str) -> bool {
    body.split("/*").skip(1).any(|c| {
        let text = c.split("*/").next().unwrap_or("").trim();
        let text = text.strip_prefix("krate:").unwrap_or(text).trim_start();
        text.eq_ignore_ascii_case("no-preload") || text.eq_ignore_ascii_case("nopreload")
    })
}

/// The source to preload: the first woff2 file, which every browser that
/// knows preload takes, else the first file in a supported format. A face
/// with its woff2 data inline has nothing to fetch.
fn pick_source(src: &str) -> Option<(String, Format)> {
    let mut first = None;
    for source in split_outside(src, b',') {
        let Some(url) = function_argument(source, "url(") else {
            continue;
        };
        let inline = url
            .get(..5)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"));
        let format = match function_argument(source, "format(") {
            Some(hint) => Format::from_hint(hint),
            None if inline => url
                .get(..40.min(url.len()))
                .is_some_and(|m| m.contains("woff2"))
                .then_some(Format::Woff2),
            None => Format::from_url(url),
        };
        let Some(format) = format.filter(|_| !url.is_empty()) else {
            continue;
        };
        if format == Format::Woff2 {
            return (!inline).then(|| (url.to_owned(), format));
        }
        if !inline {
            first.get_or_insert_with(|| (url.to_owned(), format));
        }
    }
    first
}

/// The argument of `name` ("url(") in a `src` item, without its quotes.
fn function_argument<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let source = without_leading_comments(source);
    let at = source
        .as_bytes()
        .windows(name.len())
        .position(|w| w.eq_ignore_ascii_case(name.as_bytes()))?;
    let rest = source[at + name.len()..].trim_start();
    match rest.chars().next()? {
        q @ ('"' | '\'') => rest[1..].split(q).next(),
        _ => rest.split(')').next().map(str::trim),
    }
}

/// Whether a `unicode-range` has the basic Latin letters.
fn covers_latin(range: &str) -> bool {
    const LETTER: u32 = 'a' as u32;
    range.split(',').any(|item| {
        let item = item.trim();
        let Some(item) = item
            .strip_prefix(['U', 'u'])
            .and_then(|r| r.strip_prefix('+'))
        else {
            return false;
        };
        let (from, to) = item.split_once('-').unwrap_or((item, item));
        let code = |s: &str, wildcard: &str| {
            u32::from_str_radix(&s.trim().replace('?', wildcard), 16).ok()
        };
        matches!((code(from, "0"), code(to, "F")), (Some(a), Some(b)) if a <= LETTER && LETTER <= b)
    })
}

fn family_name(value: &str) -> String {
    value
        .trim()
        .trim_matches(['"', '\''])
        .trim()
        .to_ascii_lowercase()
}

/// The families next to a generic `monospace` in the value of a property
/// or custom property: `--font-mono: "Fira Code", ui-monospace, monospace`.
fn mono_families(css: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (at, _) in css.match_indices("monospace") {
        let start = css[..at].rfind([';', '{', '}']).map_or(0, |i| i + 1);
        let end = css[at..].find([';', '}']).map_or(css.len(), |i| at + i);
        let Some((name, value)) = without_leading_comments(&css[start..end]).split_once(':') else {
            continue;
        };
        let name = name.trim();
        let shorthand = name.eq_ignore_ascii_case("font");
        if !shorthand && !name.eq_ignore_ascii_case("font-family") && !name.starts_with("--") {
            continue;
        }
        // The fallback of a `var()` is part of the stack.
        let items: Vec<&str> = value
            .split(',')
            .map(|item| item.trim().trim_end_matches(')'))
            .collect();
        if !items
            .iter()
            .any(|i| matches!(*i, "monospace" | "ui-monospace"))
        {
            continue;
        }
        for item in items {
            // `font: 12px/1.5 "Fira Code"`: the family is the quoted part.
            let family = match item.find(['"', '\'']) {
                Some(quote) if shorthand => &item[quote..],
                _ => item,
            };
            let family = family_name(family);
            if !family.is_empty() {
                out.insert(family);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSS: &str = "
:root { --font-sans: 'Body Sans', sans-serif; --font-mono: 'Fira Thing', ui-monospace, monospace; }
@font-face { font-family: 'Body Sans'; src: url('/fonts/body.woff2') format('woff2'); }
@font-face { font-family: 'Fira Thing'; src: url('/fonts/fira.woff2') format('woff2'); }
@font-face { font-family: 'JetBrains Mono Variable'; src: url('/fonts/jb.woff2') format('woff2'); }
@font-face { font-family: 'Other Sans'; /* no-preload */ src: url('/fonts/other.woff2') format('woff2'); }
";

    fn fonts(css: &str) -> Vec<(String, bool)> {
        page_fonts(&[&SheetFonts::read(css)], |u| Some(u.to_owned()))
            .into_iter()
            .map(|f| (f.href, f.mono))
            .collect()
    }

    fn urls(css: &str) -> Vec<String> {
        fonts(css).into_iter().map(|(url, _)| url).collect()
    }

    #[test]
    fn faces_and_which_are_monospace() {
        assert_eq!(
            fonts(CSS),
            [
                ("/fonts/body.woff2".to_owned(), false),
                ("/fonts/fira.woff2".to_owned(), true),
                ("/fonts/jb.woff2".to_owned(), true),
            ]
        );
    }

    /// The stack may be in another stylesheet than the face, such as the
    /// theme's.
    #[test]
    fn a_stack_in_another_sheet_makes_a_face_monospace() {
        let face = SheetFonts::read("@font-face{font-family:Input;src:url(/i.woff2)}");
        for stack in [
            "pre{font-family:Input,monospace}",
            "pre{font:12px/1.5 'Input', monospace}",
            ":root{--code-font:var(--mine, Input, ui-monospace)}",
        ] {
            let theme = SheetFonts::read(stack);
            let found = page_fonts(&[&face, &theme], |u| Some(u.to_owned()));
            assert!(found[0].mono, "{stack}");
        }
        assert!(!page_fonts(&[&face], |u| Some(u.to_owned()))[0].mono);
    }

    #[test]
    fn the_first_woff2_source_is_picked() {
        let face = |src: &str| urls(&format!("@font-face{{font-family:A;{src}}}"));
        assert_eq!(
            face("src:url(a.woff) format('woff'),url(a.woff2) format('woff2')"),
            ["a.woff2"]
        );
        assert_eq!(
            face("src:local('A'),url( \"/f?id=1\" ) format(woff2-variations)"),
            ["/f?id=1"]
        );
        assert_eq!(
            face("src:url(a.eot);src:url(a.eot?#x) format('embedded-opentype'),url(a.ttf)"),
            ["a.ttf"]
        );
        assert_eq!(face("SRC:URL(a.woff2?v=2)"), ["a.woff2?v=2"]);
        let none: [&str; 0] = [];
        assert_eq!(
            face("src:url(data:font/woff2;base64,AA==) format('woff2'),url(a.woff)"),
            none
        );
        assert_eq!(face("src:url(a.svg#a) format('svg')"), none);
        assert_eq!(face("src:local('A')"), none);
    }

    #[test]
    fn subsets_without_latin_are_left_out() {
        let face = |range: &str| {
            !urls(&format!(
                "@font-face{{src:url(a.woff2);unicode-range:{range}}}"
            ))
            .is_empty()
        };
        assert!(face("U+0000-00FF, U+0131, U+0152-0153"));
        assert!(face("u+00??"));
        assert!(face("U+20-7E"));
        assert!(!face("U+0100-02BA, U+1E00-1E9F"));
        assert!(!face("U+0400-045F, U+0490-0491"));
    }

    #[test]
    fn comments_and_strings_are_not_rules() {
        assert!(urls("/* @font-face{src:url(a.woff2)} */").is_empty());
        assert!(urls("a::before{content:'@font-face{src:url(a.woff2)}'}").is_empty());
        assert!(urls("@font-face{/* krate: no-preload */src:url(a.woff2)}").is_empty());
        assert_eq!(
            urls("@font-face{/* why: a; b } */src:url(a.woff2)}"),
            ["a.woff2"]
        );
        assert_eq!(urls("@FONT-FACE{src:url(a.woff2)"), ["a.woff2"]);
    }

    #[test]
    fn pages_with_code() {
        for (html, want) in [
            ("<p>hi</p>", false),
            ("<pre class=\"x\">a</pre>", true),
            ("<p>use <CODE>x</CODE></p>", true),
            ("<link rel=\"preload\">", false),
            ("<codex-widget></codex-widget>", false),
            ("a <pre", false),
        ] {
            assert_eq!(shows_code(html), want, "{html}");
        }
    }

    #[test]
    fn font_display_is_added_where_missing() {
        let css = "@font-face{src:url(a.woff2)}a{color:red}@font-face{font-display:block;src:url(b.woff2)}@font-face{/* font-display: x */src:url(c.woff2)}";
        assert_eq!(
            add_font_display(css.into(), "swap"),
            "@font-face{font-display:swap;src:url(a.woff2)}a{color:red}@font-face{font-display:block;src:url(b.woff2)}@font-face{font-display:swap;/* font-display: x */src:url(c.woff2)}"
        );
        assert_eq!(add_font_display("a{}".into(), "swap"), "a{}");
    }

    #[test]
    fn links_name_the_type_and_are_escaped() {
        let sheet = SheetFonts::read("@font-face{src:url('/a.otf?x=1&y=2')}");
        let links: Vec<String> = page_fonts(&[&sheet], |u| Some(u.to_owned()))
            .iter()
            .map(FontPreload::link)
            .collect();
        assert_eq!(
            links,
            [
                "<link rel=\"preload\" as=\"font\" type=\"font/otf\" href=\"/a.otf?x=1&amp;y=2\" crossorigin>"
            ]
        );
    }

    #[test]
    fn the_config_fills_in_defaults() {
        let read = |preload, display: &str, preload_limit| {
            FontOptions::from(&krate_config::FontsCfg {
                preload,
                display: display.into(),
                preload_limit,
            })
        };
        assert_eq!(read(None, "", 0), FontOptions::default());
        let off = read(Some(false), "off", 2);
        assert!(!off.preload && off.display.is_none() && off.limit == 2);
        assert_eq!(
            read(None, "optional", 0).display.as_deref(),
            Some("optional")
        );
    }
}
