//! The docs plugin (built in): documentation pages from a content
//! directory, rendered by a theme component, with a sidebar, table of
//! contents, breadcrumbs, previous/next links and a search index.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use krate_config::gotype::Any;
use krate_markdown::{Segment, Value};
use serde::Serialize;

use crate::content::{Entry, Field, FieldType};

/// `docs({...})` options.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocsOptions {
    pub content_dir: String,
    pub title: String,
    /// The theme: a module (path or package specifier) whose default
    /// export renders a docs page.
    pub theme: Option<ThemeRef>,
    /// Theme options passed to the theme as `options`.
    pub theme_options: Option<Any>,
    pub title_slot: bool,
    pub sidebar: Option<Any>,
    pub links: Vec<SocialLink>,
    pub search: SearchOptions,
    pub edit_link_pattern: String,
    pub edit_link_base: String,
    pub last_updated: bool,
    pub toc: bool,
    pub breadcrumbs: bool,
    pub pagination: bool,
    pub root_layout: bool,
    /// "light", "dark" or "system".
    pub default_theme: String,
    pub theme_script: bool,
    /// Write `<page>/index.md` and give the theme its URL.
    pub page_markdown: bool,
}

/// A theme module: a path relative to the project, or a package
/// specifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeRef {
    pub name: String,
    pub module: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SocialLink {
    pub icon: String,
    pub url: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub enabled: bool,
    /// "json", "docfind" or "pagefind".
    pub engine: String,
    pub max_results: i64,
    pub placeholder: String,
    pub hotkey: String,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            enabled: true,
            engine: "json".into(),
            max_results: 10,
            placeholder: String::new(),
            hotkey: String::new(),
        }
    }
}

fn s(o: &BTreeMap<String, Any>, k: &str) -> String {
    o.get(k).and_then(Any::as_str).unwrap_or("").to_owned()
}

fn b(o: &BTreeMap<String, Any>, k: &str, default: bool) -> bool {
    match o.get(k) {
        Some(Any::Bool(v)) => *v,
        _ => default,
    }
}

impl DocsOptions {
    /// The options of the `docs` plugin, when it is configured.
    pub fn from_config(cfg: &krate_config::Config) -> Option<Self> {
        let pc = cfg.plugins.iter().find(|p| p.name == "docs")?;
        let empty = BTreeMap::new();
        let o = pc.options.0.as_ref().unwrap_or(&empty);
        let mut opts = DocsOptions {
            content_dir: Some(s(o, "contentDir"))
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| "src/content/docs".into()),
            title: Some(s(o, "title"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Docs".into()),
            sidebar: o.get("sidebar").cloned(),
            last_updated: b(o, "lastUpdated", true),
            toc: b(o, "toc", true),
            breadcrumbs: b(o, "breadcrumbs", true),
            pagination: b(o, "pagination", true),
            root_layout: b(o, "rootLayout", false),
            default_theme: s(o, "defaultTheme"),
            theme_script: b(o, "themeScript", true),
            page_markdown: b(o, "pageMarkdown", true),
            edit_link_base: s(o, "editLinkBase"),
            ..Default::default()
        };
        if let Some(Any::Object(e)) = o.get("editLink") {
            opts.edit_link_pattern = s(e, "pattern");
            if !s(e, "base").is_empty() {
                opts.edit_link_base = s(e, "base");
            }
        }
        match o.get("theme") {
            Some(Any::String(t)) if !t.is_empty() => {
                opts.theme = Some(ThemeRef {
                    name: t.clone(),
                    module: t.clone(),
                })
            }
            Some(Any::Object(t)) => {
                let module = Some(s(t, "module"))
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| s(t, "layout"));
                if !module.is_empty() {
                    opts.theme = Some(ThemeRef {
                        name: s(t, "name"),
                        module,
                    });
                }
                opts.theme_options = t.get("options").cloned();
                opts.title_slot = b(t, "titleSlot", false);
            }
            _ => {}
        }
        if opts.theme.is_none() {
            let layout = s(o, "layout");
            if !layout.is_empty() {
                opts.theme = Some(ThemeRef {
                    name: String::new(),
                    module: layout,
                });
            }
        }
        if let Some(Any::Array(links)) = o.get("links") {
            for l in links {
                if let Some(m) = l.as_object() {
                    opts.links.push(SocialLink {
                        icon: s(m, "icon"),
                        url: s(m, "url"),
                        name: s(m, "name"),
                    });
                }
            }
        }
        match o.get("search") {
            Some(Any::Object(sm)) => {
                opts.search.enabled = b(sm, "enabled", true);
                let engine = s(sm, "engine");
                if !engine.is_empty() {
                    opts.search.engine = engine;
                }
                if let Some(Any::Number(n)) = sm.get("maxResults") {
                    opts.search.max_results = *n as i64;
                }
                opts.search.placeholder = s(sm, "placeholder");
                opts.search.hotkey = s(sm, "hotkey");
            }
            Some(Any::Bool(false)) => opts.search.enabled = false,
            _ => {}
        }
        Some(opts)
    }
}

/// The docs collection's schema: the typed fields the plugin reads.
pub fn schema() -> BTreeMap<String, Field> {
    let f = |ty| Field {
        ty,
        required: false,
        values: Vec::new(),
        default: None,
    };
    [
        ("title", FieldType::String),
        ("description", FieldType::String),
        ("template", FieldType::String),
        ("editUrl", FieldType::String),
        ("order", FieldType::Number),
        ("draft", FieldType::Boolean),
        ("keywords", FieldType::Strings),
        ("tags", FieldType::Strings),
        ("categories", FieldType::Strings),
    ]
    .into_iter()
    .map(|(k, t)| (k.to_owned(), f(t)))
    .collect()
}

/// The URL docs pages live under.
pub const BASE: &str = "/docs";

/// A small colored chip next to a sidebar link or heading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Badge {
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub variant: String,
}

/// A sidebar entry: a link, or a section with children.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SidebarItem {
    pub title: String,
    pub url: String,
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<SidebarItem>>,
    #[serde(rename = "indexURL", skip_serializing_if = "String::is_empty")]
    pub index_url: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub collapsible: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub expanded: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<Badge>,
}

impl SidebarItem {
    fn kids(&self) -> &[SidebarItem] {
        self.children.as_deref().unwrap_or(&[])
    }
}

/// A table of contents entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TocItem {
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub html: String,
    pub id: String,
    pub depth: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Breadcrumb {
    pub label: String,
    pub url: String,
    #[serde(rename = "isLast")]
    pub is_last: bool,
}

/// Per-page sidebar settings (`sidebar: { label, order, hidden ... }`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SidebarNav {
    label: String,
    order: i64,
    hidden: bool,
    badge: Option<Badge>,
    collapsible: bool,
    default_open: bool,
    icon: String,
}

/// A prev/next override.
#[derive(Clone, Debug, PartialEq, Eq)]
struct NavOverride {
    disabled: bool,
    text: String,
    link: String,
}

const DEFAULT_ORDER: i64 = 999;

/// A docs page.
#[derive(Clone, Debug)]
pub struct DocPage {
    /// The path below the content directory without extension
    /// (`guides/index`).
    pub path: String,
    pub url: String,
    pub title: String,
    title_set: bool,
    pub order: i64,
    dir: String,
    custom_sidebar: Vec<SidebarItem>,
    nav: Option<SidebarNav>,
    badge: Option<Badge>,
    pub keywords: Vec<String>,
    pub description: String,
    toc_disabled: bool,
    toc_min: u8,
    toc_max: u8,
    toc_label: String,
    hero: Option<String>,
    pub template: String,
    head: Vec<(String, Vec<(String, String)>)>,
    prev: Option<NavOverride>,
    next: Option<NavOverride>,
    pub draft: bool,
    edit_url: String,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
    pub date: String,
    pub updated: String,
    pub entry: Arc<Entry>,
    pub source: PathBuf,
    /// A page the plugin makes (a tag or category list): no breadcrumbs,
    /// table of contents, edit link or previous and next links.
    synthetic: bool,
}

