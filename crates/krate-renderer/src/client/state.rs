//! What creates state. A component runs once, so a call that creates a
//! signal, a memo or a resource runs once too: its initial value is read at
//! mount and what it made lives as long as the component. This finds those
//! calls: the runtime's own functions, and the functions of the project that
//! call one of them.

use oxc_allocator::TakeIn;
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, VisitMut, walk};
use oxc_semantic::{NodeId, Scoping, Semantic, SemanticBuilder};
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::api::{ApiImports, is_component_name, is_hook_name};
use super::lower::{Bind, Lower};

/// What a call creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Creates {
    /// State with an initial value.
    State,
    /// What follows the functions it is given: a memo, an external store.
    Memo,
    /// `createResource(source, fetcher)`.
    Resource,
    /// An effect or a lifecycle callback.
    Effect,
    /// What a project function that creates one of these returns.
    Function,
}

impl Creates {
    /// What an export of @krate/runtime creates.
    pub fn runtime(name: &str) -> Option<Creates> {
        Some(match name {
            "createSignal" | "createReducer" => Creates::State,
            "createMemo"
            | "createMemoDeps"
            | "createCallbackDeps"
            | "createDeferredValue"
            | "createExternalStore"
            | "createEffectEvent" => Creates::Memo,
            "createResource" => Creates::Resource,
            "onMount" | "onCleanup" | "createEffect" | "createRenderEffect"
            | "createEffectDeps" => Creates::Effect,
            _ => return None,
        })
    }

    /// What an export of another Krate package creates.
    pub fn package(source: &str, name: &str) -> Option<Creates> {
        matches!(
            (source, name),
            ("@krate/motion", "useMotionValue" | "useSpring")
        )
        .then_some(Creates::State)
    }
}

/// The imports and functions of a module that create state.
#[derive(Debug, Default)]
pub struct Creators {
    functions: FxHashSet<SymbolId>,
}

/// Functions that call a function argument before they return.
fn runs_now(callee: &Expression<'_>) -> bool {
    match callee.without_parentheses() {
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
        Expression::Identifier(id) => matches!(id.name.as_str(), "untrack" | "createRoot"),
        Expression::StaticMemberExpression(m) => matches!(
            m.property.name.as_str(),
            "map" | "flatMap" | "forEach" | "from" | "reduce" | "filter"
        ),
        _ => false,
    }
}

impl Creators {
    /// Whether a function of the module creates state.
    pub fn has(&self, function: SymbolId) -> bool {
        self.functions.contains(&function)
    }

    /// `imported` holds the local names of functions other modules export
    /// that create state.
    pub fn collect(
        semantic: &Semantic<'_>,
        imports: &ApiImports,
        imported: impl Fn(&str) -> bool,
    ) -> Self {
        let scoping = semantic.scoping();
        let mut out = Creators::default();
        for sym in scoping.iter_bindings_in(scoping.root_scope_id()) {
            if scoping
                .symbol_flags(sym)
                .contains(oxc_syntax::symbol::SymbolFlags::Import)
                && imports.creates(sym).is_none()
                && imported(scoping.symbol_name(sym))
            {
                out.functions.insert(sym);
            }
        }
        // A function that returns markup is a part of a render: it runs
        // again with it.
        let markup: FxHashSet<SymbolId> = semantic
            .nodes()
            .iter()
            .filter(|n| matches!(n.kind(), AstKind::JSXElement(_) | AstKind::JSXFragment(_)))
            .filter_map(|n| owner(semantic, n.id()))
            .collect();
        // Who calls whom, by the function whose body makes the call.
        let mut callers: FxHashMap<SymbolId, Vec<SymbolId>> = FxHashMap::default();
        let mut queue: Vec<SymbolId> = out.functions.iter().copied().collect();
        for node in semantic.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else {
                continue;
            };
            let direct = imports.creator_of(scoping, &call.callee).is_some();
            let callee = match call.callee.without_parentheses() {
                Expression::Identifier(id) => id
                    .reference_id
                    .get()
                    .and_then(|r| scoping.get_reference(r).symbol_id()),
                _ => None,
            };
            if !direct && callee.is_none() {
                continue;
            }
            let Some(owner) = owner(semantic, node.id()).filter(|o| !markup.contains(o)) else {
                continue;
            };
            if direct {
                queue.push(owner);
            } else if let Some(callee) = callee {
                callers.entry(callee).or_default().push(owner);
            }
        }
        while let Some(sym) = queue.pop() {
            out.functions.insert(sym);
            for caller in callers.remove(&sym).unwrap_or_default() {
                queue.push(caller);
            }
        }
        out
    }

    /// What calling `callee` creates.
    pub fn of(
        &self,
        scoping: &Scoping,
        imports: &ApiImports,
        callee: &Expression<'_>,
    ) -> Option<Creates> {
        if let Some(c) = imports.creator_of(scoping, callee) {
            return Some(c);
        }
        let Expression::Identifier(id) = callee.without_parentheses() else {
            return None;
        };
        let sym = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        self.functions.contains(&sym).then_some(Creates::Function)
    }
}

