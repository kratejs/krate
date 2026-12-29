//! Lowering: the page's components, run at build time, into IR.
//!
//! The entry component is called with the evaluator, with React and Krate
//! APIs bound to host functions (see [`host`]). What it returns is a lazy
//! JSX value; lowering walks it, evaluating attributes and children in the
//! scope the JSX was created in, and calls every component it meets the
//! same way. In parallel, the reactivity analysis says which expressions
//! read state: those become regions with their dependencies resolved to the
//! cells of the instances on the lowering stack; the rest is folded.
//!
//! A component the evaluator cannot run (it calls an unknown import while
//! rendering, say) is lowered from its return expression with its params
//! bound, and whatever is still unknown becomes a region with an unknown
//! initial value.

mod attrs;
mod builtins;
mod class;
mod host;
mod jsx;
mod lazy;
mod tree;

use std::cell::RefCell;
use std::rc::Rc;

use krate_eval::{Evaluator, Value};
use oxc_allocator::Allocator;
use oxc_ast::ast::{AssignmentTarget, BindingPattern, Class, Expression, PropertyKey, Statement};
use oxc_span::{GetSpan, Span};

use crate::IrContext;
use crate::analysis::{Api, ComponentId, DepAtom, FunctionRef, Imported, Library, Tier};
use crate::ir::*;
use crate::module::Module;
use crate::modules::{Link, ModuleSet};

use host::{ApiFn, NAMESPACE_APIS, Shared};
pub use host::{CssScopeUse, PARAM_PLACEHOLDER, PageRoute, RouteParam, layout_takes_params};
pub(crate) use host::{HostState, Special};

/// The decline reason of a setter called while rendering.
pub(crate) const RENDER_UPDATE: &str = "state update during render";

/// Why a page could not be compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileError {
    Link(String),
    /// The module has no default-exported (or single exported) component.
    NoEntry {
        path: String,
    },
}

/// What a page or layout module renders.
#[derive(Clone, Copy)]
enum Entry<'a> {
    Function(ComponentId),
    Class(&'a Class<'a>),
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileError::Link(message) => f.write_str(message),
            CompileError::NoEntry { path } => {
                write!(f, "{path}: no default-exported component to render")
            }
        }
    }
}

impl std::error::Error for CompileError {}

/// One instance on the lowering stack.
struct Frame<'a> {
    instance: InstanceId,
    module: usize,
    component: Option<ComponentId>,
    /// Concrete dependencies of each prop at the call site.
    props: Vec<(&'a str, Vec<CellId>)>,
    /// Dependencies of props that are not named (spreads).
    spread: Vec<CellId>,
}

/// Modules the embedder implements (`krate/content`): their imports are
/// bound to the values it builds, instead of being linked or unresolved.
/// Implementations live for one page, so they may record what the page
/// reads.
pub trait HostModules {
    /// Whether an import specifier names a host module.
    fn is_host_module(&self, specifier: &str) -> bool;

    /// The value of an export of a host module (`"default"` and `"*"` for
    /// default and namespace imports), or None when it has no such export.
    fn export<'a>(
        &self,
        specifier: &str,
        name: &str,
        ev: &mut Evaluator<'a, '_>,
    ) -> Option<Value<'a>>;
}

pub(crate) struct Lowerer<'a, 'm> {
    alloc: &'a Allocator,
    hosts: Option<&'m dyn HostModules>,
    /// The page's modules; module i is the evaluator's `ModuleId(i)`.
    mods: Vec<&'m Module<'a>>,
    /// One realm for all of them.
    evaluator: Evaluator<'a, 'm>,
    /// Imports linked to another module of the set: (module, specifier).
    linked: rustc_hash::FxHashMap<(usize, &'a str), usize>,
    /// See [`ModuleSet::keep_external`].
    pub(crate) externals: Option<&'m rustc_hash::FxHashSet<(usize, u32)>>,
    /// Own and star exports per module (for barrel resolution without depth cap).
    exports: Vec<ModuleExports<'a>>,
    unknown_regions: Vec<(usize, Span)>,
    /// The ones nothing renders before the browser does.
    left_out: Vec<(usize, Span)>,
    left_out_attrs: Vec<(usize, Span, String)>,
    host: Shared<'a>,
    frames: Vec<Frame<'a>>,
    next_slot: u32,
    instances: Vec<InstanceSummary<'a>>,
    unsupported: Vec<Unsupported>,
    unresolved: u32,
    declined: Vec<Declined>,
    island_depth: u32,
    runtime_depth: u32,
    /// Modules still to render into a layout's page slot, innermost last.
    pending_pages: Vec<(usize, Entry<'a>)>,
    /// The innermost pending page's instance, once lowered.
    page_instance: Option<InstanceId>,
    /// The value of the enclosing `<select>` for its options.
    select: Vec<SelectCtx>,
    ns: Vec<Namespace>,
    /// Creation-time values of the JSX trees being lowered (innermost last).
    pub(crate) jsx_values: Vec<std::rc::Rc<krate_eval::JsxValues<'a>>>,
    /// The modules of the JSX trees being lowered (innermost last).
    pub(crate) jsx_modules: Vec<usize>,
    /// The external elements whose children are being lowered.
    pub(crate) external_depth: u32,
    /// The markup lowered inside them, by the object it is the value of
    /// (kept alive with it).
    pub(crate) markup: Vec<(Value<'a>, Nodes<'a>)>,
    /// Flattening work the page may still do (see `charge`).
    pub(crate) work_left: std::cell::Cell<u64>,
    /// Enclosing `<Suspense>` boundaries, innermost last: true once
    /// something in its content suspended or threw (React's static
    /// renderer then writes the fallback).
    pub(crate) suspense: Vec<bool>,
    /// Per enclosing `<Suspense>`: its content holds a runtime component.
    pub(crate) suspense_runtime: Vec<bool>,
    errors: Vec<Option<Value<'a>>>,
    pub(crate) lazy_imports: Vec<LazyImport<'a>>,
    /// The last component that threw (for a boundary that recovers).
    last_throw: Option<BoundaryFallback>,
    boundary_fallbacks: Vec<BoundaryFallback>,
    /// Build errors in the page's markup (see [`PageIr::diagnostics`]).
    diagnostics: Vec<krate_diag::Diagnostic>,
}

/// Children visited plus text bytes flattened for one page.
const PAGE_WORK_BUDGET: u64 = 8_000_000;

/// What an enclosing `<select>` selects.
#[derive(Clone, Debug)]
pub(crate) struct SelectCtx {
    /// The selected values as strings; None when unknown.
    values: Option<Vec<String>>,
    deps: Vec<CellId>,
}

/// Compiles the page whose entry is the default export of `page`, wrapped
/// in `layouts` (outermost first).
pub fn compile_page<'a>(
    ctx: &IrContext,
    alloc: &'a Allocator,
    page: &Module<'a>,
    layouts: &[&Module<'a>],
) -> Result<PageIr<'a>, CompileError> {
    let entry = entry_of(page)?;
    let mut entries = Vec::new();
    for l in layouts {
        entries.push(entry_of(l)?);
    }
    let mut modules: Vec<&Module<'a>> = layouts.to_vec();
    modules.push(page);
    entries.push(entry);
    let mut lw = Lowerer::new(ctx, alloc, &modules, &[], None)?;
    // Layout i renders layout i + 1 (or the page) as its children.
    lw.pending_pages = (0..modules.len()).rev().map(|i| (i, entries[i])).collect();
    let root = lw.next_page().unwrap_or(&[]);
    Ok(lw.finish(root))
}

/// Compiles the page whose entry is module `page` of `set`, wrapped in the
/// layout modules `layouts` (outermost first). Imports between the set's
/// modules are linked: imported components, helpers and constants are
/// evaluated and lowered like the page's own.
pub fn compile_page_in<'a>(
    ctx: &IrContext,
    alloc: &'a Allocator,
    set: &ModuleSet<'a>,
    page: usize,
    layouts: &[usize],
) -> Result<PageIr<'a>, CompileError> {
    compile_page_with(ctx, alloc, set, page, layouts, None)
}

