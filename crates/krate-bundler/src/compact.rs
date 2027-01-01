//! Leaves out of a site's scripts what its pages do not need: the markup
//! that never changes ([`settled`]), the client router when there is no
//! other page ([`navigates`]), and most of the runtime ([`fits`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::FxHashMap;

use krate_renderer::client::direct::{self, Unit};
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

/// The pages whose scripts work on the document without the runtime, and the
/// modules written for them (see [`krate_renderer::client::direct`]).
#[derive(Default)]
pub(crate) struct DirectPages {
    /// By slug.
    pages: BTreeSet<String>,
    modules: BTreeMap<String, String>,
    /// What these call, without what none of them uses.
    helpers: String,
    /// The components in these pages that have the runtime.
    units: BTreeSet<Unit>,
    /// The pages that are one, in layouts that are not.
    page_units: BTreeMap<String, Unit>,
    /// What their code loads later, with the runtime if it uses that.
    loads: BTreeSet<String>,
}

/// The id of a module written for the pages without the runtime: the others
/// get it as it was compiled.
fn direct_id(path: &str) -> String {
    format!("{}/{path}.js", direct::DIRECT_SPECIFIER)
}

/// The module that direct code was written from.
pub(crate) fn direct_of(id: &str) -> Option<&str> {
    id.strip_prefix(direct::DIRECT_SPECIFIER)?
        .strip_prefix('/')?
        .strip_suffix(".js")
}

fn unit_id(unit: &Unit) -> String {
    format!("krate:unit/{}/{}.js", unit.path, unit.name)
}

struct DirectSources<'s> {
    modules: &'s Modules,
    /// What the pages of a site share is in modules of its own there.
    overrides: &'s FxHashMap<String, String>,
    settled: &'s BTreeMap<String, String>,
    tiers: &'s TierAnalyzer,
    manifest: &'s RuntimeManifest,
    dist: &'s Path,
    /// What the build implements, without the runtime (`krate/content`).
    hosts: &'s [&'static str],
}

impl direct::Sources for DirectSources<'_> {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        let path = self.tiers.resolve(importer, specifier)?;
        if self.modules.contains_key(&path) {
            return Some(path);
        }
        // A package of the workspace is compiled under its own path.
        let real = krate_diag::paths::canonicalize(Path::new(&path)).ok()?;
        let real = krate_diag::paths::native(real)
            .to_string_lossy()
            .into_owned();
        Some(if self.modules.contains_key(&real) {
            real
        } else {
            path
        })
    }

    fn host(&self, specifier: &str) -> bool {
        self.hosts.contains(&specifier) || specifier.starts_with("krate:shared-")
    }

    fn code(&self, path: &str) -> Result<Option<&str>, String> {
        if let Some(m) = self.modules.get(path) {
            if !m.client.globals.is_empty() {
                return Err(format!("{path} reads the runtime from the page"));
            }
            return Ok(Some(
                self.overrides
                    .get(path)
                    .or_else(|| self.settled.get(path))
                    .unwrap_or(&m.client.code),
            ));
        }
        let file = krate_frontend::resolve::file_of_module(path);
        if [".css", ".json"].iter().any(|x| file.ends_with(x)) {
            return Ok(None);
        }
        // A package: one that stands alone.
        match std::fs::read_to_string(file) {
            Ok(text)
                if ["krate", "react", "createSignal", "addEventListener"]
                    .iter()
                    .all(|w| !text.contains(w)) =>
            {
                Ok(None)
            }
            _ => Err(format!("{path} is not compiled here")),
        }
    }

    fn reads(&self, _: &str) -> bool {
        true
    }

    fn api(&self, name: &str) -> Option<String> {
        let first = self.manifest.module_of(name)?;
        let mut queue = vec![first.to_owned()];
        let mut seen = BTreeSet::new();
        while let Some(m) = queue.pop() {
            if !seen.insert(m.clone()) {
                continue;
            }
            // These have the state and the elements of the runtime.
            if ["signal.js", "dom.js", "effects.js", "list.js"].contains(&m.as_str()) {
                return None;
            }
            let text = std::fs::read_to_string(self.dist.join(&m)).ok()?;
            for part in text.split(['\'', '"']) {
                if let Some(p) = part.strip_prefix("./").filter(|p| p.ends_with(".js")) {
                    queue.push(p.to_owned());
                }
            }
        }
        Some(self.dist.join(first).to_string_lossy().into_owned())
    }

    fn specifier(&self, _: &str, path: &str, direct: bool) -> String {
        if direct {
            direct_id(path)
        } else {
            path.to_owned()
        }
    }

    fn unit(&self, unit: &Unit) -> String {
        unit_id(unit)
    }
}

