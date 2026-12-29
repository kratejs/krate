//! Server bundles: `.krate/server-bundles/<page>.server.mjs`, the page
//! module and its project imports in one ES module for Node, for pages
//! rendered per request (SSR, ISR, streaming, async server components).
//!
//! Each exports the page (`default`, and its other exports) and
//! `render(props)`, which renders it with @krate/runtime's server
//! renderer. JSX compiles to the server JSX runtime, `react` to the
//! runtime's server shim (`@krate/runtime/react-server`, which has no
//! client-only hooks, so a page that calls one fails the build), CSS
//! modules to their class maps, and packages stay imports resolved from
//! node_modules at run time. The runtime is bundled in, so a bundle runs
//! where the project's dependencies are installed.
//!
//! Next to each bundle, `<page>.watch.json` lists the files it was built
//! from (what a dev server watches to rebuild it) and `<page>.css.json` the
//! class maps of the CSS modules it uses.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use krate_diag::Diagnostic;

use crate::app::{AppConfig, CompiledPage, runtime_self_resolve, write_file};
use crate::bundler::{BundleRequest, Bundler, EntryPoint, Platform};
use crate::client::ClientCompiler;
use crate::embedded::{self, Owner};

/// A written server bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerBundle {
    pub route: String,
    /// The bundle, relative to the output directory.
    pub file: String,
    /// Source files it was built from, sorted.
    pub watch_files: Vec<String>,
    /// CSS module path to class map.
    pub css_modules: BTreeMap<String, BTreeMap<String, String>>,
}

/// The directory of server bundles, relative to the output directory (it
/// is published with the pages it renders).
pub const SERVER_BUNDLE_DIR: &str = ".krate/server-bundles";

