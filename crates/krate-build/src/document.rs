//! The HTML document around a page: `<html lang>`, the merged `<head>`
//! (the page's and its layouts' `<Head>` content, the site title template,
//! the configured head tags, canonical and social metadata), the
//! stylesheets and preloads, and the root with the page's scripts.
//!
//! Head content is handled as a list of tags with identities (`<title>`,
//! `<meta name>`, `<meta property>`, singleton `<link>`). Within what one
//! component tree renders (the page, or one layout) a later tag replaces an
//! earlier one; across them the page's tag wins over its layouts', and an
//! inner layout's over an outer one's, wherever a layout puts its `<Head>`
//! relative to `{children}`. A configured or generated tag is only added
//! when the page has none of its kind. Search
//! engines and social previews read these, so the generated tags are the
//! established ones.

use std::fmt::Write as _;

use krate_config::Config;
use krate_diag::escape;

use crate::site::UrlStyle;

/// The site-wide inputs of every document, read once from the config.
#[derive(Clone, Debug, Default)]
pub struct Shell {
    search: Option<&'static str>,
    lang: String,
    seo: krate_config::SeoConfig,
    head: krate_config::HeadConfig,
    url: UrlStyle,
    view_transitions: bool,
    html_attrs: Vec<(String, String)>,
    body_attrs: Vec<(String, String)>,
    /// The public directory: head URLs naming its files get the base path.
    public_dir: Option<std::path::PathBuf>,
}

/// What kind of page a document is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageInfo<'p> {
    /// The URL path ("/about/"), without the base path.
    pub path: &'p str,
    /// A not-found or error page: no canonical URL of its own.
    pub error_page: bool,
    /// The page's `lang` export, when it sets one.
    pub lang: Option<&'p str>,
}

impl Shell {
    pub fn from_config(cfg: &Config) -> Self {
        let attrs = |m: &krate_config::AttrMap| -> Vec<(String, String)> {
            m.0.0
                .as_ref()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default()
        };
        let mut html_attrs = attrs(&cfg.site.html_attributes);
        html_attrs.retain(|(k, _)| k != "lang");
        Shell {
            search: crate::search::engine(cfg),
            lang: if cfg.seo.locale.is_empty() {
                "en".into()
            } else {
                cfg.seo.locale.clone()
            },
            seo: cfg.seo.clone(),
            head: cfg.head.clone(),
            url: UrlStyle::from_config(cfg),
            view_transitions: cfg.view_transitions != "off",
            html_attrs,
            body_attrs: attrs(&cfg.site.body_attributes),
            public_dir: None,
        }
    }

    /// Sets the public directory (see [`Shell::document`]).
    pub fn with_public_dir(mut self, dir: std::path::PathBuf) -> Self {
        self.public_dir = Some(dir);
        self
    }

    /// The site config the runtime reads (`__krate_cfg__`, see the
    /// runtime's site-config.ts): only what differs from its defaults.
    fn runtime_config(&self) -> Option<String> {
        let mut cfg = serde_json::Map::new();
        if !self.url.base_path.is_empty() {
            cfg.insert("basePath".into(), self.url.base_path.clone().into());
        }
        if !self.view_transitions {
            cfg.insert("viewTransitions".into(), false.into());
        }
        if cfg.is_empty() {
            return None;
        }
        // `<` escaped: the value can never close the block.
        let json = serde_json::Value::Object(cfg)
            .to_string()
            .replace('<', "\\u003c");
        Some(format!(
            "<script type=\"application/json\" id=\"__krate_cfg__\">{json}</script>\n"
        ))
    }

    /// Whether a root-relative URL names a file this site serves: a
    /// generated one or a file of the public directory.
    fn is_site_file(&self, url: &str) -> bool {
        let path = url.split(['?', '#']).next().unwrap_or("");
        if ["/assets/", "/_krate/", "/chunks/"]
            .iter()
            .any(|p| path.starts_with(p))
        {
            return true;
        }
        let rel = path.trim_start_matches('/');
        self.public_dir.as_ref().is_some_and(|d| {
            !rel.is_empty() && !rel.split('/').any(|s| s == "..") && d.join(rel).is_file()
        })
    }