/// How a function that creates state is named among the reactive names a
/// module exports or imports (see [`super::reactive_exports`]): `make()`,
/// next to a getter's plain name.
pub fn created_by(name: &str) -> String {
    format!("{name}()")
}

/// How a context is named among them: `<Ctx>`.
pub fn context_named(name: &str) -> String {
    format!("<{name}>")
}

/// Adds the exported contexts and functions of `program` that create state, and the ones
/// that do if a function they import does.
pub(super) fn exports(program: &Program<'_>, out: &mut super::scan::ReactiveExports) {
    // Everything that creates state is imported.
    if !program
        .body
        .iter()
        .any(|s| matches!(s, Statement::ImportDeclaration(_)))
    {
        return;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    let scoping = semantic.scoping();
    let imports = ApiImports::collect(program);
    let mut exported: Vec<(SymbolId, String)> = Vec::new();
    let add = |id: &BindingIdentifier<'_>, exported: &mut Vec<(SymbolId, String)>| {
        if let Some(sym) = id.symbol_id.get() {
            exported.push((sym, id.name.to_string()));
        }
    };
    for stmt in &program.body {
        match stmt {
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        add(id, &mut exported);
                    }
                }
                Declaration::VariableDeclaration(d) => {
                    for d in &d.declarations {
                        if let BindingPattern::BindingIdentifier(id) = &d.id {
                            add(id, &mut exported);
                        }
                    }
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(e) => {
                for s in &e.specifiers {
                    if let Some(sym) = scoping.get_root_binding(s.local.name().as_str().into()) {
                        exported.push((sym, s.exported.name().to_string()));
                    }
                }
            }
            _ => {}
        }
    }
    if exported.is_empty() {
        return;
    }
    let contexts = super::scan::context_bindings(program, &semantic, &imports);
    for (sym, name) in &exported {
        if contexts.contains(sym) {
            out.names.insert(context_named(name));
        }
    }
    let own = Creators::collect(&semantic, &imports, |_| false);
    exported.retain(|(sym, name)| {
        let creates = own.functions.contains(sym);
        if creates {
            out.names.insert(created_by(name));
        }
        !creates
    });
    for stmt in &program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        let source = d.source.value.as_str().unwrap_or("");
        if exported.is_empty() || d.import_kind.is_type() || super::api::is_api_source(source) {
            continue;
        }
        for spec in d.specifiers.iter().flatten() {
            let ImportDeclarationSpecifier::ImportSpecifier(s) = spec else {
                continue;
            };
            let name = s.local.name.as_str();
            let through = Creators::collect(&semantic, &imports, |n| n == name);
            for (sym, export) in &exported {
                // The import itself, exported again, is a re-export.
                if through.functions.contains(sym) && s.local.symbol_id.get() != Some(*sym) {
                    out.calls.push((
                        export.clone(),
                        source.to_owned(),
                        s.imported.name().to_string(),
                    ));
                }
            }
        }
    }
}

/// The named plain function that evaluates `node`: components and
/// hooks are lowered on their own, and a callback runs later unless its
/// caller calls it at once.
fn owner(semantic: &Semantic<'_>, node: NodeId) -> Option<SymbolId> {
    let nodes = semantic.nodes();
    let mut at = node;
    loop {
        let parent = nodes.parent_id(at);
        if parent == at {
            return None;
        }
        at = parent;
        let id = match nodes.kind(at) {
            AstKind::Function(f) if f.r#async || f.generator => return None,
            AstKind::ArrowFunctionExpression(a) if a.r#async => return None,
            AstKind::Function(f) if f.is_declaration() => f.id.as_ref(),
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                let mut up = nodes.parent_id(at);
                while matches!(nodes.kind(up), AstKind::ParenthesizedExpression(_)) {
                    up = nodes.parent_id(up);
                }
                match nodes.kind(up) {
                    AstKind::CallExpression(c) if runs_now(&c.callee) => continue,
                    AstKind::VariableDeclarator(d) => match &d.id {
                        BindingPattern::BindingIdentifier(id) => Some(&**id),
                        _ => None,
                    },
                    _ => None,
                }
            }
            _ => continue,
        }?;
        let name = id.name.as_str();
        if is_component_name(name) || is_hook_name(name) {
            return None;
        }
        return id.symbol_id.get();
    }
}