/// Builds the server bundles of the pages rendered per request.
pub fn build_server_bundles(
    cfg: &AppConfig,
    pages: &[CompiledPage],
    compiler: &Arc<ClientCompiler>,
    bundler: &dyn Bundler,
    tiers: &Arc<crate::tiers::TierAnalyzer>,
) -> Result<(Vec<ServerBundle>, Vec<Diagnostic>), Vec<Diagnostic>> {
    let pages: Vec<&CompiledPage> = pages.iter().filter(|p| p.request_time).collect();
    let dir = cfg.out_dir.join(SERVER_BUNDLE_DIR);
    if pages.is_empty() {
        let _ = std::fs::remove_dir_all(&dir);
        return Ok(Default::default());
    }
    // Async pages (server components) are bundled apart: their modules
    // are in server form, with their islands as hosts.
    let order: Vec<String> = pages.iter().map(|p| p.page.route.clone()).collect();
    let (server, plain): (Vec<&CompiledPage>, Vec<&CompiledPage>) =
        pages.into_iter().partition(|p| p.server_islands.is_some());
    // So are those of the engine in the server's process.
    let here = |p: &&CompiledPage| cfg.embedded.pages && !embedded::wants_node(&p.page.source);
    let mut outs = Vec::new();
    let mut warnings = Vec::new();
    for (group, here) in [plain, server].into_iter().flat_map(|g| {
        let (engine, node): (Vec<_>, Vec<_>) = g.into_iter().partition(here);
        [(node, false), (engine, true)]
    }) {
        if group.is_empty() {
            continue;
        }
        let has_islands = group[0].server_islands.is_some();
        let request = |without: &BTreeSet<String>| {
            let mut req = server_request(cfg, compiler);
            if here {
                embedded::request(cfg, &mut req);
            }
            // Pages only: what an API route or an image route renders is no
            // page of the site.
            crate::client::locate_sources(&mut req, tiers);
            req.resolve_hook = Some(Arc::new(crate::app::AliasHook::new(tiers.clone())));
            if has_islands {
                let renderers = crate::server_islands::Renderers {
                    cfg,
                    tiers,
                    krate: true,
                    without,
                };
                crate::server_islands::server_request(&mut req, &group, Some(&renderers));
            }
            for p in &group {
                let id = format!("krate:server/{}", p.page.slug);
                req.virtual_modules.insert(id.clone(), server_entry(p));
                req.entries.push(EntryPoint {
                    name: p.page.slug.clone(),
                    module: id,
                });
            }
            req
        };
        // Islands whose modules cannot be bundled for the server render in
        // the browser only.
        let (cache_name, ids) = match (has_islands, here) {
            (true, false) => (
                "server-islands",
                crate::server_islands::island_ids(&group, true),
            ),
            (true, true) => (
                "server-islands-opon",
                crate::server_islands::island_ids(&group, true),
            ),
            (false, false) => ("server-plain", BTreeSet::new()),
            (false, true) => ("server-plain-opon", BTreeSet::new()),
        };
        let (mut out, left_out) = crate::server_islands::bundle_with_islands(ids, |without| {
            crate::app::bundle_cached(cfg, cache_name, &request(without), bundler, compiler)
        })?;
        warnings.extend(crate::server_islands::left_out_warnings(
            &group, &left_out, compiler,
        ));
        if here {
            let owners: Vec<Owner<'_>> = group
                .iter()
                .map(|p| Owner {
                    entry: &p.page.slug,
                    file: &p.page.source,
                    page: true,
                })
                .collect();
            embedded::check(cfg, &out, &owners)?;
        }
        let icons = crate::server_icons::fill(cfg, &group, &mut out, compiler)?;
        outs.push((out, group, icons));
    }
    let _ = std::fs::remove_dir_all(&dir);
    for (out, _, _) in &outs {
        for f in &out.files {
            let contents = crate::app::server_file(cfg, &f.path, &f.contents);
            write_file(&dir.join(&f.path), &contents)?;
        }
    }
    let mut bundles = Vec::new();
    for (out, p, icons) in outs
        .iter()
        .flat_map(|(o, g, i)| g.iter().map(move |p| (o, *p, i)))
    {
        let entry = out.entry(&p.page.slug).ok_or_else(|| {
            vec![Diagnostic::error(format!(
                "no server bundle for {}",
                p.page.route
            ))]
        })?;
        let mut watch: Vec<String> = Vec::new();
        let mut css_modules = BTreeMap::new();
        for f in out.static_closure(&entry.path) {
            let Some(file) = out.file(&f) else { continue };
            for m in &file.modules {
                let m = &krate_frontend::resolve::file_of_module(m).to_owned();
                if !PathBuf::from(m).is_absolute() || watch.contains(m) {
                    continue;
                }
                watch.push(m.clone());
                if m.ends_with(".module.css")
                    && let Some(s) = compiler.stylesheet(m)
                {
                    css_modules.insert(m.clone(), s.classes.clone());
                }
            }
        }
        // The page's own modules are watched even when inlined away.
        for m in &p.modules {
            if !watch.contains(m) {
                watch.push(m.clone());
            }
        }
        for f in icons {
            if !watch.contains(f) {
                watch.push(f.clone());
            }
        }
        watch.sort();
        let base = entry
            .path
            .trim_end_matches(embedded::SUFFIX)
            .trim_end_matches(".mjs")
            .trim_end_matches(".server");
        write_file(
            &dir.join(format!("{base}.watch.json")),
            serde_json::to_string_pretty(&watch)
                .unwrap_or_default()
                .as_bytes(),
        )?;
        write_file(
            &dir.join(format!("{base}.css.json")),
            serde_json::to_string_pretty(&css_modules)
                .unwrap_or_default()
                .as_bytes(),
        )?;
        bundles.push(ServerBundle {
            route: p.page.route.clone(),
            file: format!("{SERVER_BUNDLE_DIR}/{}", entry.path),
            watch_files: watch,
            css_modules,
        });
    }
    bundles.sort_by_key(|b| order.iter().position(|r| *r == b.route));
    Ok((bundles, warnings))
}

const RUNTIME_TAGS: &str = "krate:runtime-server-tags";

/// API routes and middleware to bundle for the server.
#[derive(Clone, Debug, Default)]
pub struct ServerRoutes {
    /// `(route, module)`: `/api/users/[id]` and its source.
    pub api: Vec<(String, PathBuf)>,
    pub middleware: Option<PathBuf>,
}

/// The bundled API routes and middleware (paths relative to the output).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuiltServerRoutes {
    pub api: Vec<(String, String)>,
    pub middleware: Option<String>,
    /// The source files the bundles were built from.
    pub watch_files: Vec<String>,
    /// `export const maxDuration` of API routes that set one, in seconds.
    pub max_duration: BTreeMap<String, i64>,
}

/// The directory of API route and middleware bundles, relative to the
/// output directory.
pub const SERVER_ROUTES_DIR: &str = ".krate/server";

