//! Finds the render functions of a module (components and custom hooks)
//! and the module-level bindings that can change after load.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, Semantic};
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::api::{Api, ApiImports, is_component_name, is_hook_name};
use super::hook_exports::needed_arguments;

/// What kind of render function a function is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderKind {
    /// A function component: `(props) => markup`.
    Component,
    /// A `forwardRef` render function: `(props, ref) => markup`.
    ForwardRef,
    /// A custom hook.
    Hook,
}

/// The render functions of a module, by the start offset of the function.
#[derive(Debug, Default)]
pub struct RenderFns {
    /// JSX evaluated during module initialization, before hydration starts.
    pub module_elements: FxHashSet<u32>,
    pub foreign_metadata: FxHashSet<u32>,
    pub id_sites: FxHashMap<u32, String>,
    pub by_start: FxHashMap<u32, RenderKind>,
    /// Class components, by the start offset of the class.
    pub classes: FxHashMap<u32, bool>,
    /// Hook functions declared in the module, by symbol.
    pub hooks: FxHashSet<SymbolId>,
    /// The arguments they need (see [`needed_arguments`]).
    pub hook_arguments: FxHashMap<SymbolId, usize>,
    /// Bindings declared with `let` or `var` (a `ref={el}` assigns them).
    pub mutable_locals: FxHashSet<SymbolId>,
}

pub fn scan<'a>(program: &Program<'a>, semantic: &Semantic<'a>, imports: &ApiImports) -> RenderFns {
    let scoping = semantic.scoping();
    let mut out = RenderFns::default();
    let mut s = Scan {
        scoping,
        imports,
        out: &mut out,
    };
    s.visit_program(program);
    out
}

struct Scan<'s> {
    scoping: &'s Scoping,
    imports: &'s ApiImports,
    out: &'s mut RenderFns,
}

impl<'a> Scan<'_> {
    fn mark_function(&mut self, f: &Function<'a>, name: Option<&str>, default_export: bool) {
        let Some(body) = &f.body else { return };
        // An async (server) component renders on the server only; in a
        // module the browser loads it stays a plain function.
        if f.r#async {
            return;
        }
        if let Some(kind) = self.kind_of(name, default_export, &f.params, |v| {
            v.visit_function_body(body)
        }) {
            self.out.by_start.insert(f.span.start, kind);
            if kind == RenderKind::Hook
                && let Some(id) = &f.id
                && let Some(sym) = id.symbol_id.get()
            {
                self.out.hooks.insert(sym);
                self.out
                    .hook_arguments
                    .insert(sym, needed_arguments(&f.params));
            }
        }
    }

    fn kind_of(
        &self,
        name: Option<&str>,
        default_export: bool,
        _params: &FormalParameters<'a>,
        visit: impl FnOnce(&mut Contents<'_>),
    ) -> Option<RenderKind> {
        let mut c = Contents {
            scoping: self.scoping,
            imports: self.imports,
            jsx: false,
            hooks: false,
            depth: 0,
        };
        visit(&mut c);
        match name {
            Some(n) if is_hook_name(n) => Some(RenderKind::Hook),
            Some(n) if is_component_name(n) && (c.jsx || c.hooks) => Some(RenderKind::Component),
            None if default_export && (c.jsx || c.hooks) => Some(RenderKind::Component),
            _ => None,
        }
    }

    /// A component wrapped in `memo`/`forwardRef` calls.
    fn mark_wrapped(&mut self, e: &Expression<'a>, name: Option<&str>, forward: bool) {
        match e.without_parentheses() {
            Expression::CallExpression(c) => {
                let api = self.imports.api_of(self.scoping, &c.callee);
                if !matches!(api, Some(Api::Memo | Api::ForwardRef)) {
                    return;
                }
                if let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) {
                    self.mark_wrapped(arg, name, forward || api == Some(Api::ForwardRef));
                }
            }
            Expression::ArrowFunctionExpression(a) if !a.r#async => {
                let kind = if forward {
                    Some(RenderKind::ForwardRef)
                } else {
                    self.kind_of(name, false, &a.params, |v| {
                        v.visit_arrow_function_body(&a.body)
                    })
                    // Only a component is memoized, whatever it returns.
                    .or(Some(RenderKind::Component))
                };
                if let Some(k) = kind {
                    self.out.by_start.insert(a.span.start, k);
                }
            }
            Expression::FunctionExpression(f) => {
                if forward {
                    self.out
                        .by_start
                        .insert(f.span.start, RenderKind::ForwardRef);
                } else {
                    let n = f.id.as_ref().map(|i| i.name.as_str()).or(name);
                    self.mark_function(f, n, false);
                    if !f.r#async {
                        let start = f.span.start;
                        self.out
                            .by_start
                            .entry(start)
                            .or_insert(RenderKind::Component);
                    }
                }
            }
            _ => {}
        }
    }

    fn mark_class(&mut self, c: &Class<'a>) {
        let Some(sup) = c.heritage.as_ref().map(|h| &h.expression) else {
            return;
        };
        let api = self.imports.api_of(self.scoping, sup);
        if let Some(a @ (Api::Component | Api::PureComponent)) = api {
            self.out
                .classes
                .insert(c.span.start, a == Api::PureComponent);
        }
    }
}

