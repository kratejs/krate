//! Import and export discovery: Go's bundler collectImports (bundler.go)
//! over the program the TypeScript front end leaves (tsstrip.Parse), with
//! its type-only import elision (tsstrip/elide.go), plus dynamic `import()`
//! and `require()` calls and the local export list.

use std::collections::HashSet;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use serde::Serialize;

use super::names;
use super::util::jss;
use crate::resolve::fpath;

/// How a module is imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportKind {
    /// `import x from "m"`, `import { a } from "m"`, `import * as ns from "m"`.
    Static,
    /// `import "m"` (also `import {} from "m"`).
    SideEffect,
    /// `export * from "m"` and `export * as ns from "m"`.
    ReexportAll,
    /// `export { a, b as c } from "m"`.
    ReexportNamed,
    /// `import("m")` with a literal argument.
    Dynamic,
    /// `require("m")` and TypeScript `import x = require("m")`.
    Require,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BindingKind {
    Default,
    Namespace,
    Named,
}

/// One imported or re-exported name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub kind: BindingKind,
    /// The name in the source module ("default", "*" for a namespace).
    pub imported: String,
    /// The local name (for a re-export, the exported name).
    pub local: String,
    /// An inline `type` specifier.
    pub type_only: bool,
    /// Removed by Go's elision of bindings only types refer to.
    pub elided: bool,
}

/// One import, re-export, dynamic import or require of a module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRecord {
    pub kind: ImportKind,
    pub specifier: String,
    pub bindings: Vec<Binding>,
    /// `import type`, `export type`, `import type x = require()`.
    pub type_only: bool,
    /// The whole statement is dropped by Go's type-only elision.
    pub elided: bool,
    /// A dynamic import written as a template literal without substitutions,
    /// which Go does not treat as a literal.
    pub template: bool,
    /// Import attributes (`with { type: "json" }`).
    pub attributes: Vec<(String, String)>,
    pub start: u32,
    pub end: u32,
    /// Where the specifier's string begins, for messages about it.
    #[serde(skip)]
    pub specifier_start: u32,
}

impl ImportRecord {
    /// Whether Go's bundler sees this record as a module import
    /// (collectImports): a static import or re-export that survives the
    /// type-only rules.
    pub fn is_go_module_import(&self) -> bool {
        matches!(
            self.kind,
            ImportKind::Static
                | ImportKind::SideEffect
                | ImportKind::ReexportAll
                | ImportKind::ReexportNamed
        ) && !self.type_only
            && !self.elided
    }

    /// The bindings Go keeps after dropping type-only and elided ones.
    pub fn value_bindings(&self) -> impl Iterator<Item = &Binding> {
        self.bindings.iter().filter(|b| !b.type_only && !b.elided)
    }
}

/// The exports of a module.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportList {
    /// Exported names in statement order ("default" for the default export;
    /// `export *` adds none).
    pub names: Vec<String>,
    pub has_default: bool,
    /// The local name of the default export, when it has one.
    pub default_local: Option<String>,
    /// TypeScript `export =`.
    pub export_assignment: bool,
}

pub(crate) fn is_typescript_path(path: &str) -> bool {
    matches!(
        fpath::ext(path).to_ascii_lowercase().as_str(),
        ".ts" | ".tsx" | ".mts" | ".cts"
    )
}

fn export_name(n: &ModuleExportName<'_>) -> String {
    n.name().to_string()
}

fn attrs(w: &Option<oxc_allocator::Box<'_, WithClause<'_>>>) -> Vec<(String, String)> {
    let Some(w) = w else { return Vec::new() };
    w.with_entries
        .iter()
        .map(|a| {
            let key = match &a.key {
                ImportAttributeKey::Identifier(id) => id.name.to_string(),
                ImportAttributeKey::StringLiteral(s) => jss(s.value),
            };
            (key, jss(a.value.value))
        })
        .collect()
}