/// Bundles the API routes and middleware: one ES module each in
/// `.krate/server`, sharing chunks. For Node, packages are left to
/// node_modules; for the engine in the server (see [`crate::embedded`]) they
/// are in the bundle.
pub fn build_server_routes(
    cfg: &AppConfig,
    compiler: &Arc<ClientCompiler>,
    bundler: &dyn Bundler,
    tiers: &Arc<crate::tiers::TierAnalyzer>,
) -> Result<BuiltServerRoutes, Vec<Diagnostic>> {
    crate::actions::build_action_bundles(cfg, compiler, bundler, tiers)?;
    let routes = &cfg.server_routes;
    let dir = cfg.out_dir.join(SERVER_ROUTES_DIR);
    if routes.api.is_empty() && routes.middleware.is_none() {
        // Dev page builds pass empty server_routes while dev-out/.krate/server
        // already holds the API/middleware bundles built at startup; only
        // clear stale server routes on a full published build.
        if cfg.publish {
            let _ = std::fs::remove_dir_all(&dir);
        }
        return Ok(BuiltServerRoutes::default());
    }
    let _ = std::fs::remove_dir_all(&dir);
    let name_of = |i: usize, route: &str| {
        let slug: String = route
            .trim_start_matches('/')
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("r{i}-{slug}")
    };
    // Each entry with its module, and whether the engine in the server runs it.
    let runs_here = |on: bool, file: &Path| on && !embedded::wants_node(file);
    let mut entries: Vec<(String, &Path, bool)> = routes
        .api
        .iter()
        .enumerate()
        .map(|(i, (route, file))| {
            let here = runs_here(cfg.embedded.api, file);
            (name_of(i, route), file.as_path(), here)
        })
        .collect();
    if let Some(m) = &routes.middleware {
        let here = runs_here(cfg.embedded.middleware, m);
        entries.push(("middleware".into(), m, here));
    }
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut built = BuiltServerRoutes::default();
    for here in [false, true] {
        let group: Vec<_> = entries.iter().filter(|(_, _, h)| *h == here).collect();
        if group.is_empty() {
            continue;
        }
        let mut req = server_request(cfg, compiler);
        req.resolve_hook = Some(Arc::new(crate::app::AliasHook::new(tiers.clone())));
        req.entry_names = "[name].mjs".into();
        if here {
            embedded::request(cfg, &mut req);
        }
        for (name, file, _) in &group {
            req.entries.push(EntryPoint {
                name: name.clone(),
                module: file.to_string_lossy().into_owned(),
            });
        }
        let cache_name = if here {
            "server-routes-opon"
        } else {
            "server-routes"
        };
        let out = crate::app::bundle_cached(cfg, cache_name, &req, bundler, compiler)?;
        if here {
            let owners: Vec<Owner<'_>> = group
                .iter()
                .map(|(name, file, _)| Owner {
                    entry: name,
                    file,
                    page: false,
                })
                .collect();
            embedded::check(cfg, &out, &owners)?;
        }
        for f in &out.files {
            let contents = crate::app::server_file(cfg, &f.path, &f.contents);
            write_file(&dir.join(&f.path), &contents)?;
        }
        for (name, _, _) in &group {
            let e = out
                .entry(name)
                .ok_or_else(|| vec![Diagnostic::error(format!("no server bundle for {name}"))])?;
            files.insert(name.clone(), format!("{SERVER_ROUTES_DIR}/{}", e.path));
        }
        built.watch_files.extend(out.watch_files.iter().cloned());
    }
    built.watch_files.sort();
    built.watch_files.dedup();
    for (i, (route, _)) in routes.api.iter().enumerate() {
        let file = files[&name_of(i, route)].clone();
        built.api.push((route.clone(), file));
    }
    built.middleware = files.remove("middleware");
    for (route, file) in &routes.api {
        let Ok(src) = std::fs::read_to_string(file) else {
            continue;
        };
        let path = file.to_string_lossy();
        let alloc = oxc_allocator::Allocator::default();
        let st = oxc_span::SourceType::from_path(file).unwrap_or_default();
        let ret = oxc_parser::Parser::new(&alloc, &src, st).parse();
        let (secs, warnings) =
            krate_frontend::graph::route::api_max_duration(&ret.program, &src, &path);
        for w in warnings {
            krate_diag::errln!("  {path}: {w}");
        }
        if secs > 0 {
            built.max_duration.insert(route.clone(), secs);
        }
    }
    Ok(built)
}

