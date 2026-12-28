//! The build-backed read tools: build, explain, impact, list_routes,
//! read_page and the krate://graph resource (Go's assembleSiteGraph,
//! build/sitegraph.go and the segment model of build/segments.go).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::service::Service;
use super::tools::{ToolResult, arg_str, error, go_map, json_result};

/// One route of the site graph (Go's SiteGraphRoute).
#[derive(Serialize, Clone, Debug, Default)]
pub struct GraphRoute {
    pub route: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub mode: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
    pub built: bool,
    #[serde(rename = "staticOnly", skip_serializing_if = "std::ops::Not::not")]
    pub static_only: bool,
    #[serde(rename = "notFound", skip_serializing_if = "String::is_empty")]
    pub not_found: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub forbidden: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unauthorized: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependents: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub bytes: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// One directory's segment pages (Go's SiteGraphSegment).
#[derive(Serialize, Clone, Debug, Default)]
pub struct GraphSegment {
    pub dir: String,
    #[serde(rename = "notFound", skip_serializing_if = "String::is_empty")]
    pub not_found: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub forbidden: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unauthorized: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub group: bool,
}

/// The compiled site (Go's SiteGraph).
#[derive(Serialize, Clone, Debug, Default)]
pub struct SiteGraph {
    pub root: String,
    pub routes: Vec<GraphRoute>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<GraphSegment>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, Vec<String>>,
}

fn segment_kind(base: &str) -> Option<usize> {
    Some(match base {
        "404" | "not-found" => 0,
        "500" | "error" => 1,
        "403" | "forbidden" => 2,
        "401" | "unauthorized" => 3,
        _ => return None,
    })
}

fn kind_html(kind: usize) -> &'static str {
    ["404.html", "500.html", "403.html", "401.html"][kind]
}

fn is_route_group(seg: &str) -> bool {
    seg.len() > 2 && seg.starts_with('(') && seg.ends_with(')') && !seg.starts_with("(.")
}

fn has_slot(rel: &str) -> bool {
    rel.split('/').any(|s| s.len() > 1 && s.starts_with('@'))
}

/// Go's segmentDirKey: the page's directory under pagesDir ("" for the root).
fn dir_key(page: &Path, pages_dir: &Path) -> String {
    let Some(dir) = page.parent() else {
        return String::new();
    };
    match dir.strip_prefix(pages_dir) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.to_string_lossy().replace('\\', "/"),
        _ => String::new(),
    }
}

/// One directory's segment pages (Go's SegmentEntry).
#[derive(Clone, Default)]
struct Entry {
    key: String,
    dir: String,
    group: bool,
    pages: [String; 4],
}

/// Go's segmentModel: the entries and the source of each segment HTML.
struct Segments {
    entries: Vec<Entry>,
    sources: HashMap<String, String>,
}

impl Segments {
    fn load(root: &Path, pages_dir: &Path) -> Segments {
        let mut files = Vec::new();
        walk_pages(pages_dir, &mut files);
        files.sort();
        let mut by_key: BTreeMap<String, Entry> = BTreeMap::new();
        let mut sources = HashMap::new();
        for f in files {
            let rel_pages = f
                .strip_prefix(pages_dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if has_slot(&rel_pages) {
                continue;
            }
            let Some(kind) = f
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(segment_kind)
            else {
                continue;
            };
            let key = dir_key(&f, pages_dir);
            let html = if key.is_empty() {
                kind_html(kind).to_owned()
            } else {
                format!("{key}/{}", kind_html(kind))
            };
            let rel = f
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| f.to_string_lossy().into_owned());
            sources.insert(html.clone(), rel);
            let e = by_key.entry(key.clone()).or_insert_with(|| Entry {
                dir: key
                    .split('/')
                    .filter(|s| !s.is_empty() && !is_route_group(s))
                    .collect::<Vec<_>>()
                    .join("/"),
                group: key.split('/').any(is_route_group),
                key,
                ..Default::default()
            });
            e.pages[kind] = html;
        }
        Segments {
            entries: by_key.into_values().collect(),
            sources,
        }
    }

    fn graph(&self) -> Vec<GraphSegment> {
        self.entries
            .iter()
            .map(|e| {
                let src = |k: usize| self.sources.get(&e.pages[k]).cloned().unwrap_or_default();
                GraphSegment {
                    dir: format!("/{}", e.dir),
                    not_found: src(0),
                    error: src(1),
                    forbidden: src(2),
                    unauthorized: src(3),
                    group: e.group,
                }
            })
            .collect()
    }

