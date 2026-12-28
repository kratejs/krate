//! The modules a page reaches: its entry, layouts and every local module
//! they import, parsed into the page's arena and linked by specifier.
//!
//! What counts as local is the loader's call: it resolves a specifier to a
//! source file it can read, or declines (packages, assets, files outside
//! the project). Declined imports stay unresolved and read as unknown at
//! build time; imported components among them are left to the client
//! (`Node::External`).

use std::collections::VecDeque;
use std::rc::Rc;

use krate_frontend::graph::{ImportKind, module_info};
use oxc_allocator::Allocator;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::analysis::TierConfig;
use crate::module::{Module, ParseError};

/// Where module sources come from.
pub trait SourceLoader {
    /// The path of the module `specifier` names when imported from
    /// `importer`, or None when it is not a module the build evaluates.
    /// What [`SourceLoader::load`] returns for it is parsed as a module
    /// (TypeScript and JSX allowed), so a loader can stand JavaScript in
    /// for another kind of file (a CSS module's class map).
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String>;

    /// The source text of a resolved module.
    fn load(&self, path: &str) -> Option<String>;
}

/// The file extensions of modules the build parses.
pub fn is_source_path(path: &str) -> bool {
    [".tsx", ".ts", ".jsx", ".js", ".mjs", ".mts"]
        .iter()
        .any(|e| path.ends_with(e))
        && !path.ends_with(".d.ts")
}

/// An import that was linked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link<'a> {
    pub from: usize,
    pub specifier: &'a str,
    pub to: usize,
    /// `import()`: the module is loaded on demand.
    pub dynamic: bool,
}

/// Per-worker cache of parsed and analyzed modules backed by a shared
/// arena (`'a`). Layouts and imported modules are parsed once per worker
/// thread instead of once per page.
pub struct ModuleCache<'a> {
    modules: FxHashMap<String, Result<Rc<Module<'a>>, Vec<ParseError>>>,
}

impl Default for ModuleCache<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ModuleCache<'a> {
    pub fn new() -> Self {
        ModuleCache {
            modules: FxHashMap::default(),
        }
    }

    pub fn get(&self, path: &str) -> Option<&Result<Rc<Module<'a>>, Vec<ParseError>>> {
        self.modules.get(path)
    }

    pub fn get_or_parse(
        &mut self,
        alloc: &'a Allocator,
        path: &str,
        source: &str,
        tiers: &TierConfig,
    ) -> Result<Rc<Module<'a>>, Vec<ParseError>> {
        if let Some(cached) = self.modules.get(path) {
            return cached.clone();
        }
        let parsed = Module::parse(alloc, path, source, tiers).map(Rc::new);
        self.modules.insert(path.to_owned(), parsed.clone());
        parsed
    }
}

/// A page's modules.
pub struct ModuleSet<'a> {
    modules: Vec<Rc<Module<'a>>>,
    by_path: FxHashMap<&'a str, usize>,
    links: Vec<Link<'a>>,
    /// The elements whose component stays external (see
    /// [`Self::keep_external`]).
    externals: FxHashSet<(usize, u32)>,
    /// Modules that could not be parsed, with their errors.
    pub errors: Vec<(String, Vec<ParseError>)>,
}

/// Bound the graph even for a loader that never runs out of paths. Keep
/// the existing budget for ordinary modules, but charge small forwarding
/// files less: they add an edge without any local code to evaluate.
const MODULE_BUDGET: usize = 4096 * 32;

fn module_cost(module: &Module<'_>) -> usize {
    use oxc_ast::ast::Statement;
    if module.source.len() <= 1024
        && matches!(
            module.program.body.as_slice(),
            [Statement::ExportFromDeclaration(_) | Statement::ExportAllDeclaration(_)]
        )
    {
        1
    } else {
        32
    }
}