// Published 0.6.0 predates streaming and table host exports. Use buffered
// rendering for that runtime and the same table transform as current builds.
fn render_helpers(dist: &Path) -> String {
    let modern = "export { renderToStreamAsync, tableHosts } from '@krate/runtime/server';";
    if dist.join("table-hosts.js").is_file() {
        return modern.into();
    }
    let Ok(source) = std::fs::read_to_string(dist.join("server.js")) else {
        return modern.into();
    };
    let mut helpers = String::new();
    if source.contains("renderToStreamAsync") {
        helpers.push_str("export { renderToStreamAsync } from '@krate/runtime/server';\n");
    } else {
        helpers.push_str(
            "export { renderToStringAsync as renderToStreamAsync } from '@krate/runtime/server';\n",
        );
    }
    if source.contains("tableHosts") {
        helpers.push_str("export { tableHosts } from '@krate/runtime/server';");
    } else {
        helpers.push_str(include_str!("../../../packages/runtime/src/table-hosts.ts"));
    }
    helpers
}

#[test]
fn migrate_legacy_runtime_buffers_streams_and_keeps_table_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.js");
    std::fs::write(&path, "export function renderToStringAsync(){}").unwrap();
    let legacy = render_helpers(dir.path());
    assert!(legacy.contains("renderToStringAsync as renderToStreamAsync"));
    assert!(legacy.contains("export function tableHosts"));
    std::fs::write(path, "export {tableHosts, renderToStreamAsync}").unwrap();
    let modern = render_helpers(dir.path());
    assert!(!modern.contains("renderToStringAsync as"));
    assert!(modern.contains("export { tableHosts }"));
}

pub(crate) fn server_request(cfg: &AppConfig, compiler: &Arc<ClientCompiler>) -> BundleRequest {
    let mut req = BundleRequest::new(Platform::Node, &cfg.root);
    req.virtual_modules.insert(
        "krate:render-helpers.ts".into(),
        render_helpers(&cfg.runtime_dist),
    );
    req.minify = false;
    req.entry_names = "[name].server.mjs".into();
    req.chunk_names = "chunks/[name]-[hash].mjs".into();
    req.asset_names = "assets/[name]-[hash][extname]".into();
    req.jsx_import_source = Some("@krate/runtime/server".into());
    req.alias = vec![
        ("react".into(), "@krate/runtime/react-server".into()),
        (
            "react/jsx-runtime".into(),
            "@krate/runtime/server/jsx-runtime".into(),
        ),
    ];
    // `import { Head } from "@krate/runtime"` renders with the server
    // renderer's tags (the client entry's are inert on the server).
    req.virtual_modules.insert(
        RUNTIME_TAGS.into(),
        format!(
            "export * from {:?};\nexport {{ Head, Suspense, Script, Style, Link, Image, SyntaxHighlight }} from \"@krate/runtime/server\";\nexport {{ Icon }} from {:?};\n",
            cfg.runtime_dist.join("index.js").to_string_lossy(),
            crate::server_icons::MODULE
        ),
    );
    req.virtual_modules.insert(
        crate::server_icons::MODULE.into(),
        crate::server_icons::SOURCE.into(),
    );
    req.alias
        .push(("@krate/runtime$".into(), RUNTIME_TAGS.into()));
    req.self_resolve = runtime_self_resolve(&cfg.runtime_dist);
    req.external_packages = Some(vec!["@krate/runtime".into()]);
    if let Some(reg) = cfg.actions.as_ref().filter(|r| !r.is_empty()) {
        req.virtual_modules
            .insert(crate::actions::SERVER_MODULE.into(), reg.server_source());
        req.virtual_modules.insert(
            crate::inline_actions::HELPER_MODULE.into(),
            crate::inline_actions::helper_source(reg.base_path()),
        );
    }
    req.transform = Some(Arc::new(crate::client::ServerTransform {
        compiler: compiler.clone(),
    }));
    req
}

