//! The page insight tools (Go's tools_page.go): explain_page,
//! why_hydrated, list_islands, why_in_bundle, get_page_metadata,
//! get_rendered_html and render_preview.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::analysis::{HydrationReason, MAX_GRAPH_MODULES, ModuleGraph, package_name};
use super::diag::PageRef;
use super::htmlinfo::{HtmlInfo, parse_html_info, split_html};
use super::project::{clamp_int, paginate};
use super::service::Service;
use super::tools::{
    ToolResult, arg_bool, arg_int, arg_str, error, go_map, json_result, require_str,
};

/// Go's nil slice: `null` when empty.
pub(super) fn nil_vec<T: Serialize>(v: &[T]) -> Value {
    if v.is_empty() {
        Value::Null
    } else {
        serde_json::to_value(v).unwrap_or(Value::Null)
    }
}

/// Cuts s to at most max bytes on a UTF-8 boundary (Go's truncateText).
pub(super) fn truncate_text(s: &str, max: usize) -> (&str, bool) {
    if max == 0 || s.len() <= max {
        return (s, false);
    }
    let mut cut = max;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    (&s[..cut], true)
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct AssetCost {
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub bytes: u64,
    #[serde(rename = "gzipBytes")]
    pub gzip: u64,
}

#[derive(Clone, Debug, Serialize)]
struct IslandInfo {
    #[serde(rename = "type")]
    typ: String,
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    tier: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    directive: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reasons: Vec<HydrationReason>,
    #[serde(rename = "importedBy", skip_serializing_if = "Vec::is_empty")]
    imported_by: Vec<String>,
}

const SKIP_PACKAGES: &[&str] = &[
    "krate",
    "react",
    "react-dom",
    "preact",
    "@krate/runtime",
    "@krate/components",
];

fn is_framework_package(spec: &str) -> bool {
    let name = package_name(spec);
    SKIP_PACKAGES.contains(&name.as_str())
        || name.starts_with("@krate/")
        || spec.starts_with("krate/")
        || spec.starts_with("node:")
}

/// Hooks, handlers and directives first, then the weaker browser-API hints.
fn short_reasons(rs: &[HydrationReason], max: usize) -> Vec<HydrationReason> {
    let mut out: Vec<HydrationReason> = rs
        .iter()
        .filter(|r| r.kind != "browser-api")
        .cloned()
        .collect();
    out.extend(rs.iter().filter(|r| r.kind == "browser-api").cloned());
    out.truncate(max);
    out
}

pub(super) fn gzip_size(data: &[u8]) -> u64 {
    let mut zw = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = zw.write_all(data);
    zw.finish().map_or(0, |b| b.len() as u64)
}

fn mode_explanation(mode: &str) -> &'static str {
    match mode.to_ascii_lowercase().as_str() {
        "ssg" | "static" => "rendered once at build time into static HTML",
        "ssr" => {
            "rendered per request by the SSR sidecar (the page is dynamic, e.g. dynamic export, async runtime component or request-time data)"
        }
        "isr" => "static HTML regenerated in the background on the page's revalidate interval",
        "streaming" => "shell served immediately; Suspense regions stream in per request",
        _ => "",
    }
}

const MAX_ASSET_READ: u64 = 8 << 20;

#[derive(Clone, Serialize)]
struct Agg {
    #[serde(rename = "type")]
    typ: String,
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    directive: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reasons: Vec<HydrationReason>,
    routes: Vec<String>,
}

#[derive(Clone, Serialize)]
struct Hit {
    route: String,
    #[serde(rename = "importChain")]
    chain: Vec<String>,
    tiers: Vec<String>,
    #[serde(rename = "buildTimeOnly")]
    build_time: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    via: String,
}

impl Service {
    fn page_target(a: &Value) -> String {
        let t = arg_str(a, "route");
        if t.is_empty() {
            arg_str(a, "source")
        } else {
            t
        }
    }