impl<'a> Visit<'a> for Scan<'_> {
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        // Declarations, and named function expressions (a component a
        // higher-order function returns).
        if !self.out.by_start.contains_key(&f.span.start) {
            let name = f.id.as_ref().map(|i| i.name.as_str());
            if f.is_declaration() || name.is_some() {
                self.mark_function(f, name, false);
            }
        }
        walk::walk_function(self, f, flags);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        match &it.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                let name = f.id.as_ref().map(|i| i.name.as_str());
                self.mark_function(
                    f,
                    name.filter(|n| is_component_name(n) || is_hook_name(n)),
                    true,
                );
                if name.is_none() {
                    self.mark_function(f, None, true);
                }
            }
            ExportDefaultDeclarationKind::ArrowFunctionExpression(a) if !a.r#async => {
                if let Some(k) = self.kind_of(None, true, &a.params, |v| {
                    v.visit_arrow_function_body(&a.body)
                }) {
                    self.out.by_start.insert(a.span.start, k);
                }
            }
            ExportDefaultDeclarationKind::CallExpression(_) => {
                if let Some(e) = it.declaration.as_expression() {
                    self.mark_wrapped(e, Some("Default"), false);
                }
            }
            _ => {}
        }
        walk::walk_export_default_declaration(self, it);
    }

    fn visit_variable_declaration(&mut self, d: &VariableDeclaration<'a>) {
        if d.kind != VariableDeclarationKind::Const {
            for decl in &d.declarations {
                if let BindingPattern::BindingIdentifier(id) = &decl.id
                    && let Some(sym) = id.symbol_id.get()
                {
                    self.out.mutable_locals.insert(sym);
                }
            }
        }
        walk::walk_variable_declaration(self, d);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
            let name = id.name.as_str();
            match init.without_parentheses() {
                Expression::ArrowFunctionExpression(a) if !a.r#async => {
                    if let Some(k) = self.kind_of(Some(name), false, &a.params, |v| {
                        v.visit_arrow_function_body(&a.body)
                    }) {
                        self.out.by_start.insert(a.span.start, k);
                        if k == RenderKind::Hook
                            && let Some(sym) = id.symbol_id.get()
                        {
                            self.out.hooks.insert(sym);
                            self.out
                                .hook_arguments
                                .insert(sym, needed_arguments(&a.params));
                        }
                    }
                }
                Expression::FunctionExpression(f) => {
                    self.mark_function(f, Some(name), false);
                    if is_hook_name(name)
                        && let Some(sym) = id.symbol_id.get()
                    {
                        self.out.hooks.insert(sym);
                        self.out
                            .hook_arguments
                            .insert(sym, needed_arguments(&f.params));
                    }
                }
                Expression::CallExpression(_) => self.mark_wrapped(init, Some(name), false),
                _ => {}
            }
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        self.mark_class(c);
        walk::walk_class(self, c);
    }
}