fn roots(c: &CompiledPage) -> Vec<String> {
    c.page
        .layouts
        .iter()
        .chain([&c.page.source])
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Finds the pages that get by without a runtime, or with one for some of
/// their components.
pub(crate) fn direct_pages(
    cfg: &AppConfig,
    compiled: &[CompiledPage],
    modules: &Modules,
    settled: &BTreeMap<String, String>,
    overrides: &FxHashMap<String, String>,
    tiers: &TierAnalyzer,
    manifest: &RuntimeManifest,
    icons: Option<&str>,
) -> DirectPages {
    // `KRATE_DIRECT=0` is for comparing the two.
    if !cfg.direct
        || cfg.native
        || cfg.runtime_url.is_some()
        // The runtime of the app may be older than the helpers.
        || !direct::DIRECT_MODULES
            .iter()
            .all(|f| cfg.runtime_dist.join(f).is_file())
        || std::env::var("KRATE_DIRECT").is_ok_and(|v| v == "0")
    {
        return DirectPages::default();
    }
    let sources = DirectSources {
        modules,
        overrides,
        settled,
        tiers,
        manifest,
        dist: &cfg.runtime_dist,
        hosts: cfg.hosts.as_ref().map_or(&[], |h| h.specifiers()),
    };
    let report = std::env::var_os("KRATE_DIRECT_REPORT").is_some();
    let why_not = |c: &CompiledPage| {
        if !hydrates_build(c) {
            return Some("its document is not the build's alone".to_owned());
        }
        let roots = roots(c);
        // The entry has no HTML for a page that comes back.
        roots[..roots.len() - 1]
            .iter()
            .find(|l| {
                let code = settled
                    .get(*l)
                    .or_else(|| modules.get(*l).map(|m| &m.client.code));
                !code.is_some_and(|code| compact::shows_children(code))
            })
            .map(|l| format!("{l} can hide the page"))
    };
    let mut pages: Vec<&CompiledPage> = Vec::new();
    let mut runtime: Vec<String> = Vec::new();
    for c in compiled.iter().filter(|c| ships_entry(c)) {
        match why_not(c) {
            None => pages.push(c),
            Some(why) => {
                if report {
                    eprintln!("{} has the runtime: {why}", c.page.route);
                }
                runtime.extend(roots(c));
            }
        }
    }
    let paths: Vec<Vec<String>> = pages.iter().map(|c| roots(c)).collect();
    let site = direct::write(&paths, &runtime, &sources, &|i, markup| {
        pages[i].body.contains(markup)
    });
    let mut out = DirectPages {
        units: site.all_units(),
        loads: site.loads.clone(),
        ..DirectPages::default()
    };
    for (i, (c, state)) in pages.iter().zip(&site.pages).enumerate() {
        match state {
            Ok(()) => {
                out.pages.insert(c.page.slug.clone());
                if let Some(u) = site.units.get(&i) {
                    out.page_units.insert(c.page.slug.clone(), u.clone());
                }
            }
            Err(why) if report => eprintln!("{} has the runtime: {why}", c.page.route),
            Err(_) => {}
        }
    }
    if report {
        for (path, m) in &site.modules {
            for (name, why) in &m.why {
                eprintln!("{name} of {path} has the runtime: {why}");
            }
        }
    }
    let plugins = pages
        .iter()
        .any(|c| out.pages.contains(&c.page.slug) && c.body.contains("krate:plugin"));
    out.helpers = direct::helpers(
        site.modules.values(),
        direct::Options {
            mixed: !out.units.is_empty(),
            plugins,
            dist: &cfg.runtime_dist.to_string_lossy(),
            icons,
        },
    );
    out.modules = site
        .modules
        .into_iter()
        .map(|(path, m)| (path, m.code))
        .collect();
    out
}

/// The elements that a browser with scripts makes of the root of a document.
fn elements(root: &str) -> usize {
    let mut count = 0;
    let mut depth = 1;
    // Rows right in a table get a body.
    let mut table = false;
    let mut rest = root;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix("!--") {
            rest = after.find("-->").map_or("", |e| &after[e + 3..]);
            continue;
        }
        let close = rest.starts_with('/');
        let name = rest.trim_start_matches('/');
        let name = &name[..name
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(name.len())];
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let name = name.to_ascii_lowercase();
        if close {
            if name == "div" {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            continue;
        }
        count += 1;
        match name.as_str() {
            "div" => depth += 1,
            "table" => table = true,
            "thead" | "tbody" | "tfoot" => table = false,
            "tr" if std::mem::take(&mut table) => count += 1,
            _ => {}
        }
        // To the end of the tag.
        let mut quote = None;
        let end = rest.find(|c: char| match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                false
            }
            None => {
                if matches!(c, '"' | '\'') {
                    quote = Some(c);
                }
                c == '>'
            }
        });
        rest = end.map_or("", |e| &rest[e + 1..]);
        if matches!(
            name.as_str(),
            "script" | "style" | "textarea" | "title" | "noscript" | "iframe" | "template" | "xmp"
        ) {
            let close = format!("</{name}");
            rest = rest.find(&close).map_or("", |e| &rest[e..]);
        }
    }
    count
}

