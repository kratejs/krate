//! Leaves out of a site's scripts what its pages do not need: the markup
//! that never changes ([`settled`]), the client router when there is no
//! other page ([`navigates`]), and most of the runtime ([`fits`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use krate_renderer::client::{self, compact};
use krate_renderer::runtime::{RuntimeManifest, RuntimeUsage};

use crate::app::{AppConfig, CompiledPage, ships_entry};
use crate::bundler::{BundleOutput, BundleRequest};
use crate::client::{ClientCompiler, CompiledModule};
use crate::lean_runtime::{Feature, used_by, used_by_helper};
use crate::tiers::TierAnalyzer;

type Modules = BTreeMap<String, Arc<CompiledModule>>;

/// A page that hydrates the document the build wrote.
fn hydrates_build(c: &CompiledPage) -> bool {
    !c.server_only
        && !c.request_time
        && !c.per_request
        && !c.streaming
        && c.holes.is_empty()
        && c.server_islands.is_none()
        // What is in an island can render before the page does.
        && c.islands.is_empty()
        && c.errors.is_empty()
        && !c.page.is_error_page()
}

fn in_document(body: &str, text: &str) -> bool {
    let escaped = krate_diag::escape::html(text);
    body.contains(text)
        || body.contains(&escaped)
        || body.contains(&escaped.replace("&#39;", "&#x27;"))
        || body.contains(&escaped.replace("&#39;", "'").replace("&quot;", "\""))
}

/// The modules that are bundled as other code than they compile to, with that
/// code: without `<Head>` elements, and for the pages and layouts without
/// the markup that never changes. Only the entry of a page renders those, and
/// only over the server's render.
pub(crate) fn settled(
    compiled: &[CompiledPage],
    modules: &Modules,
    tiers: &TierAnalyzer,
) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = modules
        .iter()
        .filter_map(|(path, m)| Some((path.clone(), compact::without_heads(&m.client.code)?)))
        .collect();
    let mut roots: BTreeMap<String, Vec<&CompiledPage>> = BTreeMap::new();
    // The layouts that always show what is in them.
    let mut shows: BTreeMap<String, bool> = BTreeMap::new();
    let mut hidden: BTreeSet<String> = BTreeSet::new();
    for c in compiled.iter().filter(|c| ships_entry(c)) {
        for p in c.page.layouts.iter().chain([&c.page.source]) {
            let path = p.to_string_lossy().into_owned();
            roots.entry(path).or_default().push(c);
        }
        let mut shown = true;
        for p in c.page.layouts.iter().chain([&c.page.source]) {
            let path = p.to_string_lossy().into_owned();
            if !shown {
                hidden.insert(path.clone());
            }
            shown &= *shows.entry(path).or_insert_with_key(|path| {
                let code = out.get(path);
                let code = code.or_else(|| modules.get(path).map(|m| &m.client.code));
                code.is_some_and(|code| compact::shows_children(code))
            });
        }
    }
    let imported: BTreeSet<String> = modules
        .keys()
        .flat_map(|m| tiers.import_targets(m))
        .collect();
    let roots: Vec<(String, String)> = roots
        .into_iter()
        .filter(|(path, pages)| {
            !imported.contains(path)
                && !hidden.contains(path)
                && pages.iter().all(|c| hydrates_build(c))
        })
        .filter_map(|(path, pages)| {
            let code = match out.get(&path) {
                Some(code) => code,
                None => &modules.get(&path)?.client.code,
            };
            let out = compact::settle(code)?;
            pages
                .iter()
                .all(|c| out.shown.iter().all(|t| in_document(&c.body, t)))
                .then_some((path, out.code))
        })
        .collect();
    out.extend(roots);
    out
}

/// Whether the client router has something to do: there is a page to go to,
/// or code that asks it.
pub(crate) fn navigates(
    cfg: &AppConfig,
    compiled: &[CompiledPage],
    usage: &RuntimeUsage,
    manifest: &RuntimeManifest,
    islands: bool,
) -> bool {
    let [page] = compiled
        .iter()
        .filter(|c| !c.page.is_status_page())
        .collect::<Vec<_>>()[..]
    else {
        return true;
    };
    let asks = |name: &String| {
        manifest.module_of(name).is_none_or(|m| {
            ["router", "navigation", "action", "link"]
                .iter()
                .any(|p| m.starts_with(p))
        })
    };
    islands
        || cfg.native
        || cfg.url_rules
        || cfg.runtime_url.is_some()
        || page.page.pattern.is_some()
        || !hydrates_build(page)
        || !page.loading_html.is_empty()
        || usage.names.iter().any(asks)
}