    /// `<link href>` and `<script src>` URLs of the head that name a file
    /// of the site, moved under the base path (Go: prefixHeadURLs). Other
    /// root-relative URLs may belong to another app on the host.
    fn prefix_head_urls(&self, head: &str) -> String {
        let base = &self.url.base_path;
        if base.is_empty() {
            return head.to_owned();
        }
        let mut out = String::with_capacity(head.len() + 64);
        for t in tokenize_with_text(head) {
            let lower = t.to_ascii_lowercase();
            let attr = if lower.starts_with("<link") {
                "href=\""
            } else if lower.starts_with("<script") {
                "src=\""
            } else {
                out.push_str(t);
                continue;
            };
            let open_end = t.find('>').unwrap_or(t.len());
            match t[..open_end].find(attr) {
                Some(i)
                    if t[..i].ends_with(char::is_whitespace)
                        && t[i + attr.len()..].starts_with('/')
                        && !t[i + attr.len()..].starts_with("//") =>
                {
                    let v = i + attr.len();
                    let end = v + t[v..].find('"').unwrap_or(t.len() - v);
                    if self.is_site_file(&unescape(&t[v..end])) {
                        out.push_str(&t[..v]);
                        out.push_str(&escape::html_attr(base));
                        out.push_str(&t[v..]);
                    } else {
                        out.push_str(t);
                    }
                }
                _ => out.push_str(t),
            }
        }
        out
    }

    /// The page's final head content from its head parts (the page's
    /// first, then its layouts' from the innermost out, see
    /// `krate_bundler::Document::heads`): each part deduplicated keeping
    /// its last tag of a kind, then the parts merged keeping the first
    /// (the page's), the title template applied, the site title and icon
    /// when it sets none, the configured head tags and the canonical and
    /// social tags it does not set itself.
    pub fn head(&self, parts: &[String], info: &PageInfo<'_>) -> String {
        let mut tags = Vec::new();
        for part in parts {
            let mut own = tokenize(part);
            dedupe_last(&mut own);
            tags.extend(own);
        }
        dedupe_first(&mut tags);
        let mut out = String::new();
        if let Some(engine) = self.search {
            let base = escape::html_attr(&self.url.base_path);
            let _ = writeln!(
                out,
                r#"<meta name="krate-search" content="{base}/docs/data/search-index.json" data-engine="{engine}">"#
            );
        }
        let mut has_title = false;
        for t in &tags {
            if t.key.as_deref() == Some("title") {
                has_title = true;
                out.push_str(&self.templated_title_tag(&t.html));
            } else {
                out.push_str(&t.html);
            }
            out.push('\n');
        }
        if !has_title {
            let name = &self.seo.site_name;
            let title = if name.is_empty() {
                "Krate App".to_owned()
            } else {
                apply_title_template(name, name, &self.seo.title_template)
            };
            let _ = writeln!(out, "<title>{}</title>", escape::html(&title));
        }
        let icon = self.seo.icon.trim();
        if !icon.is_empty() && !tags.iter().any(|t| t.rel_has("icon")) {
            let href = if icon.contains("://") || icon.starts_with('/') || icon.starts_with("data:")
            {
                icon.to_owned()
            } else {
                format!("/{icon}")
            };
            let _ = writeln!(
                out,
                "<link rel=\"icon\" href=\"{}\">",
                escape::html_attr(&href)
            );
        }
        // A status page is served for other URLs: search engines must not
        // index it in their place.
        if info.error_page && !has_attr(&out, "name", "robots") {
            out.push_str("<meta name=\"robots\" content=\"noindex\">\n");
        }
        out.push_str(&self.configured_head(&out));
        out.push_str(&self.seo_tags(&out, info));
        out
    }