impl<'a> Lower<'a, '_> {
    /// Lowers code of a component that runs again when what it reads
    /// changes: state it creates is kept from the first run.
    pub(super) fn runs_again<T>(&mut self, lower: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.reruns, true);
        let v = lower(self);
        self.reruns = outer;
        v
    }

    /// Lowers code within it that does not, or where each run creates its
    /// own.
    pub(super) fn runs_once<T>(&mut self, lower: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.reruns, false);
        let v = lower(self);
        self.reruns = outer;
        v
    }

    /// What calling `callee` creates.
    pub(super) fn creates(&self, callee: &Expression<'a>) -> Option<Creates> {
        self.creators.of(self.scoping, self.imports, callee)
    }

    /// What a declaration's value creates when it is state as a whole: the
    /// result of a creating call or a part of it (`createSignal(a)[0]`), or
    /// a list a callback creates (`names.map((n) => createSignal(n))`).
    pub(super) fn creates_state(&self, init: &Expression<'a>) -> Option<Creates> {
        let mut e = init.without_parentheses();
        loop {
            e = match e {
                Expression::StaticMemberExpression(m) => m.object.without_parentheses(),
                Expression::ComputedMemberExpression(m) => m.object.without_parentheses(),
                _ => break,
            };
        }
        let Expression::CallExpression(c) = e else {
            return None;
        };
        match self.creates(&c.callee) {
            // Made again when the function it is given is another one.
            Some(Creates::Memo) => c
                .arguments
                .iter()
                .filter_map(|a| a.as_expression())
                .all(|a| is_function(a.without_parentheses()) || !self.is_dynamic(a))
                .then_some(Creates::Memo),
            Some(creates) => Some(creates),
            None => {
                let mut f = CreatesNow {
                    lw: self,
                    found: false,
                };
                f.visit_call_expression(c);
                f.found.then_some(Creates::Function)
            }
        }
    }

    /// `createResource(props.id, load)` follows its source as
    /// `createResource(() => props.id, load)` does.
    pub(super) fn live_source(&mut self, init: &mut Expression<'a>) {
        let Expression::CallExpression(c) = init.without_parentheses_mut() else {
            return;
        };
        let Some(source) = c.arguments.first_mut().and_then(|a| a.as_expression_mut()) else {
            return;
        };
        if !is_function(source.without_parentheses()) && self.is_dynamic(source) {
            let value = source.take_in(&self.g);
            let init = self.cl("init");
            *source = self.thunk(self.g.call(init, vec![value]));
        }
    }

    /// Reads of the names `pat` binds, and of their properties, can change.
    pub(super) fn bind_live(&mut self, pat: &BindingPattern<'a>) {
        for id in pat.get_binding_identifiers() {
            if let Some(sym) = id.symbol_id.get() {
                self.binds.insert(sym, Bind::Source);
            }
        }
    }

    /// State created where the component runs code again (after an early
    /// return, inside a derived value): made on the first run, kept with the
    /// component. What follows its functions is made again instead, and so
    /// is what a project function returns unless a declaration names it.
    pub(super) fn keep_state(&mut self, e: &mut Expression<'a>, declared: bool) -> bool {
        if !self.reruns || self.fn_depth_in_render > 0 || self.nested_ids.is_none() {
            return false;
        }
        let creates = if declared {
            self.creates_state(e)
        } else if let Expression::CallExpression(c) = &*e {
            self.creates(&c.callee)
        } else {
            None
        };
        match creates {
            Some(Creates::State | Creates::Resource) => {}
            Some(Creates::Function) if declared => {}
            _ => return false,
        }
        let mut value = self.take(e);
        self.runs_once(|lw| lw.visit_expression(&mut value));
        let kept = self.fresh("kept");
        let keep = self.cl("keep");
        let decl = self.g.const_decl(kept.as_str(), self.g.call(keep, vec![]));
        self.nested_ids.as_mut().expect("render body").push(decl);
        *e = self
            .g
            .call(self.g.id(kept.as_str()), vec![self.thunk(value)]);
        true
    }
}

fn is_function(e: &Expression<'_>) -> bool {
    matches!(
        e,
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
}

/// Whether a callback that runs now creates state.
struct CreatesNow<'l, 'a, 's> {
    lw: &'l Lower<'a, 's>,
    found: bool,
}

impl<'a> Visit<'a> for CreatesNow<'_, 'a, '_> {
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if self.lw.creates(&c.callee).is_some() {
            self.found = true;
            return;
        }
        self.visit_expression(&c.callee);
        let now = runs_now(&c.callee);
        for a in c.arguments.iter().filter_map(|a| a.as_expression()) {
            match a.without_parentheses() {
                Expression::ArrowFunctionExpression(f) if now => {
                    walk::walk_arrow_function_body(self, &f.body)
                }
                Expression::FunctionExpression(f) if now => {
                    if let Some(b) = &f.body {
                        walk::walk_function_body(self, b);
                    }
                }
                // `items.map(createCell)`
                e @ Expression::Identifier(_) if now && self.lw.creates(e).is_some() => {
                    self.found = true
                }
                // Created beside the call: kept on its own.
                _ => {}
            }
        }
    }
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
}
