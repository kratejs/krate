//! Module linking: import bindings read the exports of linked modules.
//!
//! A module's exports are scanned from its AST once. Reading an import
//! binding resolves the export it names in the linked module and reads it
//! there, as that module's code: its own bindings, lazily resolved
//! constants and pre-bound values. An export that cannot be resolved (a
//! package, an unlinked file, a cycle still being resolved) reads as
//! unknown, never as a wrong value.

use rustc_hash::FxHashSet;
use std::rc::Rc;

use oxc_ast::AstKind;
use oxc_ast::ast::{
    BindingPattern, Class, Declaration, ExportDefaultDeclarationKind, Expression, Function,
    ModuleExportName, Program, Statement,
};
use oxc_syntax::symbol::SymbolId;

use super::lazy::holds_state;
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
            Declaration::TSNamespaceDeclaration(n) => {
                if let Some(sym) = n.id.symbol_id.get() {
                    self.names
                        .push((n.id.name.as_str(), ExportTarget::Local(sym)));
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum Binding {
    Local(SymbolId),
    Default,
    Namespace,
}

type Cell = (ModuleId, Binding);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resolution {
    Found(Cell),
    Missing,
    Ambiguous,
    Unknown,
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

    fn dependencies(&self, m: ModuleId) -> Vec<usize> {
        let rec = self.module_rec(m);
        let nodes = rec.semantic.nodes();
        if nodes.is_empty() {
            return vec![];
        }
        nodes
            .program()
            .body
            .iter()
            .filter_map(|stmt| {
                let spec = match stmt {
                    Statement::ImportDeclaration(d) if !d.import_kind.is_type() => &d.source,
                    Statement::ExportFromDeclaration(d) if !d.export_kind.is_type() => &d.source,
                    Statement::ExportAllDeclaration(d) if !d.export_kind.is_type() => &d.source,
                    _ => return None,
                };
                Some(rec.links.get(spec.value.as_str()?)?.index())
            })
            .collect()
    }

    fn imported(&self, m: ModuleId, sym: SymbolId) -> Option<(ModuleId, Option<&'a str>)> {
        let sem = self.module_rec(m).semantic;
        let nodes = sem.nodes();
        let decl = sem.scoping().symbol_declaration(sym);
        let name = match nodes.kind(decl) {
            AstKind::ImportSpecifier(s) if !s.import_kind.is_type() => {
                Some(export_name(&s.imported)?)
            }
            AstKind::ImportDefaultSpecifier(_) => Some("default"),
            AstKind::ImportNamespaceSpecifier(_) => None,
            _ => return None,
        };
        let spec = nodes.ancestor_kinds(decl).find_map(|k| match k {
            AstKind::ImportDeclaration(d) if !d.import_kind.is_type() => d.source.value.as_str(),
            _ => None,
        })?;
        Some((*self.module_rec(m).links.get(spec)?, name))
    }

    fn resolve(
        &mut self,
        m: ModuleId,
        name: Option<&'a str>,
        seen: &mut FxHashSet<(ModuleId, &'a str)>,
    ) -> Resolution {
        use Resolution::*;
        // Depth-first ResolveExport without using the native stack. Named
        // forwarding follows a single edge. Star exports contribute all
        // matching cells, and two paths to the same cell are unambiguous.
        let mut pending = vec![(Some(m), name)];
        let mut result = Missing;
        while let Some((module, name)) = pending.pop() {
            let Some(m) = module else { return Unknown };
            let cell = if let Some(name) = name {
                if !seen.insert((m, name)) {
                    continue;
                }
                let exports = self.exports_of(m);
                match exports.get(name) {
                    Some(ExportTarget::Local(sym)) => {
                        if let Some((to, n)) = self.imported(m, sym) {
                            pending.push((Some(to), n));
                            continue;
                        }
                        (m, Binding::Local(sym))
                    }
                    Some(ExportTarget::Reexport { source, name }) => {
                        pending.push((self.module_rec(m).links.get(source).copied(), name));
                        continue;
                    }
                    Some(_) => (m, Binding::Default),
                    None if name == "default" => continue,
                    None => {
                        let links = &self.module_rec(m).links;
                        for star in exports.stars.iter().rev() {
                            pending.push((links.get(*star).copied(), Some(name)));
                        }
                        continue;
                    }
                }
            } else {
                (m, Binding::Namespace)
            };
            if result != Missing && result != Found(cell) {
                return Ambiguous;
            }
            result = Found(cell);
        }
        result
    }

    fn names(&mut self, m: ModuleId) -> Option<Vec<&'a str>> {
        let mut pending = vec![m];
        let mut seen = FxHashSet::default();
        let mut names = vec![];
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let exports = self.exports_of(id);
            names.extend(exports.own_names().filter(|n| id == m || *n != "default"));
            for star in &exports.stars {
                pending.push(*self.module_rec(id).links.get(*star)?);
            }
        }
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        names.dedup();
        Some(names)
    }

    /// Validate imports before evaluating any initializer. Unsafe consumers
    /// invalidate the original cell, including through namespace aliases.
    pub fn instantiate(&mut self) -> Result<Vec<usize>, String> {
        let dependencies: Vec<_> = (0..self.modules.len())
            .map(|i| self.dependencies(ModuleId(i as u32)))
            .collect();
        let mut reverse = vec![vec![]; dependencies.len()];
        for (i, deps) in dependencies.iter().enumerate() {
            for &d in deps {
                reverse[d].push(i);
            }
        }
        let mut order = vec![];
        let mut visited = vec![false; dependencies.len()];
        for root in 0..dependencies.len() {
            if visited[root] {
                continue;
            }
            let mut stack = vec![(root, 0)];
            visited[root] = true;
            while let Some((id, index)) = stack.last_mut() {
                let id = *id;
                if let Some(&next) = dependencies[id].get(*index) {
                    *index += 1;
                    if !visited[next] {
                        visited[next] = true;
                        stack.push((next, 0));
                    }
                } else {
                    order.push(id);
                    stack.pop();
                }
            }
        }
        // The transpose in reverse finish order gives exactly the cycles.
        visited.fill(false);
        for &root in order.iter().rev() {
            if visited[root] {
                continue;
            }
            let mut group = vec![root];
            visited[root] = true;
            let mut cursor = 0;
            while cursor < group.len() {
                for &next in &reverse[group[cursor]] {
                    if !visited[next] {
                        visited[next] = true;
                        group.push(next);
                    }
                }
                cursor += 1;
            }
            let cyclic = group.len() > 1 || dependencies[root].contains(&root);
            for id in group {
                self.modules[id].cyclic = cyclic;
            }
        }
        self.find_imported_later(&order);
        // Imported functions that leave their arguments alone, so passing
        // module data to them keeps it foldable.
        self.arg_keeping_imports.clear();
        for &i in &order {
            let m = ModuleId(i as u32);
            let semantic = self.module_rec(m).semantic;
            if semantic.nodes().is_empty() {
                continue;
            }
            for sym in semantic.scoping().symbol_ids() {
                let Some((to, name)) = self.imported(m, sym) else {
                    continue;
                };
                if let Resolution::Found((fm, Binding::Local(f))) =
                    self.resolve(to, name, &mut FxHashSet::default())
                    && !self.module_rec(fm).semantic.nodes().is_empty()
                    && self.in_module(fm, |ev| ev.function_keeps_args(f))
                {
                    self.arg_keeping_imports.insert((m, sym));
                }
            }
        }
        for i in 0..self.modules.len() {
            let m = ModuleId(i as u32);
            let semantic = self.module_rec(m).semantic;
            if semantic.nodes().is_empty() {
                continue;
            }
            for &(name, target) in &self.exports_of(m).names {
                let ExportTarget::Reexport {
                    source,
                    name: Some(imported),
                } = target
                else {
                    continue;
                };
                // A direct forwarding chain can only be ambiguous at its
                // far end. Each module is checked here, so avoid re-walking
                // every suffix of the chain.
                if let Some(&to) = self.module_rec(m).links.get(source)
                    && matches!(
                        self.exports_of(to).get(imported),
                        Some(ExportTarget::Reexport { .. })
                    )
                {
                    continue;
                }
                if self.resolve(m, Some(name), &mut FxHashSet::default()) == Resolution::Ambiguous {
                    return Err(format!("ambiguous export {name}"));
                }
            }
            for sym in semantic.scoping().symbol_ids() {
                let Some((to, name)) = self.imported(m, sym) else {
                    continue;
                };
                let cell = match self.resolve(to, name, &mut FxHashSet::default()) {
                    Resolution::Ambiguous => {
                        return Err(format!("ambiguous export {}", name.unwrap_or_default()));
                    }
                    Resolution::Found(cell) => cell,
                    _ => continue,
                };
                if !self.in_module(m, |ev| ev.aliases_safe(sym)) {
                    let kept = self.in_module(m, |ev| ev.aliases_kept(sym));
                    self.invalidate(cell, !kept);
                }
            }
        }
        self.instantiated = true;
        Ok(order)
    }

    /// Records which symbols other modules import, and whether they use them
    /// only after the first render: a function that draws on a canvas, called
    /// from onMount, writes to nothing the render reads.
    fn find_imported_later(&mut self, order: &[usize]) {
        let mut importers: Vec<Vec<(SymbolId, ModuleId, SymbolId)>> =
            vec![Vec::new(); self.modules.len()];
        for i in 0..self.modules.len() {
            let m = ModuleId(i as u32);
            let semantic = self.module_rec(m).semantic;
            if semantic.nodes().is_empty() {
                continue;
            }
            for sym in semantic.scoping().symbol_ids() {
                let Some((to, name)) = self.imported(m, sym) else {
                    continue;
                };
                let Resolution::Found(cell) = self.resolve(to, name, &mut FxHashSet::default())
                else {
                    continue;
                };
                match cell {
                    (t, Binding::Local(s)) => importers[t.index()].push((s, m, sym)),
                    // Any export can be read off a namespace.
                    (t, Binding::Namespace) => {
                        for name in self.names(t).unwrap_or_default() {
                            if let Resolution::Found((t, Binding::Local(s))) =
                                self.resolve(t, Some(name), &mut FxHashSet::default())
                            {
                                self.module_rec_mut(t).imported_later.insert(s, false);
                            }
                        }
                    }
                    (_, Binding::Default) => (),
                }
            }
        }
        // Importers come first, so what is known of them is final. Modules
        // that import each other have no such order.
        for &t in order.iter().rev() {
            let cyclic = self.modules[t].cyclic;
            for &(s, m, sym) in &importers[t] {
                let later = !cyclic && self.in_module(m, |ev| ev.used_only_later(sym));
                let known = self.modules[t].imported_later.entry(s).or_insert(true);
                *known &= later;
            }
        }
    }

    /// `written`: it is, or may be; else a method of it is called that would
    /// change a collection.
    fn invalidate(&mut self, cell: Cell, written: bool) {
        let mut work = vec![cell];
        while let Some((m, b)) = work.pop() {
            // A constant primitive literal can be passed anywhere: it holds
            // and aliases nothing.
            let sem = self.module_rec(m).semantic;
            if !sem.nodes().is_empty() && is_literal_const(sem, b) {
                continue;
            }
            let known = self.module_rec_mut(m).unsafe_exports.insert(b, written);
            if known.is_some_and(|before| before || !written) {
                self.module_rec_mut(m)
                    .unsafe_exports
                    .insert(b, known == Some(true) || written);
                continue;
            }
            // An exported initializer may wrap or alias another import.
            // Conservatively follow its dependencies before folding them.
            if !sem.nodes().is_empty() {
                for sym in sem.scoping().symbol_ids() {
                    if let Some((to, name)) = self.imported(m, sym)
                        && let Resolution::Found(dep) =
                            self.resolve(to, name, &mut FxHashSet::default())
                    {
                        work.push(dep);
                    }
                }
            }
            if b == Binding::Namespace {
                for name in self.names(m).unwrap_or_default() {
                    if let Resolution::Found(c) =
                        self.resolve(m, Some(name), &mut FxHashSet::default())
                    {
                        work.push(c);
                    }
                }
            }
        }
    }

    pub(crate) fn read_import(&mut self, sym: SymbolId) -> Option<R<'a>> {
        if !self.instantiated && self.instantiate().is_err() {
            return Some(Ok(Value::Unknown));
        }
        let (to, name) = self.imported(self.cur, sym)?;
        let Resolution::Found(cell) = self.resolve(to, name, &mut FxHashSet::default()) else {
            return Some(Ok(Value::Unknown));
        };
        Some(self.read_cell(cell))
    }

    fn read_cell(&mut self, (m, b): Cell) -> R<'a> {
        if let Some(v) = self.module_rec(m).cells.get(&b) {
            return Ok(v.clone());
        }
        if self.module_rec(m).cyclic && b != Binding::Namespace {
            return Ok(Value::Unknown);
        }
        if !matches!(b, Binding::Local(_)) {
            self.module_rec_mut(m).cells.insert(b, Value::Unknown);
        }
        let result = self.in_module(m, |ev| {
            let env = ev.root_env();
            match b {
                Binding::Namespace => ev.namespace_object(),
                Binding::Local(s) => ev.read_symbol(s, &env),
                Binding::Default => match ev.exports_of(m).get("default") {
                    Some(ExportTarget::Expr(e)) => ev.eval_named(e, &env, "default".into()),
                    Some(ExportTarget::Function(f)) => {
                        Ok(ev.make_closure(FuncNode::Function(f), &env, Some("default".into())))
                    }
                    Some(ExportTarget::Class(c)) => ev.eval_class(c, &env, Some("default".into())),
                    _ => Ok(Value::Unknown),
                },
            }
        });
        let value = result.unwrap_or(Value::Unknown);
        let value = match self.module_rec(m).unsafe_exports.get(&b) {
            Some(written) if !value.is_primitive() && (*written || !holds_state(&value)) => {
                Value::Unknown
            }
            _ => value,
        };
        self.module_rec_mut(m).cells.insert(b, value.clone());
        Ok(value)
    }

    fn namespace_object(&mut self) -> R<'a> {
        let Some(names) = self.names(self.cur) else {
            return Ok(Value::Unknown);
        };
        let mut entries = Vec::new();
        for name in names {
            match self.resolve(self.cur, Some(name), &mut FxHashSet::default()) {
                Resolution::Found(cell) => entries.push((name.to_owned(), self.read_cell(cell)?)),
                Resolution::Unknown => return Ok(Value::Unknown),
                _ => (),
            }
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

/// True when `b` is a `const` whose initializer is a primitive literal
/// (`export const MODE = "x"`): its value aliases nothing.
fn is_literal_const(sem: &oxc_semantic::Semantic<'_>, b: Binding) -> bool {
    let Binding::Local(sym) = b else {
        return false;
    };
    let scoping = sem.scoping();
    if !scoping
        .symbol_flags(sym)
        .contains(oxc_syntax::symbol::SymbolFlags::ConstVariable)
    {
        return false;
    }
    let AstKind::VariableDeclarator(d) = sem.nodes().kind(scoping.symbol_declaration(sym)) else {
        return false;
    };
    let mut init = d.init.as_ref();
    while let Some(Expression::TSAsExpression(e)) = init {
        init = Some(&e.expression);
    }
    match init {
        Some(
            Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_),
        ) => true,
        Some(Expression::TemplateLiteral(t)) => t.expressions.is_empty(),
        Some(Expression::UnaryExpression(u)) => {
            matches!(u.argument, Expression::NumericLiteral(_))
        }
        _ => false,
    }
}
