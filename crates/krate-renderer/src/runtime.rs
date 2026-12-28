//! Runtime trimming: which parts of @krate/runtime a page needs.
//!
//! The runtime's build (packages/runtime/bundle.cjs) writes
//! `krate-features.json`: a core bundle, optional feature bundles (list,
//! actions, classes and boundaries, router, ...), the Suspense bundle,
//! and the ES module behind every export. Compiled client modules import
//! runtime exports by name, so a page's usage is the union of the names
//! its modules import plus the names the client helpers it uses import.
//! From that the manifest gives the feature bundles to ship (prebuilt
//! pieces) or the ES modules to bundle (a tree-shaken runtime).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde::Deserialize;

use crate::client::{ClientModule, PRELUDE};

/// One prebuilt piece of the runtime.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Piece {
    pub file: String,
    #[serde(default)]
    pub exports: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
}

/// `krate-features.json`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct RuntimeManifest {
    pub core: Piece,
    #[serde(default)]
    pub features: BTreeMap<String, Piece>,
    #[serde(default)]
    pub suspense: Piece,
    /// ES module file (in dist/) to its exports.
    #[serde(default)]
    pub esm: BTreeMap<String, Vec<String>>,
    /// Names the package index re-exports from a module of its own that
    /// no piece lists (the built-in tags), to that module: see
    /// [`RuntimeManifest::with_index`].
    #[serde(skip)]
    pub index: BTreeMap<String, String>,
}

impl RuntimeManifest {
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| format!("krate-features.json: {e}"))
    }

    /// Adds the re-exports of the package index (`dist/index.js`), so a
    /// name only the index lists is bundled from the module that defines
    /// it: importing the index runs every module it re-exports that has
    /// side effects (form actions, storage listeners, ...).
    pub fn with_index(mut self, index_js: &str) -> Self {
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, index_js, SourceType::mjs()).parse();
        for s in &ret.program.body {
            let Statement::ExportFromDeclaration(e) = s else {
                continue;
            };
            let Some(module) = e
                .source
                .value
                .as_str()
                .and_then(|src| src.strip_prefix("./"))
            else {
                continue;
            };
            if e.export_kind.is_type() || module.contains('/') {
                continue;
            }
            for sp in &e.specifiers {
                if sp.export_kind.is_type() || sp.local.name() != sp.exported.name() {
                    continue;
                }
                self.index
                    .entry(sp.exported.name().to_string())
                    .or_insert_with(|| module.to_owned());
            }
        }
        self
    }

    /// The ES module that defines `name`. Core and feature modules win
    /// over modules that re-export it.
    pub fn module_of(&self, name: &str) -> Option<&str> {
        fn in_piece<'m>(m: &'m RuntimeManifest, p: &'m Piece, name: &str) -> Option<&'m str> {
            if !p.exports.iter().any(|e| e == name) {
                return None;
            }
            p.modules
                .iter()
                .find(|x| m.esm.get(*x).is_some_and(|ex| ex.iter().any(|e| e == name)))
                .map(String::as_str)
        }
        if let Some(m) = in_piece(self, &self.core, name) {
            return Some(m);
        }
        for p in self.features.values() {
            if let Some(m) = in_piece(self, p, name) {
                return Some(m);
            }
        }
        in_piece(self, &self.suspense, name).or_else(|| self.index.get(name).map(String::as_str))
    }
}

/// The runtime exports a page uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeUsage {
    pub names: BTreeSet<String>,
}

/// The prebuilt pieces a page needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Features {
    /// Optional feature bundles, by manifest name.
    pub features: BTreeSet<String>,
    /// Whether the Suspense bundle is needed.
    pub suspense: bool,
    /// Used names no piece exports (a compiler or runtime bug).
    pub missing: Vec<String>,
}

