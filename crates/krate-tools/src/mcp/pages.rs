//! Route and page lookups for the tools (Go's build/mcpapi.go): the route
//! list, a page's detail and the resolution of a route or source path.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use krate_build::routes::{self, PageKind};
use krate_config::Config;

/// One route (Go's RouteSummary).
#[derive(Serialize, Clone, Debug)]
pub struct RouteSummary {
    pub route: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub mode: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
    #[serde(rename = "staticOnly", skip_serializing_if = "std::ops::Not::not")]
    pub static_only: bool,
    pub built: bool,
}

/// A page's detail (Go's PageDetail).
#[derive(Serialize, Clone, Debug, Default)]
pub struct PageDetail {
    pub route: String,
    pub source: String,
    #[serde(skip)]
    pub source_path: PathBuf,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(rename = "lossyTypes")]
    pub lossy_types: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ast: Option<Value>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub html: String,
}

#[derive(Deserialize, Default)]
pub struct ManifestPage {
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub mode: Value,
}

impl ManifestPage {
    /// Go's modeString: the mode as a name, from a string or a number.
    pub fn mode_string(&self) -> String {
        match &self.mode {
            Value::String(s) => s.clone(),
            Value::Number(n) => render_mode_name(n.as_i64().unwrap_or(-1)).to_string(),
            _ => String::new(),
        }
    }
}

/// Go's RenderMode.String.
pub fn render_mode_name(n: i64) -> &'static str {
    match n {
        0 => "ssg",
        1 => "ssr",
        2 => "isr",
        3 => "streaming",
        4 => "ppr",
        _ => "unknown",
    }
}

#[derive(Deserialize, Default)]
pub struct Manifest {
    #[serde(default)]
    pub pages: Vec<ManifestPage>,
    #[serde(default, rename = "staticOnlyRoutes")]
    pub static_only_routes: Vec<String>,
}

/// The built manifest (empty when the site is unbuilt; an error when it
/// does not decode).
pub fn read_manifest(out_dir: &str) -> Result<Manifest, String> {
    let path = Path::new(out_dir).join(".krate/manifest.json");
    let Ok(data) = std::fs::read(&path) else {
        return Ok(Manifest::default());
    };
    let mut m: Manifest = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    // krate-rs writes "path" (with a trailing slash) and keeps dynamic
    // fallback templates apart; Go lists both under "route", sorted.
    let rs: RsManifest = serde_json::from_slice(&data).unwrap_or_default();
    if rs
        .pages
        .iter()
        .chain(&rs.templates)
        .any(|p| !p.path.is_empty())
    {
        m.pages = rs
            .pages
            .into_iter()
            .chain(rs.templates)
            .map(|p| ManifestPage {
                route: match p.path.trim_end_matches('/') {
                    "" => "/".to_string(),
                    r => r.to_string(),
                },
                source: p.source,
                mode: p.mode,
            })
            .collect();
        m.pages.sort_by(|a, b| a.route.cmp(&b.route));
    }
    Ok(m)
}

#[derive(Deserialize, Default)]
struct RsPage {
    #[serde(default)]
    path: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    mode: Value,
}

#[derive(Deserialize, Default)]
struct RsManifest {
    #[serde(default)]
    pages: Vec<RsPage>,
    #[serde(default)]
    templates: Vec<RsPage>,
}

/// Go's routetypes.Params: the dynamic param names of a pattern.
pub fn route_params(pattern: &str) -> Vec<String> {
    pattern
        .trim_matches('/')
        .split('/')
        .filter_map(segment_param)
        .collect()
}

fn segment_param(seg: &str) -> Option<String> {
    if seg.len() < 3 || !seg.starts_with('[') || !seg.ends_with(']') {
        return None;
    }
    let mut name = &seg[1..seg.len() - 1];
    if name.starts_with('[') && name.ends_with(']') {
        name = &name[1..name.len() - 1];
    }
    let name = name.trim_start_matches("...");
    (!name.is_empty()).then(|| name.to_string())
}

/// Go's routetypes.Normalize.
pub fn normalize_route(p: &str) -> String {
    if p.is_empty() || p == "." || p == "index" {
        return "/".into();
    }
    let mut p = if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    };
    if p.len() > 1 {
        p = p.trim_end_matches('/').to_string();
        if p.is_empty() {
            p = "/".into();
        }
    }
    p
}

fn rel_slash(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| p.to_string_lossy().into_owned())
}

/// The page files and their routes, in the scan's order (Go's findPages
/// plus pageToOutput).
pub fn page_routes(cfg: &Config) -> Vec<routes::RouteFile> {
    routes::scan(Path::new(&cfg.pages_dir))
        .routes
        .into_iter()
        .filter(|r| r.kind == PageKind::Page)
        .collect()
}

