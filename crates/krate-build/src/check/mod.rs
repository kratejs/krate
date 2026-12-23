//! Quality gates (Go: internal/check): accessibility, SEO and performance
//! rules over each page's final HTML and weights, the site-wide duplicate
//! title and description rule, and custom rules written in JS/TS run in
//! embedded QuickJS. `krate check` and a build with `checks` configured
//! share them.

mod custom;
pub mod rules;
pub mod site;

pub use site::site_rel;

use std::fmt::Write as _;

use krate_config::checks::{CheckConfig, Severity};
use rayon::prelude::*;
use serde::Serialize;

use rules::Doc;

/// The page a rule sees.
#[derive(Debug, Clone, Default)]
pub struct Page {
    /// The URL path ("/" for the root).
    pub route: String,
    /// The source file relative to the project root.
    pub source: String,
    /// The document as written to disk.
    pub html: String,
    /// All client JS the route loads, in bytes.
    pub js_bytes: i64,
    /// The route's own hydration script.
    pub hydration_bytes: i64,
    /// Island chunks the route loads.
    pub island_bytes: i64,
    /// Linked stylesheets.
    pub css_bytes: i64,
}

/// One violation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub rule: String,
    pub category: String,
    #[serde(serialize_with = "severity_number")]
    pub severity: Severity,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub route: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub line: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub col: i64,
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// Go marshals check.Severity as its number.
fn severity_number<S: serde::Serializer>(s: &Severity, ser: S) -> Result<S::Ok, S::Error> {
    ser.serialize_u8(match s {
        Severity::Off => 0,
        Severity::Warning => 1,
        Severity::Error => 2,
    })
}

type RuleFn = fn(&Doc, &Page, &CheckConfig) -> Vec<Finding>;

/// The built-in rules: id, category, default severity.
const RULES: &[(&str, &str, Severity, RuleFn)] = &[
    ("a11y/img-alt", "a11y", Severity::Error, rules::img_alt),
    (
        "a11y/heading-order",
        "a11y",
        Severity::Warning,
        rules::heading_order,
    ),
    (
        "a11y/accessible-name",
        "a11y",
        Severity::Warning,
        rules::accessible_name,
    ),
    (
        "a11y/duplicate-id",
        "a11y",
        Severity::Warning,
        rules::duplicate_id,
    ),
    ("a11y/landmark", "a11y", Severity::Warning, rules::landmark),
    (
        "a11y/form-label",
        "a11y",
        Severity::Warning,
        rules::form_label,
    ),
    (
        "a11y/tabindex",
        "a11y",
        Severity::Warning,
        rules::positive_tabindex,
    ),
    (
        "a11y/aria-role",
        "a11y",
        Severity::Warning,
        rules::aria_role,
    ),
    (
        "a11y/color-contrast",
        "a11y",
        Severity::Warning,
        rules::color_contrast,
    ),
    (
        "a11y/broken-anchor",
        "a11y",
        Severity::Warning,
        rules::broken_anchor,
    ),
    ("seo/title", "seo", Severity::Error, rules::title),
    (
        "seo/description",
        "seo",
        Severity::Warning,
        rules::description,
    ),
    ("seo/canonical", "seo", Severity::Warning, rules::canonical),
    ("seo/og", "seo", Severity::Warning, rules::open_graph),
    ("seo/og-image", "seo", Severity::Warning, rules::og_image),
    ("seo/lang", "seo", Severity::Warning, rules::lang),
    (
        "seo/broken-link",
        "seo",
        Severity::Warning,
        rules::broken_link,
    ),
    ("seo/duplicate-meta", "seo", Severity::Warning, rules::none),
    (
        "perf/js-budget",
        "perf",
        Severity::Warning,
        rules::js_budget,
    ),
    (
        "perf/hydration-budget",
        "perf",
        Severity::Warning,
        rules::hydration_budget,
    ),
    (
        "perf/island-budget",
        "perf",
        Severity::Warning,
        rules::island_budget,
    ),
    (
        "perf/route-budget",
        "perf",
        Severity::Warning,
        rules::route_budget,
    ),
    (
        "perf/image-dims",
        "perf",
        Severity::Warning,
        rules::image_dims,
    ),
];

/// Every built-in rule id, sorted.
pub fn known_rule_ids() -> Vec<&'static str> {
    let mut ids: Vec<&str> = RULES.iter().map(|r| r.0).collect();
    ids.sort_unstable();
    ids
}

