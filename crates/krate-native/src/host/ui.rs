//! Follows the imports of the UI to the host code it uses.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use krate_diag::Diagnostic;
use krate_frontend::Resolver;
use krate_frontend::graph::imports::{BindingKind, ImportKind};
use krate_frontend::graph::module_info;

use super::bake::{self, Use};
use super::exports::{Export, Others, Types, exports};
use super::inline;
use super::{Unit, module_id};
use crate::placement::Placement;
use crate::project::{Project, SourceFile, is_compiled, is_go, is_script, names_of, relative};

/// A path without `.` and `..`, which need not exist.
pub fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// A place in a module of the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The path below the root.
    pub file: String,
    pub line: i64,
    pub column: i64,
    text: String,
}

impl Place {
    fn new(f: &SourceFile, at: usize) -> Self {
        let d = f.at(u32::try_from(at).unwrap_or(0), "", String::new(), "");
        Self {
            file: d.file,
            line: d.line,
            column: d.col,
            text: d.source,
        }
    }

    pub fn error(&self, code: &str, message: String, hint: &str) -> Diagnostic {
        let at = (self.line, self.column);
        Diagnostic::new(&self.file, at.0, at.1, message, hint, &self.text).with_code(code)
    }
}

/// An import of a file in Go or Rust.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledImport {
    pub file: PathBuf,
    /// The names that are imported, but not a default import.
    pub names: Vec<String>,
    /// `import * as x` or `export *`.
    pub namespace: bool,
    pub at: Place,
    pub uses: Vec<Used>,
}

/// A use of a name of host code, in the text the UI has after the split.
#[derive(Debug, Clone, PartialEq)]
pub struct Used {
    pub at: Place,
    pub what: Use,
}

/// What the UI imports of a host module.
#[derive(Debug, Default)]
pub struct Imported {
    /// All of it, by a namespace or `export *`.
    pub all: Option<Place>,
    pub names: BTreeMap<String, Place>,
    pub uses: Vec<Used>,
}

/// The exports of host modules, each read once.
pub struct Modules<'m> {
    root: &'m Path,
    resolver: &'m Resolver,
    known: HashMap<PathBuf, Rc<Vec<Export>>>,
    /// The modules that are being read, which may import each other.
    open: HashSet<PathBuf>,
    pub errors: Vec<Diagnostic>,
}

/// Resolves an import of a file. Packages of the project's `node_modules` count.
pub fn resolve(resolver: &Resolver, importer: &Path, specifier: &str) -> Option<PathBuf> {
    let path = resolver.try_resolve(&importer.to_string_lossy(), specifier)?;
    Some(plain(&krate_diag::paths::native(path)))
}

impl<'m> Modules<'m> {
    pub fn new(root: &'m Path, resolver: &'m Resolver) -> Self {
        Self {
            root,
            resolver,
            known: HashMap::new(),
            open: HashSet::new(),
            errors: Vec::new(),
        }
    }

    fn read(&self, path: &Path) -> Option<SourceFile> {
        let text = std::fs::read_to_string(path).ok()?;
        Some(SourceFile::new(self.root, path.to_owned(), text))
    }

    pub fn exports(&mut self, path: &Path) -> Rc<Vec<Export>> {
        if let Some(known) = self.known.get(path) {
            return known.clone();
        }
        let file = self.read(path).filter(|f| is_script(&f.path));
        let Some(f) = file.filter(|_| self.open.insert(path.to_owned())) else {
            return Rc::default();
        };
        let mut errors = Vec::new();
        let found = f.parsed(|parsed, tiers| {
            errors = parsed.errors.clone();
            if errors.is_empty() {
                exports(parsed, tiers, &mut From { path, all: self })
            } else {
                Vec::new()
            }
        });
        for mut e in errors {
            e.file.clone_from(&f.rel);
            self.errors.push(e);
        }
        self.open.remove(path);
        let found = Rc::new(found);
        self.known.insert(path.to_owned(), found.clone());
        found
    }
}

/// What one module asks about those it imports.
struct From<'f, 'm> {
    path: &'f Path,
    all: &'f mut Modules<'m>,
}

impl Others for From<'_, '_> {
    fn exports(&mut self, specifier: &str) -> Vec<Export> {
        let path = resolve(self.all.resolver, self.path, specifier);
        path.map(|p| self.all.exports(&p).to_vec())
            .unwrap_or_default()
    }