fn path_to_title(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    let base = base.replace(['-', '_'], " ");
    let mut c = base.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn normalize_page_path(path: &str) -> &str {
    if path == "index" || path.is_empty() {
        return "";
    }
    path.strip_suffix("/index").unwrap_or(path)
}

/// The URL of a docs page path.
pub fn page_url(path: &str) -> String {
    match normalize_page_path(path) {
        "" => format!("{BASE}/"),
        p => format!("{BASE}/{p}/"),
    }
}

fn badge_of(v: Option<&Value>) -> Option<Badge> {
    match v? {
        Value::Str(t) if !t.trim().is_empty() => Some(Badge {
            text: t.trim().to_owned(),
            variant: String::new(),
        }),
        Value::Map(m) => {
            let text = m.get("text").map(Value::to_text).unwrap_or_default();
            (!text.is_empty()).then(|| Badge {
                text,
                variant: m.get("variant").map(Value::to_text).unwrap_or_default(),
            })
        }
        _ => None,
    }
}

fn custom_sidebar(list: &[Value]) -> Vec<SidebarItem> {
    let mut out = Vec::new();
    for item in list {
        let Some(m) = item.as_map() else { continue };
        let text = |k: &str| m.get(k).map(Value::to_text).unwrap_or_default();
        let children = m
            .get("children")
            .and_then(Value::as_list)
            .map(custom_sidebar)
            .filter(|c| !c.is_empty());
        let it = SidebarItem {
            title: text("title"),
            url: text("url"),
            icon: text("icon"),
            badge: badge_of(m.get("badge")),
            children,
            ..Default::default()
        };
        if it.title.is_empty() && it.url.is_empty() && it.children.is_none() {
            continue;
        }
        out.push(it);
    }
    out
}

fn nav_override(v: Option<&Value>) -> Option<NavOverride> {
    match v? {
        Value::Bool(b) => Some(NavOverride {
            disabled: !b,
            text: String::new(),
            link: String::new(),
        }),
        Value::Str(t) => Some(NavOverride {
            disabled: false,
            text: t.clone(),
            link: String::new(),
        }),
        Value::Map(m) => Some(NavOverride {
            disabled: false,
            text: m.get("text").map(Value::to_text).unwrap_or_default(),
            link: m.get("link").map(Value::to_text).unwrap_or_default(),
        }),
        _ => None,
    }
}

impl DocPage {
    /// A page the plugin makes (a tag or category list).
    pub fn is_synthetic(&self) -> bool {
        self.synthetic
    }

    fn from_entry(entry: Arc<Entry>, root: &Path, opts: &DocsOptions) -> Self {
        let fm = &entry.data;
        let text = |k: &str| fm.get(k).map(Value::to_text).unwrap_or_default();
        let path = entry.slug.clone();
        let mut title = text("title");
        let title_set = !title.is_empty();
        if title.is_empty() {
            title = path_to_title(&path);
        }
        let mut page = DocPage {
            url: page_url(&path),
            title,
            title_set,
            order: fm
                .get("order")
                .and_then(Value::to_int)
                .unwrap_or(DEFAULT_ORDER),
            dir: String::new(),
            custom_sidebar: Vec::new(),
            nav: None,
            badge: badge_of(fm.get("badge")),
            keywords: fm
                .get("keywords")
                .map(Value::to_string_list)
                .unwrap_or_default(),
            description: text("description"),
            toc_disabled: false,
            toc_min: 2,
            toc_max: 3,
            toc_label: String::new(),
            hero: None,
            template: Some(text("template"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "doc".into()),
            head: Vec::new(),
            prev: nav_override(fm.get("prev")),
            next: nav_override(fm.get("next")),
            draft: fm.get("draft").is_some_and(Value::to_bool),
            edit_url: text("editUrl"),
            tags: fm
                .get("tags")
                .map(Value::to_string_list)
                .unwrap_or_default(),
            categories: fm
                .get("categories")
                .map(Value::to_string_list)
                .unwrap_or_default(),
            date: text("date"),
            updated: Some(text("lastUpdated"))
                .filter(|u| !u.is_empty())
                .unwrap_or_else(|| text("updated")),
            source: root.join(&entry.path),
            synthetic: false,
            path,
            entry: entry.clone(),
        };
        let mut sidebar_dir = String::new();
        match fm.get("sidebar") {
            Some(Value::Str(t)) if t.starts_with('[') => {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(t)
                    && let Some(items) = v.as_array()
                {
                    let vals: Vec<Value> = items.iter().map(json_to_value).collect();
                    page.custom_sidebar = custom_sidebar(&vals);
                }
            }
            Some(Value::Str(t)) => sidebar_dir = t.clone(),
            Some(Value::List(l)) => page.custom_sidebar = custom_sidebar(l),
            Some(Value::Map(m)) => {
                let t = |k: &str| m.get(k).map(Value::to_text).unwrap_or_default();
                page.nav = Some(SidebarNav {
                    label: t("label"),
                    order: m.get("order").and_then(Value::to_int).unwrap_or(0),
                    hidden: m.get("hidden").is_some_and(Value::to_bool),
                    badge: badge_of(m.get("badge")),
                    collapsible: m.get("collapsible").is_some_and(Value::to_bool),
                    default_open: m.get("defaultOpen").is_some_and(Value::to_bool),
                    icon: t("icon"),
                });
            }
            _ => {}
        }
        page.dir = if sidebar_dir.is_empty() {
            page.path
                .rfind('/')
                .filter(|&i| i > 0)
                .map(|i| page.path[..i].to_owned())
                .unwrap_or_default()
        } else {
            sidebar_dir
        };
        match fm.get("toc") {
            Some(Value::Bool(b)) => page.toc_disabled = !b,
            Some(Value::Str(s)) if s.trim().eq_ignore_ascii_case("false") => {
                page.toc_disabled = true
            }
            Some(Value::Map(m)) => {
                if let Some(n) = m.get("minLevel").and_then(Value::to_int) {
                    page.toc_min = n.clamp(1, 6) as u8;
                }
                if let Some(n) = m.get("maxLevel").and_then(Value::to_int) {
                    page.toc_max = n.clamp(1, 6) as u8;
                }
                page.toc_label = m.get("label").map(Value::to_text).unwrap_or_default();
            }
            _ => {}
        }
        if let Some(Value::Map(h)) = fm.get("hero") {
            let t = |k: &str| h.get(k).map(Value::to_text).unwrap_or_default();
            let mut hero = serde_json::Map::new();
            hero.insert("title".into(), t("title").into());
            hero.insert("tagline".into(), t("tagline").into());
            if !t("image").is_empty() {
                hero.insert("image".into(), t("image").into());
            }
            if let Some(actions) = h.get("actions").and_then(Value::as_list) {
                let list: Vec<serde_json::Value> = actions
                    .iter()
                    .filter_map(Value::as_map)
                    .map(|a| {
                        let mut m = serde_json::Map::new();
                        let t = |k: &str| a.get(k).map(Value::to_text).unwrap_or_default();
                        m.insert("text".into(), t("text").into());
                        m.insert("link".into(), t("link").into());
                        if !t("variant").is_empty() {
                            m.insert("variant".into(), t("variant").into());
                        }
                        serde_json::Value::Object(m)
                    })
                    .collect();
                if !list.is_empty() {
                    hero.insert("actions".into(), list.into());
                }
            }
            page.hero = Some(serde_json::Value::Object(hero).to_string());
        }
        if let Some(list) = fm.get("head").and_then(Value::as_list) {
            for item in list {
                let Some(pair) = item.as_list() else { continue };
                let tag = pair.first().map(Value::to_text).unwrap_or_default();
                if tag.is_empty() {
                    continue;
                }
                let attrs = pair
                    .get(1)
                    .and_then(Value::as_map)
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.to_text())).collect())
                    .unwrap_or_default();
                page.head.push((tag, attrs));
            }
        }
        if page.edit_url.is_empty() {
            let rel = entry.path.clone();
            if !opts.edit_link_pattern.is_empty() {
                page.edit_url = opts.edit_link_pattern.replace(":path", &rel);
            } else if !opts.edit_link_base.is_empty() {
                page.edit_url = format!("{}/{rel}", opts.edit_link_base.trim_end_matches('/'));
            }
        }
        page
    }

    /// The page's sidebar directory ("" at the top).
    pub fn dir_name(&self) -> &str {
        &self.dir
    }

    fn effective_order(&self) -> i64 {
        match &self.nav {
            Some(n) if n.order > 0 => n.order,
            _ => self.order,
        }
    }

    /// The page's table of contents.
    fn toc(&self) -> Vec<TocItem> {
        let min = self.toc_min.max(2);
        let max = self.toc_max.max(min).min(6);
        self.entry
            .headings
            .iter()
            .filter(|h| h.level >= min && h.level <= max && !h.id.is_empty())
            .map(|h| TocItem {
                title: h.text.clone(),
                html: toc_inline_html(&h.html),
                id: h.id.clone(),
                depth: h.level,
            })
            .collect()
    }
}

