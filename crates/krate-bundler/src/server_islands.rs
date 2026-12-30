//! Islands of async pages: server components and their client children.
//!
//! An async page is a server component, as in React Server Components: it
//! renders on the server only and ships no code of its own. What it
//! renders that needs the browser is an island:
//!
//! ```text
//! Preact or React tier  a tag of an island tier (see islands.rs)
//! Krate                 a tag of a hydrating Krate component of another
//!                       module (state, effects, refs, events or an
//!                       explicit client tier): the client boundary
//! ```
//!
//! The page, its layouts and the Krate modules they reach are extracted
//! in their server form ([`crate::islands::extract_with`]): each island
//! becomes `__krateIsland(id, tier, getter, schedule)`, and in the server
//! bundle `krate:islands` is `js/islands-server.js`, which evaluates the
//! getter after the page's awaits and writes the props, checked to be
//! plain data, as JSON in the `data-krate-cap` attribute of the island's
//! empty host.
//!
//! Pages rendered at build time (SSG) are prerendered in Node from that
//! server bundle. The build then fills each host: Preact islands are
//! server-rendered with the other Preact islands, Krate islands are
//! rendered by krate-ir with their props (with the islands inside them),
//! React islands show their fallback. In the browser the page's island
//! entry reads the props of each outermost host and mounts it: Krate
//! islands hydrate their server markup, Preact islands hydrate theirs and
//! React islands render with createRoot. `client:idle` and
//! `client:visible` defer that as on other pages; islands inside a Krate
//! island are its own, and its signals reach them as props.
//!
//! Pages rendered per request get the same server bundle: its render
//! writes the same hosts, which the same entry mounts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use krate_diag::{Diagnostic, Severity};
use krate_ir::{IrContext, ModuleSet, compile_page_routed};
use krate_renderer::html::{Hooks, HtmlOptions};
use oxc_allocator::Allocator;
use rayon::prelude::*;
use serde_json::Value;

use crate::app::{AppConfig, CompiledPage, IslandUse, KrateLoader, Page, PageHooks};
use crate::bundler::{BundleOutput, BundleRequest, Bundler, EntryPoint, FileKind};
use crate::client::ClientCompiler;
use crate::islands::Island;
use crate::prop_events::Needs;
use crate::tiers::{Tier, TierAnalyzer};

/// The server stub of `krate:islands`.
const ISLANDS_SERVER_JS: &str = include_str!("js/islands-server.js");

/// The host the server stub writes: its id, then its props attribute.
const HOST_OPEN: &str = "<krate-island data-island=\"";
const HOST_CAP: &str = "\" style=\"display:contents\" data-krate-cap=\"";
const HOST_CLOSE: &str = "\"></krate-island>";
/// A host with server children: its start tag ends here instead.
const HOST_SLOT: &str = "\"><krate-children style=\"display:contents\">";
const SLOT_CLOSE: &str = "</krate-children></krate-island>";

/// What an async page's islands need through the build.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct AsyncIslands {
    /// Rendered at build time (an SSG page): prerendered in Node.
    pub prerender: bool,
    #[serde(default)]
    pub(crate) request_default: bool,
    /// A client page under an async layout runs as one island.
    #[serde(default)]
    client_page: Option<String>,
    /// The props a Krate page names in its signature; None passes them all.
    #[serde(default)]
    client_page_props: Option<Vec<String>>,
    /// Every island of the page's server modules, by module and offset.
    pub islands: Vec<Island>,
    /// The server form of the modules that have islands, by path.
    pub sources: BTreeMap<String, String>,
    /// The client code of each Krate island module, by island id.
    pub krate_modules: BTreeMap<String, String>,
}

impl AsyncIslands {
    /// Whether the page itself is a Krate island, under an async layout.
    pub(crate) fn has_krate_page(&self) -> bool {
        self.krate_page_host().is_some()
    }

    /// The module that renders such a page as its island.
    pub(crate) fn krate_page_host(&self) -> Option<String> {
        self.client_page
            .as_ref()
            .filter(|id| self.krate_modules.contains_key(*id))
            .map(|id| client_page_host(id))
    }
}