pub(crate) fn server_entry(p: &CompiledPage) -> String {
    let page = p.page.source.to_string_lossy();
    // Its metadata and settings stay the page module's.
    let host = p
        .server_islands
        .as_ref()
        .and_then(crate::server_islands::AsyncIslands::krate_page_host);
    let rendered = host.as_deref().unwrap_or(&page);
    let mut out = format!(
        "import Page from {rendered:?};\nimport {{ jsx, renderToStringAsync }} from \"@krate/runtime/server\";\nimport {{ renderToStreamAsync, tableHosts }} from \"krate:render-helpers.ts\";\nexport * from {page:?};\nexport {{ Page as default }};\nconst __krateDone = (html) => (globalThis.__kratePrerender ? html : tableHosts(html));\n"
    );
    // The metadata of the layouts and the page (outermost first), resolved
    // per request with the runtime's rules.
    let mut segments: Vec<String> = Vec::new();
    for (i, l) in p.page.layouts.iter().enumerate() {
        out.push_str(&format!(
            "import * as LM{i} from {:?};\n",
            l.to_string_lossy()
        ));
        segments.push(format!("LM{i}"));
    }
    out.push_str(&format!("import * as PM from {page:?};\n"));
    segments.push("PM".into());
    out.push_str(&format!(
        "export {{ resolveMetadata as __krateResolveMetadata, renderMetadataTags as __krateRenderMetadataTags }} from \"@krate/runtime/server\";\nexport const __krateMetadata = [{}];\n",
        segments.join(", ")
    ));
    // The browser finds what an error page replaces by these marks.
    if !p.errors.is_empty() {
        out.push_str(&format!(
            "function KrateSegment({{ n, children }}) {{\n  return [{{ __raw: `{}` }}, children, {{ __raw: {:?} }}];\n}}\n",
            krate_renderer::html::error_open(0).replace('0', "${n}"),
            krate_renderer::html::ERROR_CLOSE
        ));
    }
    let marked = |layouts: usize, mut tree: String| {
        for (n, _) in p
            .errors
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, e)| e.layouts == layouts)
        {
            tree = format!("jsx(KrateSegment, {{ n: {n}, children: {tree} }})");
        }
        tree
    };
    let mut tree = marked(p.page.layouts.len(), "jsx(Page, props)".to_owned());
    for (i, l) in p.page.layouts.iter().enumerate().rev() {
        out.push_str(&format!("import L{i} from {:?};\n", l.to_string_lossy()));
        tree = marked(
            i,
            format!(
                "jsx({}, {{ children: {tree}{} }})",
                crate::app::layout_ref(p, i),
                if p.layout_params.get(i).copied().unwrap_or(false) {
                    ", params: props.params ?? {}"
                } else {
                    ""
                }
            ),
        );
    }
    out.push_str(&format!(
        "/** Renders the page (in its layouts) to HTML. */\nexport function render(props = {{}}) {{\n  return renderToStringAsync({tree}).then(__krateDone);\n}}\n/** render() that hands slow <Suspense> boundaries to `sink` (streaming). */\nexport function renderStream(props = {{}}, sink) {{\n  return renderToStreamAsync({tree}, {{ defer: (id, html) => sink.defer(id, html.then(__krateDone)) }}).then(__krateDone);\n}}\n"
    ));
    if p.page.is_error_page() {
        // A layout may be what failed: the page renders again in the ones
        // around it.
        let mut around = String::new();
        for i in 0..p.page.layouts.len() {
            let at = p.page.layouts.len() - 1 - i;
            let layout = format!(
                "jsx({}, {{ children: tree{} }})",
                crate::app::layout_ref(p, at),
                if p.layout_params.get(at).copied().unwrap_or(false) {
                    ", params: props.params ?? {}"
                } else {
                    ""
                }
            );
            around.push_str(&format!("  if (n > {at}) tree = {};\n", marked(at, layout)));
        }
        out.push_str(&format!(
            "function __krateIn(props, n) {{\n  let tree = {};\n{around}  return tree;\n}}\nexport async function renderError(props) {{\n  for (let n = {}; ; n--) {{\n    try {{\n      return __krateDone(await renderToStringAsync(__krateIn(props, n)));\n    }} catch (e) {{\n      if (n === 0 || e?.__krateRedirect || String(e?.digest).startsWith(\"NEXT_REDIRECT;\")) throw e;\n    }}\n  }}\n}}\n",
            marked(p.page.layouts.len(), "jsx(Page, props)".to_owned()),
            p.page.layouts.len()
        ));
    }
    if !p.holes.is_empty() {
        // The runtime components of the shell, by hole id, with the props
        // the build evaluated.
        let mut table = String::new();
        for (i, h) in p.holes.iter().enumerate() {
            out.push_str(&format!("import * as H{i} from {:?};\n", h.module));
            table.push_str(&format!(
                "  {:?}: () => jsx(H{i}[{:?}], ({})),\n",
                h.id,
                h.export.as_deref().unwrap_or("default"),
                h.props_js.as_deref().unwrap_or("{}")
            ));
        }
        out.push_str(&format!(
            "const __krateHoles = {{\n{table}}};\n/** Renders one runtime component of the shell. */\nexport function renderHole(id) {{\n  const h = __krateHoles[id];\n  if (!h) throw new Error(\"unknown hole \" + id);\n  return renderToStringAsync(h()).then(__krateDone);\n}}\n"
        ));
    }
    out
}