fn json_to_value(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => n
            .as_i64()
            .map(Value::Int)
            .unwrap_or_else(|| Value::Float(n.as_f64().unwrap_or(0.0))),
        serde_json::Value::String(s) => Value::Str(s.clone()),
        serde_json::Value::Array(a) => Value::List(a.iter().map(json_to_value).collect()),
        serde_json::Value::Object(o) => Value::Map(
            o.iter()
                .map(|(k, v)| (k.clone(), json_to_value(v)))
                .collect(),
        ),
    }
}

/// A heading's inner HTML for the TOC: code, emphasis, kbd, sub, sup and
/// strikethrough kept (without attributes), links and other tags
/// dropped, text escaped. Empty when it is plain text.
fn toc_inline_html(s: &str) -> String {
    const ALLOWED: &[&str] = &["code", "em", "strong", "kbd", "sub", "sup", "s", "del"];
    let mut out = String::new();
    let mut marked = false;
    let mut rest = s;
    while !rest.is_empty() {
        match rest.find('<') {
            None => {
                krate_markdown::escape::push_html(
                    &mut out,
                    &krate_markdown::escape::unescape_html(rest),
                );
                break;
            }
            Some(i) => {
                krate_markdown::escape::push_html(
                    &mut out,
                    &krate_markdown::escape::unescape_html(&rest[..i]),
                );
                let Some(end) = rest[i..].find('>') else {
                    break;
                };
                let tag = &rest[i + 1..i + end];
                rest = &rest[i + end + 1..];
                let closing = tag.starts_with('/');
                let name: String = tag
                    .trim_start_matches('/')
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_ascii_lowercase();
                if ALLOWED.contains(&name.as_str()) {
                    marked = true;
                    out.push('<');
                    if closing {
                        out.push('/');
                    }
                    out.push_str(&name);
                    out.push('>');
                }
            }
        }
    }
    if marked { out } else { String::new() }
}

