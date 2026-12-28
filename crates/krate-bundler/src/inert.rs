//! Which of a module's imports are shown to hold and read nothing that can
//! change ([`client::inert_exports`]), by following each through the modules
//! it comes from, packages included. Any other import is live.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use krate_renderer::client::{self, InertExports, Keys, is_runtime_api_source};
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};

use crate::client::{ClientCompiler, is_asset};

/// An export of a module: the path and the name.
type Name = (String, String);

/// What was found so far in a build.
#[derive(Default)]
pub(crate) struct Found {
    exports: Mutex<BTreeMap<String, Arc<InertExports>>>,
    names: Mutex<BTreeMap<Name, bool>>,
}

impl Found {
    pub(crate) fn release<'p>(&self, paths: impl Iterator<Item = &'p str>) {
        let mut exports = self.exports.lock().expect("inert exports");
        for p in paths {
            exports.remove(p);
        }
    }
}

/// The names code uses other than as a tag, whose component follows what it
/// reads itself, and the members it uses of each.
#[derive(Default)]
struct Used {
    names: BTreeSet<String>,
    members: BTreeSet<(String, String)>,
}

impl<'a> Visit<'a> for Used {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.names.insert(id.name.to_string());
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = m.object.get_inner_expression() {
            let member = (id.name.to_string(), m.property.name.to_string());
            self.members.insert(member);
        }
        walk::walk_static_member_expression(self, m);
    }
    fn visit_jsx_element_name(&mut self, _: &JSXElementName<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
}

impl ClientCompiler {
    /// The inert imports of `source`, as [`client::ImportFacts::inert`] has
    /// them. `signals`: it imports some.
    pub(crate) fn inert_imports(
        &self,
        path: &str,
        source: &str,
        signals: bool,
    ) -> BTreeMap<String, Keys> {
        let mut out = BTreeMap::new();
        // Asked about them is what markup shows, and what a module with signals
        // puts into them.
        let asks = source.contains('<') || signals || source.contains("@krate/runtime");
        if !source.contains("import") || !asks {
            return out;
        }
        let alloc = oxc_allocator::Allocator::default();
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let program = oxc_parser::Parser::new(&alloc, source, st).parse().program;
        let mut used = Used::default();
        used.visit_program(&program);
        for stmt in &program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let spec = d.source.value.as_str().unwrap_or("");
            if d.import_kind.is_type() || is_runtime_api_source(spec) {
                continue;
            }
            for s in d.specifiers.iter().flatten() {
                let local = s.local().name.as_str();
                if !used.names.contains(local) {
                    continue;
                }
                let names: Vec<(String, String)> = match s {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                        vec![(local.to_owned(), s.imported.name().to_string())]
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                        vec![(local.to_owned(), "default".to_owned())]
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => used
                        .members
                        .iter()
                        .filter(|(ns, _)| ns == local)
                        .map(|(ns, m)| (format!("{ns}.{m}"), m.clone()))
                        .collect(),
                };
                for (local, name) in names {
                    if let Some(keys) = self.inert_import(path, spec, &name) {
                        out.insert(local, keys);
                    }
                }
            }
        }
        out
    }

    /// Whether what `importer` gets as `name` from `spec` is inert, with the
    /// keys of an object literal.
    fn inert_import(&self, importer: &str, spec: &str, name: &str) -> Option<Keys> {
        let start = self.exporter_of(importer, spec, name)?;
        let mut seen = BTreeSet::from([start.clone()]);
        let mut queue = vec![start.clone()];
        while let Some(at) = queue.pop() {
            let known = self
                .inert
                .names
                .lock()
                .expect("inert names")
                .get(&at)
                .copied();
            let open = match known {
                Some(inert) => !inert,
                None if is_data(&at.0) => false,
                None => match self.inert_exports_of(&at.0).names.get(&at.1) {
                    Some(e) if !e.open => e.needs.iter().any(|(spec, name)| {
                        let Some(next) = self.exporter_of(&at.0, spec, name) else {
                            return true;
                        };
                        if seen.insert(next.clone()) {
                            queue.push(next);
                        }
                        false
                    }),
                    _ => true,
                },
            };
            if open {
                let mut names = self.inert.names.lock().expect("inert names");
                names.insert(at, false);
                names.insert(start, false);
                return None;
            }
        }
        // Nothing they reach is open, so none of them is.
        self.inert
            .names
            .lock()
            .expect("inert names")
            .extend(seen.into_iter().map(|n| (n, true)));
        if is_data(&start.0) {
            return Some(None);
        }
        let exports = self.inert_exports_of(&start.0);
        Some(exports.names.get(&start.1)?.keys.clone())
    }

    /// The module that defines `name` of `spec`, and its name there; None
    /// when it cannot be found.
    fn exporter_of(&self, importer: &str, spec: &str, name: &str) -> Option<Name> {
        let mut seen = BTreeSet::new();
        let mut queue = vec![(importer.to_owned(), spec.to_owned(), name.to_owned())];
        while let Some((importer, spec, name)) = queue.pop() {
            let Some(path) = self.tiers.resolve(&importer, &spec) else {
                continue;
            };
            if !seen.insert((path.clone(), name.clone())) {
                continue;
            }
            if is_data(&path) {
                return Some((path, name));
            }
            if !krate_ir::modules::is_source_path(&path) && !crate::is_host_language(&path) {
                continue;
            }
            let exports = self.inert_exports_of(&path);
            match exports.names.get(&name) {
                Some(e) if e.alias => {
                    let (spec, name) = e.needs.first()?.clone();
                    queue.push((path, spec, name));
                }
                Some(_) => return Some((path, name)),
                None if name == "default" => {}
                None => queue.extend(
                    exports
                        .stars
                        .iter()
                        .map(|s| (path.clone(), s.clone(), name.clone())),
                ),
            }
        }
        None
    }

    fn inert_exports_of(&self, path: &str) -> Arc<InertExports> {
        if let Some(e) = self.inert.exports.lock().expect("inert exports").get(path) {
            return e.clone();
        }
        let exports = self
            .read(path)
            .map(|source| client::inert_exports(path, &source))
            .unwrap_or_default();
        let exports = Arc::new(exports);
        self.inert
            .exports
            .lock()
            .expect("inert exports")
            .insert(path.to_owned(), exports.clone());
        exports
    }
}

/// A file whose import is data: JSON, class names, the URL of an asset.
fn is_data(path: &str) -> bool {
    path.ends_with(".json") || path.ends_with(".css") || is_asset(path)
}