/// The module's functions that may be components though they have neither
/// markup nor hooks: `({ n }) => `text ${n}``, or one that returns its
/// children or nothing. Other code may call them, so they stay as they are.
pub fn plain_components(program: &Program<'_>, fns: &RenderFns) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |name: &str, start: u32, params: &FormalParameters<'_>| {
        if is_component_name(name)
            && !fns.by_start.contains_key(&start)
            && params.items.len() <= 1
            && params.rest.is_none()
        {
            out.push(name.to_owned());
        }
    };
    for stmt in &program.body {
        let vars = match stmt {
            Statement::VariableDeclaration(d) => d,
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(d) => d,
                Declaration::FunctionDeclaration(f) => {
                    plain_function(f, &mut add);
                    continue;
                }
                _ => continue,
            },
            Statement::FunctionDeclaration(f) => {
                plain_function(f, &mut add);
                continue;
            }
            Statement::ExportDefaultDeclaration(d) => {
                if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration {
                    plain_function(f, &mut add);
                }
                continue;
            }
            _ => continue,
        };
        if vars.kind != VariableDeclarationKind::Const || vars.declare {
            continue;
        }
        for d in &vars.declarations {
            let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else {
                continue;
            };
            match init.without_parentheses() {
                Expression::ArrowFunctionExpression(a) if !a.r#async => {
                    add(id.name.as_str(), a.span.start, &a.params);
                }
                Expression::FunctionExpression(f) if !f.r#async && !f.generator => {
                    add(id.name.as_str(), f.span.start, &f.params);
                }
                _ => {}
            }
        }
    }
    out
}

fn plain_function(f: &Function<'_>, add: &mut impl FnMut(&str, u32, &FormalParameters<'_>)) {
    if let (Some(id), Some(_)) = (&f.id, &f.body)
        && !f.r#async
        && !f.generator
    {
        add(id.name.as_str(), f.span.start, &f.params);
    }
}

/// Whether a function body renders markup or calls hooks (nested functions
/// excluded).
struct Contents<'s> {
    scoping: &'s Scoping,
    imports: &'s ApiImports,
    jsx: bool,
    hooks: bool,
    depth: u32,
}

impl<'a> Visit<'a> for Contents<'_> {
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
        self.jsx = true;
    }
    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
        self.jsx = true;
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if self.depth == 0 {
            if self
                .imports
                .api_of(self.scoping, &c.callee)
                .is_some_and(Api::is_hook)
            {
                self.hooks = true;
            }
            if let Expression::Identifier(id) = c.callee.without_parentheses()
                && is_hook_name(id.name.as_str())
            {
                self.hooks = true;
            }
        }
        walk::walk_call_expression(self, c);
    }
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, f, flags);
        self.depth -= 1;
    }
    fn visit_arrow_function_expression(&mut self, a: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, a);
        self.depth -= 1;
    }
}

/// Module-level `let`/`var` bindings that are assigned after their
/// declaration: a render that reads them must re-read them.
pub fn mutable_module_bindings(semantic: &Semantic<'_>) -> FxHashSet<SymbolId> {
    let scoping = semantic.scoping();
    let root = scoping.root_scope_id();
    let mut out = FxHashSet::default();
    for sym in scoping.iter_bindings_in(root) {
        if scoping.symbol_is_mutated(sym) {
            let decl = scoping.symbol_declaration(sym);
            if matches!(semantic.nodes().kind(decl), AstKind::VariableDeclarator(_)) {
                out.insert(sym);
            }
        }
    }
    out
}