/// Builds the sidebar tree from the pages (sorted in place by directory,
/// order and title).
fn sidebar_tree(pages: &mut [DocPage]) -> Vec<SidebarItem> {
    pages.sort_by(|a, b| {
        a.dir
            .cmp(&b.dir)
            .then_with(|| a.effective_order().cmp(&b.effective_order()))
            .then_with(|| a.title.cmp(&b.title))
    });
    #[derive(Default)]
    struct Dir {
        item: SidebarItem,
        subdirs: BTreeMap<String, Dir>,
        links: Vec<(SidebarItem, i64)>,
        index: Option<usize>,
        idx_page: Option<usize>,
    }
    let mut root = Dir::default();
    for (pi, p) in pages.iter().enumerate() {
        let nav = p.nav.as_ref();
        if nav.is_some_and(|n| n.hidden) {
            continue;
        }
        let mut title = p.title.clone();
        let mut icon = String::new();
        let mut badge = None;
        if let Some(n) = nav {
            if !n.label.is_empty() {
                title = n.label.clone();
            }
            icon = n.icon.clone();
            badge = n.badge.clone();
        }
        let badge = badge.or_else(|| p.badge.clone());
        let link = SidebarItem {
            title,
            url: p.url.clone(),
            icon,
            badge,
            ..Default::default()
        };
        if p.dir.is_empty() {
            root.links.push((link, p.effective_order()));
            continue;
        }
        let mut cur = &mut root;
        for part in p.dir.split('/') {
            cur = cur
                .subdirs
                .entry(part.to_lowercase())
                .or_insert_with(|| Dir {
                    item: SidebarItem {
                        title: path_to_title(part),
                        children: Some(Vec::new()),
                        ..Default::default()
                    },
                    ..Default::default()
                });
        }
        cur.links.push((link, p.effective_order()));
        if p.path == format!("{}/index", p.dir) {
            cur.idx_page = Some(pi);
            cur.index = Some(pi);
        }
    }
    const NO_RANK: i64 = i64::MAX;
    struct Ranked {
        item: SidebarItem,
        rank: i64,
        section: bool,
    }
    fn sort_ranked(es: &mut [Ranked]) {
        es.sort_by(|a, b| {
            a.rank
                .cmp(&b.rank)
                .then_with(|| a.section.cmp(&b.section))
                .then_with(|| {
                    if a.section && b.section {
                        a.item.title.cmp(&b.item.title)
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
        });
    }
    fn flatten(mut d: Dir, pages: &[DocPage]) -> Ranked {
        let mut rank = NO_RANK;
        if let Some(ip) = d.idx_page.map(|i| &pages[i]) {
            let label = ip.nav.as_ref().map(|n| n.label.clone()).unwrap_or_default();
            if !label.is_empty() {
                d.item.title = label;
            } else if ip.title_set && !ip.title.is_empty() {
                d.item.title = ip.title.clone();
            }
            if ip.effective_order() != DEFAULT_ORDER {
                rank = ip.effective_order();
            }
        }
        let mut es: Vec<Ranked> = d
            .links
            .into_iter()
            .map(|(item, rank)| Ranked {
                item,
                rank,
                section: false,
            })
            .collect();
        for (_, sub) in d.subdirs {
            es.push(flatten(sub, pages));
        }
        sort_ranked(&mut es);
        d.item.children = Some(es.into_iter().map(|e| e.item).collect());
        if let Some(ip) = d.index.map(|i| &pages[i]) {
            d.item.index_url = ip.url.clone();
            if let Some(n) = &ip.nav {
                if d.item.icon.is_empty() {
                    d.item.icon = n.icon.clone();
                }
                d.item.collapsible |= n.collapsible;
                d.item.expanded |= n.default_open;
                d.item.badge = n.badge.clone().or_else(|| ip.badge.clone());
            }
        }
        Ranked {
            item: d.item,
            rank,
            section: true,
        }
    }
    let mut top: Vec<Ranked> = root
        .links
        .into_iter()
        .map(|(item, rank)| Ranked {
            item,
            rank,
            section: false,
        })
        .collect();
    for (_, sub) in root.subdirs {
        top.push(flatten(sub, pages));
    }
    sort_ranked(&mut top);
    top.into_iter().map(|e| e.item).collect()
}

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// The sidebar as one page sees it: sections with their index link,
/// the active branch expanded.
fn enrich(items: &[SidebarItem], active: &str) -> Vec<SidebarItem> {
    fn slug(title: &str) -> String {
        title
            .trim()
            .to_lowercase()
            .replace('_', "-")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
            .chars()
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
            .collect()
    }
    fn index_url(item: &SidebarItem) -> String {
        if !item.index_url.is_empty() {
            return item.index_url.clone();
        }
        let s = slug(&item.title);
        for c in item.kids() {
            if c.url.is_empty() || !c.kids().is_empty() {
                continue;
            }
            if c.url.trim_matches('/').rsplit('/').next() == Some(s.as_str()) {
                return c.url.clone();
            }
        }
        String::new()
    }
    fn active_in(item: &SidebarItem, active: &str) -> bool {
        item.active
            || (!item.url.is_empty() && same_url(&item.url, active))
            || item.kids().iter().any(|c| active_in(c, active))
    }
    items
        .iter()
        .map(|item| {
            let mut out = item.clone();
            out.index_url = index_url(item);
            out.collapsible =
                item.collapsible || (!item.kids().is_empty() && !out.index_url.is_empty());
            out.expanded = item.expanded || active_in(item, active);
            if !item.kids().is_empty() {
                let filtered: Vec<SidebarItem> = item
                    .kids()
                    .iter()
                    .filter(|c| {
                        out.index_url.is_empty() || !(c.url == out.index_url && c.kids().is_empty())
                    })
                    .cloned()
                    .collect();
                out.children = Some(enrich(&filtered, active));
            }
            out
        })
        .collect()
}

/// Pages in sidebar order (for previous/next), when the sidebar lists any.
fn sidebar_order(pages: &[DocPage], sections: &[SidebarItem]) -> Vec<usize> {
    let by_url: BTreeMap<String, usize> = pages
        .iter()
        .enumerate()
        .map(|(i, p)| (p.url.trim_end_matches('/').to_owned(), i))
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    fn walk(
        items: &[SidebarItem],
        by_url: &BTreeMap<String, usize>,
        seen: &mut std::collections::BTreeSet<String>,
        out: &mut Vec<usize>,
    ) {
        for it in items {
            for u in [&it.index_url, &it.url] {
                let k = u.trim_end_matches('/').to_owned();
                if u.is_empty() || seen.contains(&k) {
                    continue;
                }
                if let Some(&i) = by_url.get(&k) {
                    seen.insert(k);
                    out.push(i);
                }
            }
            walk(it.kids(), by_url, seen, out);
        }
    }
    walk(sections, &by_url, &mut seen, &mut out);
    out
}

fn breadcrumbs(path: &str, pages: &[DocPage]) -> Vec<Breadcrumb> {
    let norm = normalize_page_path(path);
    if norm.is_empty() {
        return Vec::new();
    }
    let titles: BTreeMap<&str, &str> = pages
        .iter()
        .filter(|p| !p.title.is_empty())
        .map(|p| (normalize_page_path(&p.path), p.title.as_str()))
        .collect();
    let parts: Vec<&str> = norm.split('/').collect();
    let mut out = Vec::new();
    let mut accum = String::new();
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        accum.push('/');
        accum.push_str(part);
        let key = parts[..=i].join("/");
        out.push(Breadcrumb {
            label: titles
                .get(key.as_str())
                .map_or_else(|| path_to_title(part), |t| (*t).to_owned()),
            url: format!("{BASE}{accum}/"),
            is_last: i == parts.len() - 1,
        });
    }
    out
}

/// The rendered page HTML with an anchor link in every heading that has
/// an id.
pub fn inject_heading_anchors(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 256);
    let mut rest = html;
    while let Some(i) = rest.find("<h") {
        out.push_str(&rest[..i]);
        let at = &rest[i..];
        let is_heading = at
            .as_bytes()
            .get(2)
            .is_some_and(|c| (b'1'..=b'6').contains(c));
        let Some(tag_end) = at.find('>') else {
            out.push_str(at);
            return out;
        };
        let open = &at[..=tag_end];
        let id = attr_of(open, "id");
        let close = at[tag_end + 1..].find("</h").map(|c| tag_end + 1 + c);
        match (is_heading, id, close) {
            (true, Some(id), Some(close)) => {
                let content = &at[tag_end + 1..close];
                let text = strip_inline(content);
                let mut open = open.to_owned();
                if attr_of(&open, "aria-label").is_none()
                    && attr_of(&open, "aria-labelledby").is_none()
                {
                    open.pop();
                    let _ = write!(
                        open,
                        " aria-label=\"{}\">",
                        krate_markdown::escape::attr(&text)
                    );
                }
                let _ = write!(
                    out,
                    "{open}{content}<a href=\"#{}\" class=\"heading-anchor\" data-pagefind-ignore aria-label=\"{}\"><span aria-hidden=\"true\">#</span></a>{}",
                    krate_markdown::escape::attr(&id),
                    krate_markdown::escape::attr(&format!("Link to section: {text}")),
                    &at[close..close + 5]
                );
                rest = &at[close + 5..];
            }
            _ => {
                out.push_str("<h");
                rest = &at[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn attr_of(tag: &str, name: &str) -> Option<String> {
    let pat = format!(" {name}=\"");
    let i = tag.find(&pat)? + pat.len();
    let end = tag[i..].find('"')?;
    Some(tag[i..i + end].to_owned())
}

fn strip_inline(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    krate_markdown::escape::unescape_html(out.trim())
}

/// Plain text of HTML: tags removed, a line break at block tags,
/// whitespace collapsed per line.
pub fn strip_html(s: &str) -> String {
    const BLOCK: &[&str] = &[
        "p",
        "br",
        "div",
        "li",
        "ul",
        "ol",
        "tr",
        "td",
        "th",
        "table",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "pre",
        "blockquote",
        "section",
        "article",
        "header",
        "footer",
        "nav",
        "aside",
        "hr",
        "dt",
        "dd",
    ];
    let mut out = String::with_capacity(s.len());
    let mut tag = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let name: String = tag
                    .trim()
                    .trim_start_matches('/')
                    .chars()
                    .take_while(|c| !c.is_whitespace())
                    .collect::<String>()
                    .to_lowercase();
                if BLOCK.contains(&name.as_str()) {
                    out.push('\n');
                }
            }
            c if in_tag => tag.push(c),
            c => out.push(c),
        }
    }
    out.split('\n')
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A page the plugin generates: its module and URL.
#[derive(Clone, Debug)]
pub struct GeneratedPage {
    pub source: PathBuf,
    /// The URL path ("/docs/guides/").
    pub path: String,
    pub root_layout: bool,
}

/// The docs of a build.
#[derive(Debug)]
pub struct DocsSite {
    pub opts: DocsOptions,
    /// Pages in sidebar-tree order.
    pub pages: Vec<DocPage>,
    pub sidebar: Vec<SidebarItem>,
}

/// Where generated page modules are written.
pub fn gen_dir(root: &Path) -> PathBuf {
    krate_diag::paths::native(root.join(".krate/gen"))
}

impl DocsSite {
    /// The docs from rendered entries. Drafts are left out.
    pub fn new(
        opts: DocsOptions,
        entries: &[Arc<Entry>],
        root: &Path,
        git_dates: &BTreeMap<String, String>,
    ) -> Self {
        let mut pages: Vec<DocPage> = entries
            .iter()
            .map(|e| DocPage::from_entry(e.clone(), root, &opts))
            .filter(|p| !p.draft)
            .collect();
        if opts.last_updated {
            for p in &mut pages {
                if p.updated.is_empty()
                    && let Some(d) = git_dates.get(&p.entry.path)
                {
                    p.updated = d.clone();
                }
            }
        }
        let mut sidebar = sidebar_tree(&mut pages);
        match &opts.sidebar {
            Some(Any::String(s)) if s == "none" => sidebar.clear(),
            Some(Any::Array(items)) => {
                let vals: Vec<Value> = items.iter().map(any_value).collect();
                sidebar = custom_sidebar(&vals);
            }
            _ => {}
        }
        DocsSite {
            opts,
            pages,
            sidebar,
        }
    }

    /// The search index (`docs/data/search-index.json`).
    pub fn search_index(&self, base: &str) -> String {
        #[derive(Serialize)]
        struct Item<'a> {
            title: &'a str,
            path: String,
            content: String,
            #[serde(skip_serializing_if = "<[String]>::is_empty")]
            tags: &'a [String],
            #[serde(skip_serializing_if = "<[String]>::is_empty")]
            categories: &'a [String],
        }
        let items: Vec<Item<'_>> = self
            .pages
            .iter()
            .map(|p| {
                let mut text = krate_markdown::escape::unescape_html(&strip_html(&p.entry.html));
                if let Some((i, _)) = text.char_indices().nth(500) {
                    text.truncate(i);
                }
                let mut extra: Vec<String> = Vec::new();
                for t in p.tags.iter().chain(&p.categories) {
                    let t = t.trim();
                    if !t.is_empty() && !extra.iter().any(|e| e == t) {
                        extra.push(t.to_owned());
                    }
                }
                if !extra.is_empty() {
                    text = std::iter::once(text)
                        .chain(extra)
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                Item {
                    title: &p.title,
                    path: format!("{base}{}", p.url),
                    content: text,
                    tags: &p.tags,
                    categories: &p.categories,
                }
            })
            .collect();
        serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
    }

    /// The sidebar (`docs/data/sidebar.json`).
    pub fn sidebar_json(&self) -> String {
        serde_json::to_string(&self.sidebar).unwrap_or_else(|_| "[]".into())
    }

    /// The search module (`docs/search/search.<hash>.js`) and its URL.
    pub fn search_script(&self, base: &str) -> (String, String) {
        let engine = match self.opts.search.engine.as_str() {
            // Pagefind indexes the built pages; JSON is the module's
            // fallback when its bundle is missing.
            "pagefind" => "pagefind",
            _ => "json",
        };
        let js = include_str!("../assets/docs/search.js")
            .replace(
                "var MAX_RESULTS = 8;",
                &format!("var MAX_RESULTS = {};", self.opts.search.max_results.max(1)),
            )
            .replace(
                "var ENGINE = \"docfind\";",
                &format!("var ENGINE = {};", json(engine)),
            )
            .replace(
                "var SEARCH_BASE = \"/docs/search/\";",
                &format!(
                    "var SEARCH_BASE = {};",
                    json(&format!("{base}/docs/search/"))
                ),
            )
            .replace(
                "var INDEX_JSON = \"/docs/data/search-index.json\";",
                &format!(
                    "var INDEX_JSON = {};",
                    json(&format!("{base}/docs/data/search-index.json"))
                ),
            )
            .replace(
                "var BASE_PATH = \"\";",
                &format!("var BASE_PATH = {};", json(base)),
            )
            .replace(
                "var PAGE_FIND_BASE = \"/pagefind/\";",
                &format!(
                    "var PAGE_FIND_BASE = {};",
                    json(&format!("{base}/pagefind/"))
                ),
            );
        let hash = blake3::hash(js.as_bytes()).to_hex();
        let name = format!("search.{}.js", &hash[..8]);
        let url = format!("{base}/docs/search/{name}");
        (js, url)
    }

    /// The search stylesheet.
    pub fn search_css() -> &'static str {
        include_str!("../assets/docs/search.css")
    }

    /// Writes one page module per docs page under `.krate/gen/docs`.
    pub fn generate(&self, cx: &GenContext<'_>) -> std::io::Result<Vec<GeneratedPage>> {
        let gen_root = gen_dir(cx.root);
        let order = {
            let o = sidebar_order(&self.pages, &self.sidebar);
            if o.is_empty() {
                (0..self.pages.len()).collect()
            } else {
                o
            }
        };
        let pos: BTreeMap<usize, usize> = order.iter().enumerate().map(|(k, &i)| (i, k)).collect();
        let mut out = Vec::new();
        for (i, page) in self.pages.iter().enumerate() {
            let prev = pos
                .get(&i)
                .and_then(|&k| k.checked_sub(1))
                .map(|k| &self.pages[order[k]]);
            let next = pos
                .get(&i)
                .and_then(|&k| order.get(k + 1))
                .map(|&j| &self.pages[j]);
            let route = match normalize_page_path(&page.path) {
                "" => "docs".to_owned(),
                p => format!("docs/{p}"),
            };
            let file = krate_diag::paths::native(gen_root.join(format!("{route}.tsx")));
            let src = self.page_module(page, prev, next, &file, cx);
            if std::fs::read_to_string(&file).ok().as_deref() != Some(src.as_str()) {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                crate::precompress::write_atomic(&file, src.as_bytes())?;
            }
            out.push(GeneratedPage {
                source: file,
                path: page.url.clone(),
                root_layout: self.opts.root_layout,
            });
        }
        // A page per tag and per category, listing its pages.
        for page in self.taxonomy_pages() {
            let file = krate_diag::paths::native(gen_root.join(format!("docs/{}.tsx", page.path)));
            let src = self.page_module(&page, None, None, &file, cx);
            if std::fs::read_to_string(&file).ok().as_deref() != Some(src.as_str()) {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                crate::precompress::write_atomic(&file, src.as_bytes())?;
            }
            out.push(GeneratedPage {
                source: file,
                path: page.url.clone(),
                root_layout: self.opts.root_layout,
            });
        }
        Ok(out)
    }

    /// The tag and category pages: `tags/<slug>` and `categories/<slug>`.
    fn taxonomy_pages(&self) -> Vec<DocPage> {
        let mut out = Vec::new();
        for (kind, title, describe) in [
            ("tags", "Tag: ", "Documentation pages tagged "),
            ("categories", "Category: ", "Documentation pages in the "),
        ] {
            let mut groups: BTreeMap<String, (&str, Vec<&DocPage>)> = BTreeMap::new();
            for p in &self.pages {
                let names = if kind == "tags" {
                    &p.tags
                } else {
                    &p.categories
                };
                for n in names {
                    let (_, pages) = groups.entry(slug(n)).or_insert_with(|| (n, Vec::new()));
                    if pages.last().is_none_or(|last| last.url != p.url) {
                        pages.push(p);
                    }
                }
            }
            for (segment, (name, mut pages)) in groups {
                pages.sort_by(|a, b| a.title.cmp(&b.title));
                let rel = format!("{kind}/{segment}");
                let page_title = format!("{title}{name}");
                let mut html = format!(
                    "<h1>{}</h1>\n<ul class=\"taxonomy-list\">\n",
                    krate_markdown::escape::html(&page_title)
                );
                for p in pages {
                    html.push_str(&format!(
                        "<li><a href=\"{}\">{}</a></li>\n",
                        krate_markdown::escape::attr(&p.url),
                        krate_markdown::escape::html(&p.title)
                    ));
                }
                html.push_str("</ul>");
                let description = if kind == "tags" {
                    format!("{describe}{name}.")
                } else {
                    format!("{describe}{name} category.")
                };
                let doc = krate_markdown::Document {
                    segments: vec![Segment::Html(html.clone())],
                    ..Default::default()
                };
                let entry = Arc::new(Entry {
                    slug: rel.clone(),
                    path: String::new(),
                    data: Default::default(),
                    body: String::new(),
                    html,
                    headings: Vec::new(),
                    inputs: Vec::new(),
                    doc: Arc::new(doc),
                });
                let mut page = DocPage::from_entry(entry, Path::new(""), &DocsOptions::default());
                page.title = page_title;
                page.description = description;
                page.url = format!("{BASE}/{rel}/");
                page.synthetic = true;
                page.edit_url.clear();
                out.push(page);
            }
        }
        out
    }

    fn page_module(
        &self,
        page: &DocPage,
        prev: Option<&DocPage>,
        next: Option<&DocPage>,
        file: &Path,
        cx: &GenContext<'_>,
    ) -> String {
        let opts = &self.opts;
        let gen_dir = file.parent().unwrap_or(cx.root);
        let doc = &page.entry.doc;
        let mut s = String::from("// Auto-generated by the krate docs plugin\n");
        let src_dir = page.source.parent().unwrap_or(cx.root);
        for stmt in &doc.esm {
            s.push_str(&relocate_imports(stmt, src_dir, gen_dir));
            s.push('\n');
        }
        let references = |id: &str| {
            doc.segments
                .iter()
                .any(|seg| matches!(seg, Segment::Jsx { jsx, .. } if jsx.contains(id)))
        };
        if references("frontmatter") {
            let fm = doc.frontmatter.clone().unwrap_or_default();
            let _ = writeln!(s, "const frontmatter = {};", Value::Map(fm).to_json());
        }
        let mut imports: Vec<&str> = Vec::new();
        if doc
            .segments
            .iter()
            .any(|seg| matches!(seg, Segment::Code { .. }))
        {
            imports.push("Code");
        }
        if doc
            .segments
            .iter()
            .any(|seg| matches!(seg, Segment::Aside { .. }))
        {
            imports.push("Aside");
        }
        for c in directive_components(&doc.body) {
            if !imports.contains(&c) {
                imports.push(c);
            }
        }
        for name in imports {
            if krate_markdown::mdx::esm_declares(&doc.esm, name) {
                continue;
            }
            let from = match name {
                "Code" => "@krate/components/code",
                "Aside" => "@krate/components/aside",
                _ => "@krate/components",
            };
            let _ = writeln!(s, "import {{ {name} }} from \"{from}\";");
        }
        if let Some(theme) = &opts.theme {
            let spec = if Path::new(&theme.module).is_absolute() {
                crate::site::relative(gen_dir, Path::new(&theme.module))
            } else if theme.module.starts_with('.') {
                crate::site::relative(gen_dir, &cx.root.join(&theme.module))
            } else {
                theme.module.clone()
            };
            let spec = if spec.starts_with('.')
                || spec.starts_with('/')
                || !Path::new(&theme.module).is_absolute() && !theme.module.starts_with('.')
            {
                spec
            } else {
                format!("./{spec}")
            };
            let _ = writeln!(s, "import DocsLayout from {};", json(&spec));
        }
        s.push('\n');

        // The HTML of each Markdown segment, with heading anchors.
        let mut seg_html: Vec<String> = doc
            .segments
            .iter()
            .map(|seg| match seg {
                Segment::Html(h) => {
                    let h = match cx.transform {
                        Some(t) if !h.is_empty() => t(page, h.clone()),
                        _ => h.clone(),
                    };
                    if cx.heading_anchors {
                        inject_heading_anchors(&h)
                    } else {
                        h
                    }
                }
                _ => String::new(),
            })
            .collect();
        let mut title_html = String::new();
        if opts.title_slot
            && page.template != "hero"
            && let Some(first) = seg_html.first_mut()
            && matches!(doc.segments.first(), Some(Segment::Html(_)))
            && let Some((t, rest)) = split_leading_title(first)
        {
            title_html = t;
            *first = rest;
        }

        let toc = if opts.toc && !page.synthetic {
            page.toc()
        } else {
            Vec::new()
        };
        let crumbs = if opts.breadcrumbs && !page.synthetic {
            breadcrumbs(&page.path, &self.pages)
        } else {
            Vec::new()
        };
        let sidebar_items = if page.custom_sidebar.is_empty() {
            enrich(&self.sidebar, &page.url)
        } else {
            enrich(&page.custom_sidebar, &page.url)
        };
        s.push_str("export default function DocPage() {\n  const docsProps = {\n");
        let mut prop = |k: &str, v: String| {
            let _ = writeln!(s, "    {k}: {v},");
        };
        prop("pageTitle", json(&page.title));
        prop("siteTitle", json(&opts.title));
        if !opts.search.placeholder.is_empty() || !opts.search.hotkey.is_empty() {
            prop(
                "search",
                serde_json::json!({"hotkey": opts.search.hotkey, "placeholder": opts.search.placeholder}).to_string(),
            );
        }
        prop("sidebarItems", to_json(&sidebar_items));
        prop("tocItems", to_json(&toc));
        prop("breadcrumbs", to_json(&crumbs));
        if !title_html.is_empty() {
            prop("titleHTML", json(&title_html));
        }
        if !page.description.is_empty() {
            prop("description", json(&page.description));
        }
        prop("template", json(&page.template));
        if let Some(h) = &page.hero {
            prop("hero", h.clone());
        }
        if page.toc_disabled {
            prop("tocHidden", "true".into());
        }
        if !page.toc_label.is_empty() {
            prop("tocLabel", json(&page.toc_label));
        }
        if !page.edit_url.is_empty() {
            prop("editUrl", json(&page.edit_url));
        }
        if opts.page_markdown
            && !page.synthetic
            && !crate::page_markdown::is_protected(cx.protected, &page.url)
        {
            let file = crate::page_markdown::file(page);
            prop("markdownUrl", json(&format!("{}/{file}", cx.base_path)));
        }
        if !page.tags.is_empty() {
            prop("tags", to_json(&page.tags));
            let links: Vec<serde_json::Value> = page
                .tags
                .iter()
                .map(|t| serde_json::json!({"name": t, "url": format!("{BASE}/tags/{}/", crate::docs::slug(t))}))
                .collect();
            prop("tagLinks", to_json(&links));
        }
        if !page.categories.is_empty() {
            prop("categories", to_json(&page.categories));
            let links: Vec<serde_json::Value> = page
                .categories
                .iter()
                .map(|t| serde_json::json!({"name": t, "url": format!("{BASE}/categories/{}/", crate::docs::slug(t))}))
                .collect();
            prop("categoryLinks", to_json(&links));
        }
        if !page.date.is_empty() {
            prop("date", json(&page.date));
        }
        if !page.updated.is_empty() {
            prop("lastUpdated", json(&page.updated));
        }
        if opts.pagination && !page.synthetic {
            let resolve =
                |o: &Option<NavOverride>, auto: Option<&DocPage>| -> Option<(String, String)> {
                    match o {
                        Some(o) if o.disabled => None,
                        Some(o) => {
                            let (t, l) = auto
                                .map(|p| (p.title.clone(), p.url.clone()))
                                .unwrap_or_default();
                            let t = if o.text.is_empty() { t } else { o.text.clone() };
                            let l = if o.link.is_empty() { l } else { o.link.clone() };
                            (!l.is_empty()).then_some((t, l))
                        }
                        None => auto.map(|p| (p.title.clone(), p.url.clone())),
                    }
                };
            if let Some((t, l)) = resolve(&page.prev, prev) {
                prop("prevTitle", json(&t));
                prop("prevLink", json(&l));
            }
            if let Some((t, l)) = resolve(&page.next, next) {
                prop("nextTitle", json(&t));
                prop("nextLink", json(&l));
            }
        }
        let links: Vec<serde_json::Value> = opts
            .links
            .iter()
            .map(|l| {
                let name = if l.name.is_empty() {
                    label_from_icon(&l.icon)
                } else {
                    l.name.clone()
                };
                serde_json::json!({"icon": l.icon, "url": l.url, "name": name})
            })
            .collect();
        prop("socialLinks", to_json(&links));
        prop("currentPath", json(normalize_page_path(&page.path)));
        prop("routeBase", json(BASE));
        let storage_key = opts
            .theme_options
            .as_ref()
            .and_then(Any::as_object)
            .and_then(|o| o.get("themeStorageKey"))
            .and_then(Any::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("theme")
            .to_owned();
        let mode = match opts.default_theme.as_str() {
            "light" | "dark" => opts.default_theme.as_str(),
            _ => "system",
        };
        prop(
            "colorMode",
            serde_json::json!({"default": mode, "prePaint": opts.theme_script, "storageKey": storage_key}).to_string(),
        );
        if let Some(o) = &opts.theme_options
            && o.as_object().is_some_and(|m| !m.is_empty())
        {
            prop("options", crate::site::any_to_json(o).to_string());
        }
        s.push_str("  };\n  return (\n    <>\n      <Head>\n");
        if let Some(url) = &cx.search_url {
            let _ = writeln!(
                s,
                "        <meta name=\"krate-search-src\" content={{{}}} />",
                json(url)
            );
        }
        if !page.description.is_empty() {
            let d = json(&page.description);
            let _ = writeln!(s, "        <meta name=\"description\" content={{{d}}} />");
            let _ = writeln!(
                s,
                "        <meta property=\"og:description\" content={{{d}}} />"
            );
        }
        s.push_str(&head_extras(page, opts, cx));
        for (tag, attrs) in &page.head {
            s.push_str("        <");
            s.push_str(tag);
            let mut content = String::new();
            for (k, v) in attrs {
                if k == "content" && !matches!(tag.as_str(), "meta" | "link" | "base") {
                    content = v.clone();
                    continue;
                }
                let _ = write!(s, " {k}={{{}}}", json(v));
            }
            if matches!(tag.as_str(), "meta" | "link" | "base") || content.is_empty() {
                s.push_str(" />\n");
            } else {
                let _ = writeln!(s, ">{{{}}}</{tag}>", json(&content));
            }
        }
        if opts.theme_script {
            let script = format!(
                "(function(){{try{{var k={};var s=localStorage.getItem(k);if(s!=='dark'&&s!=='light'){{s={};}}document.documentElement.setAttribute('data-theme',s);}}catch(e){{}}}})();",
                json(&storage_key),
                match mode {
                    "light" | "dark" => format!("'{mode}'"),
                    _ => "window.matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light'"
                        .into(),
                }
            );
            let _ = writeln!(
                s,
                "        <script data-krate-once=\"theme-prepaint\">{{`{}`}}</script>",
                krate_markdown::escape::template_literal(&script)
            );
        }
        s.push_str("      </Head>\n");
        let open = if opts.theme.is_some() {
            "      <DocsLayout {...docsProps} >"
        } else {
            "      <main>"
        };
        s.push_str(open);
        // A page from a Markdown file keeps each HTML segment in its own
        // element, also when it is the only one, so every docs page has the
        // same structure under .md-content; a generated page has one block.
        if page.synthetic || doc.segments.is_empty() {
            let _ = write!(
                s,
                "<div class=\"md-content\" data-pagefind-body dangerouslySetInnerHTML={{{{__html: `{}`}}}} />",
                krate_markdown::escape::template_literal(
                    seg_html.first().map_or("", String::as_str)
                )
            );
        } else {
            s.push_str("\n      <div class=\"md-content\" data-pagefind-body>\n");
            for (i, seg) in doc.segments.iter().enumerate() {
                match seg {
                    // A segment left empty (its title moved to the slot)
                    // writes nothing.
                    Segment::Html(_) if seg_html[i].is_empty() => {}
                    Segment::Html(_) => {
                        let _ = writeln!(
                            s,
                            "        {}",
                            krate_markdown::mdx::inner_html_div(&seg_html[i])
                        );
                    }
                    Segment::Jsx { jsx, .. } => {
                        let _ = writeln!(s, "        {jsx}");
                    }
                    Segment::Code { lang, meta, code } => {
                        let _ = writeln!(
                            s,
                            "        {}",
                            krate_markdown::mdx::code_jsx(lang, meta, code)
                        );
                    }
                    Segment::Aside { kind, title, html } => {
                        let _ = writeln!(
                            s,
                            "        {}",
                            krate_markdown::mdx::aside_jsx(kind, title, html)
                        );
                    }
                }
            }
            s.push_str("      </div>\n");
        }
        s.push_str(if opts.theme.is_some() {
            "      </DocsLayout>\n"
        } else {
            "      </main>\n"
        });
        s.push_str("    </>\n  );\n}\n");
        s
    }
}

/// Rewrites a docs page's rendered Markdown (the `markdown.plugins`).
pub type HtmlTransform<'c> = &'c (dyn Fn(&DocPage, String) -> String + Sync);

/// What page modules are generated with.
pub struct GenContext<'c> {
    pub root: &'c Path,
    pub heading_anchors: bool,
    /// The search module's URL, when search is on.
    pub search_url: Option<String>,
    /// The site's origin (`site.url` or `seo.baseUrl`), for JSON-LD.
    pub origin: String,
    pub base_path: String,
    /// The `auth.protect` patterns.
    pub protected: &'c [String],
    /// Feed links (`href`, type, title) when the feed plugin is on.
    pub feeds: Vec<(String, String, String)>,
    pub math: bool,
    pub mermaid: bool,
    /// Applied to each Markdown segment before heading anchors.
    pub transform: Option<HtmlTransform<'c>>,
}

impl std::fmt::Debug for GenContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenContext")
            .field("root", &self.root)
            .field("base_path", &self.base_path)
            .field("transform", &self.transform.is_some())
            .finish_non_exhaustive()
    }
}

fn head_extras(page: &DocPage, opts: &DocsOptions, cx: &GenContext<'_>) -> String {
    let mut s = String::new();
    let html = &page.entry.html;
    if cx.math && html.contains("krate-math") {
        let _ = writeln!(
            s,
            "        <link rel=\"stylesheet\" href=\"{KATEX}/katex.min.css\" data-krate-katex=\"\" />"
        );
        let _ = writeln!(
            s,
            "        <script>{{`{}`}}</script>",
            krate_markdown::escape::template_literal(&katex_loader())
        );
    }
    if cx.mermaid && html.contains("class=\"mermaid\"") {
        let _ = writeln!(
            s,
            "        <script type=\"module\">{{`{}`}}</script>",
            krate_markdown::escape::template_literal(&mermaid_loader())
        );
    }
    for (href, ty, title) in &cx.feeds {
        let _ = writeln!(
            s,
            "        <link rel=\"alternate\" href={{{}}} type={{{}}} title={{{}}} />",
            json(href),
            json(ty),
            json(title)
        );
    }
    if !cx.origin.is_empty() && !page.title.is_empty() {
        let ty = match page.template.to_lowercase().as_str() {
            "blog" | "post" => "BlogPosting",
            _ => "TechArticle",
        };
        let mut ld = serde_json::Map::new();
        ld.insert("@context".into(), "https://schema.org".into());
        ld.insert("@type".into(), ty.into());
        ld.insert("headline".into(), page.title.clone().into());
        ld.insert(
            "url".into(),
            format!(
                "{}{}{}",
                cx.origin.trim_end_matches('/'),
                cx.base_path,
                page.url
            )
            .into(),
        );
        if !page.description.is_empty() {
            ld.insert("description".into(), page.description.clone().into());
        }
        if !page.date.is_empty() {
            ld.insert("datePublished".into(), rfc3339(&page.date).into());
        }
        if !page.updated.is_empty() {
            ld.insert("dateModified".into(), rfc3339(&page.updated).into());
        }
        if !page.keywords.is_empty() {
            ld.insert("keywords".into(), page.keywords.join(", ").into());
        }
        if !opts.title.is_empty() {
            ld.insert(
                "publisher".into(),
                serde_json::json!({"@type": "Organization", "name": opts.title}),
            );
        }
        // Keys in a stable order.
        let sorted: BTreeMap<String, serde_json::Value> = ld.into_iter().collect();
        let _ = writeln!(
            s,
            "        <script type=\"application/ld+json\">{{`{}`}}</script>",
            krate_markdown::escape::template_literal(
                &serde_json::to_string(&sorted).unwrap_or_default()
            )
        );
    }
    s
}

const KATEX: &str = "https://cdn.jsdelivr.net/npm/katex@0.16.11/dist";
const MERMAID: &str = "https://cdn.jsdelivr.net/npm/mermaid@11.17.2/dist/mermaid.esm.min.mjs";

fn katex_loader() -> String {
    format!(
        "var __krateKatexP;function __krateAdd(tag,attrs){{return new Promise(function(res,rej){{var e=document.createElement(tag);for(var k in attrs){{e[k]=attrs[k];}}e.onload=res;e.onerror=rej;document.head.appendChild(e);}});}}function __krateMathRun(){{if(!document.querySelector('.krate-math')){{return;}}if(!__krateKatexP){{var b='{KATEX}';var css=document.querySelector('link[data-krate-katex]')?Promise.resolve():__krateAdd('link',{{rel:'stylesheet',href:b+'/katex.min.css'}});__krateKatexP=Promise.all([css,__krateAdd('script',{{src:b+'/katex.min.js'}})]).then(function(){{return __krateAdd('script',{{src:b+'/contrib/auto-render.min.js'}});}});}}__krateKatexP.then(function(){{if(window.renderMathInElement){{renderMathInElement(document.body,{{delimiters:[{{left:'$$',right:'$$',display:true}},{{left:'$',right:'$',display:false}}],ignoredTags:['pre','code','script','style'],throwOnError:false}});}}}}).catch(function(){{__krateKatexP=null;}});}}if(document.readyState!=='loading'){{__krateMathRun();}}else{{document.addEventListener('DOMContentLoaded',__krateMathRun);}}window.addEventListener('krate:navigate',function(){{setTimeout(__krateMathRun,60);}});"
    )
}

fn mermaid_loader() -> String {
    format!(
        "var __krateMermaidP;function __krateTheme(){{return document.documentElement.getAttribute('data-theme')==='dark'?'dark':'neutral';}}var __krateThemeSeen=__krateTheme();function __krateMermaidRun(){{if(!document.querySelector('.mermaid')){{return;}}document.querySelectorAll('.mermaid').forEach(function(el){{if(!el.getAttribute('data-src')){{el.setAttribute('data-src',el.textContent);}}}});document.querySelectorAll('.mermaid').forEach(function(el){{if(el.getAttribute('data-processed')){{el.removeAttribute('data-processed');var s=el.getAttribute('data-src');if(s!=null){{el.textContent=s;}}}}}});if(!__krateMermaidP){{__krateMermaidP=import('{MERMAID}').then(function(m){{return m.default;}});}}__krateMermaidP.then(function(mermaid){{mermaid.initialize({{startOnLoad:false,theme:__krateTheme()}});var __p=mermaid.run({{querySelector:'.mermaid'}});if(__p&&__p.catch){{__p.catch(function(){{}});}}}}).catch(function(){{__krateMermaidP=null;}});}}if(document.readyState!=='loading'){{__krateMermaidRun();}}else{{document.addEventListener('DOMContentLoaded',__krateMermaidRun);}}window.addEventListener('krate:navigate',function(){{setTimeout(__krateMermaidRun,60);}});new MutationObserver(function(){{var t=__krateTheme();if(t===__krateThemeSeen){{return;}}__krateThemeSeen=t;__krateMermaidRun();}}).observe(document.documentElement,{{attributes:true,attributeFilter:['data-theme']}});"
    )
}

/// A date as RFC 3339: `2026-01-03` is midnight UTC.
pub fn rfc3339(s: &str) -> String {
    let s = s.trim();
    if s.len() == 10 && s.as_bytes().get(4) == Some(&b'-') {
        return format!("{s}T00:00:00Z");
    }
    s.to_owned()
}

/// A tag's URL segment.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    if out.is_empty() {
        return format!(
            "group-{}",
            &blake3::hash(s.trim().as_bytes()).to_hex()[..16]
        );
    }
    out.trim_matches('-').to_owned()
}