    fn templated_title_tag(&self, tag: &str) -> String {
        let Some(open_end) = tag.find('>') else {
            return tag.to_owned();
        };
        let Some(close) = tag.rfind("</") else {
            return tag.to_owned();
        };
        let text = unescape(tag[open_end + 1..close].trim());
        let templated = apply_title_template(&text, &self.seo.site_name, &self.seo.title_template);
        if templated == text {
            return tag.to_owned();
        }
        format!(
            "{}{}{}",
            &tag[..=open_end],
            escape::html(&templated),
            &tag[close..]
        )
    }

    /// The `head` config: meta, links and scripts the page does not
    /// already have, then raw snippets.
    fn configured_head(&self, existing: &str) -> String {
        let h = &self.head;
        let mut out = String::new();
        for m in &h.meta {
            let present = if !m.charset.is_empty() {
                existing.contains("charset=")
            } else if !m.name.is_empty() {
                has_attr(existing, "name", &m.name)
            } else if !m.property.is_empty() {
                has_attr(existing, "property", &m.property)
            } else if !m.http_equiv.is_empty() {
                has_attr(existing, "http-equiv", &m.http_equiv)
            } else {
                false
            };
            if present {
                continue;
            }
            out.push_str("<meta");
            attr(&mut out, "charset", &m.charset);
            attr(&mut out, "name", &m.name);
            attr(&mut out, "property", &m.property);
            attr(&mut out, "http-equiv", &m.http_equiv);
            attr(&mut out, "content", &m.content);
            out.push_str(">\n");
        }
        for l in &h.links {
            if !l.href.is_empty() && has_attr(existing, "href", &l.href) {
                continue;
            }
            out.push_str("<link");
            attr(&mut out, "rel", &l.rel);
            attr(&mut out, "href", &l.href);
            attr(&mut out, "as", &l.as_);
            attr(&mut out, "type", &l.type_);
            attr(&mut out, "crossorigin", &l.cross_origin);
            attr(&mut out, "media", &l.media);
            attr(&mut out, "sizes", &l.sizes);
            out.push_str(">\n");
        }
        for s in &h.scripts {
            if !s.src.is_empty() && has_attr(existing, "src", &s.src) {
                continue;
            }
            out.push_str("<script");
            if s.module {
                out.push_str(" type=\"module\"");
            } else {
                attr(&mut out, "type", &s.type_);
            }
            attr(&mut out, "src", &s.src);
            if s.async_ {
                out.push_str(" async");
            }
            if s.defer {
                out.push_str(" defer");
            }
            if let Some(extra) = &s.attrs.0 {
                for (k, v) in extra {
                    attr(&mut out, k, v);
                }
            }
            out.push('>');
            out.push_str(&s.content.replace("</", "<\\/").replace("<!--", "<\\!--"));
            out.push_str("</script>\n");
        }
        for raw in &h.raw {
            out.push_str(raw);
            if !raw.ends_with('\n') {
                out.push('\n');
            }
        }
        out
    }