/// The props the default export of a module names in its signature. None when
/// it takes them as a whole.
fn named_props(m: &krate_ir::Module<'_>) -> Option<Vec<String>> {
    let page = m
        .components
        .iter()
        .find(|c| c.parent.is_none() && c.export == krate_ir::analysis::Export::Default)?;
    let params = page.function.params();
    if params.rest.is_some() {
        return None;
    }
    let Some(first) = params.items.first() else {
        return Some(Vec::new());
    };
    match &first.pattern {
        oxc_ast::ast::BindingPattern::ObjectPattern(o) if o.rest.is_none() => o
            .properties
            .iter()
            .map(|p| p.key.static_name()?.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    }
}

/// The props of an error page that render the content again.
fn is_reset(prop: &str) -> bool {
    matches!(prop, "reset" | "retry")
}

fn client_page_host(id: &str) -> String {
    format!("krate:client-page/{id}.js")
}

/// The components of a module set that hydrate on their own, as
/// (module, name; also "default" for the default export).
fn client_components(set: &ModuleSet<'_>) -> BTreeMap<(String, String), Needs> {
    let mut out = BTreeMap::new();
    for m in set.modules() {
        if crate::app::component_class(m.path, m.source) == "server" {
            continue;
        }
        for c in m.components.iter() {
            if c.parent.is_some() || !c.hydrates() || c.function.is_async() {
                continue;
            }
            let needs = Needs::of(c, m.program, m.semantic.scoping());
            if c.export == krate_ir::analysis::Export::Default {
                out.insert((m.path.to_owned(), "default".to_owned()), needs.clone());
            }
            // By its own name: it can be exported under another, or be a
            // part of a compound component.
            if !c.name.is_empty() {
                out.insert((m.path.to_owned(), c.name.to_owned()), needs);
            }
        }
        // A class component has state and a lifecycle.
        for c in &m.components.classes {
            if c.default_export {
                out.insert((m.path.to_owned(), "default".to_owned()), Needs::Always);
            }
            if !c.name.is_empty() {
                out.insert((m.path.to_owned(), c.name.to_owned()), Needs::Always);
            }
        }
    }
    out
}

/// Whether the source has a tag of this name.
fn renders_tag(source: &str, name: &str) -> bool {
    let tag = format!("<{name}");
    source.match_indices(&tag).any(|(at, _)| {
        !source[at + tag.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
    })
}

/// Reports the components with client code of the file of a page or layout: the
/// ones it declares and renders, and a layout that has state itself. The file
/// of a server component is not sent to the browser.
fn local_client_components(
    m: &krate_ir::Module<'_>,
    is_layout: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for c in m.components.iter() {
        if c.parent.is_none()
            && c.hydrates()
            && !c.function.is_async()
            && Needs::of(c, m.program, m.semantic.scoping()).browser(&[])
        {
            // A layout with state is alive on its other pages.
            let (name, why) = match c.export {
                krate_ir::analysis::Export::Default if is_layout => (
                    "The layout",
                    "a page below it is a server component (async), so on that page the layout is one too",
                ),
                krate_ir::analysis::Export::None if renders_tag(m.source, c.name) => {
                    (c.name, "it is declared in the file of a server component")
                }
                _ => continue,
            };
            diagnostics.push(crate::islands::not_an_island(
                m.path,
                m.source,
                c.function.span().start,
                name,
                why,
            ));
        }
    }
}

/// Whether `name` of a project module outside the page's module set
/// hydrates on its own. The set stops at a server component that imports a
/// package (its icons): the client components only that one renders are
/// islands of the page all the same.
fn outside_client(
    path: &str,
    name: &str,
    tiers: &TierAnalyzer,
    config: &krate_ir::analysis::TierConfig,
    compiler: &ClientCompiler,
) -> bool {
    let names = outside_clients(path, tiers, config, compiler);
    names.contains_key(name) || (name == "*" && !names.is_empty())
}

/// The client components of a module outside the page's module set.
fn outside_clients(
    path: &str,
    tiers: &TierAnalyzer,
    config: &krate_ir::analysis::TierConfig,
    compiler: &ClientCompiler,
) -> std::sync::Arc<BTreeMap<String, Needs>> {
    if let Some(names) = compiler
        .outside_clients
        .read()
        .expect("outside_clients")
        .get(path)
    {
        return names.clone();
    }
    let names: BTreeMap<String, Needs> = if (krate_frontend::resolve::in_node_modules(path)
        && !crate::client::is_krate_package_source(tiers, path))
        || !krate_ir::modules::is_source_path(path)
        || tiers.module_tier(path) != Tier::Krate
        || tiers.reaches_server_only(path)
    {
        BTreeMap::new()
    } else {
        krate_frontend::with_allocator(|alloc| {
            let mut set = ModuleSet::new();
            if let Ok(source) = compiler.read(path) {
                let source = compiler.prepare(path, source);
                // The client compiler reports syntax errors with positions.
                let _ = set.add_entry(alloc, path, &source, config);
            }
            client_components(&set)
                .into_iter()
                .map(|((_, name), needs)| (name, needs))
                .collect()
        })
    };
    let names = std::sync::Arc::new(names);
    compiler
        .outside_clients
        .write()
        .expect("outside_clients")
        .insert(path.to_owned(), names.clone());
    names
}

/// The path of a Krate island's module (virtual, beside the module the
/// island was written in).
pub(crate) fn island_module_path(island: &Island) -> String {
    let dir = Path::new(&island.module)
        .parent()
        .map_or_else(PathBuf::new, Path::to_path_buf);
    dir.join(format!("__krate_island__{}.tsx", island.id))
        .to_string_lossy()
        .into_owned()
}

/// The `krate:` id the client bundle knows a Krate island module by.
pub(crate) fn krate_module_id(id: &str) -> String {
    format!("krate:server-island/{id}.js")
}

/// Extracts the islands of an async page's server modules: `skip` are the
/// set's modules that are not the project's (the props wrapper).
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze(
    page: &Page,
    set: &ModuleSet<'_>,
    entry: usize,
    skip: Option<usize>,
    has_async: bool,
    tiers: &TierAnalyzer,
    config: &krate_ir::analysis::TierConfig,
    compiler: &ClientCompiler,
    diagnostics: &mut Vec<Diagnostic>,
) -> AsyncIslands {
    let client = client_components(set);
    let in_set: BTreeSet<&str> = set.modules().iter().map(|m| m.path).collect();
    let is_client = |target: &str, name: &str| {
        // Any component of it can be one: as an island it also renders on
        // the server, and nothing it does in the browser is lost.
        if !in_set.contains(target) && tiers.is_runtime_package(target) {
            return name != "*";
        }
        // The set knows a package's modules by their real path.
        let real = (!in_set.contains(target) && krate_frontend::resolve::in_node_modules(target))
            .then(|| krate_diag::paths::canonicalize(target).ok())
            .flatten()
            .map(|p| p.to_string_lossy().into_owned());
        let target = real.as_deref().unwrap_or(target);
        if name != "*" && in_set.contains(target) {
            client.contains_key(&(target.to_owned(), name.to_owned()))
        } else {
            outside_client(target, name, tiers, config, compiler)
        }
    };
    let needs = |target: &str, name: &str| {
        let key = (target.to_owned(), name.to_owned());
        client.get(&key).cloned().or_else(|| {
            // By the real path, or outside the page's module set.
            let real = krate_frontend::resolve::in_node_modules(target)
                .then(|| krate_diag::paths::canonicalize(target).ok())
                .flatten()
                .map(|p| p.to_string_lossy().into_owned());
            let target = real.unwrap_or(key.0);
            if in_set.contains(target.as_str()) {
                return client.get(&(target, key.1)).cloned();
            }
            if tiers.is_runtime_package(&target) {
                return None;
            }
            outside_clients(&target, tiers, config, compiler)
                .get(name)
                .cloned()
        })
    };
    let mut out = AsyncIslands::default();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut extra_queue: Vec<String> = Vec::new();
    for (i, m) in set.modules().iter().enumerate() {
        if Some(i) == skip
            || m.path.ends_with(".css")
            || crate::client::is_asset(m.path)
            || !krate_ir::modules::is_source_path(m.path)
        {
            continue;
        }
        visited.insert(m.path.to_owned());
        let tier = tiers.module_tier(m.path);
        // A page with state or handlers under an async layout: the page is
        // client code, only the layout around it is the server's.
        // An error page that takes `reset` needs the browser for it.
        let resets = page.is_error_page()
            && i == entry
            && named_props(m).is_none_or(|p| p.iter().any(|n| is_reset(n)));
        let client_page = i == entry
            && if tier == Tier::Krate || resets {
                (resets || client.contains_key(&(m.path.to_owned(), "default".to_owned())))
                    && !tiers.reaches_server_only(m.path)
            } else {
                m.program
                    .directives
                    .iter()
                    .any(|d| d.directive == "use client")
            };
        let is_layout = page.layouts.iter().any(|l| Path::new(m.path) == l);
        if (i == entry && !client_page) || is_layout {
            local_client_components(m, is_layout, diagnostics);
        }
        // The page itself has no parent JSX tag to extract. Give it a
        // host so its hooks run in the correct renderer.
        if client_page {
            let id = crate::islands::island_id(&tiers.stable_path(m.path), 0);
            out.client_page = Some(id.clone());
            let module = serde_json::to_string(m.path).unwrap();
            let island = Island {
                id,
                tier,
                module: m.path.into(),
                start: 0,
                // The form of every island module (render_krate looks for it).
                source: format!(
                    "import Page from {module};\nexport default function KrateIsland(__cap: any) {{\n  const {{ __props }} = __cap;\n  return (\n<Page {{...__props}}{reset}/>\n  );\n}}\n",
                    reset = page.handlers()
                ),
                props: vec!["...".into()],
                captures: vec![],
                handler_captures: vec![],
                fallback: None,
                deferred: false,
                lazy: false,
                slot: false,
                parts: 0,
            };
            out.client_page_props = named_props(m).map(|p| {
                p.into_iter()
                    .filter(|n| !page.is_error_page() || !is_reset(n))
                    .collect()
            });
            if tier == Tier::Krate {
                let compiled = compiler.compile(&island_module_path(&island), &island.source);
                diagnostics.extend(compiled.diagnostics.iter().cloned());
                out.krate_modules
                    .insert(island.id.clone(), compiled.client.code.clone());
            }
            out.islands.push(island);
            continue;
        }
        extra_queue.push(m.path.to_owned());
    }
    // Only what the server renders starts Krate islands. The other modules of
    // the page are the client components' own: what those render is part of
    // their island. Their package islands still need a server form.
    let real = |target: String| {
        if in_set.contains(target.as_str()) || !krate_frontend::resolve::in_node_modules(&target) {
            return target;
        }
        krate_diag::paths::canonicalize(&target)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(target)
    };
    let walk = |roots: Vec<String>, next: &dyn Fn(&str) -> Vec<String>| {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut pending = roots;
        while let Some(path) = pending.pop() {
            if seen.insert(path.clone()) {
                pending.extend(next(&path).into_iter().map(&real));
            }
        }
        seen
    };
    let entry_path = set.get(entry).path.to_owned();
    let layouts = || {
        let paths = page.layouts.iter();
        paths.map(|l| l.to_string_lossy().into_owned())
    };
    let mut roots: Vec<String> = layouts().collect();
    if out.client_page.is_none() {
        roots.push(entry_path.clone());
    }
    let server_tree = walk(roots, &|p| {
        crate::islands::server_targets(tiers, &is_client, &needs, p)
    });
    let reached = walk(layouts().chain([entry_path.clone()]).collect(), &|p| {
        let mut targets = tiers.import_targets(p);
        targets.retain(|t| crate::islands::follows(tiers, t));
        targets
    });
    let no_client = |_: &str, _: &str| false;
    let mut idx = 0;
    while idx < extra_queue.len() {
        let mod_path = extra_queue[idx].clone();
        idx += 1;
        let targets = tiers.import_targets(&mod_path);
        // A module the walk does not know (a generated one) is the server's.
        let on_server = server_tree.contains(&mod_path) || !reached.contains(&mod_path);
        let of_error = page.is_error_page() && mod_path == entry_path;
        let extract_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for target in &targets {
                for ((m, name), _) in client.range((target.clone(), String::new())..) {
                    if m != target {
                        break;
                    }
                    m.hash(&mut h);
                    name.hash(&mut h);
                }
            }
            on_server.hash(&mut h);
            of_error.hash(&mut h);
            (mod_path.clone(), h.finish())
        };
        let x = if let Some(cached) = compiler
            .server_island_extract
            .read()
            .expect("server_island_extract")
            .get(&extract_key)
        {
            cached.clone()
        } else {
            let Ok(source) = tiers.read_file(&mod_path) else {
                continue;
            };
            // The server form seals what inline actions capture.
            let source = tiers
                .inline_actions(&mod_path, &source, crate::tiers::InlineReader::Server)
                .unwrap_or(source);
            let is_client: &dyn Fn(&str, &str) -> bool =
                if on_server { &is_client } else { &no_client };
            // `<Button onClick={reset}>`: the server has no `reset` to give.
            let without_handlers = |target: &str, name: &str| {
                needs(target, name).map(|n| match n {
                    Needs::Handlers(_) => Needs::Never,
                    n => n,
                })
            };
            let needs: &dyn Fn(&str, &str) -> Option<Needs> =
                if of_error { &without_handlers } else { &needs };
            let extracted = std::sync::Arc::new(crate::islands::extract_with(
                &mod_path, &source, tiers, is_client, needs,
            ));
            compiler
                .server_island_extract
                .write()
                .expect("server_island_extract")
                .insert(extract_key, extracted.clone());
            extracted
        };
        diagnostics.extend(x.diagnostics.iter().cloned());
        if let Some(code) = &x.code {
            out.sources.insert(mod_path.clone(), code.clone());
        }
        for island in &x.islands {
            if island.tier == Tier::Krate {
                let compiled = compiler.compile(&island_module_path(island), &island.source);
                diagnostics.extend(compiled.diagnostics.iter().cloned());
                out.krate_modules
                    .insert(island.id.clone(), compiled.client.code.clone());
            }
            out.islands.push(island.clone());
        }
        // Also walk local non-'use client' modules imported by this server
        // module (e.g. a server component that imports lucide-react icons
        // alongside 'use client' Radix components and was kept on the server),
        // so its own 'use client' children are still extracted as islands.
        for target in targets {
            if visited.contains(&target)
                || krate_frontend::resolve::in_node_modules(&target)
                || !krate_ir::modules::is_source_path(&target)
            {
                continue;
            }
            if let Ok(tsrc) = tiers.read_module(&target)
                && (tiers.is_server_only_module(&target, &tsrc)
                    || (server_tree.contains(&target)
                        && !tiers.is_client_module(&target)
                        && tiers.selects_component(&mod_path)))
                && visited.insert(target.clone())
            {
                extra_queue.push(target);
            }
        }
    }
    let m = set.get(entry);
    let route = krate_frontend::graph::route_exports(m.program, m.source, m.path);
    let pinned = matches!(route.page_config.dynamic.as_str(), "force-static" | "error")
        || route.page_config.revalidate_forever;
    // The planner gives fallback templates sentinel props, not real params.
    // Synchronous `// @server` SSG pages render at build time by default;
    // only async pages default to per-request rendering when unpinned.
    out.request_default = if !has_async {
        false
    } else {
        match &page.pattern {
            Some(pattern) => {
                page.route.trim_matches('/') == pattern.trim_matches('/') || page.props.is_none()
            }
            None => !pinned && !route.has_generate_static_params,
        }
    };
    out.prerender = route.render_mode.0 == krate_frontend::graph::RenderMode::Ssg
        && (page.pattern.is_none() || page.props.is_some());
    out
}

pub(crate) struct ServerResolver(pub(crate) std::sync::Arc<TierAnalyzer>);

impl crate::bundler::ResolveHook for ServerResolver {
    fn resolve(&self, importer: &str, spec: &str) -> Option<String> {
        let resolver = self.0.resolver();
        // Node cannot load package CSS as an external ES module.
        if resolver.matches_path_alias(spec).is_some() || spec.ends_with(".css") {
            return self.0.resolve(importer, spec);
        }
        if resolver.base_url.is_empty() || !krate_frontend::resolve::is_bare_specifier(spec) {
            return None;
        }
        self.0
            .resolve(importer, spec)
            .filter(|path| !krate_frontend::resolve::in_node_modules(path))
    }
}

/// Server bundles of async pages: their modules in server form, and
/// `krate:islands` writing hosts. With `render` (pages rendered per
/// request) the hosts of the islands are filled with their server markup:
/// the bundle carries the island modules and their renderers, in import
/// contexts of their own (see [`ServerIslandContexts`]); Krate islands
/// only with `render`'s flag.
pub(crate) fn server_request(
    req: &mut BundleRequest,
    pages: &[&CompiledPage],
    render: Option<&Renderers<'_>>,
) {
    server_request_in(req, pages, render, false);
}

/// The islands a server bundle renders.
pub(crate) struct Renderers<'a> {
    pub cfg: &'a AppConfig,
    pub tiers: &'a std::sync::Arc<TierAnalyzer>,
    /// Krate islands too, not only the Preact and React ones.
    pub krate: bool,
    /// Islands left to the browser, by id.
    pub without: &'a BTreeSet<String>,
}

