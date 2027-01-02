//! Leaves out of a site's scripts what its pages do not need: the markup
//! that never changes ([`settled`]), the client router when there is no
//! other page ([`navigates`]), and the runtime. Each page has the least that
//! does all of it: code that works on the document ([`direct_pages`]), the
//! compact runtime ([`compact_pages`]), or the whole one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::FxHashMap;

use krate_renderer::client::compact::{self, COMPACT_SPECIFIER};
use krate_renderer::client::direct::{self, Sources as _};
use krate_renderer::client::share::{self, Share};
use krate_renderer::client::{self};
use krate_renderer::runtime::{RuntimeManifest, RuntimeUsage};

use crate::app::{AppConfig, CompiledPage, ships_entry};
use crate::bundler::BundleOutput;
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
        .filter_map(|(path, m)| {
            let heads = compact::without_heads(&m.client.code);
            let code = heads.as_ref().unwrap_or(&m.client.code);
            Some((path.clone(), compact::without_unused(code).or(heads)?))
        })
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
    /// Modules of the runtime with the signals of these.
    runtime: Vec<(String, String)>,
    /// The modules with signals for all pages (see [`share`]).
    neutral: BTreeSet<String>,
    /// Why the others are not one, when that is asked for.
    why: BTreeMap<String, String>,
}

/// The pages with the compact runtime, and the modules they have in a copy
/// for it.
#[derive(Default)]
pub(crate) struct CompactPages {
    pages: BTreeSet<String>,
    modules: BTreeMap<String, String>,
    neutral: BTreeSet<String>,
    /// The runtime, and its modules.
    runtime: Vec<(String, String)>,
    /// The modules of names that compact.js has not.
    names: BTreeMap<String, String>,
    used: BTreeSet<Feature>,
}

/// What a page has, from least to most.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Direct,
    Compact,
    Full,
}

/// The id of a module for the pages without the runtime, or with the compact
/// one: the others get it as it was compiled.
fn copy_id(specifier: &str, path: &str) -> String {
    format!("{specifier}/{path}.js")
}

fn direct_id(path: &str) -> String {
    copy_id(direct::DIRECT_SPECIFIER, path)
}

pub(crate) fn compact_id(path: &str) -> String {
    copy_id(COMPACT_SPECIFIER, path)
}

/// The module of the project that one with such an id comes from.
pub(crate) fn source_of(id: &str) -> Option<&str> {
    [direct::DIRECT_SPECIFIER, COMPACT_SPECIFIER]
        .iter()
        .find_map(|s| id.strip_prefix(s)?.strip_prefix('/')?.strip_suffix(".js"))
}

/// Whether a module is for pages without the whole runtime.
pub(crate) fn own(id: &str) -> bool {
    source_of(id).is_some()
        || [
            direct::DIRECT_SPECIFIER,
            direct::REPAIR_SPECIFIER,
            direct::ACTION_SPECIFIER,
        ]
        .contains(&id)
        || id.starts_with(COMPACT_SPECIFIER)
        || id.starts_with(&format!("{}-", direct::DIRECT_SPECIFIER))
}

/// Gives the modules of a bundle the names of those they come from.
pub(crate) fn name_sources(out: &mut BundleOutput) {
    for f in &mut out.files {
        if !f.modules.iter().any(|m| source_of(m).is_some()) {
            continue;
        }
        let mut seen = BTreeSet::new();
        f.modules = std::mem::take(&mut f.modules)
            .into_iter()
            .map(|m| source_of(&m).map(str::to_owned).unwrap_or(m))
            .filter(|m| seen.insert(m.clone()))
            .collect();
    }
    for (m, names) in std::mem::take(&mut out.env_reads) {
        let m = source_of(&m).map(str::to_owned).unwrap_or(m);
        out.env_reads.entry(m).or_default().extend(names);
    }
}

/// The id of `path` for what the module `importer` is for.
pub(crate) fn beside(importer: &str, path: &str) -> String {
    if is_compact(importer) {
        compact_id(path)
    } else {
        direct_id(path)
    }
}