/// The page region of a route rendered on every request: its build-time
/// document is only a shell.
const EMPTY_PAGE_REGIONS: &[&str] = &[
    "<!--suspense:page--><!--/suspense:page-->",
    "<!--krate:hole:page--><!--/krate:hole:page-->",
];

fn is_request_shell(html: &str) -> bool {
    EMPTY_PAGE_REGIONS.iter().any(|m| html.contains(m))
}

/// Whether a rule reads page content rather than asset weight.
fn lints_content(id: &str, category: &str) -> bool {
    category == "a11y" || category == "seo" || id == "perf/image-dims"
}

/// The route set the broken-link rule knows: each route with and without
/// its trailing slash.
pub fn route_set(pages: &[Page]) -> std::collections::BTreeSet<String> {
    let mut set = std::collections::BTreeSet::new();
    for p in pages {
        let r = if p.route.is_empty() { "/" } else { &p.route };
        let trimmed = r.strip_suffix('/').unwrap_or(r);
        set.insert(r.to_owned());
        set.insert(trimmed.to_owned());
        set.insert(format!("{trimmed}/"));
    }
    set
}

/// Runs every enabled rule over every page (pages in parallel), then the
/// site-wide and custom rules. Findings are ordered by route, severity
/// (errors first), rule and message.
pub fn run(cfg: &CheckConfig, pages: &mut [Page]) -> Result<Vec<Finding>, String> {
    if !cfg.active {
        return Ok(Vec::new());
    }
    for p in pages.iter_mut() {
        if p.route.is_empty() {
            p.route = "/".into();
        }
    }
    // A parsed document is not Send: each page is parsed on the worker
    // that checks it, which also reads its title and description.
    let doing = krate_diag::progress::phase("checks", Some(pages.len()));
    let per_page: Vec<(Vec<Finding>, Meta)> = pages
        .par_iter()
        .map(|p| {
            let _item = doing.item(&p.route);
            let d = Doc::parse(&p.html);
            (page_findings(cfg, p, &d), (d.title(), d.description()))
        })
        .collect();
    let mut findings = Vec::new();
    let mut metas = Vec::new();
    for (p, (fs, meta)) in pages.iter().zip(per_page) {
        findings.extend(fs);
        if !is_request_shell(&p.html) {
            metas.push((p.route.as_str(), meta));
        }
    }

    let (active, over) = cfg.rule_policy("seo/duplicate-meta", "seo");
    if active {
        for mut f in duplicate_meta(&metas) {
            f.rule = "seo/duplicate-meta".into();
            f.category = "seo".into();
            f.severity = if over != Severity::Off {
                over
            } else {
                Severity::Warning
            };
            findings.push(f);
        }
    }

    let custom = custom::run(cfg, pages);
    let err = match custom {
        Ok(fs) => {
            findings.extend(fs);
            None
        }
        Err((fs, e)) => {
            findings.extend(fs);
            Some(e)
        }
    };
    sort(&mut findings);
    match err {
        Some(e) => Err(e),
        None => Ok(findings),
    }
}

fn page_findings(cfg: &CheckConfig, p: &Page, d: &Doc) -> Vec<Finding> {
    let shell = is_request_shell(&p.html);
    let mut out = Vec::new();
    for (id, category, default, rule) in RULES {
        let (active, over) = cfg.rule_policy(id, category);
        if !active || (shell && lints_content(id, category)) {
            continue;
        }
        for mut f in rule(d, p, cfg) {
            f.rule = (*id).into();
            f.category = (*category).into();
            if over != Severity::Off {
                f.severity = over;
            } else if f.severity == Severity::Off {
                f.severity = *default;
            }
            if f.route.is_empty() {
                f.route.clone_from(&p.route);
            }
            if f.file.is_empty() {
                f.file.clone_from(&p.source);
            }
            out.push(f);
        }
    }
    out
}

/// A page's title and meta description.
type Meta = (String, Option<String>);