/// [`compile_page_in`] with host modules bound.
pub fn compile_page_with<'a, 'm>(
    ctx: &'m IrContext,
    alloc: &'a Allocator,
    set: &'m ModuleSet<'a>,
    page: usize,
    layouts: &[usize],
    hosts: Option<&'m dyn HostModules>,
) -> Result<PageIr<'a>, CompileError> {
    compile_page_routed(ctx, alloc, set, page, layouts, hosts, None)
}

/// [`compile_page_with`] for a page whose route the build knows: the
/// router hooks (`usePathname()`, `useParams()`, ...) return its values.
pub fn compile_page_routed<'a, 'm>(
    ctx: &'m IrContext,
    alloc: &'a Allocator,
    set: &'m ModuleSet<'a>,
    page: usize,
    layouts: &[usize],
    hosts: Option<&'m dyn HostModules>,
    route: Option<PageRoute>,
) -> Result<PageIr<'a>, CompileError> {
    let mut chain: Vec<(usize, Entry<'a>)> = Vec::new();
    for &l in layouts {
        chain.push((l, entry_of(set.get(l))?));
    }
    chain.push((page, entry_of(set.get(page))?));
    let modules: Vec<&Module<'a>> = set.modules().iter().map(|m| m.as_ref()).collect();
    // A lazy chunk's own imports cannot mutate data during the initial render.
    let mut edges = vec![Vec::new(); modules.len()];
    for link in set.links() {
        edges[link.from].push(*link);
    }
    let mut links = Vec::new();
    let mut pending: Vec<_> = chain.iter().map(|(m, _)| *m).collect();
    while let Some(m) = pending.pop() {
        for link in edges[m].drain(..) {
            if !link.dynamic {
                pending.push(link.to);
                links.push(link);
            }
        }
    }
    let mut lw = Lowerer::new(ctx, alloc, &modules, &links, hosts)?;
    lw.externals = Some(set.externals());
    if let Some(r) = &route
        && r.is_template()
    {
        let catch_all = r
            .params
            .iter()
            .any(|(_, v)| matches!(v, RouteParam::Many(_)));
        lw.evaluator.set_stand_in(PARAM_PLACEHOLDER, catch_all);
    }
    if route.as_ref().is_some_and(|r| r.prerendered) {
        lw.evaluator.without_env();
    }
    lw.host.borrow_mut().route = route;
    lw.pending_pages = chain.into_iter().rev().collect();
    let root = lw.next_page().unwrap_or(&[]);
    Ok(lw.finish(root))
}

/// Compiles one component of a module as if it were a page entry (with
/// empty props). Used to measure how much of a code base lowers.
pub fn compile_component<'a>(
    ctx: &IrContext,
    alloc: &'a Allocator,
    module: &Module<'a>,
    component: ComponentId,
) -> PageIr<'a> {
    let mut lw = Lowerer::new(ctx, alloc, &[module], &[], None).expect("no linked modules");
    lw.pending_pages = vec![(0, Entry::Function(component))];
    let root = lw.next_page().unwrap_or(&[]);
    lw.finish(root)
}