/// What a module with the compact runtime gets for a specifier, when that is
/// the runtime's.
pub(crate) fn compact_import(importer: &str, specifier: &str) -> Option<&'static str> {
    (is_compact(importer)
        && matches!(
            specifier,
            client::RUNTIME_SPECIFIER | client::CLIENT_SPECIFIER
        ))
    .then_some(COMPACT_SPECIFIER)
}

pub(crate) fn is_compact(id: &str) -> bool {
    id.strip_prefix(COMPACT_SPECIFIER)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// The module of the runtime that has a name, and the ones that are in a copy
/// for it.
type Api = (String, BTreeSet<String>);

/// The modules of the runtime.
struct Dist<'d>(&'d Path);

impl Dist<'_> {
    /// The modules that make or keep elements: no other runtime has those.
    const DOM: &'static [&'static str] = &[
        "dom.js",
        "effects.js",
        "list.js",
        "boundary.js",
        "react-compat.js",
        "class-component.js",
        "slot.js",
    ];

    /// The names of other modules that look into elements.
    const ELEMENTS: &'static [&'static str] = &["Slot", "cloneElement", "markSlottable"];

    /// What a module imports: the others, and the names it takes of signal.js.
    fn imports(&self, file: &str) -> Option<(Vec<String>, BTreeSet<String>)> {
        let text = std::fs::read_to_string(self.0.join(file)).ok()?;
        let parts: Vec<&str> = text.split("from ").collect();
        let (mut files, mut names) = (Vec::new(), BTreeSet::new());
        for w in parts.windows(2) {
            let Some(path) = w[1]
                .strip_prefix(['\'', '"'])
                .and_then(|a| a.split(['\'', '"']).next())
                .and_then(|p| p.strip_prefix("./"))
                .filter(|p| p.ends_with(".js"))
            else {
                continue;
            };
            if path == "signal.js" {
                // `import { a, b as c } from './signal.js'`
                let list = w[0].rsplit_once('{').map_or("", |(_, l)| l);
                let list = list.split('}').next().unwrap_or_default();
                let first = |n: &str| n.split_whitespace().next().map(str::to_owned);
                names.extend(list.split(',').filter_map(first));
            }
            files.push(path.to_owned());
        }
        Some((files, names))
    }

    /// What `file` and the modules it imports take from signal.js, and those of
    /// them that reach it: nothing when it stands alone, None when it needs the
    /// whole runtime.
    #[allow(clippy::option_option)]
    fn signals(&self, file: &str) -> Option<Option<(BTreeSet<String>, BTreeSet<String>)>> {
        let mut names = BTreeSet::new();
        let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut queue = vec![file.to_owned()];
        while let Some(m) = queue.pop() {
            if Self::DOM.contains(&m.as_str()) {
                return None;
            }
            if m == "signal.js" || all.contains_key(&m) {
                continue;
            }
            let (files, taken) = self.imports(&m)?;
            names.extend(taken);
            queue.extend(files.iter().cloned());
            all.insert(m, files);
        }
        let mut with: BTreeSet<String> = BTreeSet::from(["signal.js".to_owned()]);
        loop {
            let more: Vec<String> = all
                .iter()
                .filter(|(m, files)| !with.contains(*m) && files.iter().any(|f| with.contains(f)))
                .map(|(m, _)| m.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            with.extend(more);
        }
        with.remove("signal.js");
        Some((file == "signal.js" || !with.is_empty()).then_some((names, with)))
    }

    /// The module of the runtime that has `name`, when the compact runtime is
    /// enough for it, and the ones that have to be in a copy for that.
    fn compact(
        &self,
        name: &str,
        manifest: &RuntimeManifest,
    ) -> Option<(String, BTreeSet<String>)> {
        let file = manifest.module_of(name).filter(|f| *f != "signal.js")?;
        if Self::ELEMENTS.contains(&name) {
            return None;
        }
        match self.signals(file)? {
            None => Some((file.to_owned(), BTreeSet::new())),
            Some((names, files)) => names
                .iter()
                .all(|n| compact::has(n))
                .then(|| (file.to_owned(), files)),
        }
    }
}