/// An island whose module cannot be bundled for the server, with why.
pub(crate) type LeftOut = (String, Vec<Diagnostic>);

/// Bundles pages with the renderers of their islands `ids`. When that
/// fails, finds the islands it fails for and bundles without those: `bundle`
/// makes the bundle without a set of them. An error of the pages' own code
/// is the result's.
pub(crate) fn bundle_with_islands(
    ids: BTreeSet<String>,
    bundle: impl Fn(&BTreeSet<String>) -> Result<BundleOutput, Vec<Diagnostic>>,
) -> Result<(BundleOutput, Vec<LeftOut>), Vec<Diagnostic>> {
    let first = match bundle(&BTreeSet::new()) {
        Ok(out) => return Ok((out, Vec::new())),
        Err(e) if ids.is_empty() => return Err(e),
        Err(e) => e,
    };
    let bare = bundle(&ids)?;
    let mut left_out: Vec<LeftOut> = Vec::new();
    let mut parts = vec![ids.iter().cloned().collect::<Vec<_>>()];
    while let Some(part) = parts.pop() {
        let without = ids.iter().filter(|i| !part.contains(i)).cloned().collect();
        match bundle(&without) {
            Ok(_) => {}
            Err(e) if part.len() == 1 => left_out.push((part[0].clone(), e)),
            Err(_) => {
                let (a, b) = part.split_at(part.len() / 2);
                parts.push(b.to_vec());
                parts.push(a.to_vec());
            }
        }
    }
    let without = left_out.iter().map(|(id, _)| id.clone()).collect();
    match bundle(&without) {
        Ok(out) => Ok((out, left_out)),
        // Islands that only fail together.
        Err(_) => Ok((
            bare,
            ids.into_iter().map(|id| (id, first.clone())).collect(),
        )),
    }
}

/// The ids of the islands of async pages a server bundle can render.
pub(crate) fn island_ids(pages: &[&CompiledPage], krate: bool) -> BTreeSet<String> {
    pages
        .iter()
        .filter_map(|p| p.server_islands.as_ref())
        .flat_map(|a| &a.islands)
        .filter(|i| krate || i.tier != Tier::Krate)
        .map(|i| i.id.clone())
        .collect()
}

/// The warnings for the islands of these pages that were left out.
pub(crate) fn left_out_warnings(
    pages: &[&CompiledPage],
    left_out: &[LeftOut],
    compiler: &ClientCompiler,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (id, errors) in left_out {
        let Some(island) = pages
            .iter()
            .filter_map(|p| p.server_islands.as_ref())
            .flat_map(|a| &a.islands)
            .find(|i| i.id == *id)
        else {
            continue;
        };
        let source = compiler.read(&island.module).unwrap_or_default();
        let (line, col) = crate::islands::line_col(&source, island.start);
        let why = errors.first().map_or_else(String::new, |e| {
            // The id of an island module is no file of the project.
            let of = if e.file.is_empty() || e.file.contains("krate:") {
                String::new()
            } else {
                format!("{}: ", e.file)
            };
            format!(" ({of}{})", e.message)
        });
        out.push(
            Diagnostic::error(format!(
                "this component cannot be bundled for the server, so it is rendered in the browser only{why}"
            ))
            .with_code("KR8008")
            .with_severity(Severity::Warning)
            .with_span(island.module.as_str(), line, col)
            .with_hint("the page is sent with an empty place for it. Use what the server has too, or load the browser's part in an effect with import()"),
        );
    }
    out
}

/// [`server_request`]; with `slots_only` (a build-time prerender) only the
/// Preact and React islands with server parts, and those in them, render:
/// the build renders the others from their props.
fn server_request_in(
    req: &mut BundleRequest,
    pages: &[&CompiledPage],
    render: Option<&Renderers<'_>>,
    slots_only: bool,
) {
    // Client modules can initialize context at module scope even when
    // their component is replaced by a server host.
    req.virtual_modules.insert("krate:server-react".into(),
        "export { default, use as useContext } from '@krate/runtime/react-server'; export * from '@krate/runtime/react-server'; export { createContext } from '@krate/runtime';".into());
    req.alias
        .insert(0, ("react$".into(), "krate:server-react".into()));
    if let Some(tags) = req.virtual_modules.get_mut("krate:runtime-server-tags") {
        tags.push_str("\nexport { onMount } from \"@krate/runtime/server\";\n");
    }
    if let Some(r) = render {
        req.resolve_hook = Some(std::sync::Arc::new(ServerResolver(r.tiers.clone())));
    }
    let rendered = |i: &Island| {
        render.is_some_and(|r| (r.krate || i.tier != Tier::Krate) && !r.without.contains(&i.id))
    };
    let mut islands: BTreeMap<String, &Island> = BTreeMap::new();
    for p in pages {
        if let Some(a) = &p.server_islands {
            if let Some(id) = &a.client_page
                && let Some(island) = a.islands.iter().find(|i| i.id == *id)
            {
                let host = client_page_host(id);
                // Only the default server context gets the host. The
                // island context imports the actual page module. A Krate
                // island renders in the default context too, where an alias
                // would make it render itself: the page's entry names the
                // host (AsyncIslands::krate_page_host).
                if island.tier != Tier::Krate {
                    req.alias
                        .push((format!("{}$", island.module), host.clone()));
                }
                // The props go to the browser. Reading searchParams makes a
                // page render per request, so only what it takes is read.
                let props = match &a.client_page_props {
                    None => "props".to_owned(),
                    Some(names) => {
                        let named: Vec<String> = names
                            .iter()
                            .map(|n| format!("[{n:?}]: props[{n:?}]"))
                            .collect();
                        format!("{{ {} }}", named.join(", "))
                    }
                };
                req.virtual_modules.insert(host, format!(
                    "import {{ island }} from 'krate:islands';\nexport default function Page(props) {{ return island({id:?}, {:?}, () => ({{ __props: {props} }})); }}", island.tier.as_str()
                ));
            }
            for (path, code) in &a.sources {
                req.virtual_modules.insert(path.clone(), code.clone());
            }
            for i in &a.islands {
                if rendered(i) {
                    islands.entry(i.id.clone()).or_insert(i);
                }
            }
        }
    }
    let stub = format!(
        "import {{ renderers as __krateRenderers }} from \"krate:island-renderers\";\n{}",
        ISLANDS_SERVER_JS.replace("let renderers = null;", "let renderers = __krateRenderers;")
    );
    req.virtual_modules.insert("krate:islands".into(), stub);
    let Some(&Renderers { cfg, tiers, .. }) = render.filter(|_| !islands.is_empty()) else {
        req.virtual_modules.insert(
            "krate:island-renderers".into(),
            "export const renderers = null;\n".into(),
        );
        return;
    };
    let mut preact =
        format!("import {{ renderPreact }} from {PREACT_SSR:?};\nexport const renderers = {{\n");
    let mut react =
        format!("import {{ renderReact }} from {REACT_SSR:?};\nexport const renderers = {{\n");
    // Krate islands render with the server runtime, in the page's context;
    // their server children come first, into the slot.
    let mut krate = String::from(
        "import { jsx, renderToStringAsync } from \"@krate/runtime/server\";\nconst SLOT = '<krate-children style=\"display:contents\">';\nconst PART = (k) => '<krate-children style=\"display:contents\" data-krate-part=\"' + k + '\">';\nasync function render(K, props, children, parts) {\n  const slot = children ? SLOT + (await renderToStringAsync(children())) + '</krate-children>' : null;\n  const own = {};\n  for (const k of Object.keys(parts || {})) own[k] = PART(k) + (await renderToStringAsync(parts[k])) + '</krate-children>';\n  const extra = {};\n  for (const k of Object.keys(own)) extra[k] = { __raw: own[k] };\n  let html = await renderToStringAsync(jsx(K, { ...props, ...extra, __slot: slot && { __raw: slot } }));\n  if (slot && !html.includes(slot)) html += slot.replace('<krate-children ', '<krate-children hidden ');\n  for (const k of Object.keys(own)) if (!html.includes(own[k])) html += own[k].replace('<krate-children ', '<krate-children hidden ');\n  return { html };\n}\nexport const renderers = {\n",
    );
    let mut imports_k = String::new();
    let mut imports_p = String::new();
    let mut imports_r = String::new();
    // The DOM runtime's tags cannot render in Node. Use the same Preact
    // tags and navigation hooks as the browser and the static renderer.
    let shim = crate::app::island_runtime_modules(cfg);
    let mut ids = ServerIslandContexts {
        runtime_shim: !shim.is_empty(),
        default_alias: req.alias.clone(),
        tiers: tiers.clone(),
        preact: BTreeSet::new(),
        react: BTreeSet::new(),
    };
    req.virtual_modules.extend(shim);
    for (n, (id, island)) in islands.iter().enumerate() {
        let module = format!("krate:island/{id}.tsx");
        req.virtual_modules
            .insert(module.clone(), island.source.clone());
        if island.tier == Tier::Krate {
            imports_k.push_str(&format!("import I{n} from {module:?};\n"));
            krate.push_str(&format!(
                "  {id:?}: (props, n, children, parts) => render(I{n}, props, children, parts),\n"
            ));
        } else if island.tier == Tier::Preact {
            imports_p.push_str(&format!("import I{n} from {module:?};\n"));
            // Preact's useId mask: the island id and the use's ordinal, as
            // the client derives it (data-id-prefix past the first use).
            preact.push_str(&format!(
                "  {id:?}: (props, n, outer) => renderPreact(I{n}, {id:?}, props, n, outer),\n"
            ));
            ids.preact.insert(module);
        } else {
            // A react-reconciler island draws in the browser only.
            if crate::react_ssr::reconciler_of(island, tiers).is_some() {
                continue;
            }
            imports_r.push_str(&format!("import I{n} from {module:?};\n"));
            react.push_str(&format!(
                "  {id:?}: (props, n, outer) => renderReact(I{n}, {id:?}, props, n, outer),\n"
            ));
            ids.react.insert(module);
        }
    }
    krate.push_str("};\n");
    preact.push_str("};\n");
    react.push_str("};\n");
    req.virtual_modules.insert(
        "krate:island-renderers".into(),
        format!(
            "import {{ renderers as K }} from \"krate:island-renderers-krate\";\nimport {{ renderers as P }} from \"krate:island-renderers-preact\";\nimport {{ renderers as R }} from \"krate:island-renderers-react\";\nexport const renderers = {{ ...K, ...P, ...R }};\n{}",
            if slots_only { "renderers.__slotsOnly = true;\n" } else { "" }
        ),
    );
    req.virtual_modules.insert(
        "krate:island-renderers-krate".into(),
        if imports_k.is_empty() {
            "export const renderers = {};\n".into()
        } else {
            format!("{imports_k}{krate}")
        },
    );
    req.virtual_modules.insert(
        "krate:island-renderers-preact".into(),
        if ids.preact.is_empty() {
            "export const renderers = {};\n".into()
        } else {
            format!("{imports_p}{preact}")
        },
    );
    req.virtual_modules.insert(
        "krate:island-renderers-react".into(),
        if ids.react.is_empty() {
            "export const renderers = {};\n".into()
        } else {
            format!("{imports_r}{react}")
        },
    );
    req.virtual_modules.insert(
        crate::context_keys::SPECIFIER.into(),
        crate::context_keys::SOURCE.into(),
    );
    if !ids.preact.is_empty() {
        req.virtual_modules
            .insert(PREACT_SSR.into(), PREACT_SSR_JS.into());
        req.virtual_modules.insert(
            "preact-render-to-string".into(),
            crate::ssr::RENDER_TO_STRING.into(),
        );
        req.virtual_modules.insert(
            crate::app::PREACT_ACTION_FORMS.into(),
            include_str!("js/preact-action-forms.js").into(),
        );
        req.virtual_modules
            .extend(crate::app::preact_compat_modules(&cfg.runtime_dist));
    }
    if !ids.react.is_empty() {
        req.virtual_modules.insert(
            REACT_SSR.into(),
            include_str!("js/island-ssr-react.js").into(),
        );
        req.virtual_modules.insert(
            crate::react_ssr::TREE_SPECIFIER.into(),
            crate::react_ssr::TREE_JS.into(),
        );
    }
    // Only the server context sees the extracted source. The same file
    // imported from a Preact or React island needs its original TSX.
    for page in pages {
        if let Some(a) = &page.server_islands {
            for path in a.sources.keys() {
                if let Some(source) = req.virtual_modules.remove(path) {
                    // Rolldown resolves symlinked workspace roots before
                    // looking up the tagged module.
                    if let Ok(real) = krate_diag::paths::canonicalize(path)
                        && real != Path::new(path)
                    {
                        req.virtual_modules.insert(
                            format!("{}?krate-ctx={SERVER_CONTEXT}", real.to_string_lossy()),
                            source.clone(),
                        );
                    }
                    req.virtual_modules
                        .insert(format!("{path}?krate-ctx={SERVER_CONTEXT}"), source);
                }
            }
        }
    }
    crate::actions::add_island_proxies(req, cfg);
    req.contexts = Some(std::sync::Arc::new(ids));
}

