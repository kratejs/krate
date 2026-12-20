//! The modules a page reaches: its entry, layouts and every local module
//! they import, parsed into the page's arena and linked by specifier.
//!
//! What counts as local is the loader's call: it resolves a specifier to a
//! source file it can read, or declines (packages, assets, files outside
//! the project). Declined imports stay unresolved and read as unknown at
//! build time; imported components among them are left to the client
//! (`Node::External`).

use std::collections::VecDeque;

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

/// A page's modules.
pub struct ModuleSet<'a> {
    modules: Vec<Module<'a>>,
    by_path: FxHashMap<&'a str, usize>,
    links: Vec<Link<'a>>,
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
        Ok(self.push(module))
    }

    fn push(&mut self, module: Module<'a>) -> usize {
        let i = self.modules.len();
        self.by_path.insert(module.path, i);
        self.modules.push(module);
        i
    }

    /// Loads every module the entries reach through the loader, breadth
    /// first in import order, and links them. Modules that fail to parse
    /// are recorded in `errors` and left unlinked.
    pub fn load_imports(
        &mut self,
        alloc: &'a Allocator,
        tiers: &TierConfig,
        loader: &dyn SourceLoader,
    ) {
        let mut queue: VecDeque<usize> = (0..self.modules.len()).collect();
        let mut cost = self.modules.iter().map(module_cost).sum::<usize>();
        let mut failed: FxHashSet<String> = FxHashSet::default();
        let mut linked: FxHashSet<(usize, String)> = FxHashSet::default();
        while let Some(i) = queue.pop_front() {
            let (path, specs) = {
                let m = &self.modules[i];
                let info = module_info(m.program, m.source, m.path);
                let specs: Vec<(String, bool)> = info
                    .imports
                    .iter()
                    .filter(|r| !r.type_only && !r.template)
                    .filter_map(|r| match r.kind {
                        ImportKind::Static
                        | ImportKind::SideEffect
                        | ImportKind::ReexportAll
                        | ImportKind::ReexportNamed => Some((r.specifier.clone(), false)),
                        ImportKind::Dynamic => Some((r.specifier.clone(), true)),
                        ImportKind::Require => None,
                    })
                    .collect();
                (m.path, specs)
            };
            for (spec, dynamic) in specs {
                if !linked.insert((i, spec.clone())) {
                    continue;
                }
                let Some(target) = loader.resolve(path, &spec) else {
                    continue;
                };
                if failed.contains(&target) {
                    continue;
                }
                let to = match self.by_path.get(target.as_str()) {
                    Some(&to) => to,
                    None => {
                        let Some(src) = loader.load(&target) else {
                            continue;
                        };
                        match Module::parse(alloc, &target, &src, tiers) {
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
                                queue.push_back(to);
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
                let specifier = alloc.alloc_str(&spec);
                self.links.push(Link {
                    from: i,
                    specifier,
                    to,
                    dynamic,
                });
            }
        }
    }

    pub fn modules(&self) -> &[Module<'a>] {
        &self.modules
    }

    pub fn get(&self, i: usize) -> &Module<'a> {
        &self.modules[i]
    }

    pub fn index_of(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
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