/// The modules of an app, as they are bundled for the whole runtime.
pub(crate) struct DirectSources<'s> {
    pub(crate) modules: &'s Modules,
    /// What the pages of a site share is in modules of its own there.
    pub(crate) overrides: &'s FxHashMap<String, String>,
    pub(crate) settled: &'s BTreeMap<String, String>,
    pub(crate) tiers: &'s TierAnalyzer,
    pub(crate) manifest: &'s RuntimeManifest,
    pub(crate) dist: &'s Path,
    /// What stands in for the modules with server actions: these only need the
    /// runtime's actions.js.
    pub(crate) proxies: BTreeMap<String, String>,
    /// What the build implements, without the runtime (`krate/content`).
    pub(crate) hosts: &'s [&'static str],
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
        if self.proxies.contains_key(path) {
            return Ok(None);
        }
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
        if direct::SIGNAL_NAMES.contains(&name) {
            let path = krate_diag::paths::native(self.dist.join(first));
            return Some(direct_id(&path.to_string_lossy()));
        }
        if Dist(self.dist).signals(first)?.is_some() {
            return None;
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
}

fn roots(c: &CompiledPage) -> Vec<String> {
    c.page
        .layouts
        .iter()
        .chain([&c.page.source])
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// What the modules of all pages are to each other.
pub(crate) fn shares(
    compiled: &[CompiledPage],
    sources: &DirectSources<'_>,
) -> BTreeMap<String, Share> {
    share::shares(
        compiled.iter().filter(|c| ships_entry(c)).flat_map(roots),
        sources,
    )
}

/// Finds the pages that get by without a runtime. `moves`: a visitor goes
/// from one to another in the same document.
pub(crate) fn direct_pages(
    cfg: &AppConfig,
    compiled: &[CompiledPage],
    sources: &DirectSources<'_>,
    shares: &BTreeMap<String, Share>,
    moves: bool,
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
    let why_not = |c: &CompiledPage| {
        (!hydrates_build(c)).then(|| "its document is not the build's alone".to_owned())
    };
    let mut pages: Vec<&CompiledPage> = Vec::new();
    let mut runtime: Vec<String> = Vec::new();
    let mut why: BTreeMap<String, String> = BTreeMap::new();
    for c in compiled.iter().filter(|c| ships_entry(c)) {
        match why_not(c) {
            None => pages.push(c),
            Some(reason) => {
                why.insert(c.page.slug.clone(), reason);
                runtime.extend(roots(c));
            }
        }
    }
    let paths: Vec<Vec<String>> = pages.iter().map(|c| roots(c)).collect();
    let site = direct::write(&paths, &runtime, sources, shares, moves, &|i, markup| {
        pages[i].body.contains(markup)
    });
    let mut out = DirectPages {
        neutral: site.neutral,
        ..DirectPages::default()
    };
    for (c, state) in pages.iter().zip(site.pages) {
        match state {
            Ok(()) => {
                out.pages.insert(c.page.slug.clone());
            }
            Err(reason) => {
                why.insert(c.page.slug.clone(), reason);
            }
        }
    }
    out.why = why;
    let plugins = pages
        .iter()
        .any(|c| out.pages.contains(&c.page.slug) && c.body.contains("krate:plugin"));
    out.helpers = direct::helpers(
        site.modules.values(),
        direct::Options {
            plugins,
            dist: &cfg.runtime_dist.to_string_lossy(),
        },
    );
    if !out.pages.is_empty() {
        out.runtime = copies(
            cfg,
            direct::SIGNAL_MODULES,
            direct::SIGNALS,
            "__d",
            &direct_id,
        );
        let actions = krate_diag::paths::native(cfg.runtime_dist.join("actions.js"));
        out.runtime.push((
            direct::ACTION_SPECIFIER.to_owned(),
            direct::action_module(&direct_id(&actions.to_string_lossy())),
        ));
        let proxies = sources.proxies.iter();
        out.runtime
            .extend(proxies.map(|(path, code)| (direct_id(path), code.clone())));
    }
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
            .chain(helpers)
            .chain(self.runtime.iter().cloned())
    }
}