/// The import contexts of a request-time server bundle with islands: page
/// code in the default context (React is the runtime's server shim, JSX
/// the server renderer's), Preact islands in `preact` (React is Preact's
/// compat layer, JSX Preact's, and the packages they reach are bundled so
/// those aliases apply), real React islands in `react`.
struct ServerIslandContexts {
    runtime_shim: bool,
    /// The server request's own aliases (the default context's).
    default_alias: Vec<(String, String)>,
    tiers: std::sync::Arc<TierAnalyzer>,
    /// The island modules of each context.
    preact: BTreeSet<String>,
    react: BTreeSet<String>,
}

// The virtual module loader infers syntax from the tagged id's suffix.
const SERVER_CONTEXT: &str = "server.tsx";
const SERVER_JSX: &str = "@krate/runtime/server/jsx-runtime";
/// The server renders of Preact and React islands (`js/island-ssr-*.js`).
pub(crate) const PREACT_SSR: &str = "krate:island-ssr-preact";
pub(crate) const PREACT_SSR_JS: &str = include_str!("js/island-ssr-preact.js");
const REACT_SSR: &str = "krate:island-ssr-react";

fn alias_in(list: &[(String, String)], spec: &str) -> Option<String> {
    let mut best: Option<(&str, String)> = None;
    for (from, to) in list {
        let hit = if let Some(exact) = from.strip_suffix('$') {
            (spec == exact).then(|| to.clone())
        } else if spec == from {
            Some(to.clone())
        } else {
            spec.strip_prefix(from.as_str())
                .and_then(|r| r.strip_prefix('/'))
                .map(|r| format!("{to}/{r}"))
        };
        if let Some(t) = hit
            && best.as_ref().is_none_or(|(f, _)| from.len() > f.len())
        {
            best = Some((from, t));
        }
    }
    best.map(|(_, t)| t)
}

impl crate::bundler::ImportContexts for ServerIslandContexts {
    fn context_of_virtual(&self, id: &str) -> Option<String> {
        if id.starts_with("krate:server/") {
            Some(SERVER_CONTEXT.into())
        } else if self.preact.contains(id)
            || id == "krate:island-renderers-preact"
            || id == crate::app::ISLAND_RUNTIME
            || id == "krate:island-tags"
            || id == PREACT_SSR
            || id == crate::app::PREACT_ACTION_FORMS
        {
            Some("preact".into())
        } else if self.react.contains(id)
            || id == "krate:island-renderers-react"
            || id == REACT_SSR
            || id == crate::react_ssr::TREE_SPECIFIER
        {
            Some("react".into())
        } else {
            None
        }
    }

    fn alias(&self, ctx: Option<&str>, spec: &str) -> Option<String> {
        match ctx {
            None | Some(SERVER_CONTEXT) => alias_in(&self.default_alias, spec),
            Some("preact") if self.runtime_shim && spec == "@krate/runtime" => {
                Some(crate::app::ISLAND_RUNTIME.into())
            }
            Some("preact") if spec == SERVER_JSX => Some("preact/jsx-runtime".into()),
            Some("preact") => alias_in(&crate::app::preact_alias(), spec),
            Some(_) if spec == SERVER_JSX => Some("react/jsx-runtime".into()),
            Some(_) => None,
        }
    }

    fn separate(&self, ctx: &str, path: &str) -> bool {
        // The project's modules compile their JSX per context. Everything
        // Preact islands reach is bundled in theirs (see external), with
        // the packages it imports: the default context would leave those
        // to Node, which cannot find a dependency of a bundled package.
        if ctx == SERVER_CONTEXT {
            return (!krate_frontend::resolve::in_node_modules(path)
                || path
                    .replace('\\', "/")
                    .contains("/node_modules/lucide-react/"))
                && crate::tiers::is_script(path);
        }
        ctx == "preact"
            || !krate_frontend::resolve::in_node_modules(path)
            || self.tiers.reaches_react(path)
    }

    fn external(&self, ctx: &str, spec: &str) -> Option<bool> {
        // An icon selected from a data record (e.g. <step.icon />) is
        // rendered by the page. Its context hook needs the server shim.
        if ctx == SERVER_CONTEXT && spec == "lucide-react" {
            return Some(false);
        }
        if ctx != "preact" || krate_frontend::resolve::is_node_builtin(spec) {
            return None;
        }
        // Preact itself stays one copy from node_modules; what the islands
        // reach is bundled, so its React imports become Preact's.
        Some(spec == "preact" || spec.starts_with("preact/"))
    }
}

/// The client entry of an async page with islands: it mounts each
/// outermost host with props. Krate islands hydrate with their module
/// from the client bundle; the others load their tier's entry.
///
/// After a router swap the first host can be a kept layout island. Its
/// update takes the old page's islands out of the document while the loop
/// still lists them: those are not this page's to start.
pub(crate) fn client_entry(
    c: &CompiledPage,
    island_entries: &BTreeMap<Tier, String>,
    spa: bool,
) -> String {
    let mut out = String::from(
        "import { createSignal, el, hydrateRoot, krateHydrateIds, provide } from \"krate:client\";\nimport { krateProps, parseCap, setIslandEntries, startHost } from \"krate:islands\";\nimport { krateContext, scopeOf } from \"krate:context-keys\";\nimport { restoreHosts } from \"krate:table-hosts\";\n",
    );
    // A Krate island in a slot of a Preact island gets the context the
    // Preact tree provides there, as its own keyed contexts, following it.
    out.push_str(
        "function inScope(K, s) {\n  const [vals, set] = createSignal(s.vals);\n  s.subs.push(() => set(s.vals));\n  const own = s.vals.map((e) => [e.k, krateContext(e.k)]).filter((e) => e[1]);\n  if (!own.length) return K;\n  return (p) => own.reduce((build, [k, c]) => () => provide(c, () => (vals().find((e) => e.k === k) || {}).v, build), () => el(K, p))();\n}\n",
    );
    // What an island throws goes to the error page of the segment it is in.
    let mut hydrate = String::from(
        "const run = () => hydrateRoot(K, live.props, host);\n  if (cap.i) krateHydrateIds(cap.i, run); else run();",
    );
    if !c.errors.is_empty() {
        out.push_str(&crate::app::error_imports(c, "mountIsland"));
        let pages: Vec<String> = (0..c.errors.len()).map(|i| format!("E{i}")).collect();
        hydrate = format!(
            "mountIsland(K, host, [{}], (K) => {{\n  {hydrate}\n  }});",
            pages.join(", ")
        );
    }
    let mut table = Vec::new();
    let mut later = Vec::new();
    if let Some(a) = &c.server_islands {
        for (i, id) in a.krate_modules.keys().enumerate() {
            // Its component is loaded lazily, or it waits for its schedule.
            if a.islands
                .iter()
                .filter(|i| i.id == *id)
                .all(|i| i.lazy || i.deferred)
            {
                later.push(format!("{id:?}: () => import({:?})", krate_module_id(id)));
                continue;
            }
            out.push_str(&format!("import K{i} from {:?};\n", krate_module_id(id)));
            table.push(format!("{id:?}: K{i}"));
        }
    }
    if later.is_empty() {
        out.push_str(&format!(
            "const krate = {{ {} }};\nconst krateTier = {{ mount(id, host, cap) {{\n  const live = krateProps(host, cap);\n  const scope = scopeOf(host);\n  const K = scope ? inScope(krate[id], scope) : krate[id];\n  {hydrate}\n  return {{ update: live.update, unmount() {{}} }};\n}} }};\n",
            table.join(", ")
        ));
    } else {
        // The server's markup stays in the host until the code is there.
        out.push_str(&format!(
            "import {{ krateGetOwner, krateHosted, krateSetOwner }} from \"krate:runtime\";\nconst krate = {{ {} }};\nconst later = {{ {} }};\nconst krateTier = {{ mount(id, host, cap) {{\n  const live = krateProps(host, cap);\n  const scope = scopeOf(host);\n  let gone = false;\n  const start = (C) => {{\n    const K = scope ? inScope(C, scope) : C;\n  {hydrate}\n  }};\n  if (krate[id]) start(krate[id]);\n  else {{\n    const owner = krateGetOwner();\n    later[id]().then(krateHosted((m) => {{\n      if (gone) return;\n      const prev = krateSetOwner(owner);\n      try {{ start(m.default); }} finally {{ krateSetOwner(prev); }}\n    }}));\n  }}\n  return {{ update: live.update, unmount() {{ gone = true; }} }};\n}} }};\n",
            table.join(", "),
            later.join(", ")
        ));
    }
    let mut loaders: Vec<String> = island_entries
        .iter()
        .map(|(t, url)| format!("{}: () => import({url:?})", t.as_str()))
        .collect();
    loaders.push("krate: () => Promise.resolve(krateTier)".into());
    out.push_str(if spa {
        "import { disposeNode } from 'krate:runtime';\nexport function mount() {\n"
    } else {
        "{\n"
    });
    if let Some(pattern) = &c.page.pattern {
        out.push_str(&crate::app::route_script(pattern));
    }
    out.push_str(&format!(
        "setIslandEntries({{ {} }});\nrestoreHosts(document);\nfor (const host of document.querySelectorAll('krate-island[data-krate-cap]')) {{\n  if (!host.isConnected || (host.parentElement && host.parentElement.closest('krate-island'))) continue;\n  const d = parseCap(host.getAttribute('data-krate-cap'));\n  startHost(host.getAttribute('data-island'), d.t, () => (d.t === 'krate' ? d : d.c), host, d.s);\n}}\n",
        loaders.join(", ")
    ));
    if spa {
        out.push_str(crate::app::dispose_script(&c.page));
    }
    out.push_str("}\n");
    out
}