impl<'a, 'm> Lowerer<'a, 'm> {
    fn new(
        ctx: &'m IrContext,
        alloc: &'a Allocator,
        modules: &[&'m Module<'a>],
        links: &[Link<'a>],
        hosts: Option<&'m dyn HostModules>,
    ) -> Result<Self, CompileError> {
        let host: Shared<'a> = Rc::new(RefCell::new(HostState::default()));
        host.borrow_mut().sources = modules.iter().map(|m| (m.path, m.source)).collect();
        host.borrow_mut().id_sites = modules
            .iter()
            .map(|m| {
                crate::ir::id_sites(&ctx.root, m.path, &m.semantic, |e| {
                    m.imports.api_of(m.semantic.scoping(), e) == Some(Api::UseId)
                })
            })
            .collect();
        host.borrow_mut().module_calls = modules
            .iter()
            .map(|m| m.module_level_calls().clone())
            .collect();
        let mut evaluator = Evaluator::for_page_in(&ctx.eval, &modules[0].semantic, alloc);
        for m in &modules[1..] {
            evaluator.add_module(&m.semantic);
        }
        for l in links {
            if l.dynamic {
                continue;
            }
            evaluator.link(
                krate_eval::ModuleId(l.from as u32),
                l.specifier,
                krate_eval::ModuleId(l.to as u32),
            );
        }
        let exports = modules
            .iter()
            .map(|m| ModuleExports::scan(m.program, m.semantic.scoping()))
            .collect();
        let mut lw = Lowerer {
            alloc,
            hosts,
            mods: modules.to_vec(),
            linked: links
                .iter()
                .map(|l| ((l.from, l.specifier), l.to))
                .collect(),
            externals: None,
            exports,
            unknown_regions: Vec::new(),
            left_out: Vec::new(),
            left_out_attrs: Vec::new(),
            evaluator,
            host,
            frames: Vec::new(),
            next_slot: 0,
            instances: Vec::new(),
            unsupported: Vec::new(),
            unresolved: 0,
            declined: Vec::new(),
            island_depth: 0,
            runtime_depth: 0,
            pending_pages: Vec::new(),
            page_instance: None,
            select: Vec::new(),
            ns: vec![Namespace::Html],
            jsx_values: Vec::new(),
            jsx_modules: Vec::new(),
            external_depth: 0,
            markup: Vec::new(),
            work_left: std::cell::Cell::new(PAGE_WORK_BUDGET),
            suspense: Vec::new(),
            suspense_runtime: Vec::new(),
            errors: Vec::new(),
            lazy_imports: Vec::new(),
            last_throw: None,
            boundary_fallbacks: Vec::new(),
            diagnostics: Vec::new(),
        };
        for i in 0..modules.len() {
            lw.bind_imports(i);
        }
        let order = lw.evaluator.instantiate().map_err(CompileError::Link)?;
        for i in order {
            lw.prebind(i);
        }
        Ok(lw)
    }

    /// Binds the module's top-level components, helper functions, literal
    /// constants, imported prebound symbols and API results directly. Their
    /// values are known without the evaluator's lazy resolution, which gives
    /// up on `var` bindings, >256-star barrels, and modules invalidated by
    /// compound-component assignments.
    fn prebind(&mut self, m: usize) {
        self.prebind_imports(m);
        let module = self.mods[m];
        let scoping = module.semantic.scoping();
        for c in module.components.iter() {
            let Some(sym) = c.symbol else { continue };
            if c.parent.is_some() || scoping.symbol_is_mutated(sym) {
                continue;
            }
            let v = match c.function {
                FunctionRef::Function(f) => self.ev(m).function_value(f),
                FunctionRef::Arrow(a) => self.ev(m).arrow_value(a),
            };
            self.ev(m).bind(sym, v);
        }
        // Top-level unmutated function declarations (helpers like `cx`,
        // `googleFontsHref`, formatters): binding the closure does not run
        // the body and prevents compound-component invalidation from
        // poisoning shared utilities.
        for stmt in &module.program.body {
            let func = match stmt {
                Statement::FunctionDeclaration(f) => Some(f.as_ref()),
                Statement::ExportDeclaration(e) => match &e.declaration {
                    oxc_ast::ast::Declaration::FunctionDeclaration(f) => Some(f.as_ref()),
                    _ => None,
                },
                Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                    oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        Some(f.as_ref())
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(f) = func
                && f.body.is_some()
                && let Some(id) = &f.id
                && let Some(sym) = id.symbol_id.get()
                && !scoping.symbol_is_mutated(sym)
                && self.ev(m).bound_value(sym).is_none()
            {
                let v = self.ev(m).function_value(f);
                self.ev(m).bind(sym, v);
            }
        }
        // A compound component stores its parts on the function object.
        // Resolve both local and imported bindings before consumers render JSX.
        let symbol = |id: &oxc_ast::ast::IdentifierReference<'_>| {
            id.reference_id
                .get()
                .and_then(|r| scoping.get_reference(r).symbol_id())
        };
        for stmt in &module.program.body {
            if let Statement::ExpressionStatement(stmt) = stmt
                && let Expression::AssignmentExpression(a) = jsx::inner(&stmt.expression)
                && a.operator == oxc_syntax::operator::AssignmentOperator::Assign
                && let AssignmentTarget::StaticMemberExpression(member) = &a.left
                && let Expression::Identifier(root) = jsx::inner(&member.object)
                && let Some(root) = symbol(root).and_then(|s| self.ev(m).bound_value(s))
                && let Some(part) = match jsx::inner(&a.right) {
                    Expression::Identifier(part) => {
                        symbol(part).and_then(|s| self.ev(m).bound_value(s))
                    }
                    Expression::ArrowFunctionExpression(f) => Some(self.ev(m).arrow_value(f)),
                    Expression::FunctionExpression(f) => Some(self.ev(m).function_value(f)),
                    _ => None,
                }
                && self.ev(m).is_function(&root)
                && self.ev(m).is_function(&part)
            {
                let _ = self
                    .ev(m)
                    .set_property(&root, member.property.name.as_str(), part);
            }
        }
        for stmt in &module.program.body {
            let decl = match stmt {
                Statement::VariableDeclaration(d) => d,
                Statement::ExportDeclaration(e) => match &e.declaration {
                    oxc_ast::ast::Declaration::VariableDeclaration(d) => d,
                    _ => continue,
                },
                _ => continue,
            };
            for d in &decl.declarations {
                let Some(init) = &d.init else { continue };
                let inner = jsx::inner(init);
                // Unmutated literal data (const, let, or var; local or
                // exported) is initialized before rendering. Exported
                // arrays/objects are only prebound when no module runs
                // top-level statements that could modify them, others when
                // their own module runs none.
                let is_exported = matches!(stmt, Statement::ExportDeclaration(_));
                if let BindingPattern::BindingIdentifier(id) = &d.id
                    && !scoping.symbol_is_mutated(id.symbol_id())
                    && self.ev(m).bound_value(id.symbol_id()).is_none()
                    && literal_data(inner)
                    && (is_primitive_literal(inner)
                        || (all_refs_in_functions(module, id.symbol_id())
                            && !symbol_is_container_mutated(module, id.symbol_id())
                            && if is_exported {
                                self.no_top_level_mutations()
                            } else {
                                !runs_top_level_code(module)
                            }))
                    && let Some(v) = self.ev(m).eval_expression(init).value()
                {
                    self.ev(m).bind(id.symbol_id(), v);
                    continue;
                }
                if decl.kind != oxc_ast::ast::VariableDeclarationKind::Const {
                    continue;
                }
                let Expression::CallExpression(call) = inner else {
                    continue;
                };
                let api = module.imports.api_of(scoping, &call.callee);
                if !matches!(
                    api,
                    Some(
                        Api::CreateContext
                            | Api::CreateScope
                            | Api::CreateSignal
                            | Api::CreateMemo
                            | Api::Lazy
                            | Api::CreateResource
                            | Api::CreateReducer
                            | Api::CreateExternalStore
                            | Api::CreateDeferredValue
                    )
                ) {
                    continue;
                }
                let Some(v) = self.ev(m).eval_expression(init).value() else {
                    continue;
                };
                match &d.id {
                    BindingPattern::BindingIdentifier(id) => {
                        self.ev(m).bind(id.symbol_id(), v);
                    }
                    BindingPattern::ArrayPattern(a) => {
                        for (i, el) in a.elements.iter().enumerate() {
                            if let Some(BindingPattern::BindingIdentifier(id)) =
                                el.as_binding_pattern()
                                && let Some(x) = self.ev(m).get_property(&v, &i.to_string()).value()
                            {
                                self.ev(m).bind(id.symbol_id(), x);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Class components, defined once (after the contexts their statics
        // may name): their statics are evaluated at definition and must
        // keep their identity.
        for c in &module.components.classes {
            let Some(sym) = c.symbol else { continue };
            if scoping.symbol_is_mutated(sym)
                || scoping.symbol_scope_id(sym) != scoping.root_scope_id()
            {
                continue;
            }
            if let Some(v) = self.ev(m).class_value(c.class).value() {
                self.ev(m).bind(sym, v);
            }
        }
    }

    /// Binds every known API import of a module to its host function.
    fn bind_imports(&mut self, m: usize) {
        let module = self.mods[m];
        for (sym, imp) in module.imports.iter() {
            if let Some(hosts) = self.hosts
                && hosts.is_host_module(imp.source)
            {
                let name = match imp.imported {
                    Imported::Named(n) => n,
                    Imported::Default => "default",
                    Imported::Namespace => "*",
                };
                self.evaluator.set_module(krate_eval::ModuleId(m as u32));
                if let Some(v) = hosts.export(imp.source, name, &mut self.evaluator) {
                    self.ev(m).bind(sym, v);
                    self.ev(m).mark_pure_callee(sym);
                }
                continue;
            }
            if let Some(api) = imp.api() {
                let v = self.api_value(m, api);
                self.ev(m).bind(sym, v);
                self.ev(m).mark_pure_callee(sym);
            } else if imp.is_api_namespace() {
                let krate = imp.library == Library::Krate;
                let mut entries = Vec::new();
                for name in NAMESPACE_APIS {
                    if let Some(api) = Api::by_name(name, krate || *name == "Suspense") {
                        entries.push(((*name).to_owned(), self.api_value(m, api)));
                    }
                }
                let ns = self.ev(m).object(entries);
                self.ev(m).bind(sym, ns);
                self.ev(m).mark_pure_callee(sym);
            }
        }
    }

    /// The value an API import evaluates to.
    fn api_value(&mut self, m: usize, api: Api) -> Value<'a> {
        if api == Api::Children {
            return host::children_api(self.ev(m));
        }
        if matches!(api, Api::Component | Api::PureComponent) {
            self.evaluator.set_module(krate_eval::ModuleId(m as u32));
            let (component, pure) = HostState::class_bases(&self.host, &mut self.evaluator);
            return if api == Api::Component {
                component
            } else {
                pure
            };
        }
        let f = Rc::new(ApiFn {
            api,
            module: m,
            state: self.host.clone(),
            alloc: self.alloc,
        });
        let v = self.ev(m).host_function(f);
        let special = match api {
            Api::Fragment | Api::StrictMode => Some(Special::Fragment),
            Api::Show => Some(Special::Show),
            Api::For => Some(Special::For),
            Api::Builtin(k) => Some(Special::Builtin(k)),
            Api::Slot => Some(Special::Slot),
            _ => None,
        };
        if let Some(s) = special {
            self.host.borrow_mut().register(&v, s);
        }
        v
    }

    // An unresolved subtree can consume ids from later instances of the same hooks.
    fn discard_ambiguous_ids(&mut self, ids: &mut Vec<String>) {
        if ids.is_empty() || self.unknown_regions.is_empty() {
            return;
        }
        let host = self.host.borrow();
        let mut seen = rustc_hash::FxHashSet::default();
        let mut skip = rustc_hash::FxHashSet::default();
        while let Some((m, span)) = self.unknown_regions.pop() {
            if !seen.insert((m, span.start, span.end)) {
                continue;
            }
            for (offset, site) in &host.id_sites[m] {
                if (span.start..span.end).contains(offset) {
                    skip.insert(site.as_str());
                }
            }
            let module = self.mods[m];
            let scopes = module.semantic.scoping();
            let nodes = module.semantic.nodes();
            for node in nodes.iter() {
                let oxc_ast::AstKind::IdentifierReference(id) = node.kind() else {
                    continue;
                };
                if !span.contains_inclusive(id.span) {
                    continue;
                }
                let Some(sym) = id
                    .reference_id
                    .get()
                    .and_then(|r| scopes.get_reference(r).symbol_id())
                else {
                    continue;
                };
                if let Some(import) = module.imports.get(sym) {
                    if let Some(&target) = self.linked.get(&(m, import.source)) {
                        for component in self.mods[target].components.iter() {
                            if !matches!(import.imported, Imported::Named(name) if component.name != name)
                            {
                                self.unknown_regions
                                    .push((target, component.function.span()));
                            }
                        }
                    }
                } else {
                    let decl = nodes.kind(scopes.symbol_declaration(sym));
                    if matches!(
                        decl,
                        oxc_ast::AstKind::Function(_) | oxc_ast::AstKind::VariableDeclarator(_)
                    ) {
                        self.unknown_regions.push((m, decl.span()));
                    }
                }
            }
        }
        ids.retain(|entry| {
            entry
                .split_once(':')
                .is_none_or(|(site, _)| !skip.contains(site))
        });
    }

    fn finish(mut self, root: Nodes<'a>) -> PageIr<'a> {
        let mut cells = self.host.borrow().cells.clone();
        for c in &mut cells {
            c.name = cell_name(self.mods[c.module as usize], c.span);
        }
        let cells = self.alloc.alloc_slice_copy(&cells);
        let mut server_ids = std::mem::take(&mut self.host.borrow_mut().ids);
        self.discard_ambiguous_ids(&mut server_ids);
        let (reads_signals, css_scopes, mut diagnostics) = {
            let mut host = self.host.borrow_mut();
            (
                host.signal_read,
                std::mem::take(&mut host.css_scopes),
                std::mem::take(&mut host.diagnostics),
            )
        };
        diagnostics.extend(self.diagnostics);
        PageIr {
            root,
            cells,
            instances: self.instances,
            slot_count: self.next_slot,
            unsupported: self.unsupported,
            unresolved: self.unresolved,
            reads_signals,
            examines_params: self.evaluator.examined_stand_in(),
            left_out: self
                .left_out
                .iter()
                .map(|&(m, span)| (self.mods[m].path.to_owned(), span))
                .collect(),
            left_out_attrs: self
                .left_out_attrs
                .drain(..)
                .map(|(m, span, name)| (self.mods[m].path.to_owned(), span, name))
                .collect(),
            env_reads: self
                .evaluator
                .env_reads()
                .map(|(m, at)| (self.mods[m.0 as usize].path.to_owned(), at))
                .collect(),
            declined: self.declined,
            server_ids,
            lazy_imports: self.lazy_imports,
            page: self.page_instance,
            css_scopes,
            boundary_fallbacks: self.boundary_fallbacks,
            diagnostics,
        }
    }

    /// Renders the next pending entry (the outermost layout first; each
    /// layout renders the next one through its page slot).
    fn next_page(&mut self) -> Option<Nodes<'a>> {
        let (m, comp) = self.pending_pages.pop()?;
        let has_inner = !self.pending_pages.is_empty();
        let props = if has_inner {
            let marker = self
                .ev(m)
                .host_function(Rc::new(host::Inert { name: "page" }));
            self.host.borrow_mut().register(&marker, Special::PageSlot);
            // `function Layout(children)` gets the children themselves.
            let takes_children = matches!(comp, Entry::Function(id)
                if self.mods[m].components.get(id).function.takes_children());
            if takes_children {
                marker
            } else {
                let mut props = vec![("children".into(), marker)];
                let params = {
                    let host = self.host.borrow();
                    host::params_prop(host.route.as_ref(), self.mods[m].source)
                };
                if let Some(params) = params {
                    props.push(("params".into(), self.ev(m).object(params)));
                }
                self.ev(m).object(props)
            }
        } else {
            self.ev(m).object(Vec::new())
        };
        let (value, component, name, span, class) = match comp {
            Entry::Function(id) => {
                let c = self.mods[m].components.get(id);
                let f = match c.function {
                    FunctionRef::Function(f) => self.ev(m).function_value(f),
                    FunctionRef::Arrow(a) => self.ev(m).arrow_value(a),
                };
                (f, Some(id), c.name, c.function.span(), false)
            }
            Entry::Class(c) => {
                let v = match c.id.as_ref().and_then(|i| i.symbol_id.get()) {
                    Some(sym) => self.ev(m).bound_value(sym),
                    None => None,
                };
                let v = match v {
                    Some(v) => v,
                    None => self.ev(m).class_value(c).value().unwrap_or(Value::Unknown),
                };
                (
                    v,
                    None,
                    c.id.as_ref().map_or("", |i| i.name.as_str()),
                    c.span,
                    true,
                )
            }
        };
        let call = CallSite {
            module: m,
            value,
            component,
            name: self.str(if name.is_empty() { "default" } else { name }),
            props,
            prop_deps: Vec::new(),
            spread_deps: Vec::new(),
            props_ir: &[],
            span,
            site: "",
            layout: has_inner,
            class,
        };
        // The entry's span is in its own module, not the layout's JSX.
        self.jsx_modules.push(m);
        let node = self.lower_instance(call);
        self.jsx_modules.pop();
        if !has_inner && let Node::Component(i) = node {
            self.page_instance = Some(i.id);
        }
        Some(self.nodes(vec![node]))
    }

    // Arena helpers.

    pub(crate) fn str(&self, s: &str) -> &'a str {
        self.alloc.alloc_str(s)
    }

    pub(crate) fn nodes(&self, v: Vec<Node<'a>>) -> Nodes<'a> {
        self.alloc.alloc_slice_copy(&v)
    }

    pub(crate) fn deps_slice(&self, v: &[CellId]) -> Deps<'a> {
        self.alloc.alloc_slice_copy(v)
    }

    pub(crate) fn slot(&mut self) -> SlotId {
        let s = SlotId(self.next_slot);
        self.next_slot += 1;
        s
    }

    /// The path of the module whose JSX is being lowered (`fallback`
    /// outside any).
    fn jsx_module(&self, fallback: usize) -> String {
        let m = self.jsx_modules.last().copied().unwrap_or(fallback);
        self.mods
            .get(m)
            .map_or_else(String::new, |m| m.path.to_owned())
    }

    /// Records a build error at `span` of module `m`, once per place and
    /// message (a component rendered several times reports it once).
    pub(crate) fn error_at(&mut self, m: usize, span: Span, message: String, hint: &str) {
        let module = self.mods[m];
        let at = span.start;
        let line = module.line_of(at) as i64;
        let col = module.col_of(at) as i64;
        let start = (at as usize).min(module.source.len());
        let line_start = module.source[..start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = module.source[start..]
            .find('\n')
            .map_or(module.source.len(), |i| start + i);
        let d = krate_diag::Diagnostic::new(
            module.path,
            line,
            col,
            message,
            hint,
            &module.source[line_start..line_end],
        );
        if !self.diagnostics.iter().any(|x| {
            x.file == d.file && x.line == d.line && x.col == d.col && x.message == d.message
        }) {
            self.diagnostics.push(d);
        }
    }

    pub(crate) fn unsupported(&mut self, span: Span, reason: impl Into<String>) {
        let hydrates = self.frames.last().is_some_and(|f| {
            f.component
                .is_some_and(|c| self.module(f.module).components.get(c).hydrates())
        });
        self.unsupported.push(Unsupported {
            module: self.jsx_module(0),
            span,
            reason: reason.into(),
            client: hydrates || self.rerendered(),
        });
    }

    /// Content the build has no value for. The page's HTML is without it,
    /// unless the server renders it per request or a Suspense fallback
    /// stands for it.
    pub(crate) fn leave_out(&mut self, m: usize, span: Span) {
        self.unresolved += 1;
        self.unknown_regions.push((m, span));
        if self.runtime_depth == 0
            && self.suspense.is_empty()
            && !self.left_out.contains(&(m, span))
            && !self.is_loading(m, span)
        {
            self.left_out.push((m, span));
        }
    }

    /// Whether an expression has no value because it reads a resource that
    /// is still loading, itself or through the variables in it. The page has
    /// the loading state, as the browser's first render.
    fn is_loading(&self, m: usize, span: Span) -> bool {
        let state = self.host.borrow();
        if state.pending_reads.is_empty() {
            return false;
        }
        let semantic = &self.module(m).semantic;
        let scoping = semantic.scoping();
        let mut seen = rustc_hash::FxHashSet::default();
        let mut queue = vec![span];
        while let Some(span) = queue.pop() {
            if state
                .pending_reads
                .iter()
                .any(|(at, read)| *at == m && span.contains_inclusive(*read))
            {
                return true;
            }
            for node in semantic.nodes().iter() {
                let oxc_ast::AstKind::IdentifierReference(id) = node.kind() else {
                    continue;
                };
                if !span.contains_inclusive(id.span) {
                    continue;
                }
                let Some(symbol) = id
                    .reference_id
                    .get()
                    .and_then(|r| scoping.get_reference(r).symbol_id())
                    .filter(|s| seen.insert(*s))
                else {
                    continue;
                };
                if self
                    .evaluator
                    .is_pending(krate_eval::ModuleId(m as u32), symbol)
                {
                    return true;
                }
                if let oxc_ast::AstKind::VariableDeclarator(d) =
                    semantic.nodes().kind(scoping.symbol_declaration(symbol))
                    && let Some(init) = &d.init
                {
                    queue.push(init.span());
                }
            }
        }
        false
    }

    /// [`Lowerer::leave_out`] for the value of an attribute.
    pub(crate) fn leave_out_attr(&mut self, span: Span, name: &str) {
        self.unresolved += 1;
        let Some(m) = self.frames.last().map(|f| f.module) else {
            return;
        };
        let left = (m, span, name.to_owned());
        if self.runtime_depth == 0
            && self.suspense.is_empty()
            && !self.left_out_attrs.contains(&left)
            && !self.is_loading(m, span)
        {
            self.left_out_attrs.push(left);
        }
    }

    /// Inside an island or a runtime component: rendered again later.
    fn rerendered(&self) -> bool {
        self.island_depth > 0 || self.runtime_depth > 0
    }

    pub(crate) fn region(
        &mut self,
        deps: &[CellId],
        expr: Option<&'a Expression<'a>>,
        span: Span,
    ) -> Region<'a> {
        Region {
            slot: self.slot(),
            deps: self.deps_slice(deps),
            expr,
            span,
        }
    }

    /// Whether an import of module `m` is linked to a module of the page.
    pub(crate) fn is_linked(&self, m: usize, source: &str) -> bool {
        self.linked.contains_key(&(m, source))
    }

    pub(crate) fn module(&self, m: usize) -> &'m Module<'a> {
        self.mods[m]
    }

    /// The evaluator, with module `m` current.
    pub(crate) fn ev(&mut self, m: usize) -> &mut Evaluator<'a, 'm> {
        self.evaluator.set_module(krate_eval::ModuleId(m as u32));
        &mut self.evaluator
    }

    // Dependencies.

    /// The concrete cells an expression reads in the current context.
    pub(crate) fn expr_deps(&self, m: usize, e: &Expression<'a>) -> Vec<CellId> {
        let atoms = self.mods[m].cx().expr_deps(e);
        self.resolve(m, &atoms)
    }

    /// Resolves abstract dependencies against the instances being lowered:
    /// a hook call reads the cells of the nearest instance that ran it, a
    /// prop the call-site dependencies of the nearest instance of its
    /// component.
    pub(crate) fn resolve(&self, m: usize, atoms: &[DepAtom<'a>]) -> Vec<CellId> {
        let host = self.host.borrow();
        let mut out = Vec::new();
        for atom in atoms {
            match *atom {
                DepAtom::Hook(span) => {
                    let found = self
                        .frames
                        .iter()
                        .rev()
                        .filter(|f| f.module == m)
                        .find_map(|f| host.hook_deps.get(&(f.instance, m, span.start)));
                    match found {
                        Some(cells) => out.extend(cells.iter().copied()),
                        None => out.extend(host.module_cell(m, span)),
                    }
                }
                DepAtom::Prop { component, name } => {
                    let Some(f) = self
                        .frames
                        .iter()
                        .rev()
                        .find(|f| f.module == m && f.component == Some(component))
                    else {
                        continue;
                    };
                    match name {
                        Some(n) => {
                            if let Some((_, d)) = f.props.iter().find(|(p, _)| *p == n) {
                                out.extend(d.iter().copied());
                            }
                            out.extend(f.spread.iter().copied());
                        }
                        None => {
                            for (_, d) in &f.props {
                                out.extend(d.iter().copied());
                            }
                            out.extend(f.spread.iter().copied());
                        }
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    // Instances.

    fn lower_instance(&mut self, call: CallSite<'a>) -> Node<'a> {
        let m = call.module;
        let id = InstanceId(self.instances.len() as u32);
        let module = self.module(m);
        let comp = call.component.map(|c| *module.components.get(c));
        self.instances.push(InstanceSummary {
            id,
            module: self.mods[m].path,
            component: call.component,
            name: call.name,
            partial: false,
        });
        let tier = comp.map_or(Tier::Client, |c| c.tier);
        let source = match comp {
            Some(c) => (
                module.path,
                module.line_of(oxc_span::GetSpan::span(&c.function).start) as u32,
            ),
            None => ("", 0),
        };
        let boundary_kind = match comp {
            Some(c) if c.tier == Tier::Runtime && self.runtime_depth == 0 => {
                Some(BoundaryKind::Runtime)
            }
            Some(c) if c.hydrates() && self.island_depth == 0 && self.runtime_depth == 0 => {
                Some(BoundaryKind::Island)
            }
            _ => None,
        };
        let export = comp.and_then(|c| match c.export {
            crate::analysis::components::Export::Default => Some("default"),
            crate::analysis::components::Export::Named if !c.name.is_empty() => Some(c.name),
            _ => None,
        });
        let has_children = call
            .props
            .as_object()
            .and_then(|o| o.own_entries())
            .is_some_and(|e| e.iter().any(|(k, _)| k == "children"));
        let boundary = boundary_kind.map(|kind| Boundary {
            slot: self.slot(),
            kind,
            props_js: self.props_js(m, &call.props),
            module: module.path,
            export,
            has_children,
        });
        if boundary_kind == Some(BoundaryKind::Runtime)
            && let Some(r) = self.suspense_runtime.last_mut()
        {
            *r = true;
        }
        match boundary_kind {
            Some(BoundaryKind::Island) => self.island_depth += 1,
            Some(BoundaryKind::Runtime) => self.runtime_depth += 1,
            None => {}
        }
        self.frames.push(Frame {
            instance: id,
            module: m,
            component: call.component,
            props: call.prop_deps,
            spread: call.spread_deps,
        });
        let (prev, prev_ids, signal_read) = {
            let mut host = self.host.borrow_mut();
            (
                host.current.replace(id),
                std::mem::take(&mut host.local_ids),
                host.signal_read,
            )
        };

        let mut body = Vec::new();
        let mut partial = false;
        let mut recovery = None;
        let outcome = if call.class {
            let (outcome, fell_back) =
                self.render_class(m, &call.value, &call.props, &mut recovery);
            if let Some(d) = fell_back {
                partial = true;
                self.declined.push(Declined {
                    module: self.jsx_module(m),
                    span: call.span,
                    component: call.name.to_owned(),
                    reason: d.reason,
                    client: comp.is_none_or(|c| c.hydrates()) || self.rerendered(),
                });
            }
            outcome
        } else {
            self.ev(m).call_value(
                &call.value,
                Value::Undefined,
                std::slice::from_ref(&call.props),
            )
        };
        // A component that called useId forks the tree once for what it
        // renders (React's `finishFunctionComponent`).
        let has_id = self.host.borrow().local_ids > 0;
        let tree = has_id.then(|| {
            let mut host = self.host.borrow_mut();
            let forked = host.tree.push(1, 0);
            std::mem::replace(&mut host.tree, forked)
        });
        let mut recovered = None;
        let start = self.host.borrow().ids.len();
        if recovery.is_some() && matches!(outcome, krate_eval::Outcome::Value(_)) {
            self.errors.push(None);
        } else {
            recovery = None;
        }
        match outcome {
            krate_eval::Outcome::Value(v) => {
                if !self.lower_value(m, &v, &mut body) {
                    partial = true;
                    self.opaque_child(None, call.span, &mut body);
                }
            }
            // It throws with these props at build time. Inside Suspense,
            // React's static renderer writes the fallback (the boundary
            // renders on the client); elsewhere where it runs decides (an
            // error boundary on the client, or the request fails).
            krate_eval::Outcome::Threw(error) => {
                partial = true;
                let message = self
                    .ev(m)
                    .get_property(&error, "message")
                    .value()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "an error".into());
                let module = self.mods[m];
                self.last_throw = Some(BoundaryFallback {
                    module: module.path.to_owned(),
                    line: module.line_of(call.span.start) as u32,
                    col: module.col_of(call.span.start) as u32,
                    message,
                });
                if let Some(s) = self.suspense.last_mut() {
                    *s = true;
                } else if let Some(slot) = self.errors.last_mut() {
                    slot.get_or_insert(error);
                }
                self.opaque_child(None, call.span, &mut body);
            }
            krate_eval::Outcome::Declined(d) => {
                partial = true;
                self.declined.push(Declined {
                    module: self.jsx_module(m),
                    span: call.span,
                    component: call.name.to_owned(),
                    reason: d.reason,
                    client: comp.is_none_or(|c| c.hydrates()) || self.rerendered(),
                });
                match comp {
                    // A state update during render invalidates what ran so
                    // far: React renders again with the new state, so the
                    // values the fallback would show are stale.
                    Some(_) if d.reason == RENDER_UPDATE => {
                        self.opaque_child(None, call.span, &mut body)
                    }
                    Some(c) => {
                        self.lower_fallback(m, c.function, &call.props, call.span, &mut body)
                    }
                    None => self.opaque_child(None, call.span, &mut body),
                }
            }
        }

        if let Some(handler) = recovery {
            recovered = Some(BoundaryState::Healthy);
            if let Some(error) = self.errors.pop().flatten() {
                if let Some(fallback) = self.recover_class(m, handler) {
                    body.clear();
                    self.host.borrow_mut().ids.truncate(start);
                    self.lower_value(m, &fallback, &mut body);
                    recovered = Some(BoundaryState::Recovered);
                    if let Some(t) = self.last_throw.take() {
                        self.boundary_fallbacks.push(t);
                    }
                } else if let Some(parent) = self.errors.last_mut() {
                    parent.get_or_insert(error);
                }
            }
        }
        {
            let mut host = self.host.borrow_mut();
            if let Some(t) = tree {
                host.tree = t;
            }
            host.current = prev;
            host.local_ids = prev_ids;
            // The server renders it.
            if boundary_kind == Some(BoundaryKind::Runtime) {
                host.signal_read = signal_read;
            }
        }
        if partial && let Some(component) = comp {
            self.unknown_regions.push((m, component.function.span()));
        }
        self.frames.pop();
        match boundary_kind {
            Some(BoundaryKind::Island) => self.island_depth -= 1,
            Some(BoundaryKind::Runtime) => self.runtime_depth -= 1,
            None => {}
        }
        self.instances[id.0 as usize].partial = partial;
        let body_nodes = self.nodes(body);
        // A component marked interactive solely because of a JSX event prop
        // (such as `<Button onClick={props.onClick} />`) needs no island
        // boundary when this call site passes no handler and lowers to
        // static markup.
        let boundary = match (boundary, comp) {
            (Some(b), Some(c))
                if b.kind == BoundaryKind::Island
                    && !partial
                    && recovered.is_none()
                    && !c.interactivity.state
                    && !c.interactivity.effects
                    && !c.interactivity.refs
                    && !c.interactivity.custom_hooks
                    && !matches!(
                        c.tier_source,
                        crate::analysis::components::TierSource::UseClient
                            | crate::analysis::components::TierSource::Decorator
                            | crate::analysis::components::TierSource::BodyDirective
                    )
                    && !crate::ir::needs_client(body_nodes) =>
            {
                None
            }
            (b, _) => b,
        };
        let inst = Instance {
            recovery: recovered,
            id,
            component: call.component,
            name: call.name,
            tier,
            props: call.props_ir,
            boundary,
            body: body_nodes,
            partial,
            layout: call.layout,
            source,
            call: call.site,
        };
        Node::Component(self.alloc.alloc(inst))
    }

    /// Lowers a component that could not run: its return expression, with
    /// the props parameter bound.
    fn lower_fallback(
        &mut self,
        m: usize,
        f: FunctionRef<'a>,
        props: &Value<'a>,
        span: Span,
        out: &mut Vec<Node<'a>>,
    ) {
        let ret = f.expression_body().or_else(|| {
            f.body().and_then(|b| match b.statements.last() {
                Some(Statement::ReturnStatement(r)) => r.argument.as_ref(),
                _ => None,
            })
        });
        let Some(ret) = ret else {
            self.opaque_child(None, span, out);
            return;
        };
        let bound = self.bind_params(m, f, props);
        let v = self.ev(m).eval_expression(ret).value();
        match v {
            Some(v) if self.lower_value(m, &v, out) => {}
            _ => self.opaque_child(Some(ret), span, out),
        }
        for sym in bound {
            self.ev(m).mark_unknown(sym);
        }
    }

    /// Binds a component's props parameter for [`Self::lower_fallback`].
    /// Returns the symbols bound.
    fn bind_params(
        &mut self,
        m: usize,
        f: FunctionRef<'a>,
        props: &Value<'a>,
    ) -> Vec<oxc_syntax::symbol::SymbolId> {
        let mut bound = Vec::new();
        let Some(param) = f.params().items.first() else {
            return bound;
        };
        match &param.pattern {
            BindingPattern::BindingIdentifier(id) => {
                let sym = id.symbol_id();
                self.ev(m).bind(sym, props.clone());
                bound.push(sym);
            }
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    let key = match &prop.key {
                        PropertyKey::StaticIdentifier(k) => k.name.as_str(),
                        PropertyKey::StringLiteral(s) => match s.value.as_str() {
                            Some(s) => s,
                            None => continue,
                        },
                        _ => continue,
                    };
                    let (target, default) = match &prop.value {
                        BindingPattern::BindingIdentifier(id) => (id, None),
                        BindingPattern::AssignmentPattern(a) => match &a.left {
                            BindingPattern::BindingIdentifier(id) => (id, Some(&a.right)),
                            _ => continue,
                        },
                        _ => continue,
                    };
                    let mut v = self
                        .ev(m)
                        .get_property(props, key)
                        .value()
                        .unwrap_or(Value::Unknown);
                    if matches!(v, Value::Undefined)
                        && let Some(d) = default
                    {
                        v = self
                            .ev(m)
                            .eval_expression(d)
                            .value()
                            .unwrap_or(Value::Unknown);
                    }
                    let sym = target.symbol_id();
                    self.ev(m).bind(sym, v);
                    bound.push(sym);
                }
            }
            _ => {}
        }
        bound
    }

    /// The props of an island as JavaScript, children excluded.
    fn props_js(&mut self, m: usize, props: &Value<'a>) -> Option<&'a str> {
        let entries = props.as_object()?.own_entries()?;
        let entries: Vec<_> = entries
            .into_iter()
            .filter(|(k, _)| k != "children")
            .collect();
        let obj = self.ev(m).object(entries);
        krate_eval::to_js_source(&obj).map(|s| self.str(&s))
    }

    /// A region the build could not compute.
    pub(crate) fn opaque_child(
        &mut self,
        expr: Option<&'a Expression<'a>>,
        span: Span,
        out: &mut Vec<Node<'a>>,
    ) {
        // A child forwarded through props still has spans in its caller.
        let module = self
            .jsx_modules
            .last()
            .copied()
            .or_else(|| self.frames.last().map(|f| f.module));
        match module {
            Some(m) => self.leave_out(m, expr.map_or(span, GetSpan::span)),
            None => self.unresolved += 1,
        }
        let region = self.region(&[], expr, span);
        out.push(Node::DynChild(self.alloc.alloc(DynChild {
            region,
            initial: Initial::Unknown,
        })));
    }
}

/// A component call being lowered.
pub(crate) struct CallSite<'a> {
    module: usize,
    value: Value<'a>,
    component: Option<ComponentId>,
    name: &'a str,
    props: Value<'a>,
    prop_deps: Vec<(&'a str, Vec<CellId>)>,
    spread_deps: Vec<CellId>,
    props_ir: &'a [Prop<'a>],
    span: Span,
    /// See [`crate::ir::Instance::call`].
    site: &'a str,
    layout: bool,
    /// The value is a class component.
    class: bool,
}

/// The entry of a page or layout module: its default-exported (or only
/// exported) component.
fn entry_of<'a>(module: &Module<'a>) -> Result<Entry<'a>, CompileError> {
    if let Some(c) = module.components.class_entry() {
        return Ok(Entry::Class(c.class));
    }
    module
        .components
        .entry()
        .map(Entry::Function)
        .ok_or_else(|| CompileError::NoEntry {
            path: module.path.to_owned(),
        })
}

/// The binding a hook call's value is read through: `count` in
/// `const [count, setCount] = useState(0)`, `theme` in
/// `const theme = useContext(Theme)`.
fn cell_name<'a>(m: &Module<'a>, span: Span) -> &'a str {
    for node in m.semantic.nodes().iter() {
        let oxc_ast::AstKind::VariableDeclarator(d) = node.kind() else {
            continue;
        };
        if d.init.as_ref().map(|e| jsx::inner(e).span()) != Some(span) {
            continue;
        }
        return match &d.id {
            BindingPattern::BindingIdentifier(id) => id.name.as_str(),
            BindingPattern::ArrayPattern(a) => {
                match a.elements.first().and_then(|e| e.as_binding_pattern()) {
                    Some(BindingPattern::BindingIdentifier(id)) => id.name.as_str(),
                    _ => "",
                }
            }
            _ => "",
        };
    }
    ""
}

fn is_primitive_literal(expr: &Expression<'_>) -> bool {
    let expr = jsx::inner(expr);
    match expr {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::TemplateLiteral(t) => t.expressions.is_empty(),
        Expression::UnaryExpression(u) => {
            matches!(
                u.operator,
                oxc_syntax::operator::UnaryOperator::UnaryNegation
                    | oxc_syntax::operator::UnaryOperator::UnaryPlus
                    | oxc_syntax::operator::UnaryOperator::LogicalNot
            ) && is_primitive_literal(&u.argument)
        }
        _ => false,
    }
}

fn literal_data(expr: &Expression<'_>) -> bool {
    use oxc_ast::ast::ObjectPropertyKind;
    let expr = jsx::inner(expr);
    if is_primitive_literal(expr) {
        return true;
    }
    match expr {
        Expression::ArrayExpression(a) => a
            .elements
            .iter()
            .all(|e| e.as_expression().is_some_and(literal_data)),
        Expression::ObjectExpression(o) => o.properties.iter().all(|p| {
            matches!(
                p,
                ObjectPropertyKind::ObjectProperty(p)
                    if matches!(p.key, PropertyKey::StaticIdentifier(_) | PropertyKey::StringLiteral(_))
                        && literal_data(&p.value)
            )
        }),
        _ => false,
    }
}

/// True when any reference to `sym` in `module` mutates a property/element of
/// it or passes it to a mutating method (`push`, `splice`, `sort`, ...).
fn symbol_is_container_mutated(module: &Module<'_>, sym: oxc_syntax::symbol::SymbolId) -> bool {
    const MUTATING_METHODS: &[&str] = &[
        "push",
        "pop",
        "shift",
        "unshift",
        "splice",
        "sort",
        "reverse",
        "fill",
        "copyWithin",
    ];
    let nodes = module.semantic.nodes();
    let scoping = module.semantic.scoping();
    for r in scoping.get_resolved_references(sym) {
        for anc in nodes.ancestor_ids(r.node_id()) {
            match nodes.kind(anc) {
                oxc_ast::AstKind::StaticMemberExpression(m) => {
                    let p = nodes.parent_id(anc);
                    match nodes.kind(p) {
                        oxc_ast::AstKind::AssignmentExpression(_)
                        | oxc_ast::AstKind::UpdateExpression(_) => return true,
                        oxc_ast::AstKind::UnaryExpression(u)
                            if u.operator == oxc_syntax::operator::UnaryOperator::Delete =>
                        {
                            return true;
                        }
                        oxc_ast::AstKind::CallExpression(c)
                            if c.callee.span() == m.span
                                && MUTATING_METHODS.contains(&m.property.name.as_str()) =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                    // `DATA[0].name = x`: a write below it.
                    continue;
                }
                oxc_ast::AstKind::ComputedMemberExpression(_) => {
                    let p = nodes.parent_id(anc);
                    match nodes.kind(p) {
                        oxc_ast::AstKind::AssignmentExpression(_)
                        | oxc_ast::AstKind::UpdateExpression(_) => return true,
                        oxc_ast::AstKind::UnaryExpression(u)
                            if u.operator == oxc_syntax::operator::UnaryOperator::Delete =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                    continue;
                }
                oxc_ast::AstKind::ParenthesizedExpression(_)
                | oxc_ast::AstKind::TSAsExpression(_)
                | oxc_ast::AstKind::TSSatisfiesExpression(_)
                | oxc_ast::AstKind::TSNonNullExpression(_) => {
                    continue;
                }
                _ => {
                    break;
                }
            }
        }
    }
    false
}

#[derive(Clone, Copy)]
enum ExportEntry<'a> {
    Local(oxc_syntax::symbol::SymbolId),
    Reexport { source: &'a str, name: &'a str },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolvedExport {
    Local(oxc_syntax::symbol::SymbolId),
}

#[derive(Default)]
struct ModuleExports<'a> {
    own: rustc_hash::FxHashMap<&'a str, ExportEntry<'a>>,
    stars: Vec<&'a str>,
}

impl<'a> ModuleExports<'a> {
    fn scan(program: &'a oxc_ast::ast::Program<'a>, scoping: &oxc_semantic::Scoping) -> Self {
        use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, ModuleExportName};
        let export_name = |n: &'a ModuleExportName<'a>| -> Option<&'a str> {
            match n {
                ModuleExportName::IdentifierName(n) => Some(n.name.as_str()),
                ModuleExportName::IdentifierReference(n) => Some(n.name.as_str()),
                ModuleExportName::StringLiteral(s) => s.value.as_str(),
            }
        };
        let mut out = ModuleExports::default();
        for stmt in &program.body {
            match stmt {
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::VariableDeclaration(v) => {
                        for d in &v.declarations {
                            if let BindingPattern::BindingIdentifier(id) = &d.id
                                && let Some(sym) = id.symbol_id.get()
                            {
                                out.own.insert(id.name.as_str(), ExportEntry::Local(sym));
                            }
                        }
                    }
                    Declaration::FunctionDeclaration(f) => {
                        if let Some(id) = &f.id
                            && let Some(sym) = id.symbol_id.get()
                        {
                            out.own.insert(id.name.as_str(), ExportEntry::Local(sym));
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        if let Some(id) = &c.id
                            && let Some(sym) = id.symbol_id.get()
                        {
                            out.own.insert(id.name.as_str(), ExportEntry::Local(sym));
                        }
                    }
                    _ => {}
                },
                Statement::ExportNamedDeclaration(e) if !e.export_kind.is_type() => {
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
                            out.own.insert(name, ExportEntry::Local(sym));
                        }
                    }
                }
                Statement::ExportFromDeclaration(e) if !e.export_kind.is_type() => {
                    let Some(source) = e.source.value.as_str() else {
                        continue;
                    };
                    for spec in &e.specifiers {
                        if spec.export_kind.is_type() {
                            continue;
                        }
                        if let (Some(exported), Some(local)) =
                            (export_name(&spec.exported), export_name(&spec.local))
                        {
                            out.own.insert(
                                exported,
                                ExportEntry::Reexport {
                                    source,
                                    name: local,
                                },
                            );
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        if let Some(sym) = f.id.as_ref().and_then(|id| id.symbol_id.get()) {
                            out.own.insert("default", ExportEntry::Local(sym));
                        }
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        if let Some(sym) = c.id.as_ref().and_then(|id| id.symbol_id.get()) {
                            out.own.insert("default", ExportEntry::Local(sym));
                        }
                    }
                    ExportDefaultDeclarationKind::Identifier(r) => {
                        if let Some(sym) = r
                            .reference_id
                            .get()
                            .and_then(|id| scoping.get_reference(id).symbol_id())
                        {
                            out.own.insert("default", ExportEntry::Local(sym));
                        }
                    }
                    _ => {}
                },
                Statement::ExportAllDeclaration(e) if !e.export_kind.is_type() => {
                    if e.exported.is_none()
                        && let Some(source) = e.source.value.as_str()
                    {
                        out.stars.push(source);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// Whether a module runs statements when it loads, other than assignments
/// that give a component a part (`Menu.Item = Item`) or a name.
fn runs_top_level_code(module: &Module<'_>) -> bool {
    module.program.body.iter().any(|stmt| match stmt {
        Statement::ImportDeclaration(_)
        | Statement::ExportDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::ExportDefaultDeclaration(_)
        | Statement::ExportAllDeclaration(_)
        | Statement::FunctionDeclaration(_)
        | Statement::ClassDeclaration(_)
        | Statement::VariableDeclaration(_)
        | Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_)
        | Statement::TSEnumDeclaration(_)
        | Statement::TSNamespaceDeclaration(_)
        | Statement::EmptyStatement(_) => false,
        Statement::ExpressionStatement(es) => {
            let Expression::AssignmentExpression(a) = jsx::inner(&es.expression) else {
                return true;
            };
            let AssignmentTarget::StaticMemberExpression(mem) = &a.left else {
                return true;
            };
            let part = matches!(
                jsx::inner(&a.right),
                Expression::Identifier(_)
                    | Expression::ArrowFunctionExpression(_)
                    | Expression::FunctionExpression(_)
            ) || mem.property.name == "displayName";
            !(part
                && a.operator == oxc_syntax::operator::AssignmentOperator::Assign
                && matches!(jsx::inner(&mem.object), Expression::Identifier(_)))
        }
        _ => true,
    })
}

fn all_refs_in_functions(module: &Module<'_>, sym: oxc_syntax::symbol::SymbolId) -> bool {
    let scoping = module.semantic.scoping();
    let nodes = module.semantic.nodes();
    scoping.get_resolved_references(sym).all(|r| {
        let span = nodes.kind(r.node_id()).span();
        module.program.body.iter().any(|stmt| match stmt {
            Statement::FunctionDeclaration(f) => f.span.contains_inclusive(span),
            Statement::ExportDeclaration(e) => match &e.declaration {
                oxc_ast::ast::Declaration::FunctionDeclaration(f) => {
                    f.span.contains_inclusive(span)
                }
                _ => false,
            },
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    f.span.contains_inclusive(span)
                }
                _ => false,
            },
            _ => false,
        }) || module
            .components
            .iter()
            .any(|c| c.function.span().contains_inclusive(span))
    })
}

impl<'a> Lowerer<'a, '_> {
    /// True when no module in the page runs arbitrary top-level statements
    /// (other than compound-component assignments `Foo.Bar = Baz`) that could
    /// mutate an exported container before render.
    fn no_top_level_mutations(&self) -> bool {
        !self.mods.iter().any(|m| runs_top_level_code(m))
    }

    fn resolve_export(
        &self,
        m: usize,
        name: &'a str,
        visited: &mut rustc_hash::FxHashSet<(usize, &'a str)>,
    ) -> Option<(usize, ResolvedExport)> {
        if !visited.insert((m, name)) {
            return None;
        }
        if let Some(&entry) = self.exports[m].own.get(name) {
            return match entry {
                ExportEntry::Local(sym) => {
                    if let Some(imp) = self.mods[m].imports.get(sym) {
                        let &to = self.linked.get(&(m, imp.source))?;
                        let target_name = match imp.imported {
                            Imported::Named(n) => n,
                            Imported::Default => "default",
                            Imported::Namespace => return None,
                        };
                        self.resolve_export(to, target_name, visited)
                    } else {
                        Some((m, ResolvedExport::Local(sym)))
                    }
                }
                ExportEntry::Reexport { source, name } => {
                    let &to = self.linked.get(&(m, source))?;
                    self.resolve_export(to, name, visited)
                }
            };
        }
        if name == "default" {
            return None;
        }
        let mut found: Option<(usize, ResolvedExport)> = None;
        for &star in &self.exports[m].stars {
            let Some(&to) = self.linked.get(&(m, star)) else {
                continue;
            };
            if let Some(res) = self.resolve_export(to, name, visited) {
                match found {
                    None => found = Some(res),
                    Some(prev) if prev == res => {}
                    Some(_) => return None,
                }
            }
        }
        found
    }

    fn prebind_imports(&mut self, m: usize) {
        let imports: Vec<(oxc_syntax::symbol::SymbolId, &'a str, Imported<'a>)> = self.mods[m]
            .imports
            .iter()
            .map(|(sym, imp)| (sym, imp.source, imp.imported))
            .collect();
        for (sym, source, imported) in imports {
            if self.ev(m).bound_value(sym).is_some() {
                continue;
            }
            let Some(&to) = self.linked.get(&(m, source)) else {
                continue;
            };
            let name = match imported {
                Imported::Named(n) => n,
                Imported::Default => "default",
                Imported::Namespace => continue,
            };
            let mut visited = rustc_hash::FxHashSet::default();
            let Some((target_m, ResolvedExport::Local(target_sym))) =
                self.resolve_export(to, name, &mut visited)
            else {
                continue;
            };
            if let Some(v) = self.ev(target_m).bound_value(target_sym) {
                self.ev(m).bind(sym, v);
            }
        }
    }
}