    /// The default description and, with a site URL, the canonical link,
    /// OpenGraph and Twitter tags and the theme color, each only when the
    /// head does not set it.
    fn seo_tags(&self, head: &str, info: &PageInfo<'_>) -> String {
        let seo = &self.seo;
        let mut tags: Vec<String> = Vec::new();
        let page_desc = meta_content(head, "name", "description");
        if !seo.description.is_empty() && page_desc.is_none() {
            tags.push(format!(
                "<meta name=\"description\" content=\"{}\">",
                escape::html_attr(&seo.description)
            ));
        }
        let origin = seo.base_url.trim_end_matches('/');
        if !origin.is_empty() {
            let canonical = self.url.canonical(origin, info.path);
            if !info.error_page && !has_attr(head, "rel", "canonical") {
                tags.push(format!(
                    "<link rel=\"canonical\" href=\"{}\">",
                    escape::html_attr(&canonical)
                ));
            }
            let title = title_text(head)
                .map(|t| unescape(&t))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| seo.site_name.clone());
            let title = apply_title_template(&title, &seo.site_name, &seo.title_template);
            let desc = page_desc
                .map(|d| unescape(&d))
                .unwrap_or_else(|| seo.description.clone());
            let image = if seo.image.is_empty() || seo.image.starts_with("http") {
                seo.image.clone()
            } else {
                self.url
                    .canonical(origin, &format!("/{}", seo.image.trim_start_matches('/')))
                    .trim_end_matches('/')
                    .to_owned()
            };
            let mut prop = |name: &str, value: &str, attr_name: &str| {
                if !value.is_empty() && !head.contains(name) {
                    tags.push(format!(
                        "<meta {attr_name}=\"{name}\" content=\"{}\">",
                        escape::html_attr(value)
                    ));
                }
            };
            prop("og:title", &title, "property");
            if !info.error_page {
                prop("og:url", &canonical, "property");
            }
            prop("og:type", "website", "property");
            prop("og:site_name", &seo.site_name, "property");
            prop("og:description", &desc, "property");
            prop(
                "og:locale",
                &seo.locale.trim().replace('-', "_"),
                "property",
            );
            prop("og:image", &image, "property");
            let card = if image.is_empty() {
                "summary"
            } else {
                "summary_large_image"
            };
            prop("twitter:card", card, "name");
            let handle = seo.twitter.trim();
            let handle = if handle.is_empty() || handle.starts_with('@') {
                handle.to_owned()
            } else {
                format!("@{handle}")
            };
            prop("twitter:site", &handle, "name");
            prop("twitter:title", &title, "name");
            prop("twitter:description", &desc, "name");
            prop("twitter:image", &image, "name");
            prop("theme-color", &seo.theme_color, "name");
        }
        let mut out = tags.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    /// The whole document.
    pub fn document(
        &self,
        head: &str,
        info: &PageInfo<'_>,
        doc: &krate_bundler::Document<'_>,
    ) -> String {
        let (head, head_html_attrs, head_body_attrs) = split_doc_tags(head, false);
        let mut out = String::with_capacity(head.len() + doc.body.len() + 1024);
        let lang = info
            .lang
            .or_else(|| head_html_attrs.get("lang").map(String::as_str))
            .unwrap_or(&self.lang);
        let _ = write!(
            out,
            "<!DOCTYPE html>\n<html lang=\"{}\"",
            escape::html_attr(lang)
        );
        let mut merged_html: std::collections::BTreeMap<String, String> =
            self.html_attrs.iter().cloned().collect();
        for (k, v) in head_html_attrs {
            if k != "lang" {
                merged_html.insert(k, v);
            }
        }
        for (k, v) in &merged_html {
            attr_always(&mut out, k, v);
        }
        out.push_str(">\n<head>\n<meta charset=\"UTF-8\">\n");
        if !has_attr(&head, "name", "viewport") {
            out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0, viewport-fit=cover\">\n");
        }
        if self.view_transitions {
            out.push_str("<style data-krate-boot>@view-transition{navigation:auto}@media (prefers-reduced-motion: reduce){::view-transition-group(*),::view-transition-old(*),::view-transition-new(*){animation:none!important}}</style>\n");
        }
        if let Some(block) = self.runtime_config() {
            out.push_str(&block);
        }
        let head = self.prefix_head_urls(&head);
        out.push_str(&head);
        for s in doc.stylesheets {
            let _ = writeln!(
                out,
                "<link rel=\"stylesheet\" href=\"{}\" data-krate-style>",
                escape::html_attr(s)
            );
        }
        // The page may preload a font itself.
        let own: Vec<String> = tokenize(&head)
            .iter()
            .filter(|t| t.rel_has("preload"))
            .filter_map(|t| t.attr("href"))
            .collect();
        for f in doc.fonts.iter().filter(|f| !own.contains(&f.href)) {
            out.push_str(&f.link());
            out.push('\n');
        }
        for s in doc.preloads {
            out.push_str(&krate_bundler::app::module_preload(s));
            out.push('\n');
        }
        out.push_str("</head>\n<body");
        let mut merged_body: std::collections::BTreeMap<String, String> =
            self.body_attrs.iter().cloned().collect();
        for (k, v) in head_body_attrs {
            merged_body.insert(k, v);
        }
        for (k, v) in &merged_body {
            attr_always(&mut out, k, v);
        }
        let _ = write!(
            out,
            ">\n<div id=\"root\">{}</div>\n{}</body>\n</html>\n",
            doc.body, doc.scripts
        );
        out
    }
}