/// What the prerender of one page gave.
#[derive(serde::Deserialize)]
struct Rendered {
    html: Option<String>,
    error: Option<String>,
    /// The request-time API the render read (Go's dynamicUsage): the page
    /// renders per request instead.
    dynamic: Option<String>,
    /// Islands the render left to the browser, and why.
    #[serde(default)]
    warnings: Vec<String>,
}

/// The prerender driver after its `pages` list, as Go's prerender: each
/// page renders in a request scope marked `prerender`, where headers(),
/// cookies() and searchParams throw a dynamic-usage error.
const PRERENDER_DRIVER: &str = r#"globalThis.__kratePrerender = true;
const { AsyncLocalStorage } = await import("node:async_hooks");
const KEY = Symbol.for("krate.request.store");
if (!globalThis[KEY]) globalThis[KEY] = new AsyncLocalStorage();
const dynamicErr = (api) => {
  const e = new Error("Dynamic server usage: " + api + " cannot be used while prerendering a static page");
  e.__krateDynamicUsage = api;
  e.digest = "DYNAMIC_SERVER_USAGE";
  return e;
};
const dynamicReason = (e) => {
  if (!e || typeof e !== "object") return "";
  if (typeof e.__krateDynamicUsage === "string" && e.__krateDynamicUsage) return e.__krateDynamicUsage;
  const digest = typeof e.digest === "string" ? e.digest : "";
  if (e.__krateNotFound === true || digest === "NEXT_NOT_FOUND" || e.message === "NEXT_NOT_FOUND" || digest.startsWith("NEXT_HTTP_ERROR_FALLBACK;404")) return "notFound()";
  if (e.__krateHTTPStatus === 401 || digest === "NEXT_HTTP_ERROR_FALLBACK;401") return "unauthorized()";
  if (e.__krateHTTPStatus === 403 || digest === "NEXT_HTTP_ERROR_FALLBACK;403") return "forbidden()";
  if (e.__krateRedirect || digest.startsWith("NEXT_REDIRECT;") || String(e.message || "").startsWith("NEXT_REDIRECT:")) return "redirect()";
  return e.digest === "DYNAMIC_SERVER_USAGE" ? String(e.message || "dynamic server usage") : "";
};
const guarded = (p) => typeof p === "string" && p !== "then" && p !== "toJSON" && p !== "constructor";
const searchParams = () => {
  const make = () => new Proxy({}, {
    get(o, p, r) { if (guarded(p)) throw dynamicErr("searchParams"); return Reflect.get(o, p, r); },
    has(_o, p) { if (guarded(p)) throw dynamicErr("searchParams"); return false; },
    ownKeys() { throw dynamicErr("searchParams"); },
    getOwnPropertyDescriptor(o, p) { if (guarded(p)) throw dynamicErr("searchParams"); return Reflect.getOwnPropertyDescriptor(o, p); },
  });
  // Awaiting searchParams is a request-time read, as in Next.js 15.
  const v = make();
  Object.defineProperty(v, "then", { value: (_ok, no) => Promise.reject(dynamicErr("searchParams")).then(undefined, no) });
  return v;
};
const out = {};
// An island the render leaves to the browser says why (islands-server.js).
let warned = [];
const warn = console.warn;
console.warn = (...a) => {
  if (typeof a[0] === "string" && a[0].startsWith("[krate] island ")) warned.push(a[0].slice(8));
  else warn(...a);
};
for (const [slug, file, props, route, url] of pages) {
  const params = props.params || {};
  // Navigation hooks resolve the pattern against the request's params.
  // Keep the raw props (including arrays) for the page component.
  const routeParams = Object.fromEntries(Object.entries(params).map(([k, v]) => [k, Array.isArray(v) ? v.join("/") : v]));
  const scope = { prerender: true, url, route, method: "GET", headers: new Headers(), cookies: new Map(), params: routeParams, searchParams: {} };
  warned = [];
  try {
    const m = await import(file);
    const html = await globalThis[KEY].run(scope, () => m.render({ ...props, searchParams: searchParams() }));
    out[slug] = { html, warnings: warned };
  } catch (e) {
    const why = dynamicReason(e);
    out[slug] = why ? { dynamic: why } : { error: String((e && e.message) || e) };
  }
}
const { writeFileSync } = await import("node:fs");
writeFileSync(process.argv[2], JSON.stringify(out));
process.exit(0);
"#;

fn prerender_deadline() -> Duration {
    let secs = std::env::var("KRATE_PRERENDER_TIMEOUT")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(60);
    Duration::from_secs(secs)
}

