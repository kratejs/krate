//! Module linking: import bindings read the exports of linked modules.
//!
//! A module's exports are scanned from its AST once. Reading an import
//! binding resolves the export it names in the linked module and reads it
//! there, as that module's code: its own bindings, lazily resolved
//! constants and pre-bound values. An export that cannot be resolved (a
//! package, an unlinked file, a cycle still being resolved) reads as
//! unknown, never as a wrong value.

use std::rc::Rc;

use oxc_ast::AstKind;
use oxc_ast::ast::{
    BindingPattern, Class, Declaration, ExportDefaultDeclarationKind, Expression, Function,
    ModuleExportName, Program, Statement,
};
use oxc_syntax::symbol::SymbolId;

use super::{Evaluator, R};
use crate::value::{FuncNode, ModuleId, ObjectKind, Value};

/// What an export name stands for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ExportTarget<'a> {
    /// A binding of the module.
    Local(SymbolId),
    /// `export default <expression>`.
    Expr(&'a Expression<'a>),
    /// `export default function () {}`.
    Function(&'a Function<'a>),
    /// `export default class {}`.
    Class(&'a Class<'a>),
    /// `export { name } from "source"`; `name` None for `export * as x`.
    Reexport {
        source: &'a str,
        name: Option<&'a str>,
    },
}

/// The exports of one module.
#[derive(Debug, Default)]
pub(crate) struct Exports<'a> {
    names: Vec<(&'a str, ExportTarget<'a>)>,
    /// `export * from "source"`.
    stars: Vec<&'a str>,
}