impl RuntimeUsage {
    /// The usage of a page's compiled modules (and the client helpers they
    /// call).
    pub fn of<'m>(modules: impl IntoIterator<Item = &'m ClientModule>) -> Self {
        let helpers = helper_runtime_names();
        let mut names = BTreeSet::new();
        for m in modules {
            names.extend(m.runtime.iter().cloned());
            for h in &m.client {
                if let Some(rt) = helpers.get(h.as_str()) {
                    names.extend(rt.iter().cloned());
                }
            }
        }
        RuntimeUsage { names }
    }

    /// The pieces that define the used names: the core always, then each
    /// feature (and Suspense) that exports one of them.
    pub fn features(&self, m: &RuntimeManifest) -> Features {
        let mut out = Features::default();
        for name in &self.names {
            if m.core.exports.contains(name) {
                continue;
            }
            if let Some((f, _)) = m.features.iter().find(|(_, p)| p.exports.contains(name)) {
                out.features.insert(f.clone());
            } else if m.suspense.exports.contains(name) {
                out.suspense = true;
            } else {
                out.missing.push(name.clone());
            }
        }
        out
    }

    /// An ES module that re-exports the used names from the runtime's
    /// modules in `dist`: the entry of a tree-shaken runtime.
    pub fn esm_entry(&self, m: &RuntimeManifest, dist: &str) -> Result<String, Vec<String>> {
        let mut by_module: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let mut missing = Vec::new();
        for name in &self.names {
            match m.module_of(name) {
                Some(module) => by_module.entry(module).or_default().push(name),
                None => missing.push(name.clone()),
            }
        }
        if !missing.is_empty() {
            return Err(missing);
        }
        let mut out = String::new();
        for (module, names) in by_module {
            out.push_str(&format!(
                "export {{ {} }} from {:?};\n",
                names.join(", "),
                format!("{dist}/{module}")
            ));
        }
        Ok(out)
    }
}

/// The client helpers module with its runtime imports limited to `names`
/// (the page's [`RuntimeUsage`]): helpers that need other names are not
/// reached by the page, and a bundler drops them, so the runtime modules
/// behind those names are not bundled either. Returns the module and the
/// runtime names it still imports (`names` plus the ones it re-exports).
pub fn trimmed_prelude(names: &BTreeSet<String>) -> (String, BTreeSet<String>) {
    // A dev session asks for the same names with every edit.
    type Trimmed = (String, BTreeSet<String>);
    static LAST: std::sync::Mutex<Option<(BTreeSet<String>, Trimmed)>> =
        std::sync::Mutex::new(None);
    if let Some((of, trimmed)) = LAST.lock().expect("prelude").as_ref()
        && of == names
    {
        return trimmed.clone();
    }
    let trimmed = trim_prelude(names);
    *LAST.lock().expect("prelude") = Some((names.clone(), trimmed.clone()));
    trimmed
}

fn trim_prelude(names: &BTreeSet<String>) -> (String, BTreeSet<String>) {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, PRELUDE, SourceType::mjs()).parse();
    let mut program = ret.program;
    // Names the helpers re-export (`export { createSignal }`) stay.
    let mut keep: BTreeSet<String> = names.clone();
    for s in &program.body {
        if let Statement::ExportNamedDeclaration(e) = s {
            for sp in &e.specifiers {
                keep.insert(sp.local.name().to_string());
            }
        }
    }
    let mut imported = BTreeSet::new();
    for s in program.body.iter_mut() {
        if let Statement::ImportDeclaration(d) = s
            && d.source.value.as_str() == Some(crate::client::RUNTIME_SPECIFIER)
            && let Some(specs) = &mut d.specifiers
        {
            specs.retain(|sp| match sp {
                ImportDeclarationSpecifier::ImportSpecifier(sp) => {
                    let k = keep.contains(sp.imported.name().as_str())
                        || keep.contains(sp.local.name.as_str());
                    if k {
                        imported.insert(sp.imported.name().to_string());
                    }
                    k
                }
                _ => true,
            });
        }
    }
    (oxc_codegen::Codegen::new().build(&program).code, imported)
}

/// Every runtime export the client helpers module imports. A bundle of
/// the helpers must resolve all of them; tree-shaking drops the ones the
/// page's helpers do not reach.
pub fn prelude_imports() -> BTreeSet<String> {
    // The prelude is a constant: parse it once.
    static IMPORTS: OnceLock<BTreeSet<String>> = OnceLock::new();
    IMPORTS
        .get_or_init(|| {
            helper_runtime_names()
                .values()
                .flatten()
                .cloned()
                .collect::<BTreeSet<_>>()
                .union(&all_prelude_imports())
                .cloned()
                .collect()
        })
        .clone()
}