fn node_available() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Prerenders the async pages rendered at build time, in Node, from their
/// server bundle, and gives each its body and island uses (see the module
/// docs). Returns the markup of their Krate islands by placeholder key. A
/// page that fails to render gets an error; a missing Node a warning.
pub(crate) fn prerender(
    cfg: &AppConfig,
    compiled: &mut [CompiledPage],
    bundler: &dyn Bundler,
    tiers: &std::sync::Arc<TierAnalyzer>,
    compiler: &std::sync::Arc<ClientCompiler>,
    ctx: &IrContext,
) -> BTreeMap<String, String> {
    // The route planner supplies expanded pages and fallback templates.
    // Standalone bundler callers explicitly request a prerender.
    let inline = cfg
        .actions
        .as_ref()
        .map(|r| r.inline_modules())
        .unwrap_or_default();
    for c in compiled.iter_mut() {
        if let Some(a) = &mut c.server_islands {
            if c.per_request {
                a.prerender = false;
            } else if cfg.pages.is_some() && a.request_default && a.prerender {
                a.prerender = false;
                c.per_request = true;
                c.request_time = true;
                c.dynamic = true;
            }
        }
        if !c.per_request {
            for m in &inline {
                let path = cfg.root.join(&m.rel);
                if c.modules.iter().any(|s| Path::new(s) == path) {
                    c.diagnostics.extend(m.hoisted.static_errors(&m.rel));
                }
            }
        }
    }
    let mut html_of = BTreeMap::new();
    let pages: Vec<usize> = compiled
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.server_islands.as_ref().is_some_and(|a| a.prerender)
                && !c.diagnostics.iter().any(|d| d.severity == Severity::Error)
        })
        .map(|(i, _)| i)
        .collect();
    if pages.is_empty() {
        return html_of;
    }
    let fail_all = |compiled: &mut [CompiledPage], d: Diagnostic| {
        for &i in &pages {
            let at = compiled[i].page.source.to_string_lossy().into_owned();
            compiled[i].diagnostics.push(d.clone().with_span(at, 0, 0));
        }
    };
    if !node_available() {
        fail_all(
            compiled,
            Diagnostic::error("async pages are not prerendered: Node is not installed")
                .with_code("KR8019")
                .with_severity(Severity::Warning)
                .with_hint("install Node to render async pages and their islands at build time"),
        );
        return html_of;
    }
    let group: Vec<&CompiledPage> = pages.iter().map(|&i| &compiled[i]).collect();
    let mut req = crate::server::server_request(cfg, compiler);
    crate::client::locate_sources(&mut req, tiers);
    req.resolve_hook = Some(std::sync::Arc::new(ServerResolver(tiers.clone())));
    // Islands with server parts (or bindings that may hold JSX, such as a
    // layout's children) render in the prerender, with their slots and the
    // islands in them, in the context they provide there.
    let slotted = group.iter().any(|p| {
        p.server_islands.as_ref().is_some_and(|a| {
            a.islands
                .iter()
                .any(|i| i.tier != Tier::Krate && (i.parts > 0 || !i.captures.is_empty()))
        })
    });
    let base = req.clone();
    let request = |without: &BTreeSet<String>| {
        let mut req = base.clone();
        if slotted {
            let renderers = Renderers {
                cfg,
                tiers,
                krate: false,
                without,
            };
            server_request_in(&mut req, &group, Some(&renderers), true);
        } else {
            server_request(&mut req, &group, None);
        }
        for p in &group {
            let id = format!("krate:server/{}", p.page.slug);
            req.virtual_modules
                .insert(id.clone(), crate::server::server_entry(p));
            req.entries.push(EntryPoint {
                name: p.page.slug.clone(),
                module: id,
            });
        }
        req
    };
    // Island modules the server cannot bundle render in the browser only:
    // their slots wait in their hosts.
    // The pages render on every build; only their code comes from the cache.
    let ids = if slotted {
        island_ids(&group, false)
    } else {
        BTreeSet::new()
    };
    let bundled = bundle_with_islands(ids, |without| {
        crate::app::bundle_cached(cfg, "prerender", &request(without), bundler, compiler)
    })
    .and_then(|(mut o, left_out)| {
        crate::server_icons::fill(cfg, &group, &mut o, compiler)?;
        let warnings: Vec<(usize, Vec<Diagnostic>)> = pages
            .iter()
            .map(|&i| (i, left_out_warnings(&[&compiled[i]], &left_out, compiler)))
            .collect();
        Ok((o, warnings))
    });
    let (out, warnings) = match bundled {
        Ok(o) => o,
        Err(errs) => {
            for &i in &pages {
                compiled[i].diagnostics.extend(errs.iter().cloned());
            }
            return html_of;
        }
    };
    let work = std::fs::create_dir_all(cfg.root.join(".krate")).and_then(|_| {
        tempfile::Builder::new()
            .prefix("prerender-")
            .tempdir_in(cfg.root.join(".krate"))
    });
    let work = match work {
        Ok(w) => w,
        Err(e) => {
            fail_all(
                compiled,
                Diagnostic::error(format!("prerendering async pages: {e}")).with_code("KR8019"),
            );
            return html_of;
        }
    };
    let mut driver = String::from("const pages = [\n");
    for f in &out.files {
        if crate::app::write_file(&work.path().join(&f.path), &f.contents).is_err() {
            continue;
        }
        if let FileKind::Entry { .. } = f.kind
            && let Some(p) = group
                .iter()
                .find(|p| out.entry(&p.page.slug).is_some_and(|e| e.path == f.path))
        {
            // The props are parsed, never spliced into the script as code.
            driver.push_str(&format!(
                "  [{:?}, {:?}, JSON.parse({}), {}, {}],\n",
                p.page.slug,
                format!("./{}", f.path.replace('\\', "/")),
                script_json(&Value::String(
                    p.page.props.clone().unwrap_or_else(|| "{}".into())
                )),
                script_json(&Value::String(
                    p.page.pattern.as_ref().unwrap_or(&p.page.route).clone()
                )),
                script_json(&Value::String(
                    crate::app::page_route(&p.page)
                        .map_or_else(|| p.page.route.clone(), |r| r.pathname)
                )),
            ));
        }
    }
    driver.push_str("];\n");
    driver.push_str(PRERENDER_DRIVER);
    let script = work.path().join("prerender.mjs");
    let result_file = work.path().join("result.json");
    let ran = std::fs::write(&script, driver)
        .map_err(|e| e.to_string())
        .and_then(|_| {
            let mut cmd = std::process::Command::new("node");
            cmd.arg(&script).arg(&result_file);
            crate::ssr::run_bounded_env(cmd, &cfg.root, prerender_deadline(), &cfg.script_env)
        })
        .and_then(|_| std::fs::read(&result_file).map_err(|e| e.to_string()))
        .and_then(|bytes| {
            serde_json::from_slice::<BTreeMap<String, Rendered>>(&bytes).map_err(|e| e.to_string())
        });
    drop(work);
    for (i, w) in warnings {
        compiled[i].diagnostics.extend(w);
    }
    let results = match ran {
        Ok(r) => r,
        Err(msg) => {
            fail_all(
                compiled,
                Diagnostic::error(format!("prerendering async pages failed: {msg}"))
                    .with_code("KR8019"),
            );
            return html_of;
        }
    };
    // Pages place their islands in parallel (each renders its Krate
    // islands in its own arenas); results apply in route order.
    let view: &[CompiledPage] = compiled;
    let outcomes: Vec<Result<Option<Placed>, Box<Diagnostic>>> = pages
        .par_iter()
        .map(|&i| {
            let c = &view[i];
            let rendered = results.get(&c.page.slug);
            if rendered.is_some_and(|r| r.dynamic.is_some()) {
                return Ok(None);
            }
            let Some(html) = rendered.and_then(|r| r.html.as_deref()) else {
                let msg = rendered
                    .and_then(|r| r.error.clone())
                    .unwrap_or_else(|| "no result".into());
                let (code, msg) = match msg.strip_prefix("[KR8018] ") {
                    Some(m) => ("KR8018", m.to_owned()),
                    None => ("KR8019", msg),
                };
                return Err(Box::new(Diagnostic::error(format!("the async page failed to render: {msg}"))
                    .with_code(code)
                    .with_span(c.page.source.to_string_lossy(), 0, 0)
                    .with_hint("an async page rendered at build time must render without request data; export const dynamic = \"force-dynamic\" renders it per request")));
            };
            let mut p = PagePrerender {
                index: i,
                page: &c.page,
                islands: c
                    .server_islands
                    .as_ref()
                    .map(|a| a.islands.as_slice())
                    .unwrap_or_default(),
                ctx,
                tiers,
                compiler,
                hooks: cfg.hooks.as_deref(),
                uses: Vec::new(),
                html: BTreeMap::new(),
                diagnostics: Vec::new(),
            };
            for w in rendered.map(|r| r.warnings.as_slice()).unwrap_or_default() {
                p.diagnostics.push(
                    Diagnostic::error(w.clone())
                        .with_code("KR8008")
                        .with_severity(Severity::Warning)
                        .with_span(c.page.source.to_string_lossy(), 0, 0),
                );
            }
            let body = p.place(&strip_head_markers(html));
            Ok(Some(Placed {
                body,
                uses: p.uses,
                html: p.html,
                diagnostics: p.diagnostics,
            }))
        })
        .collect();
    for (&i, outcome) in pages.iter().zip(outcomes) {
        let c = &mut compiled[i];
        match outcome {
            // It read a request-time API: it renders per request (Go's
            // "uses X during prerender -> ssr").
            Ok(None) => {
                c.per_request = true;
                c.request_time = true;
                c.dynamic = true;
                if let Some(a) = &mut c.server_islands {
                    a.prerender = false;
                }
            }
            Ok(Some(placed)) => {
                c.diagnostics.extend(placed.diagnostics);
                c.body = placed.body;
                html_of.extend(placed.html);
                // Islands no instance rendered still load with the page
                // (a request-time render may need them).
                let mut all = placed.uses;
                for island in c.server_islands.iter().flat_map(|a| &a.islands) {
                    if !all.iter().any(|u| u.island.id == island.id) {
                        all.push(IslandUse {
                            island: island.clone(),
                            react_key: None,
                            key: String::new(),
                            call: String::new(),
                            props: None,
                            within: None,
                            cap: None,
                            id_prefix: None,
                            waiting: None,
                            on_error: false,
                        });
                    }
                }
                for u in std::mem::take(&mut c.islands) {
                    if u.on_error && !all.iter().any(|o| o.island.id == u.island.id) {
                        all.push(u);
                    }
                }
                c.islands = all;
            }
            Err(d) => c.diagnostics.push(*d),
        }
    }
    html_of
}

/// The request-time `<Head>` markers of the server renderer: the build
/// writes the page's head from its own render.
fn strip_head_markers(html: &str) -> String {
    const OPEN: &str = "<!--krate-head-->";
    const CLOSE: &str = "<!--/krate-head-->";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find(OPEN) {
        out.push_str(&rest[..i]);
        match rest[i..].find(CLOSE) {
            Some(j) => rest = &rest[i + j + CLOSE.len()..],
            None => {
                rest = &rest[i..];
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// JSON without `<`, `>`, `&`, `'` or line separators (all as `\u`
/// escapes): safe in a script element, and in a quoted attribute once its
/// `"` are escaped.
pub(crate) fn script_json(v: &Value) -> String {
    let s = serde_json::to_string(v).unwrap_or_else(|_| "null".into());
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '<' | '>' | '&' | '\'' | '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            _ => out.push(ch),
        }
    }
    out
}

/// A JavaScript expression for a JSON value. `__proto__` keys are
/// computed (`["__proto__"]: v`), so they stay own data properties as in
/// `JSON.parse` instead of setting the object's prototype.
pub(crate) fn js_literal(v: &Value) -> String {
    match v {
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(js_literal).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    let key = script_json(&Value::String(k.clone()));
                    if k == "__proto__" {
                        format!("[{key}]: {}", js_literal(v))
                    } else {
                        format!("{key}: {}", js_literal(v))
                    }
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        other => script_json(other),
    }
}

/// The Krate loader for an island module, which exists only in memory: it
/// resolves imports from the module the island was written in.
struct IslandLoader<'l> {
    inner: KrateLoader<'l>,
    path: &'l str,
    written_in: &'l str,
}

impl krate_ir::SourceLoader for IslandLoader<'_> {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        if importer != self.path {
            return self.inner.resolve(importer, specifier);
        }
        // The island module names local files by absolute path.
        let from = Path::new(self.written_in).parent()?;
        let spec = if Path::new(specifier).is_absolute() {
            relative_specifier(from, Path::new(specifier))
        } else {
            specifier.to_owned()
        };
        self.inner.resolve(self.written_in, &spec)
    }

    fn load(&self, path: &str) -> Option<String> {
        self.inner.load(path)
    }
}