/// Applies `site.titleTemplate` ("%s | Site") to a plain page title. A
/// title that already has a site or section suffix, the site name itself,
/// or one that already matches the template is left alone.
pub fn apply_title_template(title: &str, site: &str, template: &str) -> String {
    if template.is_empty() || title.is_empty() || title == site {
        return title.to_owned();
    }
    const SEPARATORS: [&str; 6] = [" | ", " - ", " :: ", " \u{2014} ", " \u{2013} ", " \u{b7} "];
    if SEPARATORS.iter().any(|s| title.contains(s)) {
        return title.to_owned();
    }
    if let Some(i) = template.find("%s") {
        let (prefix, suffix) = (&template[..i], &template[i + 2..]);
        if (!prefix.is_empty() || !suffix.is_empty())
            && title.starts_with(prefix)
            && title.ends_with(suffix)
            && title.len() > prefix.len() + suffix.len()
        {
            return title.to_owned();
        }
    }
    template.replace("%s", title)
}

fn attr(out: &mut String, name: &str, value: &str) {
    if !value.is_empty() {
        attr_always(out, name, value);
    }
}

fn attr_always(out: &mut String, name: &str, value: &str) {
    if value.is_empty() {
        let _ = write!(out, " {name}");
    } else {
        let _ = write!(out, " {name}=\"{}\"", escape::html_attr(value));
    }
}

/// Whether some tag in `head` has `name="value"` (either quote style).
fn has_attr(head: &str, name: &str, value: &str) -> bool {
    let v = escape::html_attr(value);
    head.contains(&format!("{name}=\"{v}\"")) || head.contains(&format!("{name}='{v}'"))
}

/// The text of the first `<title>`.
fn title_text(head: &str) -> Option<String> {
    let lower = head.to_ascii_lowercase();
    let open = lower.find("<title")?;
    let start = open + lower[open..].find('>')? + 1;
    let end = start + lower[start..].find("</title>")?;
    Some(head[start..end].trim().to_owned())
}

