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
use krate_ir::{IrContext, ModuleSet, compile_page_in};
use krate_renderer::html::{Hooks, HtmlOptions};
use oxc_allocator::Allocator;
use rayon::prelude::*;
use serde_json::Value;

use crate::app::{AppConfig, CompiledPage, IslandUse, KrateLoader, Page, PageHooks};
use crate::bundler::{BundleRequest, Bundler, EntryPoint, FileKind};
use crate::client::ClientCompiler;
use crate::islands::Island;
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
    /// Every island of the page's server modules, by module and offset.
    pub islands: Vec<Island>,
    /// The server form of the modules that have islands, by path.
    pub sources: BTreeMap<String, String>,
    /// The client code of each Krate island module, by island id.
    pub krate_modules: BTreeMap<String, String>,
}

/// The components of a module set that hydrate on their own, as
/// (module, export name; "default" for the default export).
fn client_components(set: &ModuleSet<'_>) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for m in set.modules() {
        for c in m.components.iter() {
            if c.parent.is_some() || !c.hydrates() || c.function.is_async() {
                continue;
            }
            let name = match c.export {
                krate_ir::analysis::Export::Default => "default",
                krate_ir::analysis::Export::Named if !c.name.is_empty() => c.name,
                _ => continue,
            };
            out.insert((m.path.to_owned(), name.to_owned()));
        }
    }
    out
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
pub(crate) fn analyze(
    page: &Page,
    set: &ModuleSet<'_>,
    entry: usize,
    skip: Option<usize>,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    diagnostics: &mut Vec<Diagnostic>,
) -> AsyncIslands {
    let client = client_components(set);
    let is_client =
        |target: &str, name: &str| client.contains(&(target.to_owned(), name.to_owned()));
    let mut out = AsyncIslands::default();
    for (i, m) in set.modules().iter().enumerate() {
        if Some(i) == skip
            || m.path.ends_with(".css")
            || crate::client::is_asset(m.path)
            || !krate_ir::modules::is_source_path(m.path)
        {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(m.path) else {
            continue;
        };
        // The server form seals what inline actions capture.
        let source = tiers
            .inline_actions(m.path, &source, crate::tiers::InlineReader::Server)
            .unwrap_or(source);
        let x = crate::islands::extract_with(m.path, &source, tiers, &is_client);
        diagnostics.extend(x.diagnostics);
        if let Some(code) = x.code {
            out.sources.insert(m.path.to_owned(), code);
        }
        for island in x.islands {
            if island.tier == Tier::Krate {
                let compiled = compiler.compile(&island_module_path(&island), &island.source);
                diagnostics.extend(compiled.diagnostics.iter().cloned());
                out.krate_modules
                    .insert(island.id.clone(), compiled.client.code.clone());
            }
            out.islands.push(island);
        }
    }
    let m = set.get(entry);
    let route = krate_frontend::graph::route_exports(m.program, m.source, m.path);
    // A fallback template of a dynamic route has no params to render with.
    out.prerender = route.render_mode.0 == krate_frontend::graph::RenderMode::Ssg
        && (page.pattern.is_none() || page.props.is_some());
    out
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
    render: Option<(&AppConfig, &std::sync::Arc<TierAnalyzer>, bool)>,
) {
    let with_krate = render.is_some_and(|(_, _, k)| k);
    let mut islands: BTreeMap<String, &Island> = BTreeMap::new();
    for p in pages {
        if let Some(a) = &p.server_islands {
            for (path, code) in &a.sources {
                req.virtual_modules.insert(path.clone(), code.clone());
            }
            for i in &a.islands {
                if with_krate || i.tier != Tier::Krate {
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
    let Some((cfg, tiers, _)) = render.filter(|_| !islands.is_empty()) else {
        req.virtual_modules.insert(
            "krate:island-renderers".into(),
            "export const renderers = null;\n".into(),
        );
        return;
    };
    let mut preact = format!(
        "import {{ h }} from \"preact\";\nimport render from \"preact-render-to-string\";\nimport {:?};\nexport const renderers = {{\n",
        crate::app::PREACT_ACTION_FORMS
    );
    let mut react = format!(
        "import {{ renderToString }} from \"react-dom/server\";\nimport {{ islandTree }} from {:?};\nexport const renderers = {{\n",
        crate::react_ssr::TREE_SPECIFIER
    );
    // Krate islands render with the server runtime, in the page's context;
    // their server children come first, into the slot.
    let mut krate = String::from(
        "import { jsx, renderToStringAsync } from \"@krate/runtime/server\";\nconst SLOT = '<krate-children style=\"display:contents\">';\nasync function render(K, props, children) {\n  const slot = children ? SLOT + (await renderToStringAsync(children())) + '</krate-children>' : null;\n  let html = await renderToStringAsync(jsx(K, { ...props, __slot: slot && { __raw: slot } }));\n  if (slot && !html.includes(slot)) html += slot.replace('<krate-children ', '<krate-children hidden ');\n  return { html };\n}\nexport const renderers = {\n",
    );
    let mut imports_k = String::new();
    let mut imports_p = String::new();
    let mut imports_r = String::new();
    let mut ids = ServerIslandContexts {
        default_alias: req.alias.clone(),
        tiers: tiers.clone(),
        preact: BTreeSet::new(),
        react: BTreeSet::new(),
    };
    for (n, (id, island)) in islands.iter().enumerate() {
        let module = format!("krate:island/{id}.tsx");
        req.virtual_modules
            .insert(module.clone(), island.source.clone());
        if island.tier == Tier::Krate {
            imports_k.push_str(&format!("import I{n} from {module:?};\n"));
            krate.push_str(&format!(
                "  {id:?}: (props, n, children) => render(I{n}, props, children),\n"
            ));
        } else if island.tier == Tier::Preact {
            imports_p.push_str(&format!("import I{n} from {module:?};\n"));
            // Preact's useId mask: the island id and the use's ordinal, as
            // the client derives it (data-id-prefix past the first use).
            preact.push_str(&format!(
                "  {id:?}: (props, n) => {{ const root = h(I{n}, props); const mask = {id:?} + '-' + n; root.__m = [mask, 0]; return {{ html: render(root), prefix: n ? mask : '' }}; }},\n"
            ));
            ids.preact.insert(module);
        } else {
            // A react-reconciler island draws in the browser only.
            if crate::react_ssr::reconciler_of(island, tiers).is_some() {
                continue;
            }
            imports_r.push_str(&format!("import I{n} from {module:?};\n"));
            // A Suspense boundary that did not finish would make the
            // browser switch to a client render: such a render is dropped.
            react.push_str(&format!(
                "  {id:?}: (props, n) => {{ const prefix = {id:?} + '-' + n + '-'; const html = renderToString(islandTree(I{n}, props, null), {{ identifierPrefix: prefix }}); return html.includes('<!--$!-->') || html.includes('<!--$?-->') ? null : {{ html, prefix }}; }},\n"
            ));
            ids.react.insert(module);
        }
    }
    krate.push_str("};\n");
    preact.push_str("};\n");
    react.push_str("};\n");
    req.virtual_modules.insert(
        "krate:island-renderers".into(),
        "import { renderers as K } from \"krate:island-renderers-krate\";\nimport { renderers as P } from \"krate:island-renderers-preact\";\nimport { renderers as R } from \"krate:island-renderers-react\";\nexport const renderers = { ...K, ...P, ...R };\n".into(),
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
    if !ids.preact.is_empty() {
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
            crate::react_ssr::TREE_SPECIFIER.into(),
            crate::react_ssr::TREE_JS.into(),
        );
    }
    req.contexts = Some(std::sync::Arc::new(ids));
}

/// The import contexts of a request-time server bundle with islands: page
/// code in the default context (React is the runtime's server shim, JSX
/// the server renderer's), Preact islands in `preact` (React is Preact's
/// compat layer, JSX Preact's, and the packages they reach are bundled so
/// those aliases apply), real React islands in `react`.
struct ServerIslandContexts {
    /// The server request's own aliases (the default context's).
    default_alias: Vec<(String, String)>,
    tiers: std::sync::Arc<TierAnalyzer>,
    /// The island modules of each context.
    preact: BTreeSet<String>,
    react: BTreeSet<String>,
}

const SERVER_JSX: &str = "@krate/runtime/server/jsx-runtime";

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
        if self.preact.contains(id)
            || id == "krate:island-renderers-preact"
            || id == crate::app::PREACT_ACTION_FORMS
        {
            Some("preact".into())
        } else if self.react.contains(id)
            || id == "krate:island-renderers-react"
            || id == crate::react_ssr::TREE_SPECIFIER
        {
            Some("react".into())
        } else {
            None
        }
    }

    fn alias(&self, ctx: Option<&str>, spec: &str) -> Option<String> {
        match ctx {
            None => alias_in(&self.default_alias, spec),
            Some("preact") if spec == SERVER_JSX => Some("preact/jsx-runtime".into()),
            Some("preact") => alias_in(&crate::app::preact_alias(), spec),
            Some(_) if spec == SERVER_JSX => Some("react/jsx-runtime".into()),
            Some(_) => None,
        }
    }

    fn separate(&self, _ctx: &str, path: &str) -> bool {
        // The project's modules compile their JSX per context.
        !krate_frontend::resolve::in_node_modules(path) || self.tiers.reaches_react(path)
    }

    fn external(&self, ctx: &str, spec: &str) -> Option<bool> {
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
pub(crate) fn client_entry(
    c: &CompiledPage,
    island_entries: &BTreeMap<Tier, String>,
    spa: bool,
) -> String {
    let mut out = String::from(
        "import { hydrateRoot, krateHydrateIds } from \"krate:client\";\nimport { krateProps, setIslandEntries, startHost } from \"krate:islands\";\n",
    );
    let mut table = Vec::new();
    if let Some(a) = &c.server_islands {
        for (i, id) in a.krate_modules.keys().enumerate() {
            out.push_str(&format!("import K{i} from {:?};\n", krate_module_id(id)));
            table.push(format!("{id:?}: K{i}"));
        }
    }
    out.push_str(&format!(
        "const krate = {{ {} }};\nconst krateTier = {{ mount(id, host, cap) {{\n  const live = krateProps(host, cap);\n  const run = () => hydrateRoot(krate[id], live.props, host);\n  if (cap.i) krateHydrateIds(cap.i, run); else run();\n  return {{ update: live.update, unmount() {{}} }};\n}} }};\n",
        table.join(", ")
    ));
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
    out.push_str(&format!(
        "setIslandEntries({{ {} }});\nfor (const host of document.querySelectorAll('krate-island[data-krate-cap]')) {{\n  if (host.parentElement && host.parentElement.closest('krate-island')) continue;\n  const d = JSON.parse(host.getAttribute('data-krate-cap'));\n  startHost(host.getAttribute('data-island'), d.t, () => (d.t === 'krate' ? d : d.c), host, d.s);\n}}\n",
        loaders.join(", ")
    ));
    if spa {
        out.push_str("return () => disposeNode(document.getElementById('root'));\n");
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
}

/// The prerender driver after its `pages` list, as Go's prerender: each
/// page renders in a request scope marked `prerender`, where headers(),
/// cookies() and searchParams throw a dynamic-usage error.
const PRERENDER_DRIVER: &str = r#"const { AsyncLocalStorage } = await import("node:async_hooks");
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
for (const [slug, file, props] of pages) {
  const params = props.params || {};
  const scope = { prerender: true, url: "http://localhost/", method: "GET", headers: new Headers(), cookies: new Map(), params, searchParams: {} };
  try {
    const m = await import(file);
    const html = await globalThis[KEY].run(scope, () => m.render({ ...props, searchParams: searchParams() }));
    out[slug] = { html };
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
    req.resolve_hook = Some(std::sync::Arc::new(crate::app::AliasHook::new(
        tiers.clone(),
    )));
    server_request(&mut req, &group, None);
    for p in &group {
        let id = format!("krate:server/{}", p.page.slug);
        req.virtual_modules
            .insert(id.clone(), crate::server::server_entry(p));
        req.entries.push(EntryPoint {
            name: p.page.slug.clone(),
            module: id,
        });
    }
    let out = match bundler.bundle(&req) {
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
                "  [{:?}, {:?}, JSON.parse({})],\n",
                p.page.slug,
                format!("./{}", f.path),
                script_json(&Value::String(
                    p.page.props.clone().unwrap_or_else(|| "{}".into())
                ))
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
            crate::ssr::run_bounded(cmd, &cfg.root, prerender_deadline())
        })
        .and_then(|_| std::fs::read(&result_file).map_err(|e| e.to_string()))
        .and_then(|bytes| {
            serde_json::from_slice::<BTreeMap<String, Rendered>>(&bytes).map_err(|e| e.to_string())
        });
    drop(work);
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
                            props: None,
                            cap: None,
                        });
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
        self.place_until(html, false).0
    }

    /// [`Self::place`] up to the end of the slot it is in (`in_slot`): the
    /// markup and the length it took, past the slot's end.
    fn place_until(&mut self, html: &str, in_slot: bool) -> (String, usize) {
        let mut out = String::with_capacity(html.len());
        let mut at = 0;
        loop {
            let rest = &html[at..];
            let host = rest.find(HOST_OPEN);
            let end = if in_slot { rest.find(SLOT_CLOSE) } else { None };
            match (host, end) {
                (_, Some(e)) if host.is_none_or(|h| e < h) => {
                    out.push_str(&rest[..e]);
                    return (out, at + e + SLOT_CLOSE.len());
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
        let (slotted, after) = if let Some(r) = rest.strip_prefix(HOST_SLOT) {
            (true, r)
        } else {
            (false, rest.strip_prefix(HOST_CLOSE)?)
        };
        let island = self.islands.iter().find(|i| i.id == id)?.clone();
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
            props: None,
            cap: None,
        });
        let children = if slotted {
            let (html, used) = self.place_until(after, true);
            len += used;
            Some(html)
        } else {
            None
        };
        Some((len, self.place_island(island, &head, key, at, children)))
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
        self.uses[at].props = Some(js_literal(&cap));
        let slot = children.map(|html| {
            format!("<krate-children style=\"display:contents\">{html}</krate-children>")
        });
        if island.tier == Tier::Krate {
            match self.render_krate(&island, &cap, &key, slot.as_deref()) {
                Ok((mut html, ids)) => {
                    // Server children the island does not show yet wait,
                    // hidden, in its host.
                    if let Some(slot) = &slot
                        && !html.contains("<krate-children ")
                    {
                        html.push_str(&slot.replacen(
                            "<krate-children ",
                            "<krate-children hidden ",
                            1,
                        ));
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
                    if let Some(slot) = &slot {
                        self.html.insert(
                            key.clone(),
                            slot.replacen("<krate-children ", "<krate-children hidden ", 1),
                        );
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
                    .compile(m.path, &std::fs::read_to_string(m.path).unwrap_or_default())
            };
            for i in &c.islands {
                islands.insert((i.module.clone(), i.start), i.clone());
            }
        }
        let ir = compile_page_in(self.ctx, &alloc, &set, entry, &[]).map_err(|e| e.to_string())?;
        let nested = std::cell::RefCell::new(Vec::new());
        let failed = std::cell::RefCell::new(Vec::new());
        let external = |x: &krate_ir::ir::External<'_>| {
            let inner = islands.get(&(x.module.to_owned(), x.span.start))?;
            let k = format!("{key}-{}", nested.borrow().len());
            nested.borrow_mut().push(IslandUse {
                island: inner.clone(),
                react_key: x.key.map(str::to_owned),
                key: k.clone(),
                props: crate::app::server_props(inner, x),
                cap: None,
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
            },
        );
        self.diagnostics.extend(failed.into_inner());
        self.uses.extend(nested.into_inner());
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