/// Titles and descriptions shared by several routes, reported once on the
/// first route (in page order) that has them.
fn duplicate_meta<'a>(pages: &'a [(&'a str, Meta)]) -> Vec<Finding> {
    let mut titles: Vec<(String, Vec<&str>)> = Vec::new();
    let mut descs: Vec<(String, Vec<&str>)> = Vec::new();
    for (route, (t, desc)) in pages {
        let route: &str = if route.is_empty() { "/" } else { route };
        if !t.is_empty() {
            add(&mut titles, t.clone(), route);
        }
        if let Some(desc) = desc {
            let desc = desc.trim().to_owned();
            if !desc.is_empty() {
                add(&mut descs, desc, route);
            }
        }
    }
    let mut out = Vec::new();
    for (title, routes) in &titles {
        if routes.len() > 1 {
            out.push(Finding {
                route: routes[0].to_owned(),
                message: format!(
                    "duplicate <title> shared by {} pages: {}",
                    routes.len(),
                    rules::go_quote(title)
                ),
                hint: format!(
                    "Give each page a unique title (routes: {}).",
                    routes.join(", ")
                ),
                ..Finding::default()
            });
        }
    }
    for (desc, routes) in &descs {
        if routes.len() > 1 {
            let shared: String = if desc.chars().count() > 60 {
                desc.chars().take(60).collect::<String>() + "..."
            } else {
                desc.clone()
            };
            out.push(Finding {
                route: routes[0].to_owned(),
                message: format!(
                    "duplicate meta description shared by {} pages",
                    routes.len()
                ),
                hint: format!(
                    "Give each page a unique description (routes: {}). Shared: {shared}",
                    routes.join(", ")
                ),
                ..Finding::default()
            });
        }
    }
    out
}

/// Adds `route` to the routes of `key`; keys keep their first appearance.
fn add<'a>(list: &mut Vec<(String, Vec<&'a str>)>, key: String, route: &'a str) {
    match list.iter_mut().find(|(k, _)| *k == key) {
        Some((_, rs)) => rs.push(route),
        None => list.push((key, vec![route])),
    }
}

/// Orders findings by route, severity (errors first), rule, message.
pub fn sort(fs: &mut [Finding]) {
    fs.sort_by(|a, b| {
        a.route
            .cmp(&b.route)
            .then_with(|| b.severity.cmp(&a.severity))
            .then_with(|| a.rule.cmp(&b.rule))
            .then_with(|| a.message.cmp(&b.message))
    });
}

/// Error and warning counts.
pub fn counts(fs: &[Finding]) -> (usize, usize) {
    let e = fs.iter().filter(|f| f.severity == Severity::Error).count();
    let w = fs
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();
    (e, w)
}

/// Whether a finding meets the failure threshold (Off never fails).
pub fn failing(fs: &[Finding], fail_on: Severity) -> bool {
    fail_on != Severity::Off && fs.iter().any(|f| f.severity >= fail_on)
}

/// Whether the report is colored: not with NO_COLOR, KRATE_NO_COLOR or
/// TERM=dumb.
pub fn color_enabled() -> bool {
    krate_diag::term::caps().out.color
}

struct Style(bool);

impl Style {
    fn wrap(&self, code: &str, v: &str) -> String {
        if self.0 {
            format!("{code}{v}\x1b[0m")
        } else {
            v.to_owned()
        }
    }
}

/// The report: findings grouped by route, rule ids aligned.
pub fn format(fs: &[Finding], color: bool) -> String {
    let st = Style(color);
    let width = fs.iter().map(|f| f.rule.chars().count()).max().unwrap_or(0);
    let mut b = String::new();
    let mut last = "";
    for f in fs {
        if f.route != last {
            if !last.is_empty() {
                b.push('\n');
            }
            let _ = writeln!(
                b,
                "  {}",
                st.wrap("\x1b[1m", &st.wrap("\x1b[36m", &f.route))
            );
            last = &f.route;
        }
        let mark = if f.severity == Severity::Error {
            st.wrap("\x1b[91m", "x")
        } else {
            st.wrap("\x1b[33m", "!")
        };
        let pad = " ".repeat(width - f.rule.chars().count());
        let rule = st.wrap("\x1b[90m", &format!("{}{pad}", f.rule));
        let _ = writeln!(b, "    {mark} {rule}  {}", f.message);
        if !f.hint.is_empty() {
            let _ = writeln!(
                b,
                "        {} {}",
                st.wrap("\x1b[90m", "->"),
                st.wrap("\x1b[90m", &format!("hint: {}", f.hint))
            );
        }
    }
    b
}

/// "N error(s) - M warning(s)".
pub fn summary(errors: usize, warnings: usize, color: bool) -> String {
    const DIM: &str = "\x1b[90m";
    let st = Style(color);
    // None of a kind is nothing to look at.
    let count =
        |n: usize, color, what| st.wrap(if n == 0 { DIM } else { color }, &format!("{n} {what}"));
    format!(
        "{}{}{}",
        count(errors, "\x1b[91m", "error(s)"),
        st.wrap(DIM, " - "),
        count(warnings, "\x1b[33m", "warning(s)")
    )
}

#[cfg(test)]
mod tests;