/// A page's modules and all that these bring.
fn reached(c: &CompiledPage, shares: &BTreeMap<String, Share>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut queue = roots(c);
    while let Some(p) = queue.pop() {
        if out.contains(&p) {
            continue;
        }
        if let Some(s) = shares.get(&p) {
            queue.extend(s.imports.iter().chain(&s.loads).cloned());
        }
        out.insert(p);
    }
    out
}

/// Finds the pages that get by with the compact runtime, of those that are
/// not direct. `entries`: the sources of their entries. `not`: the ones that
/// turned out to need more. `used`: what the bundle showed they use.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compact_pages(
    cfg: &AppConfig,
    compiled: &[CompiledPage],
    sources: &DirectSources<'_>,
    shares: &BTreeMap<String, Share>,
    moves: bool,
    direct: &DirectPages,
    entries: &BTreeMap<String, String>,
    not: &BTreeSet<String>,
    used: &BTreeSet<Feature>,
) -> CompactPages {
    let report = std::env::var_os("KRATE_DIRECT_REPORT").is_some();
    let able = !cfg.native
        && cfg.runtime_url.is_none()
        && compact::COMPACT_MODULES
            .iter()
            .all(|f| cfg.runtime_dist.join(f).is_file())
        // For comparing them, as `KRATE_DIRECT=0` is.
        && !std::env::var("KRATE_COMPACT").is_ok_and(|v| v == "0");
    let dist = Dist(&cfg.runtime_dist);
    // The names that the runtime's own modules have, with those.
    let apis: std::cell::RefCell<BTreeMap<String, Option<Api>>> = std::cell::RefCell::default();
    let api = |name: &str| {
        apis.borrow_mut()
            .entry(name.to_owned())
            .or_insert_with(|| dist.compact(name, sources.manifest))
            .clone()
    };
    let more = |name: &str| api(name).is_some();
    let mut fits: BTreeMap<&str, Result<(), String>> = BTreeMap::new();
    let mut module = |path: &str| -> Result<(), String> {
        if let Some((key, m)) = sources.modules.get_key_value(path) {
            return fits
                .entry(key)
                .or_insert_with(|| {
                    let lacks = match sources.settled.get(path) {
                        Some(code) => compact::why_not_with(code, &more),
                        None => compact::lacks(&m.client)
                            .into_iter()
                            .find(|n| !more(n))
                            .map(str::to_owned)
                            .or_else(|| compact::why_not_with(&m.client.code, &more)),
                    };
                    let globals = m.client.globals.iter();
                    match lacks.or_else(|| {
                        globals
                            .filter(|n| sources.manifest.module_of(n).is_some())
                            .map(|n| format!("{n} of the page"))
                            .next()
                    }) {
                        Some(name) => Err(format!("{path}: {name}")),
                        None => Ok(()),
                    }
                })
                .clone();
        }
        Ok(())
    };
    let mut pages: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut rest: BTreeSet<String> = BTreeSet::new();
    let mut why: BTreeMap<&str, String> = BTreeMap::new();
    for c in compiled.iter().filter(|c| ships_entry(c) && !direct.has(c)) {
        let all = reached(c, shares);
        let slug = c.page.slug.as_str();
        let reason = if !able {
            Some("the site has the whole runtime".to_owned())
        } else if not.contains(slug) {
            Some("a package in its bundle".to_owned())
        } else if !c.islands.is_empty() || c.server_islands.is_some() || c.server_only {
            Some("islands".to_owned())
        } else if !c.errors.is_empty() {
            Some("error pages".to_owned())
        } else {
            entries
                .get(slug)
                .and_then(|e| compact::why_not_with(e, &more))
                .map(|n| format!("its entry: {n}"))
                .or_else(|| all.iter().find_map(|p| module(p).err()))
        };
        match reason {
            None => {
                pages.insert(slug, all);
            }
            Some(reason) => {
                rest.extend(all);
                why.insert(slug, reason);
            }
        }
    }
    let mut out = CompactPages::default();
    // The state that pages with the whole runtime have too.
    loop {
        let mut gone: Option<(&str, String)> = None;
        out.neutral.clear();
        'pages: for (slug, all) in pages.iter().filter(|_| moves) {
            for path in all.iter().filter(|p| rest.contains(*p)) {
                match shares.get(path).filter(|s| s.runtime && s.state) {
                    Some(s) if s.neutral => out.neutral.extend(share::neutral(path, shares)),
                    Some(_) => {
                        gone = Some((slug, path.clone()));
                        break 'pages;
                    }
                    None => {}
                }
            }
        }
        let Some((slug, path)) = gone else {
            break;
        };
        rest.extend(pages.remove(slug).into_iter().flatten());
        why.insert(
            slug,
            format!("a page with the whole runtime has the state of {path}"),
        );
    }
    if report {
        for c in compiled.iter().filter(|c| ships_entry(c)) {
            let slug = c.page.slug.as_str();
            let route = &c.page.route;
            let first = direct.why.get(slug).map_or("", String::as_str);
            match why.get(slug) {
                _ if direct.has(c) => krate_diag::errln!("{route} is direct"),
                None => krate_diag::errln!("{route} has the compact runtime: {first}"),
                Some(second) => krate_diag::errln!("{route} has the runtime: {first}; {second}"),
            }
        }
    }
    if pages.is_empty() {
        return out;
    }
    out.pages = pages.keys().map(|s| (*s).to_owned()).collect();
    for path in pages.values().flatten() {
        if out.modules.contains_key(path)
            || out.neutral.contains(path)
            || direct.neutral.contains(path)
            || !shares.get(path).is_some_and(|s| s.runtime)
        {
            continue;
        }
        if let Ok(Some(code)) = sources.code(path) {
            out.modules.insert(path.clone(), code.to_owned());
        }
    }
    let codes: Vec<&String> = out.modules.values().collect();
    out.used = used.clone();
    out.used.extend(codes.iter().flat_map(|c| used_by(c)));
    for m in out.modules.keys().filter_map(|p| sources.modules.get(p)) {
        out.used
            .extend(m.client.client.iter().flat_map(|h| used_by_helper(h)));
    }
    let id = |file: &str| {
        let path = krate_diag::paths::native(cfg.runtime_dist.join(file));
        compact_id(&path.to_string_lossy())
    };
    // The names the runtime's own modules have, and what is in a copy for it.
    let mut files: BTreeSet<String> = BTreeSet::new();
    for m in out.modules.keys().filter_map(|p| sources.modules.get(p)) {
        for name in m.client.client.iter().chain(&m.client.runtime) {
            if !compact::has(name)
                && let Some((file, copied)) = api(name)
            {
                let path = krate_diag::paths::native(cfg.runtime_dist.join(&file));
                let path = path.to_string_lossy();
                let from = if copied.contains(&file) {
                    compact_id(&path)
                } else {
                    path.into_owned()
                };
                files.extend(copied);
                out.names.insert(name.clone(), from);
            }
        }
    }
    files.extend(compact::COMPACT_MODULES.iter().map(|f| (*f).to_owned()));
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let parts = [
        ("STYLES", codes.iter().any(|c| compact::styles(c))),
        ("URLS", codes.iter().any(|c| compact::urls(c))),
        ("LINKS", codes.iter().any(|c| compact::links(c))),
        ("SUSPENSE", codes.iter().any(|c| compact::suspends(c))),
        (
            "EFFECTS",
            codes
                .iter()
                .any(|c| c.contains("createEffectDeps") || c.contains("imperativeHandle")),
        ),
        ("FIELDS", out.used.contains(&Feature::Controls)),
        ("REFS", out.used.contains(&Feature::Refs)),
    ];
    for (specifier, mut code) in compact::compact_modules(&cfg.runtime_dist.to_string_lossy(), &id)
    {
        for (part, _) in parts.iter().filter(|(_, used)| !used) {
            code = compact::without(&code, part);
        }
        out.runtime.push((specifier, code));
    }
    let left: BTreeSet<Feature> = crate::lean_runtime::ALL
        .into_iter()
        .filter(|f| !out.used.contains(f))
        .collect();
    let lean: BTreeMap<String, String> =
        crate::lean_runtime::virtual_modules(&cfg.runtime_dist, &left)
            .into_iter()
            .flatten()
            .map(|(path, code)| (compact_id(&path), code))
            .collect();
    let proxies = sources.proxies.iter();
    out.runtime
        .extend(proxies.map(|(path, code)| (compact_id(path), code.clone())));
    let signals = format!("export * from {COMPACT_SPECIFIER:?};\n");
    out.runtime.extend(
        copies(cfg, &files, &signals, "__c", &compact_id)
            .into_iter()
            .map(|(id, code)| match lean.get(&id) {
                Some(lean) if !id.ends_with("signal.js.js") => {
                    let file = id.trim_end_matches(".js").rsplit(['/', '\\']).next();
                    let file = format!("{}.js", file.unwrap_or_default().trim_end_matches(".js"));
                    (id, compact::runtime_module(&file, lean, "__c"))
                }
                _ => (id, code),
            }),
    );
    out
}