/// Module-level `const X = createContext(...)` bindings.
pub fn context_bindings(
    program: &Program<'_>,
    semantic: &Semantic<'_>,
    imports: &ApiImports,
) -> FxHashSet<SymbolId> {
    let scoping = semantic.scoping();
    let mut out = FxHashSet::default();
    for stmt in &program.body {
        let decl = match stmt {
            Statement::VariableDeclaration(d) => d,
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(d) => d,
                _ => continue,
            },
            _ => continue,
        };
        for d in &decl.declarations {
            let (BindingPattern::BindingIdentifier(id), Some(Expression::CallExpression(c))) =
                (&d.id, d.init.as_ref().map(|e| e.without_parentheses()))
            else {
                continue;
            };
            if imports.api_of(scoping, &c.callee) == Some(Api::CreateContext)
                && let Some(sym) = id.symbol_id.get()
            {
                out.insert(sym);
            }
        }
    }
    out
}

/// Module-level functions, classes and objects, which are no contexts
/// whatever their properties are called.
pub fn plain_bindings(semantic: &Semantic<'_>, imports: &ApiImports) -> FxHashSet<SymbolId> {
    let scoping = semantic.scoping();
    scoping
        .iter_bindings_in(scoping.root_scope_id())
        .filter(|&sym| {
            if scoping.symbol_is_mutated(sym) {
                return false;
            }
            match semantic.nodes().kind(scoping.symbol_declaration(sym)) {
                AstKind::Function(_) | AstKind::Class(_) => true,
                AstKind::VariableDeclarator(d) => {
                    matches!(d.id, BindingPattern::BindingIdentifier(_))
                        && match d.init.as_ref().map(|e| e.without_parentheses()) {
                            Some(
                                Expression::ArrowFunctionExpression(_)
                                | Expression::FunctionExpression(_)
                                | Expression::ClassExpression(_)
                                | Expression::ObjectExpression(_),
                            ) => true,
                            Some(Expression::CallExpression(c)) => matches!(
                                imports.api_of(scoping, &c.callee),
                                Some(Api::Memo | Api::ForwardRef | Api::Lazy)
                            ),
                            _ => false,
                        }
                }
                _ => false,
            }
        })
        .collect()
}

/// The runtime functions whose module-level result is a getter that can
/// change: `createSignal`'s first element (with or without `persist`) and
/// `createMemo`/`krateDerived`.
fn reactive_init(program: &Program<'_>, init: &Expression<'_>) -> Option<bool> {
    let Expression::CallExpression(c) = init.without_parentheses() else {
        return None;
    };
    let Expression::Identifier(callee) = c.callee.without_parentheses() else {
        return None;
    };
    for stmt in &program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        if !d
            .source
            .value
            .as_str()
            .is_some_and(|s| s.starts_with("@krate/runtime"))
        {
            continue;
        }
        for spec in d.specifiers.iter().flatten() {
            if let oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(s) = spec
                && s.local.name == callee.name
            {
                return match s.imported.name().as_str() {
                    "createSignal" => Some(true),
                    "createMemo" | "krateDerived" => Some(false),
                    _ => None,
                };
            }
        }
    }
    None
}

/// Module-level getters of signals and memos (see [`reactive_init`]): a
/// call to one is a reactive read wherever it renders.
pub fn reactive_module_bindings(program: &Program<'_>) -> FxHashSet<SymbolId> {
    reactive_module_getters(program)
        .into_iter()
        .filter_map(|(_, sym)| sym)
        .collect()
}

/// A signal of the host code of an app, as the module that stands for the host
/// code has it: `const Count = __krateSig("src/lib/tasks.Count")`.
fn is_host_signal(init: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = init else {
        return false;
    };
    matches!(&call.callee, Expression::Identifier(id) if id.name == "__krateSig")
}