/// Static imports and re-exports in statement order, with Go's elision.
pub(crate) fn static_imports(program: &Program<'_>, path: &str, source: &str) -> Vec<ImportRecord> {
    let mut out = Vec::new();
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(d) => {
                let mut bindings = Vec::new();
                if let Some(specs) = &d.specifiers {
                    for s in specs {
                        match s {
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(x) => {
                                bindings.push(Binding {
                                    kind: BindingKind::Default,
                                    imported: "default".into(),
                                    local: x.local.name.to_string(),
                                    type_only: false,
                                    elided: false,
                                })
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(x) => bindings
                                .push(Binding {
                                    kind: BindingKind::Namespace,
                                    imported: "*".into(),
                                    local: x.local.name.to_string(),
                                    type_only: false,
                                    elided: false,
                                }),
                            ImportDeclarationSpecifier::ImportSpecifier(x) => {
                                bindings.push(Binding {
                                    kind: BindingKind::Named,
                                    imported: export_name(&x.imported),
                                    local: x.local.name.to_string(),
                                    type_only: x.import_kind.is_type(),
                                    elided: false,
                                })
                            }
                        }
                    }
                }
                let kind = if d.specifiers.as_ref().is_none_or(|s| s.is_empty()) {
                    ImportKind::SideEffect
                } else {
                    ImportKind::Static
                };
                out.push(ImportRecord {
                    kind,
                    specifier: jss(d.source.value),
                    bindings,
                    type_only: d.import_kind.is_type(),
                    elided: false,
                    template: false,
                    attributes: attrs(&d.with_clause),
                    start: d.span.start,
                    end: d.span.end,
                    specifier_start: d.source.span.start,
                });
            }
            Statement::ExportAllDeclaration(d) => {
                let bindings = d
                    .exported
                    .as_ref()
                    .map(|n| {
                        vec![Binding {
                            kind: BindingKind::Namespace,
                            imported: "*".into(),
                            local: export_name(n),
                            type_only: false,
                            elided: false,
                        }]
                    })
                    .unwrap_or_default();
                out.push(ImportRecord {
                    kind: ImportKind::ReexportAll,
                    specifier: jss(d.source.value),
                    bindings,
                    type_only: d.export_kind.is_type(),
                    elided: false,
                    template: false,
                    attributes: attrs(&d.with_clause),
                    start: d.span.start,
                    end: d.span.end,
                    specifier_start: d.source.span.start,
                });
            }
            Statement::ExportFromDeclaration(d) => {
                let bindings = d
                    .specifiers
                    .iter()
                    .map(|s| Binding {
                        kind: BindingKind::Named,
                        imported: export_name(&s.local),
                        local: export_name(&s.exported),
                        type_only: s.export_kind.is_type(),
                        elided: false,
                    })
                    .collect();
                out.push(ImportRecord {
                    kind: ImportKind::ReexportNamed,
                    specifier: jss(d.source.value),
                    bindings,
                    type_only: d.export_kind.is_type(),
                    elided: false,
                    template: false,
                    attributes: attrs(&d.with_clause),
                    start: d.span.start,
                    end: d.span.end,
                    specifier_start: d.source.span.start,
                });
            }
            _ => {}
        }
    }
    if is_typescript_path(path) && source.contains("import") {
        elide_type_only_imports(program, &mut out);
    }
    out
}

/// Go's elideTypeOnlyImports: drops import bindings that only type positions
/// refer to, and an import left with none of its bindings.
fn elide_type_only_imports(program: &Program<'_>, imports: &mut [ImportRecord]) {
    let has_bindings = |r: &ImportRecord| {
        matches!(r.kind, ImportKind::Static | ImportKind::SideEffect)
            && !r.type_only
            && r.bindings.iter().any(|b| !b.type_only)
    };
    if !imports.iter().any(has_bindings) {
        return;
    }
    let value = names::value_names(program);
    let mut used = value.names;
    if value.jsx {
        // Classic JSX runtimes reference React implicitly.
        used.insert("React");
    }
    let mut mentioned: Option<HashSet<&str>> = None;
    for r in imports.iter_mut() {
        if !has_bindings(r) {
            continue;
        }
        let before = r.bindings.iter().filter(|b| !b.type_only).count();
        let mut removed = 0;
        for b in r.bindings.iter_mut().filter(|b| !b.type_only) {
            if b.local.is_empty() || used.contains(b.local.as_str()) {
                continue;
            }
            let m = mentioned.get_or_insert_with(|| names::mentioned_names(program));
            if m.contains(b.local.as_str()) {
                b.elided = true;
                removed += 1;
            }
        }
        if removed == before {
            r.elided = true;
        }
    }
}