    pub(super) fn out_dir_abs(&self) -> PathBuf {
        let out = self
            .config()
            .map(|c| c.out_dir.clone())
            .unwrap_or_default();
        let p = Path::new(&out);
        let abs = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.root.join(p)
        };
        PathBuf::from(krate_config::paths::clean(&abs.to_string_lossy()))
    }

    fn built_html_file(&self, route: &str) -> Option<PathBuf> {
        let out = self.out_dir_abs();
        let trim = route.trim_matches('/');
        let mut cands = vec![out.join(trim).join("index.html")];
        if !trim.is_empty() {
            cands.push(out.join(format!("{trim}.html")));
        }
        cands.into_iter().find(|c| c.is_file())
    }

    /// The built document of a route: (bytes, project-relative path).
    pub(super) fn read_built(&self, route: &str, max: u64) -> Result<(Vec<u8>, String), String> {
        let Some(abs) = self.built_html_file(route) else {
            return Err(format!(
                "route {route} has not been built (no output in {}); run the build tool first",
                self.rel_to_root(&self.out_dir_abs())
            ));
        };
        let data = std::fs::read(&abs).map_err(|e| e.to_string())?;
        if data.len() as u64 > max {
            return Err(format!(
                "{} is larger than {max} bytes",
                self.rel_to_root(&abs)
            ));
        }
        Ok((data, self.rel_to_root(&abs)))
    }

    fn asset_file(&self, url: &str) -> Option<PathBuf> {
        if url.contains("://") || url.starts_with("//") || url.starts_with("data:") {
            return None;
        }
        let mut u = url
            .split('?')
            .next()
            .unwrap_or("")
            .split('#')
            .next()
            .unwrap_or("");
        let bp = self
            .config()
            .map(|c| c.base_url_path())
            .unwrap_or_default();
        if !bp.is_empty() {
            u = u.strip_prefix(bp.as_str()).unwrap_or(u);
        }
        let rel = krate_config::paths::clean(u.trim_start_matches('/'));
        if rel == ".." || rel.starts_with("../") {
            return None;
        }
        Some(self.out_dir_abs().join(rel))
    }

    fn cost_of(&self, url: &str, typ: &str) -> Option<AssetCost> {
        let f = self.asset_file(url)?;
        let meta = std::fs::metadata(&f).ok().filter(|m| !m.is_dir())?;
        let mut c = AssetCost {
            url: url.to_string(),
            path: self.rel_to_root(&f),
            typ: typ.to_string(),
            bytes: meta.len(),
            gzip: 0,
        };
        if meta.len() <= MAX_ASSET_READ
            && let Ok(data) = std::fs::read(&f)
        {
            c.gzip = gzip_size(&data);
        }
        Some(c)
    }

    /// The JS and CSS a built page loads, with their cost and totals.
    pub(super) fn page_assets(
        &self,
        info: &HtmlInfo,
        html_bytes: usize,
    ) -> (Vec<AssetCost>, BTreeMap<String, u64>) {
        let mut out: Vec<AssetCost> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut add = |url: &str, typ: &str| {
            if !seen.insert(url.to_string()) {
                return;
            }
            if let Some(c) = self.cost_of(url, typ) {
                out.push(c);
            }
        };
        for sc in &info.scripts {
            if !sc.src.is_empty() {
                add(&sc.src, "js");
            }
        }
        for l in &info.links {
            if l.rel == "modulepreload" || (l.rel == "preload" && l.as_ == "script") {
                add(&l.href, "js");
            }
        }
        for st in &info.stylesheets {
            add(st, "css");
        }
        let mut totals = BTreeMap::from([("htmlBytes".to_string(), html_bytes as u64)]);
        for a in &out {
            *totals.entry(format!("{}Bytes", a.typ)).or_default() += a.bytes;
            *totals.entry(format!("{}Gzip", a.typ)).or_default() += a.gzip;
        }
        (out, totals)
    }

    fn page_graph(&self, p: &PageRef) -> (ModuleGraph, Vec<String>) {
        let layouts = self.layout_chain(&p.source);
        let mut entries = layouts.clone();
        entries.push(p.source.clone());
        (self.build_module_graph(&entries), layouts)
    }

    /// The parts of a page that need the browser.
    fn islands_of(&self, g: &ModuleGraph) -> Vec<IslandInfo> {
        let mut directives: HashMap<String, String> = HashMap::new();
        for rel in &g.order {
            let m = &g.modules[rel];
            for u in &m.jsx {
                if u.directive.is_empty() {
                    continue;
                }
                let head = u.tag.split('.').next().unwrap_or("");
                if let Some(spec) = m.local_of.get(head) {
                    let (kind, res) = self.resolve_import(&m.path, spec);
                    if kind == "local" {
                        directives.insert(res, u.directive.clone());
                    }
                }
            }
        }
        let mut out = Vec::new();
        for rel in &g.order {
            let m = &g.modules[rel];
            if m.tier != "client" || !m.interactive() {
                continue;
            }
            let base = krate_config::paths::base(rel);
            let name = base
                .strip_suffix(krate_config::paths::ext(rel))
                .unwrap_or(&base);
            out.push(IslandInfo {
                typ: if *rel == g.entry {
                    "page"
                } else {
                    "client-component"
                }
                .into(),
                name: name.to_string(),
                file: rel.clone(),
                tier: m.tier.clone(),
                directive: directives.get(rel).cloned().unwrap_or_default(),
                reasons: short_reasons(&m.reasons, 6),
                imported_by: Vec::new(),
            });
        }
        for (p, imps) in &g.packages {
            let importers: Vec<String> = imps
                .iter()
                .filter(|imp| {
                    g.modules.get(*imp).is_some_and(|m| m.tier == "client")
                        && !is_framework_package(p)
                })
                .cloned()
                .collect();
            if !importers.is_empty() {
                out.push(IslandInfo {
                    typ: "package-island".into(),
                    name: p.clone(),
                    file: String::new(),
                    tier: String::new(),
                    directive: String::new(),
                    reasons: Vec::new(),
                    imported_by: importers,
                });
            }
        }
        out
    }

    pub(super) fn explain_page(&self, a: &Value) -> ToolResult {
        let p = match self.find_page(&Self::page_target(a)) {
            Ok(p) => p,
            Err(e) => return error(e),
        };
        if p.source.is_empty() {
            return error(format!(
                "route {} has no source file (generated by a plugin); explain_page analyses authored sources",
                p.route
            ));
        }
        let (g, layouts) = self.page_graph(&p);
        let Some(page) = g.modules.get(&p.source) else {
            return error(format!("cannot read {}", p.source));
        };
        let islands = self.islands_of(&g);
        let hydrating = islands
            .iter()
            .filter(|i| i.typ != "package-island")
            .count();
        let mut tiers: BTreeMap<String, i64> = BTreeMap::new();
        for m in g.modules.values() {
            *tiers.entry(m.tier.clone()).or_default() += 1;
        }
        let built = match self.read_built(&p.route, 8 << 20) {
            Ok((data, rel)) => {
                let info = parse_html_info(&String::from_utf8_lossy(&data));
                let (assets, totals) = self.page_assets(&info, data.len());
                go_map(vec![
                    ("html", json!(rel)),
                    ("shipsJavaScript", json!(!info.scripts.is_empty())),
                    ("scripts", nil_vec(&info.scripts)),
                    ("assets", nil_vec(&assets)),
                    ("totals", json!(totals)),
                ])
            }
            Err(e) => go_map(vec![("built", json!(false)), ("hint", json!(e))]),
        };
        let mut build_time = Vec::new();
        let mut server_mods = Vec::new();
        let mut mods = Vec::new();
        for rel in &g.order {
            let m = &g.modules[rel];
            let entry = || {
                go_map(vec![
                    ("file", json!(rel)),
                    ("tier", json!(m.tier)),
                    ("tierSource", json!(m.tier_source)),
                ])
            };
            match m.tier.as_str() {
                "server" | "static" => build_time.push(entry()),
                "runtime" => server_mods.push(entry()),
                _ => {}
            }
            mods.push(go_map(vec![
                ("file", json!(rel)),
                ("tier", json!(m.tier)),
                ("interactive", json!(m.interactive())),
                ("sourceBytes", json!(m.bytes)),
            ]));
        }
        let mut out = vec![
            ("route", json!(p.route)),
            ("source", json!(p.source)),
            ("mode", json!(p.mode)),
            ("modeWhy", json!(mode_explanation(&p.mode))),
            ("layouts", nil_vec(&layouts)),
            (
                "page",
                go_map(vec![
                    ("tier", json!(page.tier)),
                    ("tierSource", json!(page.tier_source)),
                    (
                        "exports",
                        if page.parsed { json!(page.exports) } else { Value::Null },
                    ),
                    ("parseError", json!(page.parse_error)),
                ]),
            ),
            ("moduleCount", json!(g.modules.len())),
            ("tiers", json!(tiers)),
            ("islands", json!(islands)),
            ("hydratesComponents", json!(hydrating > 0)),
            ("built", built),
            ("buildTimeOnly", json!(build_time)),
            ("requestTime", json!(server_mods)),
            (
                "moduleNote",
                json!(
                    "sourceBytes is the size of the source file, not its share of a bundle; per-asset sizes under built.assets are exact."
                ),
            ),
        ];
        if g.truncated {
            out.push((
                "note",
                json!(format!(
                    "module graph truncated at {MAX_GRAPH_MODULES} modules"
                )),
            ));
        }
        if mods.len() > 60 {
            out.push(("modulesTruncated", json!(mods.len() - 60)));
            mods.truncate(60);
        }
        out.push(("modules", json!(mods)));
        json_result(go_map(out))
    }

    pub(super) fn why_hydrated(&self, a: &Value) -> ToolResult {
        let p = match self.find_page(&Self::page_target(a)) {
            Ok(p) => p,
            Err(e) => return error(e),
        };
        if p.source.is_empty() {
            return error(format!("route {} has no authored source file", p.route));
        }
        let (g, layouts) = self.page_graph(&p);
        let mut owners: Vec<(String, Vec<String>, Vec<HydrationReason>)> = Vec::new();
        for rel in &g.order {
            let m = &g.modules[rel];
            if m.tier != "client" || !m.interactive() {
                continue;
            }
            let rs: Vec<HydrationReason> = m
                .reasons
                .iter()
                .filter(|r| r.kind != "browser-api")
                .cloned()
                .collect();
            owners.push((rel.clone(), g.chain(rel), short_reasons(&rs, 8)));
        }
        let owners_json: Vec<Value> = owners
            .iter()
            .map(|(f, c, r)| json!({"file": f, "importChain": c, "reasons": r}))
            .collect();
        let mut out = vec![
            ("route", json!(p.route)),
            ("source", json!(p.source)),
            ("layouts", nil_vec(&layouts)),
            ("hydratesComponents", json!(!owners.is_empty())),
            ("owners", nil_vec(&owners_json)),
        ];
        let mut scripts = Vec::new();
        if let Ok((data, _)) = self.read_built(&p.route, 8 << 20) {
            scripts = parse_html_info(&String::from_utf8_lossy(&data)).scripts;
            out.push(("builtScripts", nil_vec(&scripts)));
            out.push(("shipsJavaScript", json!(!scripts.is_empty())));
        }
        let summary = if !owners.is_empty() {
            format!(
                "{} client module(s) hydrate on this page because they use hooks/signals, event handlers or a client:* directive.",
                owners.len()
            )
        } else if !scripts.is_empty() {
            "No component on this page needs hydration. The scripts it loads are shared runtime features (router, prefetch, dev tools), not component code.".into()
        } else {
            "This page is plain HTML: nothing on it needs the browser.".into()
        };
        out.push(("summary", json!(summary)));
        let mut tips = Vec::new();
        for (file, _, reasons) in &owners {
            let only_handlers = reasons.iter().all(|r| r.kind == "event-handler");
            if *file == p.source {
                tips.push(format!(
                    "{file} is the page itself: move the interactive part into a small client component so the rest of the page stays static HTML."
                ));
            } else if g.modules.contains_key(file)
                && !reasons.iter().any(|r| r.kind == "island-directive")
            {
                // client:* directives only defer compiled package islands
                // (KR8012); on a Krate component they do nothing.
                tips.push(format!(
                    "{file} hydrates with the page; client:visible and client:idle do not defer Krate components (KR8012). To ship less JavaScript, keep static parts in a component without state or handlers, or use a native element that needs none (for example <details> for a disclosure)."
                ));
            }
            if only_handlers && reasons.len() == 1 {
                tips.push(format!(
                    "{file} hydrates only for {}; if it is a plain link or form, a native element needs no JavaScript.",
                    reasons[0].name
                ));
            }
        }
        out.push(("suggestions", nil_vec(&tips)));
        json_result(go_map(out))
    }

    fn route_list_or_err(&self) -> Result<Vec<super::pages::RouteSummary>, String> {
        let cfg = self.config()?;
        super::pages::route_list(&self.root, &cfg)
    }

    fn only_route(a: &Value) -> String {
        let only = arg_str(a, "route");
        if only.is_empty() {
            only
        } else {
            super::pages::normalize_route(&only)
        }
    }

    pub(super) fn list_islands(&self, a: &Value) -> ToolResult {
        let routes = match self.route_list_or_err() {
            Ok(r) => r,
            Err(e) => return error(e),
        };
        let only = Self::only_route(a);
        let mut by_key: HashMap<String, usize> = HashMap::new();
        let mut items: Vec<Agg> = Vec::new();
        let mut scanned = 0;
        for r in &routes {
            if r.source.is_empty() || (!only.is_empty() && r.route != only) {
                continue;
            }
            scanned += 1;
            let pr = PageRef {
                route: r.route.clone(),
                source: r.source.clone(),
                mode: r.mode.clone(),
                params: Vec::new(),
            };
            let (g, _) = self.page_graph(&pr);
            for mut is in self.islands_of(&g) {
                if is.typ == "page" {
                    is.typ = "client-component".into();
                }
                let key = format!("{}:{}:{}", is.typ, is.name, is.file);
                let i = *by_key.entry(key).or_insert_with(|| {
                    items.push(Agg {
                        typ: is.typ.clone(),
                        name: is.name.clone(),
                        file: is.file.clone(),
                        directive: is.directive.clone(),
                        reasons: is.reasons.clone(),
                        routes: Vec::new(),
                    });
                    items.len() - 1
                });
                items[i].routes.push(r.route.clone());
            }
        }
        items.sort_by_key(|x| std::cmp::Reverse(x.routes.len()));
        let (page, next) = match paginate(&items, a, 50, 200) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(go_map(vec![
            ("routesScanned", json!(scanned)),
            ("total", json!(items.len())),
            ("islands", json!(page)),
            ("nextCursor", json!(next)),
            (
                "note",
                json!(
                    "static source analysis: client components with hooks, event handlers or client:* directives, and npm packages imported by client modules"
                ),
            ),
        ]))
    }

    pub(super) fn why_in_bundle(&self, a: &Value) -> ToolResult {
        let mut module = match require_str(a, "module") {
            Ok(m) => m.trim().to_string(),
            Err(r) => return r,
        };
        let mut is_file = false;
        if let Ok((abs, rel)) =
            self.resolve_project_path(module.strip_prefix("./").unwrap_or(&module))
            && abs.is_file()
        {
            is_file = true;
            module = rel;
        }
        let routes = match self.route_list_or_err() {
            Ok(r) => r,
            Err(e) => return error(e),
        };
        let only = Self::only_route(a);
        let mut hits = Vec::new();
        let mut scanned = 0;
        let pkg = package_name(&module);
        for r in &routes {
            if r.source.is_empty() || (!only.is_empty() && r.route != only) {
                continue;
            }
            scanned += 1;
            let pr = PageRef {
                route: r.route.clone(),
                source: r.source.clone(),
                ..Default::default()
            };
            let (g, _) = self.page_graph(&pr);
            let (target, via) = if is_file {
                if g.modules.contains_key(&module) {
                    (module.clone(), String::new())
                } else {
                    (String::new(), String::new())
                }
            } else {
                match g.packages.get(&pkg).and_then(|v| v.first()) {
                    Some(first) => (first.clone(), format!("imports {pkg}")),
                    None => (String::new(), String::new()),
                }
            };
            if target.is_empty() {
                continue;
            }
            let chain = g.chain(&target);
            let mut h = Hit {
                route: r.route.clone(),
                chain: chain.clone(),
                tiers: Vec::new(),
                build_time: false,
                via,
            };
            for (i, c) in chain.iter().enumerate() {
                let t = g.modules[c].tier.clone();
                if i > 0 && matches!(t.as_str(), "server" | "static" | "runtime") {
                    h.build_time = true;
                }
                h.tiers.push(t);
            }
            hits.push(h);
        }
        if hits.is_empty() {
            return json_result(go_map(vec![
                ("module", json!(module)),
                ("kind", json!(if is_file { "file" } else { "package" })),
                ("routesScanned", json!(scanned)),
                ("reachable", json!(false)),
                (
                    "note",
                    json!(
                        "not reachable from any page or layout through static imports; it may be unused, or imported dynamically"
                    ),
                ),
            ]));
        }
        let (page, next) = match paginate(&hits, a, 25, 200) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(go_map(vec![
            ("module", json!(module)),
            ("reachable", json!(true)),
            ("routesScanned", json!(scanned)),
            ("total", json!(hits.len())),
            ("routes", json!(page)),
            ("nextCursor", json!(next)),
            (
                "note",
                json!(
                    "import chains come from static source analysis. buildTimeOnly means a server/static/runtime component sits on the chain, so the module runs at build or request time and is not part of the browser bundle."
                ),
            ),
        ]))
    }

    pub(super) fn get_page_metadata(&self, a: &Value) -> ToolResult {
        let p = match self.find_page(&Self::page_target(a)) {
            Ok(p) => p,
            Err(e) => return error(e),
        };
        let mut out = vec![
            ("route", json!(p.route)),
            ("source", json!(p.source)),
            ("mode", json!(p.mode)),
            ("params", nil_vec(&p.params)),
        ];
        if let Ok(gr) = self.site_graph() {
            for n in gr["routes"].as_array().into_iter().flatten() {
                if n["route"] == json!(p.route) {
                    let f = |k: &str| json!(n[k].as_str().unwrap_or(""));
                    out.push((
                        "segmentPages",
                        go_map(vec![
                            ("notFound", f("notFound")),
                            ("error", f("error")),
                            ("forbidden", f("forbidden")),
                            ("unauthorized", f("unauthorized")),
                        ]),
                    ));
                    out.push((
                        "staticOnly",
                        json!(n["staticOnly"].as_bool().unwrap_or(false)),
                    ));
                }
            }
        }
        if !p.source.is_empty() {
            out.push(("layouts", nil_vec(&self.layout_chain(&p.source))));
            if let Ok(m) = self.analyze_module(&p.source) {
                let meta: Vec<&String> = m
                    .exports
                    .iter()
                    .filter(|e| {
                        matches!(
                            e.as_str(),
                            "metadata"
                                | "generateMetadata"
                                | "revalidate"
                                | "dynamic"
                                | "dynamicParams"
                                | "generateStaticParams"
                        )
                    })
                    .collect();
                out.push(("pageExports", nil_vec(&meta)));
                out.push(("tier", json!(m.tier)));
            }
        }
        let (data, rel) = match self.read_built(&p.route, 8 << 20) {
            Ok(x) => x,
            Err(e) => {
                out.push(("built", json!(false)));
                out.push(("hint", json!(e)));
                return json_result(go_map(out));
            }
        };
        let info = parse_html_info(&String::from_utf8_lossy(&data));
        out.push(("built", json!(true)));
        out.push(("html", json!(rel)));
        out.push((
            "head",
            go_map(vec![
                ("lang", json!(info.lang)),
                ("title", json!(info.title)),
                ("canonical", json!(info.canonical)),
                ("meta", json!(info.meta)),
                ("jsonLdTypes", json!(info.json_ld)),
                ("links", nil_vec(&info.links)),
                ("stylesheets", nil_vec(&info.stylesheets)),
                ("scripts", nil_vec(&info.scripts)),
            ]),
        ));
        let get = |k: &str| info.meta.get(k).map_or("", String::as_str);
        let mut missing = Vec::new();
        if info.title.is_empty() {
            missing.push("title");
        }
        if get("description").is_empty() {
            missing.push("meta description");
        }
        if info.canonical.is_empty() {
            missing.push("canonical link");
        }
        if get("og:title").is_empty() {
            missing.push("og:title");
        }
        out.push(("missing", nil_vec(&missing)));
        json_result(go_map(out))
    }

    pub(super) fn get_rendered_html(&self, a: &Value) -> ToolResult {
        let p = match self.find_page(&Self::page_target(a)) {
            Ok(p) => p,
            Err(e) => return error(e),
        };
        let (data, rel) = match self.read_built(&p.route, 16 << 20) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        let full = String::from_utf8_lossy(&data).into_owned();
        let mut doc = match arg_str(a, "part").as_str() {
            "" | "full" => full.clone(),
            "head" => split_html(&full).0,
            "body" => split_html(&full).1,
            _ => return error("part must be one of: full, head, body"),
        };
        if arg_str(a, "format") == "text" {
            doc = parse_html_info(&full).text;
        }
        let offset = arg_int(a, "offset", 0);
        let mut offset = if offset < 0 || offset as usize > doc.len() {
            doc.len()
        } else {
            offset as usize
        };
        while !doc.is_char_boundary(offset) {
            offset -= 1;
        }
        let max = clamp_int(a, "maxBytes", 64 << 10, 512 << 10) as usize;
        let (chunk, cut) = truncate_text(&doc[offset..], max);
        let next = if cut {
            (offset + chunk.len()).to_string()
        } else {
            String::new()
        };
        json_result(go_map(vec![
            ("route", json!(p.route)),
            ("file", json!(rel)),
            ("totalBytes", json!(doc.len())),
            ("offset", json!(offset)),
            ("returnedBytes", json!(chunk.len())),
            ("nextOffset", json!(next)),
            ("html", json!(chunk)),
        ]))
    }

    pub(super) fn render_preview(&self, a: &Value) -> ToolResult {
        let p = match self.find_page(&Self::page_target(a)) {
            Ok(p) => p,
            Err(e) => return error(e),
        };
        if arg_bool(a, "rebuild", false)
            && let Err(f) = self.run_build()
        {
            return error(format!("build failed: {}\n\n{}", f.msg, f.out));
        }
        let (data, rel) = match self.read_built(&p.route, 16 << 20) {
            Ok(x) => x,
            Err(e) => return error(format!("{e} (or pass rebuild: true)")),
        };
        let info = parse_html_info(&String::from_utf8_lossy(&data));
        let limit = clamp_int(a, "limit", 30, 200) as usize;
        let (mut internal, mut external) = (0, 0);
        let mut anchors = Vec::new();
        for an in &info.anchors {
            if an.href.contains("://") || an.href.starts_with("//") {
                external += 1;
            } else {
                internal += 1;
            }
            if anchors.len() < limit {
                anchors.push(json!({"href": an.href, "text": an.text}));
            }
        }
        let missing_alt = info.images.iter().filter(|i| !i.has_alt).count();
        let imgs: Vec<Value> = info
            .images
            .iter()
            .take(limit)
            .map(|i| json!({"src": i.src, "alt": i.alt, "hasAlt": i.has_alt}))
            .collect();
        let heads: Vec<_> = info.headings.iter().take(limit).cloned().collect();
        let (text, cut) = truncate_text(
            &info.text,
            clamp_int(a, "textChars", 1500, 20000) as usize,
        );
        let landmarks = if info.landmarks.is_empty() {
            Value::Null
        } else {
            json!(info.landmarks)
        };
        json_result(go_map(vec![
            ("route", json!(p.route)),
            ("file", json!(rel)),
            ("lang", json!(info.lang)),
            ("title", json!(info.title)),
            (
                "description",
                json!(info.meta.get("description").cloned().unwrap_or_default()),
            ),
            ("landmarks", landmarks),
            ("headings", nil_vec(&heads)),
            (
                "links",
                go_map(vec![
                    ("internal", json!(internal)),
                    ("external", json!(external)),
                    ("sample", nil_vec(&anchors)),
                ]),
            ),
            (
                "images",
                go_map(vec![
                    ("count", json!(info.images.len())),
                    ("missingAlt", json!(missing_alt)),
                    ("sample", json!(imgs)),
                ]),
            ),
            ("forms", json!(info.forms)),
            ("buttons", json!(info.buttons)),
            ("scripts", json!(info.scripts.len())),
            ("stylesheets", json!(info.stylesheets.len())),
            ("words", json!(info.text_words)),
            ("text", json!(text)),
            ("textTruncated", json!(cut)),
            (
                "note",
                json!(
                    "a structural text rendering of the built HTML (no layout or paint); use page_check for a real browser"
                ),
            ),
        ]))
    }
}