impl Default for ModuleSet<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ModuleSet<'a> {
    pub fn new() -> Self {
        ModuleSet {
            modules: Vec::new(),
            by_path: FxHashMap::default(),
            links: Vec::new(),
            externals: FxHashSet::default(),
            errors: Vec::new(),
        }
    }

    /// Parses an entry (a page or layout) whose source is given. Returns
    /// its index; an entry already added is not parsed again.
    pub fn add_entry(
        &mut self,
        alloc: &'a Allocator,
        path: &str,
        source: &str,
        tiers: &TierConfig,
    ) -> Result<usize, Vec<ParseError>> {
        if let Some(&i) = self.by_path.get(path) {
            return Ok(i);
        }
        let module = Module::parse(alloc, path, source, tiers)?;
        Ok(self.push(Rc::new(module)))
    }

    /// Like [`Self::add_entry`], but reuses a parsed module from `cache`
    /// when already present (used for shared layouts).
    pub fn add_cached_entry(
        &mut self,
        alloc: &'a Allocator,
        cache: &mut ModuleCache<'a>,
        path: &str,
        source: &str,
        tiers: &TierConfig,
    ) -> Result<usize, Vec<ParseError>> {
        if let Some(&i) = self.by_path.get(path) {
            return Ok(i);
        }
        let module = cache.get_or_parse(alloc, path, source, tiers)?;
        Ok(self.push(module))
    }

    fn push(&mut self, module: Rc<Module<'a>>) -> usize {
        let i = self.modules.len();
        self.by_path.insert(module.path, i);
        self.modules.push(module);
        i
    }

    /// Loads every module the entries reach through the loader, breadth
    /// first in import order, and links them. Modules that fail to parse
    /// are recorded in `errors` and left unlinked.
    ///
    /// Pure re-export barrels (files whose statements are exclusively
    /// `export ... from ...` / `export * from ...`) are filtered to the
    /// export names actually requested by their importers, avoiding parsing
    /// hundreds of unused sibling modules in large component libraries.
    pub fn load_imports(
        &mut self,
        alloc: &'a Allocator,
        tiers: &TierConfig,
        loader: &dyn SourceLoader,
    ) {
        self.load_imports_inner(alloc, None, tiers, loader, 0);
    }

    /// Like [`Self::load_imports`], reusing parsed modules from `cache`.
    pub fn load_imports_cached(
        &mut self,
        alloc: &'a Allocator,
        cache: &mut ModuleCache<'a>,
        tiers: &TierConfig,
        loader: &dyn SourceLoader,
    ) {
        self.load_imports_inner(alloc, Some(cache), tiers, loader, 0);
    }

    /// Loads what the entries added since the set had `from` modules reach.
    /// The modules before are loaded: they only follow what the new ones
    /// import from them.
    pub fn load_added_imports(
        &mut self,
        alloc: &'a Allocator,
        cache: Option<&mut ModuleCache<'a>>,
        tiers: &TierConfig,
        loader: &dyn SourceLoader,
        from: usize,
    ) {
        self.load_imports_inner(alloc, cache, tiers, loader, from);
    }

    fn load_imports_inner(
        &mut self,
        alloc: &'a Allocator,
        mut cache: Option<&mut ModuleCache<'a>>,
        tiers: &TierConfig,
        loader: &dyn SourceLoader,
        from: usize,
    ) {
        let mut queue: VecDeque<usize> = (from..self.modules.len()).collect();
        let mut in_queue: FxHashSet<usize> = queue.iter().copied().collect();
        let mut needed: Vec<Needed> = vec![Needed::Names(FxHashSet::default()); from];
        needed.resize(self.modules.len(), Needed::All);
        let mut cost = self.modules.iter().map(|m| module_cost(m)).sum::<usize>();
        let mut failed: FxHashSet<String> = FxHashSet::default();
        let mut linked: FxHashSet<(usize, String)> = FxHashSet::default();
        while let Some(i) = queue.pop_front() {
            in_queue.remove(&i);
            let (path, edges) = {
                let m = &self.modules[i];
                let need = needed.get(i).unwrap_or(&Needed::All);
                (m.path, collect_edges(m, need))
            };
            for edge in edges {
                if !linked.insert((i, edge.specifier.clone())) {
                    // Already linked from `i`; still propagate any newly
                    // needed names to the target if it is already loaded.
                    if let Some(target) = loader.resolve(path, &edge.specifier)
                        && let Some(&to) = self.by_path.get(target.as_str())
                        && merge_needed(&mut needed[to], edge.needed)
                        && in_queue.insert(to)
                    {
                        queue.push_back(to);
                    }
                    continue;
                }
                let Some(target) = loader.resolve(path, &edge.specifier) else {
                    continue;
                };
                if failed.contains(&target) {
                    continue;
                }
                let to = match self.by_path.get(target.as_str()) {
                    Some(&to) => {
                        if merge_needed(&mut needed[to], edge.needed) && in_queue.insert(to) {
                            queue.push_back(to);
                        }
                        to
                    }
                    None => {
                        let parsed = if let Some(cached) =
                            cache.as_deref().and_then(|c| c.get(&target))
                        {
                            if let Ok(m) = cached
                                && edge.star_filter
                                && let Needed::Names(ref wanted) = edge.needed
                                && !might_export_any(m.source, wanted)
                            {
                                linked.remove(&(i, edge.specifier));
                                continue;
                            }
                            cached.clone()
                        } else {
                            let Some(src) = loader.load(&target) else {
                                continue;
                            };
                            // For `export *` edges from a pure barrel whose callers
                            // only need specific named exports, skip parsing files
                            // that cannot possibly export any of those names.
                            if edge.star_filter
                                && let Needed::Names(ref wanted) = edge.needed
                                && !might_export_any(&src, wanted)
                            {
                                linked.remove(&(i, edge.specifier));
                                continue;
                            }
                            if let Some(c) = cache.as_deref_mut() {
                                c.get_or_parse(alloc, &target, &src, tiers)
                            } else {
                                Module::parse(alloc, &target, &src, tiers).map(Rc::new)
                            }
                        };
                        match parsed {
                            Ok(m) => {
                                cost += module_cost(&m);
                                if cost > MODULE_BUDGET {
                                    self.errors.push((target, vec![ParseError {
                                        message: "Page module budget exceeded. Split the import graph into smaller pages.".into(),
                                        span: Default::default(),
                                    }]));
                                    return;
                                }
                                let to = self.push(m);
                                needed.push(edge.needed);
                                if in_queue.insert(to) {
                                    queue.push_back(to);
                                }
                                to
                            }
                            Err(e) => {
                                failed.insert(target.clone());
                                self.errors.push((target, e));
                                continue;
                            }
                        }
                    }
                };
                let specifier = alloc.alloc_str(&edge.specifier);
                self.links.push(Link {
                    from: i,
                    specifier,
                    to,
                    dynamic: edge.dynamic,
                });
            }
        }
    }

    pub fn modules(&self) -> &[Rc<Module<'a>>] {
        &self.modules
    }

    pub fn get(&self, i: usize) -> &Module<'a> {
        &self.modules[i]
    }

    pub fn index_of(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// Lowers the element that starts at `start` in module `i` as a
    /// component of another module ([`crate::ir::External`]) though its
    /// module is in the set: the browser renders it as an island, so its
    /// content is the island's.
    pub fn keep_external(&mut self, i: usize, start: u32) {
        self.externals.insert((i, start));
    }

    pub(crate) fn externals(&self) -> &FxHashSet<(usize, u32)> {
        &self.externals
    }

    pub fn links(&self) -> &[Link<'a>] {
        &self.links
    }

    pub fn len(&self) -> usize {
        self.modules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
}

/// Loads project sources from the file system with krate-frontend's
/// resolver. Packages (anything under `node_modules`) are not evaluated.
pub struct FsLoader {
    pub resolver: krate_frontend::Resolver,
}

impl Default for FsLoader {
    fn default() -> Self {
        FsLoader {
            resolver: krate_frontend::Resolver::new(),
        }
    }
}

impl SourceLoader for FsLoader {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        let path = self.resolver.try_resolve(importer, specifier)?;
        (!krate_frontend::resolve::in_node_modules(&path) && is_source_path(&path)).then_some(path)
    }

    fn load(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

#[derive(Clone, Debug)]
enum Needed {
    All,
    Names(FxHashSet<String>),
}

struct Edge {
    specifier: String,
    dynamic: bool,
    needed: Needed,
    star_filter: bool,
}

fn merge_needed(dst: &mut Needed, incoming: Needed) -> bool {
    match (dst, incoming) {
        (Needed::All, _) => false,
        (d @ Needed::Names(_), Needed::All) => {
            *d = Needed::All;
            true
        }
        (Needed::Names(existing), Needed::Names(more)) => {
            let mut changed = false;
            for n in more {
                if existing.insert(n) {
                    changed = true;
                }
            }
            changed
        }
    }
}

fn is_pure_barrel(program: &oxc_ast::ast::Program<'_>) -> bool {
    use oxc_ast::ast::Statement;
    !program.body.is_empty()
        && program.body.iter().all(|stmt| {
            matches!(
                stmt,
                Statement::ExportAllDeclaration(_) | Statement::ExportFromDeclaration(_)
            )
        })
}

fn has_star_reexport(src: &str) -> bool {
    let mut rest = src;
    while let Some(i) = rest.find("export") {
        let after = rest[i + "export".len()..].trim_start();
        if after.starts_with('*') {
            return true;
        }
        rest = &rest[i + "export".len()..];
    }
    false
}

fn might_export_any(src: &str, wanted: &FxHashSet<String>) -> bool {
    if has_star_reexport(src) {
        return true;
    }
    wanted.iter().any(|name| src.contains(name.as_str()))
}

fn collect_edges(m: &Module<'_>, need: &Needed) -> Vec<Edge> {
    use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};

    if let Needed::Names(wanted) = need
        && is_pure_barrel(m.program)
    {
        let mut by_spec: Vec<(String, Needed, bool)> = Vec::new();
        let mut push_edge = |spec: String, incoming: Needed, star_filter: bool| {
            if let Some((_, existing, sf)) = by_spec.iter_mut().find(|(s, _, _)| *s == spec) {
                merge_needed(existing, incoming);
                *sf &= star_filter;
            } else {
                by_spec.push((spec, incoming, star_filter));
            }
        };
        for stmt in &m.program.body {
            match stmt {
                Statement::ExportFromDeclaration(d) => {
                    if d.export_kind.is_type() {
                        continue;
                    }
                    let Some(src) = d.source.value.as_str() else {
                        continue;
                    };
                    let mut locals = FxHashSet::default();
                    for spec in &d.specifiers {
                        if spec.export_kind.is_type() {
                            continue;
                        }
                        if wanted.contains(spec.exported.name().as_str()) {
                            locals.insert(spec.local.name().to_string());
                        }
                    }
                    if !locals.is_empty() {
                        push_edge(src.to_owned(), Needed::Names(locals), false);
                    }
                }
                Statement::ExportAllDeclaration(d) => {
                    if d.export_kind.is_type() {
                        continue;
                    }
                    let Some(src) = d.source.value.as_str() else {
                        continue;
                    };
                    if let Some(ns) = &d.exported {
                        if wanted.contains(ns.name().as_str()) {
                            push_edge(src.to_owned(), Needed::All, false);
                        }
                    } else {
                        push_edge(src.to_owned(), Needed::Names(wanted.clone()), true);
                    }
                }
                _ => {}
            }
        }
        return by_spec
            .into_iter()
            .map(|(specifier, needed, star_filter)| Edge {
                specifier,
                dynamic: false,
                needed,
                star_filter,
            })
            .collect();
    }

    // Collect per-specifier requested names from top-level static imports so
    // downstream pure barrels only load the symbols this module actually uses.
    let mut import_needs: FxHashMap<String, Needed> = FxHashMap::default();
    for stmt in &m.program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        if d.import_kind.is_type() {
            continue;
        }
        let Some(src) = d.source.value.as_str() else {
            continue;
        };
        let entry = import_needs
            .entry(src.to_owned())
            .or_insert_with(|| Needed::Names(FxHashSet::default()));
        let Some(specs) = &d.specifiers else {
            *entry = Needed::All;
            continue;
        };
        if specs.is_empty() {
            *entry = Needed::All;
            continue;
        }
        let mut names = FxHashSet::default();
        let mut all = false;
        for s in specs {
            match s {
                ImportDeclarationSpecifier::ImportSpecifier(sp) => {
                    if !sp.import_kind.is_type() {
                        names.insert(sp.imported.name().to_string());
                    }
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                    names.insert("default".to_owned());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                    all = true;
                }
            }
        }
        merge_needed(
            entry,
            if all {
                Needed::All
            } else {
                Needed::Names(names)
            },
        );
    }

    let info = module_info(m.program, m.source, m.path);
    let mut edges: Vec<Edge> = Vec::new();
    for r in &info.imports {
        if r.type_only || r.template {
            continue;
        }
        let (dynamic, edge_need) = match r.kind {
            ImportKind::Static => (
                false,
                import_needs
                    .get(&r.specifier)
                    .cloned()
                    .unwrap_or(Needed::All),
            ),
            ImportKind::SideEffect | ImportKind::ReexportAll | ImportKind::ReexportNamed => {
                (false, Needed::All)
            }
            ImportKind::Dynamic => (true, Needed::All),
            ImportKind::Require => continue,
        };
        if let Some(existing) = edges
            .iter_mut()
            .find(|e| e.specifier == r.specifier && e.dynamic == dynamic)
        {
            merge_needed(&mut existing.needed, edge_need);
        } else {
            edges.push(Edge {
                specifier: r.specifier.clone(),
                dynamic,
                needed: edge_need,
                star_filter: false,
            });
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct MapLoader {
        files: FxHashMap<String, String>,
        loaded: RefCell<Vec<String>>,
    }

    impl SourceLoader for MapLoader {
        fn resolve(&self, _importer: &str, specifier: &str) -> Option<String> {
            let key = format!("{}.tsx", specifier.trim_start_matches("./"));
            self.files.contains_key(&key).then_some(key)
        }

        fn load(&self, path: &str) -> Option<String> {
            self.loaded.borrow_mut().push(path.to_owned());
            self.files.get(path).cloned()
        }
    }

    #[test]
    fn selective_barrel_loading_skips_unused_star_and_named_reexports() {
        let mut files = FxHashMap::default();
        files.insert(
            "barrel.tsx".into(),
            "export * from './used';\nexport * from './unused';\nexport { NamedUsed } from './named_used';\nexport { NamedUnused } from './named_unused';\n".into(),
        );
        files.insert(
            "used.tsx".into(),
            "export function Used() { return <div/>; }".into(),
        );
        files.insert(
            "unused.tsx".into(),
            "export function Unused() { return <span/>; }".into(),
        );
        files.insert(
            "named_used.tsx".into(),
            "export function NamedUsed() { return <p/>; }".into(),
        );
        files.insert(
            "named_unused.tsx".into(),
            "export function NamedUnused() { return <b/>; }".into(),
        );

        let loader = MapLoader {
            files,
            loaded: RefCell::new(Vec::new()),
        };
        let alloc = Allocator::default();
        let tiers = TierConfig::default();
        let mut set = ModuleSet::new();
        set.add_entry(
            &alloc,
            "entry.tsx",
            "import { Used, NamedUsed } from './barrel'; export default function Page() { return <><Used/><NamedUsed/></>; }",
            &tiers,
        )
        .unwrap();
        set.load_imports(&alloc, &tiers, &loader);

        assert!(set.index_of("used.tsx").is_some());
        assert!(set.index_of("named_used.tsx").is_some());
        assert!(set.index_of("unused.tsx").is_none());
        assert!(set.index_of("named_unused.tsx").is_none());
        // named_unused.tsx was not even read from the loader.
        assert!(
            !loader
                .loaded
                .borrow()
                .iter()
                .any(|p| p == "named_unused.tsx")
        );
    }

    #[test]
    fn selective_barrel_requeues_when_second_caller_needs_new_name() {
        let mut files = FxHashMap::default();
        files.insert(
            "barrel.tsx".into(),
            "export * from './a';\nexport * from './b';\nexport * from './c';\n".into(),
        );
        files.insert(
            "a.tsx".into(),
            "export function A() { return <div/>; }".into(),
        );
        files.insert(
            "b.tsx".into(),
            "export function B() { return <div/>; }".into(),
        );
        files.insert(
            "c.tsx".into(),
            "export function C() { return <div/>; }".into(),
        );
        files.insert(
            "helper.tsx".into(),
            "import { B } from './barrel'; export function Helper() { return <B/>; }".into(),
        );

        let loader = MapLoader {
            files,
            loaded: RefCell::new(Vec::new()),
        };
        let alloc = Allocator::default();
        let tiers = TierConfig::default();
        let mut set = ModuleSet::new();
        set.add_entry(
            &alloc,
            "entry.tsx",
            "import { A } from './barrel'; import { Helper } from './helper'; export default function Page() { return <><A/><Helper/></>; }",
            &tiers,
        )
        .unwrap();
        set.load_imports(&alloc, &tiers, &loader);

        assert!(set.index_of("a.tsx").is_some());
        assert!(set.index_of("b.tsx").is_some());
        assert!(set.index_of("c.tsx").is_none());
    }
}