fn all_prelude_imports() -> BTreeSet<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, PRELUDE, SourceType::mjs()).parse();
    let mut out = BTreeSet::new();
    for s in &ret.program.body {
        if let Statement::ImportDeclaration(d) = s {
            for spec in d.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(sp) = spec {
                    out.insert(sp.imported.name().to_string());
                }
            }
        }
    }
    out
}

/// For each client helper, the runtime exports it uses (directly or
/// through other helpers).
pub fn helper_runtime_names() -> &'static BTreeMap<String, BTreeSet<String>> {
    static NAMES: OnceLock<BTreeMap<String, BTreeSet<String>>> = OnceLock::new();
    NAMES.get_or_init(|| scan_prelude(PRELUDE))
}

fn scan_prelude(src: &str) -> BTreeMap<String, BTreeSet<String>> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, SourceType::mjs()).parse();
    assert!(!ret.diagnostics.has_errors(), "prelude.js does not parse");
    let program = ret.program;
    let semantic = oxc_semantic::SemanticBuilder::new()
        .build(&program)
        .semantic;
    let scoping = semantic.scoping();
    // Runtime imports by local name.
    let mut runtime: BTreeMap<String, String> = BTreeMap::new();
    for s in &program.body {
        if let Statement::ImportDeclaration(d) = s {
            for spec in d.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(sp) = spec {
                    runtime.insert(sp.local.name.to_string(), sp.imported.name().to_string());
                }
            }
        }
    }
    // Top-level declarations and the module bindings each references.
    let mut refs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut exported: BTreeSet<String> = BTreeSet::new();
    for s in &program.body {
        let mut r = Refs {
            scoping,
            names: BTreeSet::new(),
        };
        let (name, export) = match s {
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => {
                    r.visit_function(f, oxc_syntax::scope::ScopeFlags::Function);
                    (f.id.as_ref().map(|i| i.name.to_string()), true)
                }
                Declaration::VariableDeclaration(v) => {
                    r.visit_variable_declaration(v);
                    (first_name(v), true)
                }
                Declaration::ClassDeclaration(c) => {
                    r.visit_class(c);
                    (c.id.as_ref().map(|i| i.name.to_string()), true)
                }
                _ => continue,
            },
            Statement::FunctionDeclaration(f) => {
                r.visit_function(f, oxc_syntax::scope::ScopeFlags::Function);
                (f.id.as_ref().map(|i| i.name.to_string()), false)
            }
            Statement::VariableDeclaration(v) => {
                r.visit_variable_declaration(v);
                (first_name(v), false)
            }
            Statement::ClassDeclaration(c) => {
                r.visit_class(c);
                (c.id.as_ref().map(|i| i.name.to_string()), false)
            }
            _ => continue,
        };
        let Some(name) = name else { continue };
        if export {
            exported.insert(name.clone());
        }
        refs.insert(name, r.names);
    }
    let mut out = BTreeMap::new();
    for name in &exported {
        let mut seen = BTreeSet::new();
        let mut stack = vec![name.clone()];
        let mut rt = BTreeSet::new();
        while let Some(n) = stack.pop() {
            if !seen.insert(n.clone()) {
                continue;
            }
            for r in refs.get(&n).into_iter().flatten() {
                if let Some(imported) = runtime.get(r) {
                    rt.insert(imported.clone());
                } else if refs.contains_key(r) {
                    stack.push(r.clone());
                }
            }
        }
        out.insert(name.clone(), rt);
    }
    out
}

fn first_name(v: &VariableDeclaration<'_>) -> Option<String> {
    match &v.declarations.first()?.id {
        BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
        _ => None,
    }
}

/// The module-scope bindings a declaration references.
struct Refs<'s> {
    scoping: &'s oxc_semantic::Scoping,
    names: BTreeSet<String>,
}

impl<'a> Visit<'a> for Refs<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let sym = id
            .reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id());
        if let Some(sym) = sym
            && self.scoping.symbol_scope_id(sym) == self.scoping.root_scope_id()
        {
            self.names.insert(id.name.to_string());
        }
        walk::walk_identifier_reference(self, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prelude_helpers_name_their_runtime_imports() {
        let names = helper_runtime_names();
        assert!(names["hydrateRoot"].contains("adoptValue"));
        assert!(names["list"].contains("krateList"));
        assert!(names["Slot"].contains("withVNodes"));
        // capture is reached through dyn.
        assert!(names["dyn"].contains("krateGetOwner"));
    }
}