/// Writes on the root of a document how many elements it has.
pub(crate) fn count_elements(html: String) -> String {
    const ROOT: &str = "<div id=\"root\"";
    let Some(at) = html.find(&format!("{ROOT}>")) else {
        return html;
    };
    let at = at + ROOT.len();
    let count = elements(&html[at + 1..]);
    format!(
        "{} data-krate-nodes=\"{count}\"{}",
        &html[..at],
        &html[at..]
    )
}

impl DirectPages {
    pub(crate) fn has(&self, c: &CompiledPage) -> bool {
        self.pages.contains(&c.page.slug)
    }

    /// The modules with parts of these pages that have the runtime, as they
    /// are bundled: with an export for each.
    pub(crate) fn unit_modules(
        &self,
        modules: &Modules,
        settled: &BTreeMap<String, String>,
        overrides: &mut FxHashMap<String, String>,
    ) -> BTreeMap<String, String> {
        let paths: BTreeSet<&String> = self
            .units
            .iter()
            .filter(|u| u.own)
            .map(|u| &u.path)
            .collect();
        paths
            .into_iter()
            .filter_map(|p| {
                let code = match settled.get(p) {
                    Some(code) => code,
                    None => &modules.get(p)?.client.code,
                };
                let exports = direct::unit_exports(p, &self.units);
                if let Some(code) = overrides.get_mut(p) {
                    code.push_str(&format!("\n{exports}"));
                }
                Some((p.clone(), format!("{code}\n{exports}")))
            })
            .collect()
    }

    /// The modules the bundle needs for these pages, by id; `finish` is what
    /// the bundler's transform does to compiled code.
    pub(crate) fn virtual_modules(
        &self,
        finish: impl Fn(&str) -> String,
    ) -> impl Iterator<Item = (String, String)> {
        let helpers = [
            (direct::DIRECT_SPECIFIER, self.helpers.as_str()),
            (direct::REPAIR_SPECIFIER, direct::REPAIR),
        ]
        .into_iter()
        .filter(|_| !self.pages.is_empty())
        .map(|(id, code)| (id.to_owned(), code.to_owned()));
        self.modules
            .iter()
            .map(move |(path, code)| (direct_id(path), finish(code)))
            .chain(self.units.iter().map(|u| (unit_id(u), u.code())))
            .chain(helpers)
    }

    /// The entry of one of these pages, from the one that hydrates with the
    /// runtime.
    pub(crate) fn entry(&self, c: &CompiledPage, source: &str) -> String {
        let mut out = direct::entry(source);
        let unit = self.page_units.get(&c.page.slug);
        for p in c.page.layouts.iter().chain([&c.page.source]) {
            let path = p.to_string_lossy();
            let from = format!("from {path:?};");
            if let Some(u) = unit
                && p == &c.page.source
            {
                out = out.replace(
                    &format!("import Page {from}"),
                    &format!(
                        "import {{ lazy as lazyPage }} from {:?};\nconst Page = lazyPage(() => import({:?}));",
                        direct::DIRECT_SPECIFIER,
                        unit_id(u)
                    ),
                );
            } else if self.modules.contains_key(path.as_ref()) {
                out = out.replace(&from, &format!("from {:?};", direct_id(&path)));
            }
        }
        out
    }
}

/// The modules of the project that the entries of some pages reach.
fn reached<'m>(
    compiled: &[CompiledPage],
    modules: &'m Modules,
    tiers: &TierAnalyzer,
    direct: &DirectPages,
) -> Vec<(&'m String, &'m CompiledModule)> {
    let mut queue: Vec<String> = compiled
        .iter()
        .filter(|c| ships_entry(c) && !direct.has(c))
        .flat_map(roots)
        .chain(direct.units.iter().map(|u| u.path.clone()))
        .chain(direct.loads.iter().cloned())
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
    direct: &DirectPages,
    entries: impl IntoIterator<Item = &'e String>,
) -> bool {
    !cfg.native
        && cfg.runtime_url.is_none()
        && compact::COMPACT_MODULES
            .iter()
            .all(|f| cfg.runtime_dist.join(f).is_file())
        && direct.units.iter().all(|u| compact::fits_code(&u.code()))
        && reached(compiled, modules, tiers, direct)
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
    direct: &DirectPages,
) -> BundleRequest {
    let reached = reached(compiled, modules, tiers, direct);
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

#[cfg(test)]
mod tests {
    use super::count_elements;

    #[test]
    fn a_document_says_how_many_elements_it_has() {
        for (root, count) in [
            ("", 0),
            (
                "<p>a<br>b</p><!-- <i></i> --><div class=\"a>b\"><b></b></div>",
                4,
            ),
            ("<noscript><p></p></noscript><textarea><i></textarea>", 2),
            ("<table><tr><td></td></tr></table>", 4),
            ("<table><thead><tr></tr></thead></table>", 3),
        ] {
            let html = count_elements(format!(
                "<body><div id=\"root\">{root}</div><script></script>"
            ));
            assert!(
                html.contains(&format!("<div id=\"root\" data-krate-nodes=\"{count}\">")),
                "{html}"
            );
        }
    }
}