/// Dynamic `import()` with a literal argument and `require("x")` calls,
/// anywhere in the program, in source order.
pub(crate) fn call_imports(program: &Program<'_>) -> Vec<ImportRecord> {
    struct V {
        out: Vec<ImportRecord>,
    }
    fn rec(
        kind: ImportKind,
        spec: &str,
        template: bool,
        span: oxc_span::Span,
        at: oxc_span::Span,
    ) -> ImportRecord {
        ImportRecord {
            kind,
            specifier: spec.to_string(),
            bindings: Vec::new(),
            type_only: false,
            elided: false,
            template,
            attributes: Vec::new(),
            start: span.start,
            end: span.end,
            specifier_start: at.start,
        }
    }
    impl<'a> Visit<'a> for V {
        fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
            match &it.source {
                Expression::StringLiteral(s) => self.out.push(rec(
                    ImportKind::Dynamic,
                    &jss(s.value),
                    false,
                    it.span,
                    s.span,
                )),
                Expression::TemplateLiteral(t)
                    if t.expressions.is_empty() && t.quasis.len() == 1 =>
                {
                    if let Some(c) = &t.quasis[0].value.cooked {
                        self.out
                            .push(rec(ImportKind::Dynamic, &jss(*c), true, it.span, t.span));
                    }
                }
                _ => {}
            }
            walk::walk_import_expression(self, it);
        }
        fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
            if let Expression::Identifier(id) = &it.callee
                && id.name == "require"
                && let Some(Argument::StringLiteral(s)) = it.arguments.first()
            {
                self.out.push(rec(
                    ImportKind::Require,
                    &jss(s.value),
                    false,
                    it.span,
                    s.span,
                ));
            }
            walk::walk_call_expression(self, it);
        }
        fn visit_ts_import_equals_declaration(&mut self, it: &TSImportEqualsDeclaration<'a>) {
            if let TSModuleReference::ExternalModuleReference(m) = &it.module_reference {
                let mut r = rec(
                    ImportKind::Require,
                    &jss(m.expression.value),
                    false,
                    it.span,
                    m.expression.span,
                );
                r.type_only = it.import_kind.is_type();
                r.bindings.push(Binding {
                    kind: BindingKind::Default,
                    imported: "default".into(),
                    local: it.id.name.to_string(),
                    type_only: r.type_only,
                    elided: false,
                });
                self.out.push(r);
            }
        }
    }
    let mut v = V { out: Vec::new() };
    v.visit_program(program);
    v.out
}

fn binding_names(p: &BindingPattern<'_>, out: &mut Vec<String>) {
    match p {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.to_string()),
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                binding_names(&prop.value, out);
            }
            if let Some(rest) = &o.rest {
                binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().filter_map(|e| e.as_binding_pattern()) {
                binding_names(el, out);
            }
            if let Some(rest) = &a.rest {
                binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => binding_names(&a.left, out),
    }
}

/// The names a declaration exports, as Go's front end keeps them: types,
/// interfaces and `declare` forms have no runtime binding.
pub(crate) fn declaration_names(d: &Declaration<'_>) -> Vec<String> {
    let mut out = Vec::new();
    match d {
        Declaration::VariableDeclaration(v) if !v.declare => {
            for decl in &v.declarations {
                binding_names(&decl.id, &mut out);
            }
        }
        Declaration::FunctionDeclaration(f) if !f.declare && f.body.is_some() => {
            if let Some(id) = &f.id {
                out.push(id.name.to_string());
            }
        }
        Declaration::ClassDeclaration(c) if !c.declare => {
            if let Some(id) = &c.id {
                out.push(id.name.to_string());
            }
        }
        Declaration::TSEnumDeclaration(e) if !e.declare => out.push(e.id.name.to_string()),
        Declaration::TSNamespaceDeclaration(n) if !n.declare => out.push(n.id.name.to_string()),
        _ => {}
    }
    out
}

/// The local export list.
pub(crate) fn exports(program: &Program<'_>) -> ExportList {
    let mut list = ExportList::default();
    for stmt in &program.body {
        match stmt {
            Statement::ExportAllDeclaration(d) => {
                if !d.export_kind.is_type()
                    && let Some(n) = &d.exported
                {
                    list.names.push(export_name(n));
                }
            }
            Statement::ExportDeclaration(d) => list.names.extend(declaration_names(&d.declaration)),
            Statement::ExportNamedDeclaration(d) => {
                if d.export_kind.is_type() {
                    continue;
                }
                for s in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    let name = export_name(&s.exported);
                    if name == "default" {
                        list.has_default = true;
                        list.default_local = Some(export_name(&s.local));
                    }
                    list.names.push(name);
                }
            }
            Statement::ExportFromDeclaration(d) => {
                if d.export_kind.is_type() {
                    continue;
                }
                for s in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    list.names.push(export_name(&s.exported));
                }
            }
            Statement::ExportDefaultDeclaration(d) => {
                if matches!(
                    d.declaration,
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
                ) {
                    continue;
                }
                list.has_default = true;
                list.default_local = match &d.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        f.id.as_ref().map(|i| i.name.to_string())
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        c.id.as_ref().map(|i| i.name.to_string())
                    }
                    ExportDefaultDeclarationKind::Identifier(i) => Some(i.name.to_string()),
                    _ => None,
                };
                list.names.push("default".into());
            }
            Statement::TSExportAssignment(_) => list.export_assignment = true,
            _ => {}
        }
    }
    list
}