impl CompactPages {
    pub(crate) fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    fn has(&self, c: &CompiledPage) -> bool {
        self.pages.contains(&c.page.slug)
    }

    pub(crate) fn virtual_modules(
        &self,
        finish: impl Fn(&str) -> String,
    ) -> impl Iterator<Item = (String, String)> {
        self.modules
            .iter()
            .map(move |(path, code)| {
                let fixed = compact::with_fixed(code);
                let code = fixed.as_ref().unwrap_or(code);
                let code = compact::with_compact(code, &|n| self.names.get(n).cloned());
                (compact_id(path), finish(&code))
            })
            .chain(self.runtime.iter().cloned())
    }
}

/// The modules that are bundled once with signals for all pages.
pub(crate) fn neutral(direct: &DirectPages, compact: &CompactPages) -> BTreeSet<String> {
    direct.neutral.union(&compact.neutral).cloned().collect()
}

/// What those import.
pub(crate) fn state_modules(cfg: &AppConfig) -> [(String, String); 4] {
    let id = |side: &str| format!("{}/{side}", share::STATE_SPECIFIER);
    let signals = krate_diag::paths::native(cfg.runtime_dist.join("signal.js"));
    [
        (share::STATE_SPECIFIER.to_owned(), share::STATE.to_owned()),
        (
            id("direct"),
            format!("export {{ tier }} from {:?};\n", direct::DIRECT_SPECIFIER),
        ),
        (id("compact"), share::tier_module(COMPACT_SPECIFIER)),
        (
            id("runtime"),
            share::tier_module(&signals.to_string_lossy()),
        ),
    ]
}