/// The content of the first `<meta {attr}="{value}" content="...">`.
fn meta_content(head: &str, attr_name: &str, value: &str) -> Option<String> {
    for t in tokenize(head) {
        if !t.html.starts_with("<meta") {
            continue;
        }
        if t.attr(attr_name).as_deref() == Some(value) {
            return t.attr("content");
        }
    }
    None
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Removes `<html>` and `<body>` elements from `<Head>` markup and returns
/// their attributes (matching Go's `splitDocTags`). When `last` is true, later
/// elements override earlier ones attribute by attribute; otherwise earlier
/// ones win.
fn split_doc_tags(
    head: &str,
    last: bool,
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
                if last || !target.contains_key(&k) {
                    target.insert(k, v);
                }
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
                let v = unescape(&tag[v_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let v_start = i;
                while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'>') {
                    i += 1;
                }
                unescape(&tag[v_start..i])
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

/// A tag of head markup and its identity.
#[derive(Clone, Debug)]
struct Tag {
    html: String,
    key: Option<String>,
}

impl Tag {
    fn attr(&self, name: &str) -> Option<String> {
        tag_attr(&self.html, name)
    }

    fn rel_has(&self, word: &str) -> bool {
        self.html.starts_with("<link")
            && self
                .attr("rel")
                .is_some_and(|r| r.split_ascii_whitespace().any(|w| w == word))
    }
}

/// The value of an attribute in an opening tag (lower-cased name match).
fn tag_attr(tag: &str, name: &str) -> Option<String> {
    let open = &tag[..tag.find('>').unwrap_or(tag.len())];
    let lower = open.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at > 0 && lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = &open[from..];
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let rest = &rest[1..];
        let (q, rest) = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => (q, &rest[1..]),
            _ => {
                let end = rest
                    .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                    .unwrap_or(rest.len());
                return Some(unescape(&rest[..end]));
            }
        };
        let end = rest.find(q)?;
        return Some(unescape(&rest[..end]));
    }
    None
}

/// Head markup as tags and the text between them, in order.
fn tokenize_with_text(head: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    for t in tokenize(head) {
        let start = i + head[i..].find(t.html.as_str()).unwrap_or(0);
        if start > i {
            out.push(&head[i..start]);
        }
        out.push(&head[start..start + t.html.len()]);
        i = start + t.html.len();
    }
    if i < head.len() {
        out.push(&head[i..]);
    }
    out
}

/// Splits head markup into tags (raw-text elements whole).
fn tokenize(head: &str) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(lt) = head[i..].find('<') {
        let start = i + lt;
        let lower = head[start..].to_ascii_lowercase();
        let end = if lower.starts_with("<!--") {
            lower.find("-->").map_or(head.len(), |e| start + e + 3)
        } else if let Some(name) = ["script", "style", "title", "noscript", "template"]
            .into_iter()
            .find(|n| lower.starts_with(&format!("<{n}")))
        {
            let close = format!("</{name}>");
            lower
                .find(&close)
                .map_or(head.len(), |e| start + e + close.len())
        } else {
            lower.find('>').map_or(head.len(), |e| start + e + 1)
        };
        let html = head[start..end].to_owned();
        let key = key_of(&html);
        out.push(Tag { html, key });
        i = end;
    }
    out
}

/// The identity of a head tag, or None for tags that may repeat.
fn key_of(tag: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let a = |n: &str| tag_attr(tag, n).map(|v| v.to_ascii_lowercase());
    if lower.starts_with("<title") {
        return Some("title".into());
    }
    if lower.starts_with("<meta") {
        if let Some(n) = a("name") {
            return Some(match a("media") {
                Some(m) => format!("meta:name:{n}|{m}"),
                None => format!("meta:name:{n}"),
            });
        }
        if let Some(p) = a("property") {
            return Some(format!("meta:property:{p}"));
        }
        if a("charset").is_some() {
            return Some("meta:charset".into());
        }
        return None;
    }
    if lower.starts_with("<link") {
        let rel = a("rel")?;
        return match rel.as_str() {
            "canonical" | "manifest" => Some(format!("link:{rel}")),
            "icon" | "shortcut icon" | "apple-touch-icon" => Some(format!(
                "link:{rel}|{}|{}|{}",
                a("sizes").unwrap_or_default(),
                a("type").unwrap_or_default(),
                a("media").unwrap_or_default()
            )),
            "alternate" => a("hreflang").map(|h| format!("link:alternate:{h}")),
            _ => None,
        };
    }
    if lower.starts_with("<script")
        && let Some(once) = a("data-krate-once")
    {
        return Some(format!("script:once:{once}"));
    }
    None
}

/// Keeps the first tag of each identity, in place.
fn dedupe_first(tags: &mut Vec<Tag>) {
    let mut seen = std::collections::HashSet::new();
    tags.retain(|t| t.key.as_ref().is_none_or(|k| seen.insert(k.clone())));
}