impl<'a> Exports<'a> {
    pub(crate) fn scan(program: &'a Program<'a>, scoping: &oxc_semantic::Scoping) -> Self {
        let mut out = Exports::default();
        for stmt in &program.body {
            match stmt {
                Statement::ExportDeclaration(e) => out.declaration(&e.declaration),
                Statement::ExportNamedDeclaration(e) => {
                    if e.export_kind.is_type() {
                        continue;
                    }
                    for spec in &e.specifiers {
                        if spec.export_kind.is_type() {
                            continue;
                        }
                        let ModuleExportName::IdentifierReference(r) = &spec.local else {
                            continue;
                        };
                        let sym = r
                            .reference_id
                            .get()
                            .and_then(|id| scoping.get_reference(id).symbol_id());
                        if let (Some(name), Some(sym)) = (export_name(&spec.exported), sym) {
                            out.names.push((name, ExportTarget::Local(sym)));
                        }
                    }
                }
                Statement::ExportFromDeclaration(e) => {
                    if e.export_kind.is_type() {
                        continue;
                    }
                    let Some(source) = e.source.value.as_str() else {
                        continue;
                    };
                    for spec in &e.specifiers {
                        if spec.export_kind.is_type() {
                            continue;
                        }
                        if let (Some(name), Some(local)) =
                            (export_name(&spec.exported), export_name(&spec.local))
                        {
                            out.names.push((
                                name,
                                ExportTarget::Reexport {
                                    source,
                                    name: Some(local),
                                },
                            ));
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(e) => {
                    let target = match &e.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            match f.id.as_ref().and_then(|id| id.symbol_id.get()) {
                                Some(sym) => ExportTarget::Local(sym),
                                None => ExportTarget::Function(f),
                            }
                        }
                        ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                            match c.id.as_ref().and_then(|id| id.symbol_id.get()) {
                                Some(sym) => ExportTarget::Local(sym),
                                None => ExportTarget::Class(c),
                            }
                        }
                        ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => continue,
                        other => match other.as_expression() {
                            Some(e) => ExportTarget::Expr(e),
                            None => continue,
                        },
                    };
                    out.names.push(("default", target));
                }
                Statement::ExportAllDeclaration(e) => {
                    if e.export_kind.is_type() {
                        continue;
                    }
                    let Some(source) = e.source.value.as_str() else {
                        continue;
                    };
                    match e.exported.as_ref().map(export_name) {
                        Some(Some(name)) => {
                            out.names
                                .push((name, ExportTarget::Reexport { source, name: None }));
                        }
                        Some(None) => {}
                        None => out.stars.push(source),
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn declaration(&mut self, decl: &'a Declaration<'a>) {
        match decl {
            Declaration::VariableDeclaration(v) => {
                for d in &v.declarations {
                    collect_bindings(&d.id, &mut |name, sym| {
                        self.names.push((name, ExportTarget::Local(sym)));
                    });
                }
            }
            Declaration::FunctionDeclaration(f) => {
                if let Some(id) = &f.id
                    && let Some(sym) = id.symbol_id.get()
                {
                    self.names
                        .push((id.name.as_str(), ExportTarget::Local(sym)));
                }
            }
            Declaration::ClassDeclaration(c) => {
                if let Some(id) = &c.id
                    && let Some(sym) = id.symbol_id.get()
                {
                    self.names
                        .push((id.name.as_str(), ExportTarget::Local(sym)));
                }
            }
            // Types, interfaces, enums and namespaces: enums and namespaces
            // read as unknown through their symbols.
            Declaration::TSEnumDeclaration(e) => {
                if let Some(sym) = e.id.symbol_id.get() {
                    self.names
                        .push((e.id.name.as_str(), ExportTarget::Local(sym)));
                }
            }
            _ => {}
        }
    }

    fn get(&self, name: &str) -> Option<ExportTarget<'a>> {
        // The last declaration of a name wins (duplicates are early errors).
        self.names
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .map(|(_, t)| *t)
    }

    /// Every exported name, star exports excluded.
    fn own_names(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.names.iter().map(|(n, _)| *n)
    }
}

fn collect_bindings<'a>(p: &'a BindingPattern<'a>, f: &mut impl FnMut(&'a str, SymbolId)) {
    match p {
        BindingPattern::BindingIdentifier(id) => {
            if let Some(sym) = id.symbol_id.get() {
                f(id.name.as_str(), sym);
            }
        }
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                collect_bindings(&prop.value, f);
            }
            if let Some(rest) = &o.rest {
                collect_bindings(&rest.argument, f);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in &a.elements {
                if let Some(p) = el.as_binding_pattern() {
                    collect_bindings(p, f);
                }
            }
            if let Some(rest) = &a.rest {
                collect_bindings(&rest.argument, f);
            }
        }
        BindingPattern::AssignmentPattern(a) => collect_bindings(&a.left, f),
    }
}

fn export_name<'a>(n: &ModuleExportName<'a>) -> Option<&'a str> {
    match n {
        ModuleExportName::IdentifierName(n) => Some(n.name.as_str()),
        ModuleExportName::IdentifierReference(n) => Some(n.name.as_str()),
        ModuleExportName::StringLiteral(s) => s.value.as_str(),
    }
}

/// What an import binding imports.
enum Imported<'a> {
    Name(&'a str),
    Namespace,
}