/// The entry of a page, from the one that hydrates with the whole runtime. Adds
/// the ones with its icons to `modules`.
pub(crate) fn entry(
    c: &CompiledPage,
    source: &str,
    direct: &DirectPages,
    compact: &CompactPages,
    shares: &BTreeMap<String, Share>,
    icons: &crate::client_icons::ClientIcons,
    modules: &mut BTreeMap<String, String>,
) -> String {
    let side = match () {
        () if direct.has(c) => Side::Direct,
        () if compact.has(c) => Side::Compact,
        () => Side::Full,
    };
    let mut out = match side {
        Side::Direct => direct::entry(source, direct::DIRECT_SPECIFIER),
        Side::Compact => compact::with_compact(source, &|n| compact.names.get(n).cloned()),
        Side::Full => source.to_owned(),
    };
    for path in roots(c) {
        let id = match side {
            Side::Direct if direct.modules.contains_key(&path) => direct_id(&path),
            Side::Compact if compact.modules.contains_key(&path) => compact_id(&path),
            _ => continue,
        };
        out = out.replace(&format!("from {path:?};"), &format!("from {id:?};"));
    }
    let helpers = match side {
        Side::Direct => direct::DIRECT_SPECIFIER,
        Side::Compact => compact::BUILT,
        Side::Full => "",
    };
    if side != Side::Full {
        for (id, code) in icons.modules_of(&c.page.slug, helpers) {
            out = format!("import {id:?};\n{out}");
            modules.insert(id, code);
        }
    }
    let shared = |p: &String| direct.neutral.contains(p) || compact.neutral.contains(p);
    const MOUNT: &str = "export function mount() {\n";
    if out.contains(MOUNT) && reached(c, shares).iter().any(shared) {
        let name = match side {
            Side::Direct => "direct",
            Side::Compact => "compact",
            Side::Full => "runtime",
        };
        let state = share::STATE_SPECIFIER;
        out = format!(
            "import {{ use as krateUse }} from {state:?};\nimport {{ tier as krateTier$ }} from \"{state}/{name}\";\n{}",
            out.replacen(MOUNT, &format!("{MOUNT}krateUse(krateTier$);\n"), 1)
        );
    }
    out
}