    fn has_class(&mut self, specifier: &str, name: &str) -> bool {
        let path = resolve(self.all.resolver, self.path, specifier);
        let file = path.and_then(|p| self.all.read(&p));
        file.filter(|f| is_script(&f.path) && f.text.contains("class"))
            .is_some_and(|f| f.parsed(|parsed, _| Types::of(parsed.program).has_class(name)))
    }
}

/// The UI and what it uses of host code.
pub struct Ui<'u> {
    project: &'u Project<'u>,
    placement: &'u Placement,
    resolver: &'u Resolver,
    /// The file of the client.
    client: PathBuf,
    /// The text of modules that differ from their files.
    pub overlays: BTreeMap<PathBuf, String>,
    /// The functions that were cut out, by the id of their new module.
    pub units: BTreeMap<String, Unit>,
    pub hosts: BTreeMap<PathBuf, Imported>,
    pub go: Vec<CompiledImport>,
    pub rust: Vec<CompiledImport>,
    pub errors: Vec<Diagnostic>,
}

/// Where the local names of a module come from.
enum Source {
    Host(PathBuf),
    Go(usize),
    Rust(usize),
}

impl<'u> Ui<'u> {
    pub fn new(
        project: &'u Project<'u>,
        placement: &'u Placement,
        resolver: &'u Resolver,
        client: PathBuf,
    ) -> Self {
        Self {
            project,
            placement,
            resolver,
            client,
            overlays: BTreeMap::new(),
            units: BTreeMap::new(),
            hosts: BTreeMap::new(),
            go: Vec::new(),
            rust: Vec::new(),
            errors: Vec::new(),
        }
    }

    fn is_host(&self, path: &Path) -> bool {
        self.placement
            .module(path)
            .is_some_and(|m| m.whole.is_some())
    }

    /// A script of the project, and not of a package.
    fn is_own(&self, path: &Path) -> bool {
        let Ok(below) = path.strip_prefix(self.project.root) else {
            return false;
        };
        let mut parts = below.components().map(|c| c.as_os_str());
        is_script(path) && !parts.any(|p| p == "node_modules" || p == ".krate")
    }

    /// The modules to start from: the pages, or everything without them.
    fn entries(&self) -> Vec<PathBuf> {
        let own = self.project.files.iter().map(|f| &f.path);
        let own: Vec<&PathBuf> = own.filter(|p| self.is_own(p) && !self.is_host(p)).collect();
        let pages = self.project.pages_dir();
        let is_page = |p: &&&PathBuf| pages.as_ref().is_some_and(|dir| p.starts_with(dir));
        let found: Vec<PathBuf> = own.iter().filter(is_page).map(|p| (*p).clone()).collect();
        if found.is_empty() {
            own.into_iter().cloned().collect()
        } else {
            found
        }
    }

    pub fn walk(&mut self, entries: &[PathBuf], modules: &mut Modules<'_>) {
        let mut queue: VecDeque<PathBuf> = if entries.is_empty() {
            self.entries().into()
        } else {
            entries.to_vec().into()
        };
        let mut seen = HashSet::new();
        while let Some(path) = queue.pop_front() {
            if self.is_own(&path) && !self.is_host(&path) && seen.insert(path.clone()) {
                self.module(&path, modules, &mut queue);
            }
        }
    }

    fn module(&mut self, path: &Path, modules: &mut Modules<'_>, queue: &mut VecDeque<PathBuf>) {
        let known = self.project.files.iter().find(|f| f.path == path);
        let read = || {
            let text = std::fs::read_to_string(path).ok()?;
            let root = self.project.root;
            Some(SourceFile::new(root, path.to_owned(), text))
        };
        let Some(mut f) = known.cloned().or_else(read) else {
            return;
        };
        let id = module_id(&f.rel);
        let host = self.placement.module(path);
        let inline: Vec<_> = host.iter().flat_map(|m| &m.funcs).cloned().collect();
        let mut baked = HashMap::new();
        if !inline.is_empty() {
            let client = self.client_for(path);
            let split = f.parsed(|parsed, tiers| {
                let mut others = From { path, all: modules };
                inline::split(&f, (&id, &client), &inline, parsed, tiers, &mut others)
            });
            match split {
                Ok(split) => {
                    let builds = split.moved.iter().filter(|m| m.build);
                    baked = builds.map(|m| (m.name.clone(), m.name.clone())).collect();
                    self.overlays.insert(path.to_owned(), split.ui.clone());
                    let ending = path.extension().unwrap_or_default().to_string_lossy();
                    let new = path.with_extension(format!("krate-host.{ending}"));
                    let new = new.to_string_lossy().into_owned();
                    let file = f.clone();
                    f.text.clone_from(&split.ui);
                    let uses = Vec::new();
                    self.units.insert(
                        new,
                        Unit {
                            id,
                            file,
                            split,
                            uses,
                        },
                    );
                }
                Err(errors) => self.errors.extend(errors),
            }
        }
        self.imports(&f, &baked, queue);
    }