    /// Go's LookupSegmentPage for a matched route: the nearest directory,
    /// walking up from the page's own, with a page of the kind.
    fn source_for(&self, kind: usize, root: &Path, pages_dir: &Path, source: &str) -> String {
        if source.is_empty() || self.entries.is_empty() {
            return String::new();
        }
        let mut dir = dir_key(&root.join(source), pages_dir);
        loop {
            if let Some(e) = self.entries.iter().find(|e| e.key == dir)
                && !e.pages[kind].is_empty()
            {
                return self
                    .sources
                    .get(&e.pages[kind])
                    .cloned()
                    .unwrap_or_default();
            }
            if dir.is_empty() {
                return String::new();
            }
            dir = dir
                .rfind('/')
                .map_or(String::new(), |i| dir[..i].to_owned());
        }
    }
}

const PAGE_EXTS: &[&str] = &["tsx", "ts", "jsx", "js", "md", "mdx"];

fn walk_pages(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_pages(&p, out);
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| PAGE_EXTS.contains(&x.to_ascii_lowercase().as_str()))
        {
            out.push(p);
        }
    }
}

/// Go's isRootRouteOutput.
fn is_root_output(name: &str) -> bool {
    name == "index.html"
        || (name.starts_with("index.") && (name.contains(".js") || name.contains(".css")))
}

/// Go's routeOutputs: the files under the route's output directory.
fn route_outputs(out_dir: &Path, route: &str) -> (Vec<String>, u64) {
    let name = route.trim_matches('/');
    let mut outs = Vec::new();
    let mut total = 0;
    if name.is_empty() {
        if let Ok(rd) = std::fs::read_dir(out_dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if e.path().is_dir() || !is_root_output(&n) {
                    continue;
                }
                total += e.metadata().map_or(0, |m| m.len());
                outs.push(n);
            }
        }
    } else {
        fn walk(base: &Path, dir: &Path, outs: &mut Vec<String>, total: &mut u64) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, outs, total);
                } else {
                    if let Ok(rel) = p.strip_prefix(base) {
                        outs.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                    *total += e.metadata().map_or(0, |m| m.len());
                }
            }
        }
        walk(out_dir, &out_dir.join(name), &mut outs, &mut total);
    }
    outs.sort();
    (outs, total)
}

/// A failed build: a summary, the formatted diagnostics and the
/// diagnostics themselves.
pub(super) struct BuildFail {
    pub msg: String,
    pub out: String,
    pub diags: Vec<krate_diag::Diagnostic>,
}

/// A finished build: the report and its log.
pub(super) struct BuildRun {
    pub report: krate_build::BuildReport,
    pub out_dir: PathBuf,
    pub log: String,
    /// The API route sources (absolute).
    pub api: Vec<String>,
}

impl Service {
    fn rel_of(&self, p: &str) -> String {
        let path = Path::new(p);
        match path.strip_prefix(&self.root) {
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => p.replace('\\', "/"),
        }
    }