fn label_from_icon(icon: &str) -> String {
    let name = icon.rsplit(':').next().unwrap_or(icon);
    let mut c = name.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// The leading `<h1>` of rendered HTML and the rest.
fn split_leading_title(html: &str) -> Option<(String, String)> {
    let t = html.trim_start();
    if !t.starts_with("<h1") {
        return None;
    }
    let end = t.find("</h1>")? + 5;
    Some((t[..end].to_owned(), t[end..].trim_start().to_owned()))
}

/// The components a document's container directives use.
fn directive_components(body: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    for line in body.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix(":::").map(str::trim_start) else {
            continue;
        };
        let names: &[&'static str] = if rest.starts_with("card") {
            &["Card"]
        } else if rest.starts_with("steps") {
            &["Steps", "Step"]
        } else if rest.starts_with("tabs") {
            &["Tabs", "TabsList", "TabsTrigger", "TabsContent"]
        } else if rest.starts_with("code-group") {
            &["Tabs", "TabsList", "TabsTrigger", "TabsContent", "Code"]
        } else {
            &[]
        };
        for n in names {
            if !out.contains(n) {
                out.push(*n);
            }
        }
    }
    out.sort_unstable();
    out
}

/// Relative import specifiers of an ESM statement, re-pointed from `from`
/// (the document's directory) to `to` (the generated module's).
fn relocate_imports(stmt: &str, from: &Path, to: &Path) -> String {
    let mut out = String::with_capacity(stmt.len());
    let mut rest = stmt;
    while let Some(i) = rest.find(['"', '\'']) {
        let q = rest.as_bytes()[i] as char;
        out.push_str(&rest[..=i]);
        let after = &rest[i + 1..];
        let Some(end) = after.find(q) else {
            out.push_str(after);
            return out;
        };
        let spec = &after[..end];
        if spec.starts_with("./") || spec.starts_with("../") {
            let target = from.join(spec);
            let mut rel = crate::site::relative(to, &target);
            if !rel.starts_with('.') {
                rel = format!("./{rel}");
            }
            out.push_str(&rel);
        } else {
            out.push_str(spec);
        }
        out.push(q);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn json(s: &str) -> String {
    krate_markdown::frontmatter::json_string(s)
}

fn to_json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

fn any_value(a: &Any) -> Value {
    match a {
        Any::Null => Value::Null,
        Any::Bool(b) => Value::Bool(*b),
        Any::Number(n) => Value::Float(*n),
        Any::String(s) => Value::Str(s.clone()),
        Any::Array(items) => Value::List(items.iter().map(any_value).collect()),
        Any::Object(m) => Value::Map(m.iter().map(|(k, v)| (k.clone(), any_value(v))).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taxonomy_merges_colliding_slugs_and_hashes_empty_ones() {
        let pages = ["one", "two"]
            .into_iter()
            .map(|name| {
                let entry = Arc::new(Entry {
                    slug: name.into(),
                    path: format!("{name}.md"),
                    data: Default::default(),
                    body: String::new(),
                    html: String::new(),
                    headings: Vec::new(),
                    inputs: Vec::new(),
                    doc: Arc::new(krate_markdown::Document::default()),
                });
                let mut page = DocPage::from_entry(entry, Path::new(""), &DocsOptions::default());
                page.tags = if name == "one" {
                    vec!["C++".into(), "C#".into()]
                } else {
                    vec!["C#".into()]
                };
                page.categories = vec!["日本語".into(), "中文".into()];
                page
            })
            .collect();
        let site = DocsSite {
            opts: DocsOptions::default(),
            pages,
            sidebar: Vec::new(),
        };
        let groups = site.taxonomy_pages();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].title, "Tag: C++");
        assert_eq!(groups[0].url, "/docs/tags/c/");
        assert_eq!(groups[0].entry.html.matches("<li>").count(), 2);
        assert_ne!(groups[1].url, groups[2].url);
        for name in ["日本語", "中文"] {
            assert!(!slug(name).is_empty());
            assert!(
                groups
                    .iter()
                    .any(|g| g.url == format!("/docs/categories/{}/", slug(name)))
            );
        }
    }

    #[test]
    fn anchors_and_plain_text() {
        let h = inject_heading_anchors("<h2 id=\"a-b\">A <code>b</code></h2>\n<p>x</p>");
        assert_eq!(
            h,
            "<h2 id=\"a-b\" aria-label=\"A b\">A <code>b</code><a href=\"#a-b\" class=\"heading-anchor\" data-pagefind-ignore aria-label=\"Link to section: A b\"><span aria-hidden=\"true\">#</span></a></h2>\n<p>x</p>"
        );
        assert_eq!(strip_html("<p>a  b</p><ul><li>c</li></ul>"), "a b\nc");
        assert_eq!(
            toc_inline_html("A <code>x</code> <a href=\"#\">y</a>"),
            "A <code>x</code> y"
        );
        assert_eq!(toc_inline_html("plain"), "");
    }

    #[test]
    fn urls_and_crumbs() {
        assert_eq!(page_url("index"), "/docs/");
        assert_eq!(page_url("guides/index"), "/docs/guides/");
        assert_eq!(page_url("guides/advanced"), "/docs/guides/advanced/");
        assert_eq!(rfc3339("2026-01-03"), "2026-01-03T00:00:00Z");
        assert_eq!(
            relocate_imports(
                "import X from './x';",
                Path::new("/p/src/content/docs"),
                Path::new("/p/.krate/gen/docs")
            ),
            "import X from '../../../src/content/docs/x';"
        );
    }
}