    /// Reads the imports of a module and the uses of what they bind.
    fn imports(
        &mut self,
        f: &SourceFile,
        baked: &HashMap<String, String>,
        queue: &mut VecDeque<PathBuf>,
    ) {
        f.parsed(|parsed, tiers| {
            if parsed.has_errors() {
                // The build tells of them.
                return;
            }
            let text = tiers.map_or(&*f.text, |t| &*t.source);
            let info = module_info(parsed.program, text, &f.path.to_string_lossy());
            // The local names, by where they are from.
            let mut names: Vec<(Source, HashMap<String, String>)> = Vec::new();
            for import in info.imports.iter().filter(|i| !i.type_only && !i.elided) {
                let Some(target) = resolve(self.resolver, &f.path, &import.specifier) else {
                    continue;
                };
                let at = Place::new(f, import.start as usize);
                let bindings: Vec<_> = import
                    .bindings
                    .iter()
                    .filter(|b| !b.type_only && !b.elided)
                    .collect();
                let namespace =
                    matches!(import.kind, ImportKind::ReexportAll | ImportKind::Dynamic)
                        || bindings.iter().any(|b| b.kind == BindingKind::Namespace);
                let named = bindings.iter().filter(|b| b.kind != BindingKind::Namespace);
                let imported: Vec<String> = named.clone().map(|b| b.imported.clone()).collect();
                let locals = named
                    .map(|b| (b.local.clone(), b.imported.clone()))
                    .collect();
                let source = if is_compiled(&target) {
                    let (all, source): (_, fn(usize) -> Source) = if is_go(&target) {
                        (&mut self.go, Source::Go)
                    } else {
                        (&mut self.rust, Source::Rust)
                    };
                    all.push(CompiledImport {
                        file: target,
                        names: imported.into_iter().filter(|n| n != "default").collect(),
                        namespace,
                        at,
                        uses: Vec::new(),
                    });
                    source(all.len() - 1)
                } else if self.is_host(&target) {
                    let host = self.hosts.entry(target.clone()).or_default();
                    if namespace {
                        host.all.get_or_insert(at.clone());
                    }
                    for name in &imported {
                        host.names.entry(name.clone()).or_insert(at.clone());
                        if import.kind == ImportKind::ReexportNamed {
                            // Whoever imports it from here is not looked at.
                            let what = Use {
                                name: name.clone(),
                                range: import.start as usize..import.end as usize,
                                how: bake::How::Mentioned,
                            };
                            host.uses.push(Used {
                                at: at.clone(),
                                what,
                            });
                        }
                    }
                    Source::Host(target)
                } else {
                    queue.push_back(target);
                    continue;
                };
                if import.kind == ImportKind::Static {
                    names.push((source, locals));
                }
            }
            if names.is_empty() && baked.is_empty() {
                return;
            }
            let semantic = names_of(parsed.program);
            let used = |locals: &HashMap<String, String>| {
                let uses = bake::uses(&semantic, locals).into_iter();
                let used = uses.map(|what| Used {
                    at: Place::new(f, what.range.start),
                    what,
                });
                used.collect::<Vec<_>>()
            };
            for (source, locals) in names {
                match source {
                    Source::Go(n) => self.go[n].uses.extend(used(&locals)),
                    Source::Rust(n) => self.rust[n].uses.extend(used(&locals)),
                    Source::Host(path) => {
                        self.hosts
                            .entry(path)
                            .or_default()
                            .uses
                            .extend(used(&locals));
                    }
                }
            }
            if !baked.is_empty()
                && let Some(unit) = self.units.values_mut().find(|u| u.file.rel == f.rel)
            {
                unit.uses = used(baked);
            }
        });
    }

    /// How a module of the UI imports the client of host code.
    pub fn client_for(&self, module: &Path) -> String {
        super::specifier(module.parent().unwrap_or(module), &self.client)
    }

    /// The path below the root.
    pub fn shown(&self, path: &Path) -> String {
        relative(self.project.root, path)
    }
}