/// Go's Builder.RouteList.
pub fn route_list(root: &Path, cfg: &Config) -> Result<Vec<RouteSummary>, String> {
    let mut by_route: std::collections::HashMap<String, RouteSummary> = Default::default();
    let mut order = Vec::new();
    if let Ok(m) = read_manifest(&cfg.out_dir) {
        for p in &m.pages {
            let sum = RouteSummary {
                route: p.route.clone(),
                source: p.source.clone(),
                mode: p.mode_string(),
                params: route_params(&p.route),
                static_only: false,
                built: true,
            };
            if !by_route.contains_key(&sum.route) {
                order.push(sum.route.clone());
            }
            by_route.insert(sum.route.clone(), sum);
        }
        for r in &m.static_only_routes {
            if let Some(s) = by_route.get_mut(r) {
                s.static_only = true;
            }
        }
    }
    for r in page_routes(cfg) {
        let rel = rel_slash(root, &r.source);
        if let Some(existing) = by_route.get_mut(&r.pattern) {
            if existing.source.is_empty() {
                existing.source = rel;
            }
            continue;
        }
        let params = r
            .rel
            .split('/')
            .filter_map(|s| {
                let s = s.trim_start_matches('(');
                krate_build::site::segment_param(s).map(|(name, _)| name.to_string())
            })
            .collect();
        order.push(r.pattern.clone());
        by_route.insert(
            r.pattern.clone(),
            RouteSummary {
                route: r.pattern.clone(),
                source: rel,
                mode: "ssg".into(),
                params,
                static_only: false,
                built: false,
            },
        );
    }
    Ok(order
        .into_iter()
        .filter_map(|r| by_route.remove(&r))
        .collect())
}

fn has_page_ext(p: &str) -> bool {
    matches!(
        Path::new(p)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .as_deref(),
        Some("tsx" | "ts" | "jsx" | "js" | "md" | "mdx")
    )
}

/// The route of a page file (Go's routeFromOutName(pageToOutput(...))).
fn route_of_file(cfg: &Config, abs: &Path) -> String {
    page_routes(cfg)
        .into_iter()
        .find(|r| r.source == abs)
        .map(|r| r.pattern)
        .unwrap_or_else(|| {
            let rel = abs
                .strip_prefix(&cfg.pages_dir)
                .map(|r| r.with_extension("").to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let rel = rel.trim_end_matches("/index").trim_end_matches("index");
            normalize_route(rel)
        })
}

/// Go's resolvePageSource: (source, route).
pub fn resolve_page_source(
    root: &Path,
    cfg: &Config,
    route_or_source: &str,
) -> Result<(PathBuf, String), String> {
    let arg = route_or_source.trim();
    if arg.is_empty() {
        return Err("route or source path is required".into());
    }
    if arg.contains(['/', '\\']) && has_page_ext(arg) {
        let mut candidates = vec![PathBuf::from(arg)];
        if !Path::new(arg).is_absolute() {
            candidates.push(root.join(arg));
        }
        for c in candidates {
            if let Ok(abs) = std::path::absolute(&c)
                && abs.exists()
            {
                let abs = PathBuf::from(krate_config::paths::clean(&abs.to_string_lossy()));
                let route = route_of_file(cfg, &abs);
                return Ok((abs, route));
            }
        }
    }
    let norm = normalize_route(arg);
    if norm == "/" {
        for name in ["index.tsx", "index.ts", "index.jsx", "index.js"] {
            let p = Path::new(&cfg.pages_dir).join(name);
            if p.exists() {
                return Ok((p, "/".into()));
            }
        }
        return Err(format!("no root page found in {}", cfg.pages_dir));
    }
    page_routes(cfg)
        .into_iter()
        .find(|r| r.pattern == norm)
        .map(|r| (r.source, norm))
        .ok_or_else(|| format!("no page found for {route_or_source:?}"))
}

/// The built HTML of a route (Go's readBuiltHTML).
pub fn read_built_html(out_dir: &str, route: &str) -> String {
    let rel = route.trim_start_matches('/');
    let path = if rel.is_empty() {
        Path::new(out_dir).join("index.html")
    } else {
        Path::new(out_dir).join(rel).join("index.html")
    };
    std::fs::read_to_string(path).unwrap_or_default()
}

/// Go's PageDetailFor. `format` is source, ast, html or all.
pub fn page_detail(
    root: &Path,
    cfg: &Config,
    route_or_source: &str,
    format: &str,
) -> Result<PageDetail, String> {
    let (src, route) = resolve_page_source(root, cfg, route_or_source)?;
    let mut d = PageDetail {
        route: route.clone(),
        source: rel_slash(root, &src),
        source_path: src.clone(),
        ..Default::default()
    };
    let want_source = format == "source" || format == "all";
    let want_ast = format == "ast" || format == "all";
    let want_html = format == "html" || format == "all";
    if want_source || want_ast {
        let data = std::fs::read_to_string(&src).map_err(|e| e.to_string())?;
        if want_source {
            d.content = data.clone();
        }
        if want_ast {
            let alloc = oxc_allocator::Allocator::default();
            let ret = oxc_parser::Parser::new(&alloc, &data, oxc_span::SourceType::tsx()).parse();
            if ret.diagnostics.is_empty() {
                d.ast = Some(krate_frontend::astdoc::encode_program(&ret.program, &data));
            }
            d.lossy_types = krate_frontend::astdoc::drops_types(&ret.program);
        }
    }
    if let Ok(m) = read_manifest(&cfg.out_dir)
        && let Some(p) = m.pages.iter().find(|p| p.route == route)
    {
        d.mode = p.mode_string();
    }
    if want_html {
        d.html = read_built_html(&cfg.out_dir, &route);
    }
    Ok(d)
}