/// The module-level reactive getters: name and symbol.
fn reactive_module_getters<'p>(program: &'p Program<'_>) -> Vec<(&'p str, Option<SymbolId>)> {
    let mut out = Vec::new();
    for stmt in &program.body {
        let decl = match stmt {
            Statement::VariableDeclaration(d) => d,
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(d) => d,
                _ => continue,
            },
            _ => continue,
        };
        for d in &decl.declarations {
            let Some(init) = &d.init else { continue };
            let made = reactive_init(program, init);
            let made = made.or_else(|| is_host_signal(init).then_some(false));
            let id = match (made, &d.id) {
                (Some(true), BindingPattern::ArrayPattern(a)) => match a.elements.first() {
                    Some(ArrayPatternElement::BindingIdentifier(id)) => id,
                    _ => continue,
                },
                (Some(false), BindingPattern::BindingIdentifier(id)) => id,
                _ => continue,
            };
            out.push((id.name.as_str(), id.symbol_id.get()));
        }
    }
    out
}

/// The reactive getters and the state creating functions a module exports,
/// and the re-exports that may add more: `(specifier, Some([(imported, exported)]))` for a list,
/// `(specifier, None)` for `export *`.
#[derive(Debug, Default, Clone)]
pub struct ReactiveExports {
    /// Getters by name, functions that create state as `name()`, contexts
    /// as `<name>`.
    pub names: std::collections::BTreeSet<String>,
    pub reexports: Vec<Reexport>,
    /// Exported functions that call an imported one, which may create
    /// state: `(exported, specifier, imported)`.
    pub calls: Vec<(String, String, String)>,
}

/// A re-export: the specifier, and the `(imported, exported)` names it
/// lists (None for `export *`).
pub type Reexport = (String, Option<Vec<(String, String)>>);

/// [`ReactiveExports`] of a module's source; empty when it does not parse.
pub fn reactive_exports(path: &str, source: &str) -> ReactiveExports {
    let mut out = ReactiveExports::default();
    if !source.contains("@krate/runtime") && !source.contains("export") {
        return out;
    }
    krate_frontend::with_allocator(|alloc| {
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return out;
        }
        let program = &ret.program;
        let getters = reactive_module_getters(program);
        super::state::exports(program, &mut out);
        for stmt in &program.body {
            match stmt {
                Statement::ExportDeclaration(e) => {
                    if let Declaration::VariableDeclaration(d) = &e.declaration {
                        for decl in &d.declarations {
                            for id in decl.id.get_binding_identifiers() {
                                if getters.iter().any(|(n, _)| *n == id.name.as_str()) {
                                    out.names.insert(id.name.to_string());
                                }
                            }
                        }
                    }
                }
                Statement::ExportNamedDeclaration(e) => {
                    for s in &e.specifiers {
                        let local = s.local.name();
                        if getters.iter().any(|(n, _)| *n == local.as_str()) {
                            out.names.insert(s.exported.name().to_string());
                        } else if let Some((spec, imported)) = imported_as(program, local.as_str())
                        {
                            out.reexports.push((
                                spec,
                                Some(vec![(imported, s.exported.name().to_string())]),
                            ));
                        }
                    }
                }
                Statement::ExportFromDeclaration(e) => {
                    let list = e
                        .specifiers
                        .iter()
                        .map(|s| (s.local.name().to_string(), s.exported.name().to_string()))
                        .collect();
                    out.reexports
                        .push((e.source.value.as_str().unwrap_or("").to_owned(), Some(list)));
                }
                Statement::ExportAllDeclaration(e) if e.exported.is_none() => {
                    out.reexports
                        .push((e.source.value.as_str().unwrap_or("").to_owned(), None));
                }
                _ => {}
            }
        }
        out
    })
}

/// The specifier and imported name of a local import binding.
fn imported_as(program: &Program<'_>, local: &str) -> Option<(String, String)> {
    for stmt in &program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        for spec in d.specifiers.iter().flatten() {
            if let oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(s) = spec
                && s.local.name == local
            {
                return Some((
                    d.source.value.as_str().unwrap_or("").to_owned(),
                    s.imported.name().to_string(),
                ));
            }
        }
    }
    None
}