/// The modules of the project that pages with the whole runtime have.
pub(crate) fn full(
    compiled: &[CompiledPage],
    direct: &DirectPages,
    compact: &CompactPages,
    shares: &BTreeMap<String, Share>,
) -> BTreeSet<String> {
    compiled
        .iter()
        .filter(|c| ships_entry(c) && !direct.has(c) && !compact.has(c))
        .flat_map(|c| reached(c, shares))
        .collect()
}

/// Modules of the runtime in a copy that has other `signals`, by the ids `id`
/// gives them.
fn copies(
    cfg: &AppConfig,
    files: &[&str],
    signals: &str,
    mark: &str,
    id: &dyn Fn(&str) -> String,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for d in dist_dirs(cfg) {
        let path = |file: &str| krate_diag::paths::native(d.join(file));
        out.push((id(&path("signal.js").to_string_lossy()), signals.to_owned()));
        for file in files {
            let path = path(file);
            let code = std::fs::read_to_string(&path).unwrap_or_default();
            out.push((
                id(&path.to_string_lossy()),
                compact::runtime_module(file, &code, mark),
            ));
        }
    }
    out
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

/// What a bundle has that the build only saw in it (packages): the pages with
/// the compact runtime that need the whole one, and what the others use of
/// the compact one.
pub(crate) fn surprises(
    cfg: &AppConfig,
    out: &BundleOutput,
    compiler: &ClientCompiler,
    compact: &CompactPages,
) -> (BTreeSet<String>, BTreeSet<Feature>) {
    let dirs = dist_dirs(cfg);
    let modules = compiler.compiled();
    let files: BTreeMap<&str, &crate::bundler::OutputFile> =
        out.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut not = BTreeSet::new();
    let mut used = BTreeSet::new();
    for slug in &compact.pages {
        let mut queue: Vec<&str> = out
            .entry(slug)
            .map(|f| f.path.as_str())
            .into_iter()
            .collect();
        let mut seen = BTreeSet::new();
        while let Some(f) = queue.pop().and_then(|p| files.get(p)) {
            if !seen.insert(&f.path) {
                continue;
            }
            queue.extend(
                f.imports
                    .iter()
                    .chain(&f.dynamic_imports)
                    .map(String::as_str),
            );
            for m in &f.modules {
                let path = Path::new(krate_frontend::resolve::file_of_module(m));
                // A style sheet or data, as a module.
                let data = [".css", ".json"].iter().any(|x| m.ends_with(x));
                if !path.is_absolute() || data || modules.contains_key(m) {
                    continue;
                }
                if let Some(rel) = dirs.iter().find_map(|d| path.strip_prefix(d).ok()) {
                    // The ones that stand alone.
                    let alone = Dist(&cfg.runtime_dist).signals(&rel.to_string_lossy());
                    if alone != Some(None) {
                        if std::env::var_os("KRATE_DIRECT_REPORT").is_some() {
                            krate_diag::errln!("{slug} gets the whole runtime for {m}");
                        }
                        not.insert(slug.clone());
                    }
                    continue;
                }
                match std::fs::read_to_string(path) {
                    // A package finds the runtime through the global object,
                    // if at all.
                    Ok(text)
                        if !["krate", "globalThis.h", "createSignal"]
                            .iter()
                            .any(|w| text.contains(w)) =>
                    {
                        used.extend(used_by(&text));
                    }
                    _ => {
                        if std::env::var_os("KRATE_DIRECT_REPORT").is_some() {
                            krate_diag::errln!("{slug} gets the whole runtime for {m}");
                        }
                        not.insert(slug.clone());
                    }
                }
            }
        }
    }
    used.retain(|f| !compact.used.contains(f));
    (not, used)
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