/// The modules of the project that the entries reach.
fn reached<'m>(
    compiled: &[CompiledPage],
    modules: &'m Modules,
    tiers: &TierAnalyzer,
) -> Vec<(&'m String, &'m CompiledModule)> {
    let mut queue: Vec<String> = compiled
        .iter()
        .filter(|c| ships_entry(c))
        .flat_map(|c| c.page.layouts.iter().chain([&c.page.source]))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut out = BTreeMap::new();
    while let Some(p) = queue.pop() {
        if let Some((path, m)) = modules.get_key_value(&p)
            && out.insert(path, m.as_ref()).is_none()
        {
            queue.extend(tiers.import_targets(path));
        }
    }
    out.into_iter().collect()
}

/// Whether the compact runtime has all that the site's scripts use, as far
/// as the build has read them. `entries` are the sources of the entries.
pub(crate) fn fits<'e>(
    cfg: &AppConfig,
    compiled: &[CompiledPage],
    modules: &Modules,
    settled: &BTreeMap<String, String>,
    tiers: &TierAnalyzer,
    entries: impl IntoIterator<Item = &'e String>,
) -> bool {
    !cfg.native
        && cfg.runtime_url.is_none()
        && compact::COMPACT_MODULES
            .iter()
            .all(|f| cfg.runtime_dist.join(f).is_file())
        && reached(compiled, modules, tiers)
            .into_iter()
            .all(|(path, m)| match settled.get(path) {
                Some(code) => compact::fits_code(code) && m.client.globals.is_empty(),
                None => compact::fits(&m.client),
            })
        && entries.into_iter().all(|e| compact::fits_code(e))
}

fn dist_dirs(cfg: &AppConfig) -> Vec<PathBuf> {
    let mut dirs = vec![cfg.runtime_dist.clone()];
    if let Ok(c) = krate_diag::paths::canonicalize(&cfg.runtime_dist)
        && c != cfg.runtime_dist
    {
        dirs.push(c);
    }
    dirs
}

/// `req` with the compact runtime.
pub(crate) fn request(
    cfg: &AppConfig,
    req: &BundleRequest,
    compiled: &[CompiledPage],
    modules: &Modules,
    settled: &BTreeMap<String, String>,
    tiers: &TierAnalyzer,
) -> BundleRequest {
    let reached = reached(compiled, modules, tiers);
    let codes: Vec<&String> = reached
        .iter()
        .map(|(path, m)| settled.get(*path).unwrap_or(&m.client.code))
        .collect();
    let mut used: BTreeSet<Feature> = codes.iter().flat_map(|c| used_by(c)).collect();
    for (_, m) in &reached {
        used.extend(m.client.client.iter().flat_map(|h| used_by_helper(h)));
    }
    let mut runtime = compact::compact_module(&cfg.runtime_dist.to_string_lossy());
    for (part, used) in [
        ("STYLES", codes.iter().any(|c| compact::styles(c))),
        ("URLS", codes.iter().any(|c| compact::urls(c))),
        (
            "EFFECTS",
            codes.iter().any(|c| c.contains("createEffectDeps")),
        ),
        ("FIELDS", used.contains(&Feature::Controls)),
        ("REFS", used.contains(&Feature::Refs)),
    ] {
        if !used {
            runtime = compact::without(&runtime, part);
        }
    }
    let mut req = req.clone();
    let all = format!("export * from {:?};\n", client::CLIENT_SPECIFIER);
    for d in dist_dirs(cfg) {
        let path = krate_diag::paths::native(d.join("signal.js"));
        req.virtual_modules
            .insert(path.to_string_lossy().into_owned(), all.clone());
    }
    req.virtual_modules
        .insert(client::RUNTIME_SPECIFIER.into(), all);
    req.virtual_modules
        .insert(client::CLIENT_SPECIFIER.into(), runtime);
    req
}

/// Whether a bundle made with [`request`] has no code that needs the
/// whole runtime: modules the build only saw while bundling (packages).
pub(crate) fn holds(
    cfg: &AppConfig,
    out: &BundleOutput,
    compiler: &ClientCompiler,
    settled: &BTreeMap<String, String>,
) -> bool {
    let dirs = dist_dirs(cfg);
    let modules = compiler.compiled();
    out.files.iter().flat_map(|f| &f.modules).all(|m| {
        let path = Path::new(krate_frontend::resolve::file_of_module(m));
        if !path.is_absolute() || settled.contains_key(m) {
            return true;
        }
        if let Some(rel) = dirs.iter().find_map(|d| path.strip_prefix(d).ok()) {
            return rel == Path::new("signal.js")
                || compact::COMPACT_MODULES.iter().any(|f| rel == Path::new(f));
        }
        if let Some(c) = modules.get(m) {
            return compact::fits(&c.client);
        }
        // A package finds the runtime through the global object, if at all.
        std::fs::read_to_string(path).is_ok_and(|text| {
            !["krate", "globalThis.h", "createSignal"]
                .iter()
                .any(|w| text.contains(w))
        })
    })
}