    /// Go's runBuild: builds the site (quality gates excluded) and returns
    /// the report with a log of what was written.
    pub(super) fn run_build(&self) -> Result<BuildRun, BuildFail> {
        let cfg = self.config().map_err(|e| BuildFail {
            msg: e,
            out: String::new(),
            diags: Vec::new(),
        })?;
        let builder = krate_build::Builder::for_project(&self.root, (*cfg).clone());
        let report = match builder.build(&krate_build::BuildOptions {
            skip_checks: true,
            ..Default::default()
        }) {
            Ok(r) => r,
            Err(f) => {
                let out = krate_diag::format_diagnostics(&f.diagnostics);
                let n = f
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == krate_diag::Severity::Error)
                    .count();
                return Err(BuildFail {
                    msg: format!("{n} error(s)"),
                    out,
                    diags: f.diagnostics,
                });
            }
        };
        let mut log = String::new();
        for r in &report.routes {
            log.push_str(&format!("  > {}\n    + {}\n", r.source, r.html_file));
        }
        let api = builder
            .server_routes()
            .api
            .iter()
            .map(|(_, p)| p.to_string_lossy().into_owned())
            .collect();
        Ok(BuildRun {
            report,
            out_dir: builder.out_dir(),
            log,
            api,
        })
    }

    /// Go's SiteGraph, after a build.
    pub(super) fn graph_of(&self, run: &BuildRun) -> Result<SiteGraph, String> {
        let cfg = self.config()?;
        let routes = super::pages::route_list(&self.root, &cfg)?;
        // Page source (absolute) to the files its compilation read.
        let mut page_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for p in &run.report.app.pages {
            let Some(r) = run
                .report
                .routes
                .iter()
                .find(|r| r.html_file == p.html_file)
            else {
                continue;
            };
            let abs = self.root.join(&r.source).to_string_lossy().into_owned();
            let deps = page_deps.entry(abs).or_default();
            // Files outside the project (package internals) are left out.
            for i in p
                .inputs
                .iter()
                .filter(|i| Path::new(i).starts_with(&self.root))
            {
                if !deps.contains(i) {
                    deps.push(i.clone());
                }
            }
        }
        // An API route is its own module graph's entry, as in Go.
        for a in &run.api {
            page_deps
                .entry(a.clone())
                .or_insert_with(|| vec![a.clone()]);
        }
        let mut dep_graph: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (page, deps) in &page_deps {
            for d in deps {
                let pages = dep_graph.entry(d.clone()).or_default();
                if !pages.contains(page) {
                    pages.push(page.clone());
                }
            }
        }
        let rels = |v: &[String]| v.iter().map(|p| self.rel_of(p)).collect::<Vec<_>>();
        let pages_dir = self.root.join(&cfg.pages_dir);
        let segs = Segments::load(&self.root, &pages_dir);
        let mut g = SiteGraph {
            root: ".".into(),
            segments: segs.graph(),
            ..Default::default()
        };
        for r in routes {
            let abs = if r.source.is_empty() {
                String::new()
            } else {
                self.root.join(&r.source).to_string_lossy().into_owned()
            };
            let (outputs, bytes) = route_outputs(&run.out_dir, &r.route);
            g.routes.push(GraphRoute {
                dependencies: page_deps.get(&abs).map(|d| rels(d)).unwrap_or_default(),
                dependents: dep_graph.get(&abs).map(|d| rels(d)).unwrap_or_default(),
                not_found: segs.source_for(0, &self.root, &pages_dir, &r.source),
                error: segs.source_for(1, &self.root, &pages_dir, &r.source),
                forbidden: segs.source_for(2, &self.root, &pages_dir, &r.source),
                unauthorized: segs.source_for(3, &self.root, &pages_dir, &r.source),
                route: r.route,
                source: r.source,
                mode: r.mode,
                params: r.params,
                built: r.built,
                static_only: r.static_only,
                outputs,
                bytes,
            });
        }
        for (f, pages) in dep_graph {
            g.files.insert(self.rel_of(&f), rels(&pages));
        }
        Ok(g)
    }

    /// Go's assembleSiteGraph: the error carries the build output.
    fn assemble_graph(&self) -> Result<SiteGraph, String> {
        let run = self
            .run_build()
            .map_err(|f| format!("build failed: {}\n\n{}", f.msg, f.out))?;
        self.graph_of(&run)
            .map_err(|e| format!("assembling site graph: {e}\n\n{}", run.log))
    }

    /// The krate://graph resource.
    pub(super) fn site_graph(&self) -> Result<Value, String> {
        let g = self.assemble_graph()?;
        Ok(serde_json::to_value(&g).unwrap_or_default())
    }

    pub(super) fn list_routes(&self, _a: &Value) -> ToolResult {
        let routes = self
            .config()
            .and_then(|cfg| super::pages::route_list(&self.root, &cfg));
        match routes {
            Ok(r) => json_result(go_map(vec![
                ("count", json!(r.len())),
                ("routes", serde_json::to_value(&r).unwrap_or_default()),
            ])),
            Err(e) => error(format!("listing routes: {e}")),
        }
    }

    fn looks_like_source_path(target: &str) -> bool {
        if !target.contains(['/', '\\']) {
            return false;
        }
        let ext = Path::new(target)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        matches!(
            ext.as_str(),
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" | "md" | "mdx"
        )
    }

    pub(super) fn read_page(&self, a: &Value) -> ToolResult {
        let mut target = arg_str(a, "route");
        if target.is_empty() {
            target = arg_str(a, "source");
        }
        if target.is_empty() {
            return error("provide route or source");
        }
        let format = match arg_str(a, "format").as_str() {
            "" => "source".to_string(),
            f @ ("source" | "ast" | "html" | "all") => f.to_string(),
            _ => return error("format must be one of: source, ast, html, all"),
        };
        let mut lookup = target.clone();
        if Self::looks_like_source_path(&target) {
            let mut t = target.clone();
            if Path::new(&t).is_absolute() {
                match Path::new(&t).strip_prefix(&self.root) {
                    Ok(r) => t = r.to_string_lossy().into_owned(),
                    Err(_) => {
                        return error(format!("refusing to read outside the project: {target}"));
                    }
                }
            }
            let (abs, rel) = match self.resolve_project_path(&t) {
                Ok(v) => v,
                Err(e) => return error(e),
            };
            if self.policy.denied(&rel) {
                return error(format!(
                    "refusing to read {rel}: it {}",
                    self.policy.denied_reason(&rel)
                ));
            }
            lookup = abs.to_string_lossy().into_owned();
        }
        let cfg = match self.config() {
            Ok(c) => c,
            Err(e) => return error(e),
        };
        let d = match super::pages::page_detail(&self.root, &cfg, &lookup, &format) {
            Ok(d) => d,
            Err(e) => return error(e),
        };
        if !d.source_path.as_os_str().is_empty() {
            let Ok(rel) = d.source_path.strip_prefix(&self.root) else {
                return error(format!(
                    "refusing to read outside the project: {}",
                    d.source_path.display()
                ));
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if self.policy.denied(&rel) {
                return error(format!(
                    "refusing to read {rel}: it {}",
                    self.policy.denied_reason(&rel)
                ));
            }
        }
        json_result(serde_json::to_value(&d).unwrap_or_default())
    }

    pub(super) fn build_tool(&self, _a: &Value) -> ToolResult {
        self.log_message("info", "building site");
        let run = match self.run_build() {
            Ok(r) => r,
            Err(f) => return error(format!("build failed: {}\n\n{}", f.msg, f.out)),
        };
        let routes = self
            .config()
            .and_then(|cfg| super::pages::route_list(&self.root, &cfg))
            .map_or(0, |r| r.len());
        self.log_message("info", "build complete");
        json_result(go_map(vec![
            ("ok", json!(true)),
            ("routes", json!(routes)),
            ("output", json!(run.log.trim())),
        ]))
    }

    pub(super) fn explain(&self, a: &Value) -> ToolResult {
        let target = match super::tools::require_str(a, "route") {
            Ok(t) => t,
            Err(r) => return r,
        };
        let g = match self.assemble_graph() {
            Ok(g) => g,
            Err(e) => return error(e),
        };
        let want = super::pages::normalize_route(&target);
        match g.routes.iter().find(|r| r.route == want) {
            Some(r) => json_result(serde_json::to_value(r).unwrap_or_default()),
            None => error(format!(
                "route {} not found in the built site",
                super::policy::quote(&target)
            )),
        }
    }

    pub(super) fn impact(&self, a: &Value) -> ToolResult {
        let target = arg_str(a, "path");
        let route = arg_str(a, "route");
        if target.is_empty() && route.is_empty() {
            return error("provide path or route");
        }
        let g = match self.assemble_graph() {
            Ok(g) => g,
            Err(e) => return error(e),
        };
        #[derive(Serialize, Default)]
        struct Impact {
            #[serde(skip_serializing_if = "String::is_empty")]
            path: String,
            #[serde(skip_serializing_if = "String::is_empty")]
            route: String,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            dependents: Vec<String>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            dependencies: Vec<String>,
        }
        let mut res = Impact::default();
        if !route.is_empty() {
            let want = super::policy::normalize(route.trim_start_matches('/'));
            let Some(r) = g
                .routes
                .iter()
                .find(|r| r.route == route || r.route.trim_start_matches('/') == want)
            else {
                return error(format!("route not found: {route}"));
            };
            res.route = r.route.clone();
            res.dependents = r.dependents.clone();
            res.dependencies = r.dependencies.clone();
        } else {
            res.path = super::policy::normalize(&target);
            res.dependents = g.files.get(&res.path).cloned().unwrap_or_default();
        }
        json_result(serde_json::to_value(&res).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_pages_resolve_like_go() {
        let d = tempfile::tempdir().unwrap();
        let pages = d.path().join("src/pages");
        for f in [
            "404.tsx",
            "blog/error.tsx",
            "(shop)/cart/not-found.tsx",
            "@modal/404.tsx",
            "blog/[slug].tsx",
            "(shop)/cart/index.tsx",
        ] {
            let p = pages.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "export default () => null;\n").unwrap();
        }
        let segs = Segments::load(d.path(), &pages);
        let g = segs.graph();
        let dirs: Vec<(&str, bool)> = g.iter().map(|s| (s.dir.as_str(), s.group)).collect();
        assert_eq!(dirs, [("/", false), ("/cart", true), ("/blog", false)]);
        let src = "src/pages/blog/[slug].tsx";
        assert_eq!(
            segs.source_for(0, d.path(), &pages, src),
            "src/pages/404.tsx"
        );
        assert_eq!(
            segs.source_for(1, d.path(), &pages, src),
            "src/pages/blog/error.tsx"
        );
        let cart = "src/pages/(shop)/cart/index.tsx";
        assert_eq!(
            segs.source_for(0, d.path(), &pages, cart),
            "src/pages/(shop)/cart/not-found.tsx"
        );
        assert_eq!(segs.source_for(2, d.path(), &pages, cart), "");
    }

    #[test]
    fn root_outputs_keep_the_root_page_files() {
        assert!(is_root_output("index.html"));
        assert!(is_root_output("index.ab12cd.js"));
        assert!(!is_root_output("404.html"));
        assert!(!is_root_output("sitemap.xml"));
    }
}