impl<'a> Evaluator<'a, '_> {
    fn exports_of(&mut self, m: ModuleId) -> Rc<Exports<'a>> {
        if let Some(e) = &self.module_rec(m).exports {
            return e.clone();
        }
        let semantic = self.module_rec(m).semantic;
        let e = if semantic.nodes().is_empty() {
            Rc::new(Exports::default())
        } else {
            Rc::new(Exports::scan(
                semantic.nodes().program(),
                semantic.scoping(),
            ))
        };
        self.module_rec_mut(m).exports = Some(e.clone());
        e
    }

    /// The value of an import binding of the current module, or None when
    /// the symbol is not an import binding.
    pub(crate) fn read_import(&mut self, sym: SymbolId) -> Option<R<'a>> {
        let semantic = self.semantic();
        if semantic.nodes().is_empty() {
            return None;
        }
        let scoping = semantic.scoping();
        let decl = scoping.symbol_declaration(sym);
        let nodes = semantic.nodes();
        let imported = match nodes.kind(decl) {
            AstKind::ImportSpecifier(s) => {
                if s.import_kind.is_type() {
                    return Some(Ok(Value::Unknown));
                }
                match export_name(&s.imported) {
                    Some(n) => Imported::Name(n),
                    None => return Some(Ok(Value::Unknown)),
                }
            }
            AstKind::ImportDefaultSpecifier(_) => Imported::Name("default"),
            AstKind::ImportNamespaceSpecifier(_) => Imported::Namespace,
            _ => return None,
        };
        let source = nodes.ancestor_kinds(decl).find_map(|k| match k {
            AstKind::ImportDeclaration(d) => Some(d),
            _ => None,
        })?;
        if source.import_kind.is_type() {
            return Some(Ok(Value::Unknown));
        }
        let Some(spec) = source.source.value.as_str() else {
            return Some(Ok(Value::Unknown));
        };
        let Some(target) = self.module_rec(self.cur).links.get(spec).copied() else {
            return Some(Ok(Value::Unknown));
        };
        Some(self.in_module(target, |ev| match imported {
            Imported::Name(name) => Ok(ev.export_value(name, 0)?.unwrap_or(Value::Unknown)),
            Imported::Namespace => ev.namespace_object(0),
        }))
    }

    /// The value of an export of the current module. None when the module
    /// does not export the name.
    fn export_value(&mut self, name: &str, depth: u32) -> R<'a, Option<Value<'a>>> {
        if depth > 32 {
            return Ok(Some(Value::Unknown));
        }
        let exports = self.exports_of(self.cur);
        let Some(target) = exports.get(name) else {
            if name == "default" {
                return Ok(None);
            }
            for star in exports.stars.clone() {
                let Some(m) = self.module_rec(self.cur).links.get(star).copied() else {
                    // An unlinked star export may provide the name.
                    return Ok(Some(Value::Unknown));
                };
                if let Some(v) = self.in_module(m, |ev| ev.export_value(name, depth + 1))? {
                    return Ok(Some(v));
                }
            }
            return Ok(None);
        };
        let env = self.root_env();
        let v = match target {
            ExportTarget::Local(sym) => self.read_symbol(sym, &env)?,
            ExportTarget::Expr(e) => match self.eval_expr(e, &env) {
                Ok(v) => v,
                Err(super::Abort::Throw(_)) => Value::Unknown,
                Err(e) => return Err(e),
            },
            ExportTarget::Function(f) => {
                self.make_closure(FuncNode::Function(f), &env, Some("default".into()))
            }
            ExportTarget::Class(c) => self.eval_class(c, &env, None).unwrap_or(Value::Unknown),
            ExportTarget::Reexport { source, name: n } => {
                let Some(m) = self.module_rec(self.cur).links.get(source).copied() else {
                    return Ok(Some(Value::Unknown));
                };
                return self.in_module(m, |ev| match n {
                    Some(n) => Ok(Some(
                        ev.export_value(n, depth + 1)?.unwrap_or(Value::Unknown),
                    )),
                    None => ev.namespace_object(depth + 1).map(Some),
                });
            }
        };
        Ok(Some(v))
    }

    /// The module namespace object of the current module.
    fn namespace_object(&mut self, depth: u32) -> R<'a> {
        let exports = self.exports_of(self.cur);
        let mut names: Vec<String> = exports.own_names().map(str::to_owned).collect();
        for star in exports.stars.clone() {
            match self.module_rec(self.cur).links.get(star).copied() {
                Some(m) => {
                    let inner = self.exports_of(m);
                    names.extend(
                        inner
                            .own_names()
                            .filter(|n| *n != "default")
                            .map(str::to_owned),
                    );
                }
                // The names an unlinked module adds are not known.
                None => return Ok(Value::Unknown),
            }
        }
        // Namespace keys are sorted by code unit.
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        names.dedup();
        let mut entries = Vec::new();
        for n in names {
            let v = self.export_value(&n, depth + 1)?.unwrap_or(Value::Unknown);
            entries.push((n, v));
        }
        let o = self.object_with_proto(entries, Value::Null);
        if let Value::Object(obj) = &o {
            let mut d = obj.borrow_mut();
            d.extensible = false;
            for p in d.props.values_mut() {
                p.writable = true;
                p.configurable = false;
            }
            debug_assert!(matches!(d.kind, ObjectKind::Ordinary));
        }
        Ok(o)
    }
}