/// Keeps the last tag of each identity, in place.
fn dedupe_last(tags: &mut Vec<Tag>) {
    let mut seen = std::collections::HashSet::new();
    let mut keep = vec![true; tags.len()];
    for (i, t) in tags.iter().enumerate().rev() {
        if let Some(k) = &t.key
            && !seen.insert(k.clone())
        {
            keep[i] = false;
        }
    }
    let mut it = keep.into_iter();
    tags.retain(|_| it.next().unwrap_or(true));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> Shell {
        Shell {
            lang: "en".into(),
            seo: krate_config::SeoConfig {
                base_url: "https://example.com".into(),
                site_name: "Site".into(),
                description: "Default".into(),
                title_template: "%s | Site".into(),
                twitter: "site".into(),
                theme_color: "#000".into(),
                locale: "en-US".into(),
                ..Default::default()
            },
            url: UrlStyle {
                origin: "https://example.com".into(),
                base_path: String::new(),
                trailing_slash: "always".into(),
            },
            ..Default::default()
        }
    }

    #[test]
    fn titles() {
        assert_eq!(
            apply_title_template("About", "Site", "%s | Site"),
            "About | Site"
        );
        assert_eq!(apply_title_template("Site", "Site", "%s | Site"), "Site");
        assert_eq!(apply_title_template("A - B", "Site", "%s | Site"), "A - B");
        assert_eq!(apply_title_template("About", "Site", ""), "About");
    }

    #[test]
    fn page_head_wins_and_defaults_fill_in() {
        let s = shell();
        let head = s.head(
            &[
                "<title>Draft</title><title>About &amp; Us</title><meta name=\"description\" content=\"Page &quot;desc&quot;\"/>".into(),
                "<title>Layout</title><meta name=\"description\" content=\"layout\"/>".into(),
            ],
            &PageInfo {
                path: "/about/",
                ..Default::default()
            },
        );
        assert!(
            head.contains("<title>About &amp; Us | Site</title>"),
            "{head}"
        );
        assert!(
            !head.contains("Layout") && !head.contains("Draft"),
            "{head}"
        );
        assert_eq!(head.matches("name=\"description\"").count(), 1, "{head}");
        assert!(head.contains("<link rel=\"canonical\" href=\"https://example.com/about/\">"));
        assert!(head.contains("<meta property=\"og:title\" content=\"About &amp; Us | Site\">"));
        assert!(
            head.contains("<meta property=\"og:description\" content=\"Page &quot;desc&quot;\">"),
            "{head}"
        );
        assert!(head.contains("<meta property=\"og:locale\" content=\"en_US\">"));
        assert!(head.contains("<meta name=\"twitter:site\" content=\"@site\">"));
        assert!(head.contains("<meta name=\"theme-color\" content=\"#000\">"));
    }

    /// The page's tags win over its layouts' and an inner layout's over an
    /// outer one's, wherever each puts its `<Head>`.
    #[test]
    fn page_first_across_layouts() {
        let s = shell();
        let info = PageInfo {
            path: "/a/",
            ..Default::default()
        };
        let head = s.head(
            &[
                "<meta name=\"description\" content=\"page\">".into(),
                "<title>Inner</title><meta name=\"description\" content=\"inner\"><meta name=\"author\" content=\"inner\">".into(),
                "<title>Outer</title><meta name=\"author\" content=\"outer\"><meta name=\"keywords\" content=\"outer\">".into(),
            ],
            &info,
        );
        assert!(head.contains("<title>Inner | Site</title>"), "{head}");
        assert!(head.contains("content=\"page\""), "{head}");
        assert!(
            head.contains("<meta name=\"author\" content=\"inner\">"),
            "{head}"
        );
        assert!(
            head.contains("<meta name=\"keywords\" content=\"outer\">"),
            "{head}"
        );
        assert!(
            !head.contains("Outer") && !head.contains("content=\"outer\"><meta name=\"author"),
            "{head}"
        );
        assert_eq!(head.matches("name=\"description\"").count(), 1, "{head}");
        assert_eq!(head.matches("name=\"author\"").count(), 1, "{head}");
    }

    #[test]
    fn error_pages_and_missing_titles() {
        let s = shell();
        let head = s.head(
            &[String::new()],
            &PageInfo {
                path: "/",
                error_page: true,
                ..Default::default()
            },
        );
        assert!(head.contains("<title>Site</title>"), "{head}");
        assert!(
            head.contains("<meta name=\"robots\" content=\"noindex\">"),
            "{head}"
        );
        assert!(!head.contains("canonical"), "{head}");
        assert!(!head.contains("og:url"), "{head}");
        assert!(head.contains("<meta name=\"description\" content=\"Default\">"));
    }
}