/// `to` as a relative import from the directory `from`.
fn relative_specifier(from: &Path, to: &Path) -> String {
    let a: Vec<_> = from.components().collect();
    let b: Vec<_> = to.components().collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = vec!["..".into(); a.len() - common];
    if parts.is_empty() {
        parts.push(".".into());
    }
    parts.extend(
        b[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

/// What placing a prerendered page's islands gave.
struct Placed {
    body: String,
    uses: Vec<IslandUse>,
    /// Krate island markup by placeholder key.
    html: BTreeMap<String, String>,
    diagnostics: Vec<Diagnostic>,
}

/// One prerendered page: places its islands.
struct PagePrerender<'p> {
    index: usize,
    page: &'p Page,
    islands: &'p [Island],
    ctx: &'p IrContext,
    tiers: &'p TierAnalyzer,
    compiler: &'p ClientCompiler,
    hooks: Option<&'p dyn PageHooks>,
    uses: Vec<IslandUse>,
    html: BTreeMap<String, String>,
    diagnostics: Vec<Diagnostic>,
}

impl PagePrerender<'_> {
    /// The body with each host the server stub wrote replaced by the
    /// placeholder of the island's use.
    fn place(&mut self, html: &str) -> String {
        self.place_until(html, None).0
    }

    /// [`Self::place`] up to `end` (the end of the slot or host it is in):
    /// the markup and the length it took, past `end`.
    fn place_until(&mut self, html: &str, end: Option<&str>) -> (String, usize) {
        let mut out = String::with_capacity(html.len());
        let mut at = 0;
        loop {
            let rest = &html[at..];
            let host = rest.find(HOST_OPEN);
            let close = end.and_then(|c| rest.find(c).map(|e| (e, c.len())));
            match (host, close) {
                (_, Some((e, len))) if host.is_none_or(|h| e < h) => {
                    out.push_str(&rest[..e]);
                    return (out, at + e + len);
                }
                (Some(i), _) => {
                    out.push_str(&rest[..i]);
                    let after = &rest[i + HOST_OPEN.len()..];
                    match self.island_at(after) {
                        Some((len, text)) => {
                            out.push_str(&text);
                            at += i + HOST_OPEN.len() + len;
                        }
                        None => {
                            out.push_str(HOST_OPEN);
                            at += i + HOST_OPEN.len();
                        }
                    }
                }
                _ => {
                    out.push_str(rest);
                    return (out, html.len());
                }
            }
        }
    }

    /// The island whose host starts `s` (after `HOST_OPEN`): the length
    /// it takes and its placeholder.
    fn island_at(&mut self, s: &str) -> Option<(usize, String)> {
        let q = s.find('"')?;
        let id = &s[..q];
        let cap_at = s[q..].strip_prefix(HOST_CAP)?;
        // The props attribute ends at the first '"' (the stub escapes them).
        let end = cap_at.find('"')?;
        let head: Value = serde_json::from_str(&cap_at[..end].replace("&quot;", "\"")).ok()?;
        let mut rest = &cap_at[end..];
        // The root's key, when it has one.
        let mut react_key = None;
        if let Some(r) = rest.strip_prefix("\" data-key=\"") {
            let k = r.find('"')?;
            react_key = Some(
                r[..k]
                    .replace("&quot;", "\"")
                    .replace("&lt;", "<")
                    .replace("&amp;", "&"),
            );
            rest = &r[k..];
        }
        // The host's content: a Krate island's server children, or the
        // markup of a Preact or React island with server parts (rendered,
        // or the slots it waits with).
        enum Content<'h> {
            None,
            Slot,
            Parts,
            Rendered(Option<&'h str>),
            Waiting,
        }
        let island = self.islands.iter().find(|i| i.id == id)?.clone();
        let (content, after) = if let Some(r) = rest.strip_prefix("\">").filter(|r| {
            island.tier == Tier::Krate && island.parts > 0 && r.starts_with("<krate-children ")
        }) {
            (Content::Parts, r)
        } else if let Some(r) = rest.strip_prefix(HOST_SLOT) {
            (Content::Slot, r)
        } else if let Some(r) = rest.strip_prefix(HOST_CLOSE) {
            (Content::None, r)
        } else if let Some(r) = rest.strip_prefix("\" data-ssr=\"\"") {
            let (prefix, r) = match r.strip_prefix(" data-id-prefix=\"") {
                Some(p) => {
                    let q = p.find('"')?;
                    (Some(&p[..q]), &p[q + 1..])
                }
                None => (None, r),
            };
            (Content::Rendered(prefix), r.strip_prefix('>')?)
        } else {
            (Content::Waiting, rest.strip_prefix("\">")?)
        };
        if head.get("t").and_then(Value::as_str) != Some(island.tier.as_str()) {
            return None;
        }
        let mut len = s.len() - after.len();
        let key = format!("{}-s{}", self.index, self.uses.len());
        let at = self.uses.len();
        // The use comes before the islands in its server children.
        self.uses.push(IslandUse {
            island: island.clone(),
            react_key,
            key: key.clone(),
            call: String::new(),
            props: None,
            within: None,
            cap: None,
            id_prefix: None,
            waiting: None,
            on_error: false,
        });
        let mut inner = None;
        let mut parts: Vec<(String, String)> = Vec::new();
        let children = match content {
            Content::None => None,
            Content::Parts => {
                // The server children, then each part, then the host's end.
                let mut main = None;
                let mut r = after;
                loop {
                    if let Some(x) = r.strip_prefix("</krate-island>") {
                        len += r.len() - x.len();
                        break;
                    }
                    let (name, x) = if let Some(x) =
                        r.strip_prefix("<krate-children style=\"display:contents\">")
                    {
                        (None, x)
                    } else {
                        let x = r.strip_prefix(
                            "<krate-children style=\"display:contents\" data-krate-part=\"",
                        )?;
                        let q = x.find('"')?;
                        (Some(x[..q].to_owned()), x[q..].strip_prefix("\">")?)
                    };
                    len += r.len() - x.len();
                    let (html, used) = self.place_until(x, Some("</krate-children>"));
                    len += used;
                    r = &x[used..];
                    match name {
                        None => main = Some(html),
                        Some(n) => parts.push((n, html)),
                    }
                }
                main
            }
            Content::Slot => {
                let (html, used) = self.place_until(after, Some(SLOT_CLOSE));
                len += used;
                Some(html)
            }
            Content::Rendered(prefix) => {
                let (html, used) = self.place_until(after, Some("</krate-island>"));
                len += used;
                inner = Some((Some(prefix.unwrap_or("").to_owned()), html));
                None
            }
            Content::Waiting => {
                let (html, used) = self.place_until(after, Some("</krate-island>"));
                len += used;
                inner = Some((None, html));
                None
            }
        };
        if let Some((prefix, html)) = inner {
            // Rendered here: the build does not render it again.
            match prefix {
                Some(p) => {
                    self.html.insert(key.clone(), html);
                    self.uses[at].id_prefix = Some(p);
                }
                None => self.uses[at].waiting = Some(html),
            }
        }
        Some((
            len,
            self.place_island(island, &head, key, at, children, parts),
        ))
    }

    /// Records the island use `at` (`key`) with its props, and renders a
    /// Krate island; its server children go into its slot.
    fn place_island(
        &mut self,
        island: Island,
        head: &Value,
        key: String,
        at: usize,
        children: Option<String>,
        parts: Vec<(String, String)>,
    ) -> String {
        let tier = island.tier.as_str();
        let cap = head.get("c").cloned().unwrap_or(Value::Null);
        let mut out = serde_json::Map::new();
        out.insert("t".into(), Value::String(tier.to_owned()));
        out.insert("c".into(), cap.clone());
        if let Some(s) = head.get("s").and_then(Value::as_str)
            && matches!(s, "idle" | "visible")
        {
            out.insert("s".into(), Value::String(s.to_owned()));
        }
        if self.uses[at].id_prefix.is_none() && self.uses[at].waiting.is_none() {
            self.uses[at].props = Some(js_literal(&cap));
        }
        let slot = children.map(|html| {
            format!("<krate-children style=\"display:contents\">{html}</krate-children>")
        });
        let parts: Vec<(String, String)> = parts
            .into_iter()
            .map(|(n, html)| {
                let el = format!(
                    "<krate-children style=\"display:contents\" data-krate-part=\"{n}\">{html}</krate-children>"
                );
                (n, el)
            })
            .collect();
        if island.tier == Tier::Krate {
            match self.render_krate(&island, &cap, &key, slot.as_deref(), &parts) {
                Ok((mut html, ids)) => {
                    // Server children the island does not show yet wait,
                    // hidden, in its host.
                    if let Some(slot) = &slot
                        && !html.contains("<krate-children style=\"display:contents\">")
                    {
                        html.push_str(&slot.replacen(
                            "<krate-children ",
                            "<krate-children hidden ",
                            1,
                        ));
                    }
                    for (n, el) in &parts {
                        if !html.contains(&format!("data-krate-part=\"{n}\"")) {
                            html.push_str(&el.replacen(
                                "<krate-children ",
                                "<krate-children hidden ",
                                1,
                            ));
                        }
                    }
                    if let Some(ids) = ids {
                        out.insert(
                            "i".into(),
                            Value::Array(ids.into_iter().map(Value::String).collect()),
                        );
                    }
                    self.html.insert(key.clone(), html);
                }
                Err(msg) => {
                    // The browser renders it instead; its server children
                    // wait in the host for it.
                    let mut waiting = String::new();
                    for el in slot.iter().chain(parts.iter().map(|(_, el)| el)) {
                        waiting.push_str(&el.replacen(
                            "<krate-children ",
                            "<krate-children hidden ",
                            1,
                        ));
                    }
                    if !waiting.is_empty() {
                        self.html.insert(key.clone(), waiting);
                    }
                    self.diagnostics.push(
                        Diagnostic::error(format!(
                            "island {} is rendered in the browser only: {msg}",
                            island.id
                        ))
                        .with_code("KR8008")
                        .with_severity(Severity::Warning)
                        .with_span(island.module.as_str(), 0, 0),
                    );
                }
            }
        }
        self.uses[at].cap = Some(script_json(&Value::Object(out)));
        format!("<!--krate:island:{key}-->")
    }

    /// The server markup of a Krate island with its props, from krate-ir,
    /// and its hydration ids. The islands inside it are added to the
    /// page's uses, after it.
    fn render_krate(
        &mut self,
        island: &Island,
        cap: &Value,
        key: &str,
        slot: Option<&str>,
        parts: &[(String, String)],
    ) -> Result<(String, Option<Vec<String>>), String> {
        let path = island_module_path(island);
        let map = cap.as_object().ok_or("its props are not an object")?;
        // The island module renders through a wrapper with the props; the
        // island function keeps its offsets (the islands inside it are
        // found by offset).
        const EXPORT: &str = "export default function KrateIsland(";
        let at = island
            .source
            .find(EXPORT)
            .ok_or("the island module has no component")?;
        let mut src = island.source.clone();
        src.replace_range(
            at..at + "export default ".len(),
            &" ".repeat("export default ".len()),
        );
        let mut attrs = String::new();
        for (k, v) in map {
            let ident = !k.is_empty()
                && !k.starts_with(|c: char| c.is_ascii_digit())
                && k.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
            if !ident {
                return Err(format!("binding {k:?} is not an identifier"));
            }
            attrs.push_str(&format!(" {k}={{{}}}", js_literal(v)));
        }
        if let Some(html) = slot {
            // The slot's markup, placed as is (its islands are placeholders).
            let inner = html
                .strip_prefix("<krate-children style=\"display:contents\">")
                .and_then(|h| h.strip_suffix("</krate-children>"))
                .unwrap_or(html);
            attrs.push_str(&format!(
                " __slot={{<krate-children style=\"display:contents\" dangerouslySetInnerHTML={{{{ __html: {} }}}} />}}",
                script_json(&Value::String(inner.to_owned()))
            ));
        }
        for (n, el) in parts {
            let inner = el
                .split_once('>')
                .map(|(_, r)| r)
                .and_then(|h| h.strip_suffix("</krate-children>"))
                .unwrap_or(el);
            attrs.push_str(&format!(
                " {n}={{<krate-children style=\"display:contents\" data-krate-part={} dangerouslySetInnerHTML={{{{ __html: {} }}}} />}}",
                script_json(&Value::String(n.clone())),
                script_json(&Value::String(inner.to_owned()))
            ));
        }
        src.push_str(&format!(
            "\nexport default function KrateIslandRender() {{ return <KrateIsland{attrs} />; }}\n"
        ));
        let src = self.compiler.prepare(&path, src);
        let alloc = Allocator::default();
        let mut set = ModuleSet::new();
        let entry = set
            .add_entry(&alloc, &path, &src, &self.ctx.tiers)
            .map_err(|e| e.first().map(|e| e.message.clone()).unwrap_or_default())?;
        set.load_imports(
            &alloc,
            &self.ctx.tiers,
            &IslandLoader {
                inner: KrateLoader {
                    tiers: self.tiers,
                    compiler: self.compiler,
                },
                path: &path,
                written_in: &island.module,
            },
        );
        let mut islands: BTreeMap<(String, u32), Island> = BTreeMap::new();
        for m in set.modules() {
            if m.path.ends_with(".css") || crate::client::is_asset(m.path) {
                continue;
            }
            let c = if m.path == path {
                self.compiler.compile(&path, &island.source)
            } else {
                self.compiler
                    .compile(m.path, &self.tiers.read_file(m.path).unwrap_or_default())
            };
            for i in &c.islands {
                islands.insert((i.module.clone(), i.start), i.clone());
            }
        }
        let ir = compile_page_routed(
            self.ctx,
            &alloc,
            &set,
            entry,
            &[],
            None,
            crate::app::page_route(self.page),
        )
        .map_err(|e| e.to_string())?;
        let nested = std::cell::RefCell::new(Vec::new());
        let failed = std::cell::RefCell::new(Vec::new());
        let external = |x: &krate_ir::ir::External<'_>| {
            let inner = islands.get(&(x.module.to_owned(), x.span.start))?;
            let k = format!("{key}-{}", nested.borrow().len());
            nested.borrow_mut().push(IslandUse {
                island: inner.clone(),
                react_key: x.key.map(str::to_owned),
                key: k.clone(),
                call: x.call.to_owned(),
                props: crate::app::server_props(inner, x, false),
                within: None,
                cap: None,
                id_prefix: None,
                waiting: None,
                on_error: false,
            });
            Some(format!("<!--krate:island:{k}-->"))
        };
        let page = self.page;
        let hooks = self.hooks;
        let builtin = |b: &krate_ir::ir::Builtin<'_>| match hooks?.builtin(page, b) {
            Ok(html) => html,
            Err(d) => {
                failed.borrow_mut().push(*d);
                None
            }
        };
        let html = krate_renderer::html::render_hooks(
            ir.root,
            HtmlOptions::default(),
            Hooks {
                external: &external,
                builtin: &builtin,
                errors: &[],
            },
        );
        self.diagnostics.extend(failed.into_inner());
        let mut nested = nested.into_inner();
        // Islands the render did not reach (a branch it did not take, a
        // part that threw) still load with the page: the island renders
        // them in the browser.
        for inner in islands.values() {
            if !nested.iter().any(|u| u.island.id == inner.id) {
                nested.push(IslandUse {
                    island: inner.clone(),
                    react_key: None,
                    key: String::new(),
                    call: String::new(),
                    props: None,
                    within: None,
                    cap: None,
                    id_prefix: None,
                    waiting: None,
                    on_error: false,
                });
            }
        }
        self.uses.extend(nested);
        Ok((html, ir.ids().map(<[String]>::to_vec)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_json_cannot_end_the_script() {
        let v = serde_json::json!({ "a": "</script><!-- x & y ' \u{2028}\u{2029} >" });
        let s = script_json(&v);
        assert!(!s.contains(['<', '>', '&', '\''].as_slice()), "{s}");
        assert!(!s.contains('\u{2028}') && !s.contains('\u{2029}'), "{s}");
        let back: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn proto_keys_stay_data() {
        let v: Value = serde_json::from_str(r#"{"__proto__":{"polluted":1},"a":[1,"x"]}"#).unwrap();
        let js = js_literal(&v);
        assert!(js.starts_with("{[\"__proto__\"]: {"), "{js}");
        assert!(js.contains("\"a\": [1, \"x\"]"), "{js}");
    }

    #[test]
    fn relative_specifiers() {
        assert_eq!(
            relative_specifier(
                Path::new("/p/src/pages"),
                Path::new("/p/src/components/A.tsx")
            ),
            "../components/A.tsx"
        );
        assert_eq!(
            relative_specifier(Path::new("/p/src"), Path::new("/p/src/A.tsx")),
            "./A.tsx"
        );
    }

    #[test]
    fn head_markers_are_removed() {
        assert_eq!(
            strip_head_markers("a<!--krate-head--><title>t</title><!--/krate-head-->b"),
            "ab"
        );
    }
}

#[test]
fn w5a_pending_fallback_is_checked_after_resolution() {
    if !node_available() {
        return;
    }
    let script = ISLANDS_SERVER_JS.replace(
        "import { jsx } from '@krate/runtime/server';",
        "const jsx = (type, props) => ({type, props});",
    );
    let test = r#"
        const render = v => island('abc', 'preact', {__props: {value: {fallback: {user: Promise.resolve(v)}}}});
        const settled = await render('Ada').type();
        const host = settled.props.children(null);
        if (!host.__raw.includes('&quot;user&quot;:&quot;Ada&quot;')) throw Error('missing data');
        try { await render(() => {}).type(); throw Error('accepted function'); }
        catch (e) { if (!e.message.includes('KR8018')) throw e; }
    "#;
    assert!(
        std::process::Command::new("node")
            .args(["--input-type=module", "-e", &format!("{script}\n{test}")])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn w5a_client_element_is_placed_once_in_preact_slot() {
    if !node_available() {
        return;
    }
    let source = include_str!("js/island-preact.js");
    let start = source.find("const clientSlots").unwrap();
    let end = source[start..].find("export function mountWith").unwrap() + start;
    let script = format!(
        r#"
        const hooks = () => {{}}, Slot = {{}}, h = (type, props) => props;
        {}
        let mounts = 0;
        const child = {{ __ka: 1, mount() {{ mounts++; return {{nodeType: 11, childNodes: [1, 2]}} }} }};
        const first = revive({{ children: child }}).children;
        const next = revive({{ children: child }}).children;
        if (mounts !== 1 || first.slot !== next.slot || first.slot.nodes.join() !== '1,2') throw Error('lost child');
        "#,
        &source[start..end]
    );
    assert!(
        std::process::Command::new("node")
            .args(["-e", &script])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn island_cap_round_trips_rich_js_types() {
    if !node_available() {
        return;
    }
    let server = include_str!("js/islands-server.js").replace(
        "import { jsx } from '@krate/runtime/server';",
        "const jsx = (type, props) => ({type, props});",
    );
    let client = include_str!("js/islands.js");
    let dec_start = client.find("const ERR_CTORS").unwrap();
    let dec_end = client[dec_start..].find("function nested(").unwrap() + dec_start;
    let decoder =
        client[dec_start..dec_end].replace("export function parseCap", "function parseCap");
    let test = r#"
        class BotsApiError extends Error {
          constructor(msg, status) {
            super(msg);
            this.name = 'BotsApiError';
            this.status = status;
          }
        }
        class CustomDTO {
          toJSON() { return { ok: true }; }
        }
        const fakeTemporal = { [Symbol.toStringTag]: 'Temporal.PlainDate', toString: () => '2026-12-20' };
        const payload = {
          onboardedAt: new Date('2026-01-02T03:04:05.000Z'),
          invalidDate: new Date(NaN),
          error: new BotsApiError('upstream down', 503),
          re: /foo\d+/gi,
          url: new URL('https://bygenesis.xyz/templates?a=1'),
          sp: new URLSearchParams('x=1&y=2'),
          map: new Map([['k', new Date('2025-05-06T00:00:00.000Z')]]),
          set: new Set([1, 'two']),
          big: 12345678901234567890n,
          bytes: new Uint8Array([1, 2, 255]),
          boxedStr: new String('hello'),
          specialNum: NaN,
          dto: new CustomDTO(),
          temporal: fakeTemporal,
          escaped: { $k: 'D', v: 'literal' },
        };
        const host = island('abc', 'preact', { __props: payload }).props.children(null);
        const m = host.__raw.match(/data-krate-cap="([^"]+)"/);
        if (!m) throw Error('missing cap attr');
        const raw = m[1].replace(/&quot;/g, '"');
        const out = parseCap(raw).c.__props;
        if (!(out.onboardedAt instanceof Date) || out.onboardedAt.toISOString() !== '2026-01-02T03:04:05.000Z') throw Error('Date');
        if (!(out.invalidDate instanceof Date) || !Number.isNaN(out.invalidDate.getTime())) throw Error('invalid Date');
        if (!(out.error instanceof Error) || out.error.name !== 'BotsApiError' || out.error.message !== 'upstream down' || out.error.status !== 503) throw Error('Error subclass');
        if (!(out.re instanceof RegExp) || out.re.source !== 'foo\\d+' || out.re.flags !== 'gi') throw Error('RegExp');
        if (!(out.url instanceof URL) || out.url.href !== 'https://bygenesis.xyz/templates?a=1') throw Error('URL');
        if (!(out.sp instanceof URLSearchParams) || out.sp.get('y') !== '2') throw Error('URLSearchParams');
        if (!(out.map instanceof Map) || !(out.map.get('k') instanceof Date)) throw Error('Map');
        if (!(out.set instanceof Set) || !out.set.has('two')) throw Error('Set');
        if (out.big !== 12345678901234567890n) throw Error('BigInt');
        if (!(out.bytes instanceof Uint8Array) || out.bytes[2] !== 255) throw Error('Uint8Array');
        if (out.boxedStr !== 'hello') throw Error('boxed String');
        if (!Number.isNaN(out.specialNum)) throw Error('NaN');
        if (out.dto.ok !== true) throw Error('toJSON');
        if (out.temporal !== '2026-12-20' && String(out.temporal) !== '2026-12-20') throw Error('Temporal');
        if (out.escaped.$k !== 'D' || out.escaped.v !== 'literal') throw Error('$k escape');
    "#;
    assert!(
        std::process::Command::new("node")
            .args([
                "--input-type=module",
                "-e",
                &format!("{server}\n{decoder}\n{test}")
            ])
            .status()
            .unwrap()
            .success()
    );
}
