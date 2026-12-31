//! The client lowering: React components into components that run once.
//!
//! A compiled component runs its body once per mount. Every value React
//! would recompute on a re-render becomes a getter: state hooks become
//! signals, render-time values become derived getters, and the reads of
//! those bindings become calls (`count` is read as `count()`). Markup
//! becomes `h()` calls whose changing parts are functions: a function
//! attribute is a binding, a function child a region. See `jsx.rs` for the
//! markup and `hooks.rs` for the hooks.

use std::collections::{BTreeMap, BTreeSet};

use krate_diag::Diagnostic;
use oxc_allocator::{CloneIn, TakeIn};
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::{SPAN, Span};
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::api::{Api, ApiImports, ImportKind, is_hook_name};
use super::build::Gen;
use super::inert::Piece;
use super::scan::{RenderFns, RenderKind};
use super::state::{Creates, Creators};

/// How a binding is read in compiled code.
#[derive(Debug)]
pub(crate) enum Bind<'a> {
    /// A getter: `x` is read as `x()`.
    Getter,
    /// A value read as is whose properties are live (props, a resource).
    Source,
    /// A destructured prop: `x` is read as `obj.key` (with its default).
    Prop {
        obj: Ident<'a>,
        key: Ident<'a>,
        default: Option<Expression<'a>>,
    },
    /// A destructured part of a getter's value: `x` is read as
    /// `base().a[0]`.
    Member {
        base: Ident<'a>,
        path: Vec<PathSeg<'a>>,
    },
    /// A value captured when a closure was created: `x` is read as the
    /// local.
    Captured(Ident<'a>),
    /// A getter parameter with a default: `x` is read as
    /// `dflt(base(), () => default)`.
    GetterDefault {
        base: Ident<'a>,
        default: Expression<'a>,
    },
    /// A rest element of a destructured getter value.
    Rest {
        base: Ident<'a>,
        path: Vec<PathSeg<'a>>,
        /// The keys the pattern takes, as expressions.
        omit: Vec<&'a Expression<'a>>,
    },
}

/// A step from a destructured value to a name in its pattern.
#[derive(Clone, Debug)]
pub(crate) enum PathSeg<'a> {
    Key(Ident<'a>),
    /// `[key]: x`
    Computed(&'a Expression<'a>),
    Index(u32),
    /// `...rest` of an array pattern, from this index.
    From(u32),
    /// `x = default`
    Default(&'a Expression<'a>),
}

/// A render function being lowered.
pub(crate) struct Frame<'a> {
    /// The props object, read for the re-render triggers.
    pub props: Option<Ident<'a>>,
    /// State getters: what makes React re-render this function.
    pub getters: Vec<Ident<'a>>,
    /// The name of the re-render trigger function.
    pub render: Ident<'a>,
    /// Number of initialized getters when the trigger was first requested.
    pub first_trigger: Option<usize>,
    /// The form status of `useFormStatus`, bound to the root element.
    pub form_status: Option<Ident<'a>>,
}

pub(crate) struct Lower<'a, 's> {
    pub g: Gen<'a>,
    pub scoping: &'s Scoping,
    pub imports: &'s ApiImports,
    pub fns: &'s RenderFns,
    pub mutable: &'s FxHashSet<SymbolId>,
    pub contexts: &'s FxHashSet<SymbolId>,
    /// Module-level functions, classes and objects: never a context.
    pub plain: FxHashSet<SymbolId>,
    pub binds: FxHashMap<SymbolId, Bind<'a>>,
    pub frames: Vec<Frame<'a>>,
    /// IDs allocated once in the current render body's setup, and the
    /// state its re-run parts keep.
    pub(super) nested_ids: Option<Vec<Statement<'a>>>,
    /// The calls that create state.
    pub creators: Creators,
    /// Whether the code being lowered runs again when what it reads
    /// changes: state it creates is kept from the first run.
    pub(super) reruns: bool,
    pub runtime: BTreeSet<&'static str>,
    pub client: BTreeSet<&'static str>,
    pub diagnostics: Vec<Diagnostic>,
    pub icon_names: BTreeSet<String>,
    /// Static inner HTML loaded on demand (see `ClientModule::lazy_html`).
    pub lazy_html: BTreeMap<String, String>,
    pub path: &'s str,
    pub source: &'s str,
    uid: u32,
    pub(super) prefix: String,
    /// Set while lowering a class component's render (reads of `this`
    /// are dynamic).
    pub class_depth: u32,
    /// Inside a render region whose `return`s render.
    pub render_returns: u32,
    /// Functions entered since the render region started.
    pub fn_depth_in_render: u32,
    pub inherited: FxHashMap<u32, Vec<ClassElement<'a>>>,
    pub row_functions: FxHashMap<SymbolId, Expression<'a>>,
    /// Module-level signal and memo getters, declared here or imported:
    /// a call to one is a reactive read.
    pub reactive: FxHashSet<SymbolId>,
    /// Derived `let` and `var` bindings that nothing assigns.
    pub variables: FxHashSet<SymbolId>,
    /// What is shown not to change.
    pub inert: super::inert::Inert,
    /// Resources and what holds them.
    pub live: super::live::LiveValues,
    /// The imported custom hooks compiled as this module is.
    pub hook_imports: super::HookImports,
    /// The getters of hook calls lifted out of an expression.
    pub lifted: FxHashSet<Ident<'a>>,
    /// Local functions listed in a hook's dependency array.
    pub dep_functions: FxHashSet<SymbolId>,
    /// Bindings of `useRef` results.
    pub ref_symbols: FxHashSet<SymbolId>,
    /// The next element is a list row's root (its key is the row's).
    pub list_row_root: bool,
    /// A block-bodied row's returned element is its root.
    pub row_key_pending: bool,
    /// `this` inside the class component being lowered.
    pub class_this: Option<super::class::ClassThis<'a>>,
    /// Methods and arrow fields of that class.
    pub class_members: FxHashSet<String>,
    /// Local names of renderer boundary components (see
    /// `compile_module_full`).
    pub renderers: BTreeSet<String>,
    /// Inside the children of a renderer component: `<Suspense>` is the
    /// renderer's own boundary.
    pub renderer_depth: u32,
    /// The createContext call-site key prefix of the module (see
    /// [`super::context_site`]), and the calls keyed so far.
    pub context_site: Option<String>,
    pub context_calls: u32,
    /// The function a lowered class becomes.
    pub class_fn: Option<(
        Span,
        oxc_allocator::ArenaBox<'a, FormalParameters<'a>>,
        oxc_allocator::ArenaBox<'a, FunctionBody<'a>>,
    )>,
}

impl<'a, 's> Lower<'a, 's> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        g: Gen<'a>,
        scoping: &'s Scoping,
        imports: &'s ApiImports,
        fns: &'s RenderFns,
        mutable: &'s FxHashSet<SymbolId>,
        contexts: &'s FxHashSet<SymbolId>,
        path: &'s str,
        source: &'s str,
    ) -> Self {
        let depth = scoping
            .symbol_names()
            .chain(
                scoping
                    .root_unresolved_references()
                    .keys()
                    .map(|name| name.as_str()),
            )
            .map(|name| name.bytes().take_while(|&b| b == b'$').count())
            .max()
            .unwrap_or_default();
        Lower {
            prefix: "$".repeat(depth + 1),
            g,
            scoping,
            imports,
            fns,
            mutable,
            contexts,
            plain: FxHashSet::default(),
            binds: FxHashMap::default(),
            frames: Vec::new(),
            nested_ids: None,
            creators: Creators::default(),
            reruns: false,
            runtime: BTreeSet::new(),
            client: BTreeSet::new(),
            diagnostics: Vec::new(),
            icon_names: BTreeSet::new(),
            lazy_html: BTreeMap::new(),
            path,
            source,
            uid: 0,
            class_depth: 0,
            render_returns: 0,
            fn_depth_in_render: 0,
            inherited: FxHashMap::default(),
            row_functions: FxHashMap::default(),
            reactive: FxHashSet::default(),
            variables: FxHashSet::default(),
            inert: Default::default(),
            live: Default::default(),
            hook_imports: Default::default(),
            lifted: FxHashSet::default(),
            dep_functions: FxHashSet::default(),
            ref_symbols: FxHashSet::default(),
            list_row_root: false,
            row_key_pending: false,
            class_this: None,
            class_members: FxHashSet::default(),
            class_fn: None,
            renderers: BTreeSet::new(),
            renderer_depth: 0,
            context_site: None,
            context_calls: 0,
        }
    }

    /// A runtime export, imported as `$name`.
    pub fn rt(&mut self, name: &'static str) -> Expression<'a> {
        self.runtime.insert(name);
        self.g.id(&format!("{}{name}", self.prefix))
    }

    /// A client helper, imported as `$$name`.
    pub fn cl(&mut self, name: &'static str) -> Expression<'a> {
        self.client.insert(name);
        self.g.id(&format!("{}${name}", self.prefix))
    }

    /// A fresh local name.
    pub fn fresh(&mut self, base: &str) -> Ident<'a> {
        self.uid += 1;
        self.g.ident(&format!("{}{base}{}", self.prefix, self.uid))
    }

    pub fn symbol_of(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        self.scoping
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }

    pub fn alloc(&self) -> &'a oxc_allocator::Allocator {
        self.g.alloc()
    }

    pub fn take(&self, e: &mut Expression<'a>) -> Expression<'a> {
        e.take_in(&self.g)
    }

    pub fn clone_expr(&self, e: &Expression<'a>) -> Expression<'a> {
        e.clone_in_with_semantic_ids(self.alloc())
    }

    /// Lowers an expression in place and returns it.
    pub fn lowered(&mut self, mut e: Expression<'a>) -> Expression<'a> {
        self.visit_expression(&mut e);
        e
    }

    /// `() => e`
    pub fn thunk(&self, e: Expression<'a>) -> Expression<'a> {
        self.g.arrow(&[], e)
    }

    pub fn warning(&mut self, code: &str, span: Span, message: impl Into<String>) {
        let line = self.source[..(span.start as usize).min(self.source.len())]
            .bytes()
            .filter(|b| *b == b'\n')
            .count()
            + 1;
        let d = Diagnostic::error(message.into())
            .with_severity(krate_diag::Severity::Warning)
            .with_code(code)
            .with_span(self.path, line as i64, 1);
        self.diagnostics.push(d);
    }

    pub fn error(&mut self, code: &str, span: Span, message: impl Into<String>) {
        let line = self.source[..(span.start as usize).min(self.source.len())]
            .bytes()
            .filter(|b| *b == b'\n')
            .count()
            + 1;
        let d =
            Diagnostic::error(message.into())
                .with_code(code)
                .with_span(self.path, line as i64, 1);
        self.diagnostics.push(d);
    }

    // Reads of bound names.

    /// The compiled read of a bound name, or None to keep the reference.
    pub(super) fn read_bind(
        &mut self,
        sym: SymbolId,
        id: &IdentifierReference<'a>,
    ) -> Option<Expression<'a>> {
        let b = self.binds.get(&sym)?;
        let g = &self.g;
        Some(match b {
            Bind::Getter => g.call(g.id(id.name.as_str()), vec![]),
            Bind::Captured(local) => g.id(local.as_str()),
            Bind::Source => return None,
            Bind::Prop { obj, key, default } => {
                let read = g.member(g.id(obj.as_str()), key.as_str());
                match default {
                    None => read,
                    Some(d) => {
                        let d = d.clone_in(self.alloc());
                        let thunk = self.g.arrow(&[], d);
                        let f = self.cl("dflt");
                        self.g.call(f, vec![read, thunk])
                    }
                }
            }
            Bind::Member { base, path } => {
                let (base, path) = (*base, path.clone());
                self.read_path(base, &path)
            }
            Bind::GetterDefault { base, default } => {
                let read = g.call(g.id(base.as_str()), vec![]);
                let d = default.clone_in(self.alloc());
                let thunk = self.g.arrow(&[], d);
                let f = self.cl("dflt");
                self.g.call(f, vec![read, thunk])
            }
            Bind::Rest { base, path, omit } => {
                let (base, path) = (*base, path.clone());
                let omit = g.array(omit.iter().map(|k| self.clone_expr(k)).collect());
                let e = self.read_path(base, &path);
                let f = self.cl("rest");
                self.g.call(f, vec![e, omit])
            }
        })
    }

    /// `base()` and the steps of a pattern after it.
    fn read_path(&mut self, base: Ident<'a>, path: &[PathSeg<'a>]) -> Expression<'a> {
        let mut e = self.g.call(self.g.id(base.as_str()), vec![]);
        for seg in path {
            e = match seg {
                PathSeg::Key(k) => self.g.member(e, k.as_str()),
                PathSeg::Computed(k) => self.g.computed(e, self.clone_expr(k)),
                PathSeg::Index(i) => self.g.index(e, f64::from(*i)),
                PathSeg::From(i) => {
                    let slice = self.g.member(e, "slice");
                    self.g.call(slice, vec![self.g.num(f64::from(*i))])
                }
                PathSeg::Default(d) => {
                    let default = self.thunk(self.clone_expr(d));
                    let f = self.cl("dflt");
                    self.g.call(f, vec![e, default])
                }
            };
        }
        e
    }

    /// A lowered copy of an expression in a pattern (a default, a computed
    /// key), which every read of the name repeats.
    fn pattern_expr(&mut self, e: &Expression<'a>) -> &'a Expression<'a> {
        let e = self.clone_expr(e);
        let e = self.lowered(e);
        self.alloc().alloc(e)
    }

    /// The step a property of an object pattern takes, and its key for
    /// `...rest`.
    fn pattern_key(&mut self, key: &PropertyKey<'a>) -> (PathSeg<'a>, &'a Expression<'a>) {
        if let Some(name) = key.static_name()
            && let Some(name) = name.as_str()
        {
            let name = self.g.ident(name);
            let omit = self.g.str(name.as_str());
            return (PathSeg::Key(name), self.alloc().alloc(omit));
        }
        let key = self.pattern_expr(key.to_expression());
        (PathSeg::Computed(key), key)
    }

    // Dynamic analysis.

    /// Whether an expression can change after it first ran. It can unless
    /// it is shown to read nothing that does (see [`super::inert`]).
    pub fn is_dynamic(&self, e: &Expression<'a>) -> bool {
        match self.liveness(|d| d.visit_expression(e)) {
            Liveness::Fixed => false,
            Liveness::State => true,
            // Read later, a variable of a loop has another value.
            Liveness::Unknown => self.reassigned_locals(e).is_empty(),
        }
    }

    /// The names of reassigned local variables an expression reads: the
    /// index of a loop, a cursor.
    fn reassigned_locals(&self, e: &Expression<'a>) -> Vec<&'a str> {
        struct Reads<'l, 'a, 's> {
            lw: &'l Lower<'a, 's>,
            names: Vec<&'a str>,
        }
        impl<'a> Visit<'a> for Reads<'_, 'a, '_> {
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                let scoping = self.lw.scoping;
                if let Some(sym) = self.lw.symbol_of(id)
                    && scoping.symbol_is_mutated(sym)
                    && scoping.symbol_scope_id(sym) != scoping.root_scope_id()
                    && !self.lw.binds.contains_key(&sym)
                    && !self.names.contains(&id.name.as_str())
                {
                    self.names.push(id.name.as_str());
                }
            }
        }
        let mut r = Reads {
            lw: self,
            names: Vec::new(),
        };
        r.visit_expression(e);
        r.names
    }

    /// The variables a live expression of a render must take with it, as they
    /// are where the markup is made. Elsewhere the caller follows what the
    /// function reads.
    pub(super) fn captured_locals(&self, e: &Expression<'a>) -> Vec<&'a str> {
        if !self.in_render() || self.liveness(|d| d.visit_expression(e)) != Liveness::Unknown {
            return Vec::new();
        }
        self.reassigned_locals(e)
    }

    /// `((i) => () => e)(i)`, or `() => e` without names.
    pub(super) fn thunk_with(&self, names: &[&str], e: Expression<'a>) -> Expression<'a> {
        let thunk = self.thunk(e);
        if names.is_empty() {
            return thunk;
        }
        let args = names.iter().map(|n| self.g.id(n)).collect();
        self.g.call(self.g.arrow(names, thunk), args)
    }

    /// Whether what an expression gives has properties that can change.
    pub fn holds_live(&self, e: &Expression<'a>) -> bool {
        let none = FxHashSet::default();
        !(self.inert).shows(self.scoping, self.fns, Piece::Value(e), &none)
    }

    /// Whether an expression reads something known to change: a getter,
    /// props, a module binding that is reassigned, `this` in a class render,
    /// or a function of the component.
    pub fn follows_state(&self, e: &Expression<'a>) -> bool {
        self.liveness(|d| d.visit_expression(e)) == Liveness::State
    }

    /// [`Self::follows_state`] for an arrow body.
    pub fn body_follows_state(&self, b: &ArrowFunctionBody<'a>) -> bool {
        self.liveness(|d| walk::walk_arrow_function_body(d, b)) == Liveness::State
    }

    /// [`Self::follows_state`] for a function body.
    pub fn function_body_follows_state(&self, b: &FunctionBody<'a>) -> bool {
        self.liveness(|d| walk::walk_function_body(d, b)) == Liveness::State
    }

    /// Whether the value of a form field follows an expression. A `let` or
    /// `var` of the component gives the field its first value only: the
    /// field owns its edits.
    pub(super) fn controls_field(&self, e: &Expression<'a>) -> bool {
        let live = self.liveness(|d| {
            d.variables = false;
            d.visit_expression(e)
        });
        live != Liveness::Fixed && self.is_dynamic(e)
    }

    pub(super) fn liveness(&self, visit: impl FnOnce(&mut Dynamic<'_, 'a, '_>)) -> Liveness {
        let mut d = Dynamic {
            lw: self,
            found: Liveness::Fixed,
            shown: false,
            variables: true,
        };
        visit(&mut d);
        d.found
    }

    /// Registers a pattern's names as reads of `base()` (a getter).
    pub fn bind_pattern_from(
        &mut self,
        pat: &BindingPattern<'a>,
        base: Ident<'a>,
        path: Vec<PathSeg<'a>>,
    ) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(sym) = id.symbol_id.get() {
                    let b = if path.is_empty() {
                        Bind::Getter
                    } else {
                        Bind::Member { base, path }
                    };
                    self.binds.insert(sym, b);
                }
            }
            BindingPattern::ObjectPattern(o) => {
                let mut taken = Vec::new();
                for p in &o.properties {
                    let (step, key) = self.pattern_key(&p.key);
                    taken.push(key);
                    let mut sub = path.clone();
                    sub.push(step);
                    self.bind_pattern_from(&p.value, base, sub);
                }
                if let Some(rest) = &o.rest
                    && let BindingPattern::BindingIdentifier(id) = &rest.argument
                    && let Some(sym) = id.symbol_id.get()
                {
                    self.binds.insert(
                        sym,
                        Bind::Rest {
                            base,
                            path: path.clone(),
                            omit: taken,
                        },
                    );
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for (i, el) in a.elements.iter().enumerate() {
                    let Some(el) = el.as_binding_pattern() else {
                        continue;
                    };
                    let mut sub = path.clone();
                    sub.push(PathSeg::Index(i as u32));
                    self.bind_pattern_from(el, base, sub);
                }
                if let Some(rest) = &a.rest {
                    let mut sub = path;
                    sub.push(PathSeg::From(a.elements.len() as u32));
                    self.bind_pattern_from(&rest.argument, base, sub);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                let default = self.pattern_expr(&ap.right);
                let mut path = path;
                path.push(PathSeg::Default(default));
                self.bind_pattern_from(&ap.left, base, path);
            }
        }
    }

    // Render functions.

    pub fn in_render(&self) -> bool {
        !self.frames.is_empty()
    }

    /// The re-render triggers of the innermost render function.
    pub fn render_triggers(&mut self) -> Expression<'a> {
        let f = self.frames.last_mut().expect("in a render function");
        f.first_trigger.get_or_insert(f.getters.len());
        let name = f.render;
        self.g.id(name.as_str())
    }

    /// Lowers a component or custom hook body.
    pub fn lower_render_fn(
        &mut self,
        kind: RenderKind,
        params: &mut FormalParameters<'a>,
        body: &mut FunctionBody<'a>,
    ) {
        let render = self.fresh("render");
        self.frames.push(Frame {
            props: None,
            getters: Vec::new(),
            render,
            first_trigger: None,
            form_status: None,
        });
        let mut out: Vec<Statement<'a>> = Vec::new();
        match kind {
            RenderKind::Component | RenderKind::ForwardRef => {
                self.bind_props(params, kind, &mut out)
            }
            RenderKind::Hook => self.bind_hook_params(params, &mut out),
        }
        let stmts: Vec<Statement<'a>> = body.statements.take_in(&self.g).into_iter().collect();
        self.render_body(kind, stmts, &mut out);

        let frame = self.frames.pop().expect("frame");
        if let Some(initialized) = frame.first_trigger {
            let mut items: Vec<Expression<'a>> = frame
                .getters
                .iter()
                .map(|n| self.g.call(self.g.id(n.as_str()), vec![]))
                .collect();
            if let Some(p) = frame.props {
                let deps = self.rt("krateDepsOf");
                let call = self.g.call(deps, vec![self.g.id(p.as_str())]);
                let spread = ArrayExpressionElement::new_spread_element(SPAN, call, &self.g);
                let mut arr = self.g.array(std::mem::take(&mut items));
                if let Expression::ArrayExpression(a) = &mut arr {
                    a.elements.push(spread);
                }
                items.push(arr);
            } else {
                let arr = self.g.array(std::mem::take(&mut items));
                items.push(arr);
            }
            let arr = items.pop().expect("array");
            let mut f = self.g.arrow(&[], arr);
            if initialized < frame.getters.len() {
                // Setup can read a derived value before later hooks bind
                // their getters. Attach those subscriptions before rendering.
                let wrap = self.rt("krateRenderDeps");
                f = self.g.call(wrap, vec![f]);
                let ready = self.g.member(self.g.id(frame.render.as_str()), "ready");
                let end = out.len()
                    - usize::from(matches!(out.last(), Some(Statement::ReturnStatement(_))));
                out.insert(end, self.g.expr_stmt(self.g.call(ready, vec![])));
            }
            out.insert(
                0,
                self.g.declare(
                    VariableDeclarationKind::Const,
                    self.g.binding(frame.render.as_str()),
                    f,
                ),
            );
        }
        let stmts = if matches!(kind, RenderKind::Component | RenderKind::ForwardRef) {
            // A component body subscribes nothing: a region that creates
            // it must not re-render when the component's setup reads.
            let inner = self.g.arrow_block(&[], out);
            let untrack = self.rt("untrack");
            vec![self.g.ret(self.g.call(untrack, vec![inner]))]
        } else {
            out
        };
        body.statements = self.g.vec_from(stmts);
    }

    /// Lowers the statements of a render function: setup, then the render.
    pub fn render_body(
        &mut self,
        kind: RenderKind,
        stmts: Vec<Statement<'a>>,
        out: &mut Vec<Statement<'a>>,
    ) {
        let outer_ids = self.nested_ids.replace(Vec::new());
        let outer_reruns = std::mem::take(&mut self.reruns);
        // `if (!context) throw ..` before a hook is a check of the setup.
        let split = stmts
            .iter()
            .enumerate()
            .position(|(i, s)| {
                is_render_control(s)
                    && !(only_throws(s)
                        && stmts[i + 1..].iter().any(|s| self.statement_calls_hook(s)))
            })
            .unwrap_or(stmts.len());
        for st in &stmts {
            self.collect_dep_functions(st);
            self.check_hook_rules(st);
        }
        let mut setup: Vec<Option<Statement<'a>>> = Vec::new();
        let mut tail = Vec::new();
        for (i, s) in stmts.into_iter().enumerate() {
            if i < split {
                setup.push(Some(s));
            } else {
                tail.push(s);
            }
        }
        for i in 0..setup.len() {
            let Some(s) = setup[i].take() else { continue };
            // A single branch can compute several results. Deriving just
            // the last one leaves earlier reads at their initial values.
            if let Some(first) = literal_local(&s)
                && setup
                    .get(i + 1)
                    .and_then(Option::as_ref)
                    .and_then(literal_local)
                    .is_some()
            {
                let mut vars = vec![first];
                vars.extend(
                    setup[i + 1..]
                        .iter()
                        .map_while(|slot| literal_local(slot.as_ref()?)),
                );
                let end = i + vars.len();
                if let Some(Some(branch @ Statement::IfStatement(_))) = setup.get(end)
                    && vars.iter().all(|&sym| {
                        let writes = assignment_count(branch, sym, self.scoping);
                        writes > 0
                            && self
                                .scoping
                                .get_resolved_references(sym)
                                .filter(|r| r.is_write())
                                .count()
                                == writes
                    })
                {
                    let mut group = vec![s];
                    group.extend(setup[i + 1..=end].iter_mut().filter_map(Option::take));
                    self.render_variable_block(&vars, group, out);
                    continue;
                }
            }
            // `let x; ...; x = ...`: a value the render computes in steps.
            if let Some(sym) = render_variable(&s)
                && let Some(last) = (i + 1..setup.len()).rev().find(|j| {
                    setup[*j]
                        .as_ref()
                        .is_some_and(|t| assigns(t, sym, self.scoping))
                })
                // A lazy getter cannot cross intervening setup statements.
                && setup[i + 1..=last].iter().all(|slot| {
                    slot.as_ref().is_some_and(|t| assigns(t, sym, self.scoping))
                })
            {
                let mut group = vec![s];
                for slot in setup.iter_mut().take(last + 1).skip(i + 1) {
                    if slot.as_ref().is_some_and(|t| assigns(t, sym, self.scoping)) {
                        group.push(slot.take().expect("statement"));
                    }
                }
                self.render_variable_block(&[sym], group, out);
                continue;
            }
            self.setup_statement(s, out);
        }
        self.render_tail(kind, tail, out);
        self.reruns = outer_reruns;
        let ids = std::mem::replace(&mut self.nested_ids, outer_ids).expect("render body");
        if !ids.is_empty() {
            out.splice(0..0, ids);
        }
    }

    /// KR2008: a hook inside a condition or loop of a render body.
    fn check_hook_rules(&mut self, st: &Statement<'a>) {
        struct Rules<'l, 'a, 's> {
            lw: &'l Lower<'a, 's>,
            depth: u32,
            found: Option<(Span, String)>,
        }
        impl<'a> Visit<'a> for Rules<'_, 'a, '_> {
            fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
                if self.depth > 0 && self.found.is_none() {
                    let api = self.lw.imports.api_of(self.lw.scoping, &c.callee);
                    let custom = matches!(c.callee.without_parentheses(), Expression::Identifier(id) if is_hook_name(id.name.as_str()));
                    if api.is_some_and(|a| a.is_hook()) || custom {
                        let name = match c.callee.without_parentheses() {
                            Expression::Identifier(id) => id.name.to_string(),
                            _ => "hook".to_owned(),
                        };
                        self.found = Some((c.span, name));
                    }
                }
                walk::walk_call_expression(self, c);
            }
            fn visit_if_statement(&mut self, s: &IfStatement<'a>) {
                self.visit_expression(&s.test);
                self.depth += 1;
                self.visit_statement(&s.consequent);
                if let Some(a) = &s.alternate {
                    self.visit_statement(a);
                }
                self.depth -= 1;
            }
            fn visit_for_statement(&mut self, s: &ForStatement<'a>) {
                self.depth += 1;
                walk::walk_for_statement(self, s);
                self.depth -= 1;
            }
            fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
                self.depth += 1;
                walk::walk_for_of_statement(self, s);
                self.depth -= 1;
            }
            fn visit_for_in_statement(&mut self, s: &ForInStatement<'a>) {
                self.depth += 1;
                walk::walk_for_in_statement(self, s);
                self.depth -= 1;
            }
            fn visit_while_statement(&mut self, s: &WhileStatement<'a>) {
                self.depth += 1;
                walk::walk_while_statement(self, s);
                self.depth -= 1;
            }
            fn visit_switch_statement(&mut self, s: &SwitchStatement<'a>) {
                self.depth += 1;
                walk::walk_switch_statement(self, s);
                self.depth -= 1;
            }
            fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
            fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
            fn visit_class(&mut self, _: &Class<'a>) {}
        }
        let mut r = Rules {
            lw: self,
            depth: 0,
            found: None,
        };
        r.visit_statement(st);
        if let Some((span, name)) = r.found {
            self.error(
                "KR2008",
                span,
                format!("{name} is called inside a condition or loop: hooks must run in the same order on every render"),
            );
        }
    }

    /// Records the identifiers in hook dependency arrays (`[fetchUser]`).
    fn collect_dep_functions(&mut self, st: &Statement<'a>) {
        let call = match st {
            Statement::ExpressionStatement(es) => match es.expression.without_parentheses() {
                Expression::CallExpression(c) => c,
                _ => return,
            },
            Statement::VariableDeclaration(d) => {
                for decl in &d.declarations {
                    if let Some(Expression::CallExpression(c)) =
                        decl.init.as_ref().map(|e| e.without_parentheses())
                    {
                        self.collect_from_call(c);
                    }
                }
                return;
            }
            _ => return,
        };
        self.collect_from_call(call);
    }

    fn collect_from_call(&mut self, c: &CallExpression<'a>) {
        let at = match self.imports.api_of(self.scoping, &c.callee) {
            Some(
                Api::UseEffect
                | Api::UseLayoutEffect
                | Api::UseInsertionEffect
                | Api::UseMemo
                | Api::UseCallback,
            ) => 1,
            Some(Api::UseImperativeHandle) => 2,
            _ => return,
        };
        let Some(Expression::ArrayExpression(arr)) =
            c.arguments.get(at).and_then(|a| a.as_expression())
        else {
            return;
        };
        for el in &arr.elements {
            if let Some(Expression::Identifier(id)) = el.as_expression()
                && let Some(sym) = self.symbol_of(id)
            {
                self.dep_functions.insert(sym);
            }
        }
    }

    /// `let x = a; if (c) x = b;` as `const x = krateDerived(() => { ...; return x; })`.
    fn render_variable_block(
        &mut self,
        vars: &[SymbolId],
        mut group: Vec<Statement<'a>>,
        out: &mut Vec<Statement<'a>>,
    ) {
        for s in group.iter_mut() {
            self.lift_statement(s, out);
        }
        self.runs_again(|lw| {
            for s in group.iter_mut() {
                lw.visit_statement(s);
            }
        });
        let (name, result) = if let [sym] = vars {
            let name = self.scoping.symbol_name(*sym);
            self.binds.insert(*sym, Bind::Getter);
            (name.to_owned(), self.g.id(name))
        } else {
            let base = self.fresh("values");
            let mut items = Vec::with_capacity(vars.len());
            for (index, &sym) in vars.iter().enumerate() {
                items.push(self.g.id(self.scoping.symbol_name(sym)));
                self.binds.insert(
                    sym,
                    Bind::Member {
                        base,
                        path: vec![PathSeg::Index(index as u32)],
                    },
                );
            }
            (base.to_string(), self.g.array(items))
        };
        group.push(self.g.ret(result));
        let body = self.g.arrow_block(&[], group);
        let triggers = self.render_triggers();
        let derived = self.rt("krateDerived");
        out.push(
            self.g
                .const_decl(&name, self.g.call(derived, vec![body, triggers])),
        );
    }

    /// Binds a component's props parameter: a destructured parameter
    /// becomes reads of a `$props` object, so the props stay live.
    fn bind_props(
        &mut self,
        params: &mut FormalParameters<'a>,
        kind: RenderKind,
        out: &mut Vec<Statement<'a>>,
    ) {
        let props_name: Ident<'a>;
        if let Some(first) = params.items.first_mut() {
            match &first.pattern {
                BindingPattern::BindingIdentifier(id) => {
                    props_name = id.name;
                    if let Some(sym) = id.symbol_id.get() {
                        self.binds.insert(sym, Bind::Source);
                    }
                }
                _ => {
                    props_name = self.fresh("props");
                    let pat = first.pattern.take_in(&self.g);
                    first.pattern = self.g.binding(props_name.as_str());
                    self.bind_props_pattern(&pat, props_name, out);
                }
            }
        } else {
            props_name = self.fresh("props");
            let p = FormalParameter::new_plain(SPAN, self.g.binding(props_name.as_str()), &self.g);
            params.items.push(p);
        }
        if kind == RenderKind::ForwardRef && params.items.len() > 1 {
            // forwardRef((props, ref) => ...): the ref is the `ref` prop.
            let second = params.items.remove(1);
            let read = self.g.member(self.g.id(props_name.as_str()), "ref");
            out.push(
                self.g
                    .declare(VariableDeclarationKind::Const, second.pattern, read),
            );
        }
        params.items.truncate(1);
        if let Some(f) = self.frames.last_mut() {
            f.props = Some(props_name);
        }
    }

    fn bind_props_pattern(
        &mut self,
        pat: &BindingPattern<'a>,
        obj: Ident<'a>,
        out: &mut Vec<Statement<'a>>,
    ) {
        match pat {
            BindingPattern::ObjectPattern(o) => {
                let mut taken = Vec::new();
                for p in &o.properties {
                    let (step, omit) = self.pattern_key(&p.key);
                    taken.push(omit);
                    let (target, default) = match &p.value {
                        BindingPattern::AssignmentPattern(ap) => (&ap.left, Some(&ap.right)),
                        other => (other, None),
                    };
                    match (target, &step) {
                        (BindingPattern::BindingIdentifier(id), &PathSeg::Key(key)) => {
                            if let Some(sym) = id.symbol_id.get() {
                                let default = default.map(|d| {
                                    let d = self.clone_expr(d);
                                    self.lowered(d)
                                });
                                self.binds.insert(sym, Bind::Prop { obj, key, default });
                            }
                        }
                        _ => {
                            // A nested pattern or a computed key: bind it to
                            // a getter of the prop.
                            let base = match target {
                                BindingPattern::BindingIdentifier(id) => id.name,
                                _ => self.fresh("p"),
                            };
                            let object = self.g.id(obj.as_str());
                            let mut read = match &step {
                                PathSeg::Key(key) => self.g.member(object, key.as_str()),
                                _ => self.g.computed(object, self.clone_expr(omit)),
                            };
                            if let Some(d) = default {
                                let d = self.clone_expr(d);
                                let d = self.lowered(d);
                                let d = self.thunk(d);
                                let f = self.cl("dflt");
                                read = self.g.call(f, vec![read, d]);
                            }
                            let thunk = self.thunk(read);
                            out.push(self.g.const_decl(base.as_str(), thunk));
                            self.bind_pattern_from(target, base, Vec::new());
                        }
                    }
                }
                if let Some(rest) = &o.rest
                    && let BindingPattern::BindingIdentifier(id) = &rest.argument
                {
                    let omit = self
                        .g
                        .array(taken.iter().map(|k| self.clone_expr(k)).collect());
                    let f = self.cl("rest");
                    let init = self.g.call(f, vec![self.g.id(obj.as_str()), omit]);
                    out.push(self.g.const_decl(id.name.as_str(), init));
                    if let Some(sym) = id.symbol_id.get() {
                        self.binds.insert(sym, Bind::Source);
                    }
                }
            }
            BindingPattern::AssignmentPattern(ap) => self.bind_props_pattern(&ap.left, obj, out),
            _ => {}
        }
    }

    /// Custom hook parameters are getters: call sites pass `() => arg`.
    fn bind_hook_params(
        &mut self,
        params: &mut FormalParameters<'a>,
        out: &mut Vec<Statement<'a>>,
    ) {
        for p in params.items.iter_mut() {
            if let Some(initializer) = p.initializer.take() {
                // An omitted argument needs a callable getter. Apply the
                // default to its value so a supplied getter can also switch
                // to and from undefined. Share one result across reads.
                let arg = self.fresh("arg");
                let pat = p.pattern.take_in(&self.g);
                p.pattern = self.g.binding(arg.as_str());
                p.initializer = Some(self.g.boxed(self.thunk(self.g.undefined())));
                let default = self.lowered(initializer.unbox());
                let read = self.g.call(self.g.id(arg.as_str()), vec![]);
                let dflt = self.cl("dflt");
                let value = self.g.call(dflt, vec![read, self.thunk(default)]);
                let derived = self.rt("krateDerived");
                let getter = self.g.call(derived, vec![self.thunk(value)]);
                let base = match &pat {
                    BindingPattern::BindingIdentifier(id) => id.name,
                    _ => self.fresh("param"),
                };
                out.push(self.g.const_decl(base.as_str(), getter));
                self.bind_pattern_from(&pat, base, Vec::new());
                if let Some(f) = self.frames.last_mut() {
                    f.getters.push(base);
                }
                continue;
            }
            match &p.pattern {
                BindingPattern::BindingIdentifier(id) => {
                    if let Some(sym) = id.symbol_id.get() {
                        self.binds.insert(sym, Bind::Getter);
                        let name = id.name;
                        if let Some(f) = self.frames.last_mut() {
                            f.getters.push(name);
                        }
                    }
                }
                BindingPattern::AssignmentPattern(_)
                | BindingPattern::ObjectPattern(_)
                | BindingPattern::ArrayPattern(_) => {
                    let base = self.fresh("arg");
                    let pat = p.pattern.take_in(&self.g);
                    p.pattern = self.g.binding(base.as_str());
                    match &pat {
                        BindingPattern::AssignmentPattern(ap) => {
                            // `(x = d)`: x reads `dflt(base(), () => d)`.
                            if let BindingPattern::BindingIdentifier(id) = &ap.left
                                && let Some(sym) = id.symbol_id.get()
                            {
                                let d = self.clone_expr(&ap.right);
                                let default = self.lowered(d);
                                self.binds
                                    .insert(sym, Bind::GetterDefault { base, default });
                            }
                        }
                        other => self.bind_pattern_from(other, base, Vec::new()),
                    }
                    if let Some(f) = self.frames.last_mut() {
                        f.getters.push(base);
                    }
                }
            }
        }
    }

    /// A statement before the render: declarations become signals and
    /// getters, hook calls are lowered, anything else runs once.
    fn setup_statement(&mut self, stmt: Statement<'a>, out: &mut Vec<Statement<'a>>) {
        let mut stmt = stmt;
        if !matches!(
            stmt,
            Statement::VariableDeclaration(_) | Statement::ExpressionStatement(_)
        ) {
            self.lift_statement(&mut stmt, out);
        }
        match stmt {
            s if is_render_control(&s) => {
                let mut s = s;
                self.visit_statement(&mut s);
                out.push(s);
            }
            Statement::VariableDeclaration(mut decl) => {
                let kind = decl.kind;
                for mut d in decl.declarations.take_in(&self.g) {
                    self.setup_declarator(kind, &mut d, out);
                }
            }
            Statement::ExpressionStatement(mut es) => {
                self.lift_arguments(&mut es.expression, out);
                if let Expression::CallExpression(_) = es.expression.without_parentheses()
                    && let Some(stmt) = self.hook_statement(&mut es.expression)
                {
                    out.extend(stmt);
                    return;
                }
                // `onMount(...)`, `createEffect(...)`, `@krate/three`'s
                // `createFrame(...)`, and custom `use*` hook statements:
                // set up once synchronously during component setup.
                if let Expression::CallExpression(c) = es.expression.without_parentheses()
                    && (self.imports.is_lifecycle_call(self.scoping, &c.callee)
                        || self.creates(&c.callee).is_some()
                        || self.is_custom_hook_callee(&c.callee)
                        || matches!(
                            c.callee.without_parentheses(),
                            Expression::Identifier(id) if is_hook_name(id.name.as_str())
                        ))
                {
                    let mut s = Statement::ExpressionStatement(es);
                    self.visit_statement(&mut s);
                    out.push(s);
                    return;
                }
                self.render_statement(Statement::ExpressionStatement(es), out);
            }
            Statement::FunctionDeclaration(_)
            | Statement::ClassDeclaration(_)
            | Statement::EmptyStatement(_) => {
                let mut s = stmt;
                self.visit_statement(&mut s);
                out.push(s);
            }
            other => self.render_statement(other, out),
        }
    }

    /// A statement React runs on every render: it runs now and again
    /// whenever the component would re-render.
    fn render_statement(&mut self, mut s: Statement<'a>, out: &mut Vec<Statement<'a>>) {
        self.runs_again(|lw| lw.visit_statement(&mut s));
        let triggers = self.render_triggers();
        let read = self.g.expr_stmt(self.g.call(triggers, vec![]));
        let body = self.g.arrow_block(&[], vec![read, s]);
        let eff = self.rt("createEffect");
        out.push(self.g.expr_stmt(self.g.call(eff, vec![body])));
    }

    fn setup_declarator(
        &mut self,
        kind: VariableDeclarationKind,
        d: &mut VariableDeclarator<'a>,
        out: &mut Vec<Statement<'a>>,
    ) {
        let Some(mut init) = d.init.take() else {
            out.push(
                self.g
                    .declare(kind, d.id.take_in(&self.g), self.g.undefined()),
            );
            return;
        };
        // A hook call.
        self.lift_arguments(&mut init, out);
        if let Some(stmts) = self.hook_declarator(&d.id, &mut init) {
            out.extend(stmts);
            return;
        }
        let inner = init.without_parentheses();
        let is_fn = matches!(
            inner,
            Expression::ArrowFunctionExpression(_)
                | Expression::FunctionExpression(_)
                | Expression::ClassExpression(_)
        );
        // `const { a, b } = props`
        if let (BindingPattern::ObjectPattern(_), Expression::Identifier(id)) = (&d.id, inner)
            && let Some(sym) = self.symbol_of(id)
            && matches!(self.binds.get(&sym), Some(Bind::Source))
            && self
                .frames
                .last()
                .and_then(|f| f.props)
                .is_some_and(|p| p == id.name)
        {
            let obj = id.name;
            let pat = d.id.take_in(&self.g);
            self.bind_props_pattern(&pat, obj, out);
            return;
        }
        // A resource is made once; its properties are read where they are
        // used.
        let reads = self.live.pattern_reads(self.scoping, &d.id, &init);
        if kind == VariableDeclarationKind::Const
            && (reads || self.live.gives_object(self.scoping, &init))
            && self.is_made_once(&init)
        {
            if reads {
                let value = self.fresh("live");
                let base = self.fresh("d");
                self.bind_pattern_from(&d.id, base, Vec::new());
                let init = self.lowered(init);
                out.push(self.g.const_decl(value.as_str(), init));
                let get = self.thunk(self.g.id(value.as_str()));
                out.push(self.g.const_decl(base.as_str(), get));
            } else {
                let init = self.lowered(init);
                out.push(self.g.declare(kind, d.id.take_in(&self.g), init));
            }
            return;
        }
        // A function React re-creates on every render and an effect or memo
        // depends on: a new identity whenever the component re-renders.
        if is_fn
            && kind == VariableDeclarationKind::Const
            && let BindingPattern::BindingIdentifier(id) = &d.id
            && let Some(sym) = id.symbol_id.get()
            && self.dep_functions.contains(&sym)
            && self.function_follows_state(&init)
        {
            let init = self.lowered(init);
            let thunk = self.thunk(init);
            let triggers = self.render_triggers();
            let derived = self.rt("krateDerived");
            let call = self.g.call(derived, vec![thunk, triggers]);
            self.binds.insert(sym, Bind::Getter);
            out.push(self.g.declare(kind, d.id.take_in(&self.g), call));
            return;
        }
        let live = if is_fn {
            Liveness::Fixed
        } else {
            self.liveness(|v| v.visit_expression(&init))
        };
        let dynamic = live == Liveness::State;
        // `let x = count()` that nothing assigns is a constant.
        let constant = kind == VariableDeclarationKind::Const
            || d.id.get_binding_identifiers().iter().all(|id| {
                id.symbol_id.get().is_some_and(|s| {
                    !self.scoping.symbol_is_mutated(s)
                        && self.scoping.symbol_redeclarations(s).is_empty()
                })
            });
        if dynamic
            && constant
            && let Some(creates) = self.creates_state(&init)
        {
            // State lives as long as the component: its initial value is
            // read once, whatever changes later.
            if creates == Creates::Resource {
                self.live_source(&mut init);
            }
            let init = self.lowered(init);
            if matches!(creates, Creates::Resource | Creates::Function) {
                // Its properties (`data.loading`) may read signals.
                self.bind_live(&d.id);
            }
            out.push(self.g.declare(kind, d.id.take_in(&self.g), init));
            return;
        }
        // Something the compiler cannot see through: what it gave is kept if
        // it was made here, and read again if it is data.
        let unknown = (live == Liveness::Unknown
            || !is_fn && !d.id.is_binding_identifier() && self.holds_live(&init))
            && self.reassigned_locals(&init).is_empty();
        if constant && (dynamic || unknown && !self.sets_up(&init)) {
            if kind != VariableDeclarationKind::Const {
                let ids = d.id.get_binding_identifiers();
                self.variables
                    .extend(ids.iter().filter_map(|id| id.symbol_id.get()));
            }
            // A value React recomputes on every render.
            let init = self.runs_again(|lw| lw.lowered(init));
            let thunk = self.thunk(init);
            let call = if dynamic {
                let triggers = self.render_triggers();
                let derived = self.rt("krateDerived");
                self.g.call(derived, vec![thunk, triggers])
            } else {
                let now = self.cl("now");
                self.g.call(now, vec![thunk])
            };
            match &d.id {
                BindingPattern::BindingIdentifier(id) => {
                    if let Some(sym) = id.symbol_id.get() {
                        self.binds.insert(sym, Bind::Getter);
                    }
                    out.push(self.g.declare(kind, d.id.take_in(&self.g), call));
                }
                pat => {
                    let base = self.fresh("d");
                    self.bind_pattern_from(pat, base, Vec::new());
                    out.push(self.g.const_decl(base.as_str(), call));
                }
            }
            return;
        }
        let init = self.lowered(init);
        out.push(self.g.declare(kind, d.id.take_in(&self.g), init));
    }

    /// Whether an expression is a part of what a call that creates state
    /// gives: `createSignal(0)[0]`, `make(id).loading`.
    fn makes_state(&self, e: &Expression<'a>) -> bool {
        match e.get_inner_expression() {
            Expression::StaticMemberExpression(m) => self.makes_state(&m.object),
            Expression::ComputedMemberExpression(m) => self.makes_state(&m.object),
            Expression::CallExpression(c) => {
                self.creates(&c.callee).is_some()
                    || self.live.makes_one(self.scoping, e)
                    || self.makes_state(&c.callee)
            }
            _ => false,
        }
    }

    /// Whether an initializer sets something up that lives as long as the
    /// component: it creates state, calls a hook or a function of the
    /// runtime, or makes an instance.
    fn sets_up(&self, init: &Expression<'a>) -> bool {
        let mut e = init.get_inner_expression();
        loop {
            e = match e {
                Expression::StaticMemberExpression(m) => m.object.get_inner_expression(),
                Expression::ComputedMemberExpression(m) => m.object.get_inner_expression(),
                Expression::AwaitExpression(_)
                | Expression::ImportExpression(_)
                | Expression::NewExpression(_) => return true,
                _ => break,
            };
        }
        let Expression::CallExpression(c) = e else {
            return false;
        };
        let (name, from) = match c.callee.get_inner_expression() {
            Expression::Identifier(id) => (id.name.as_str(), Some(id)),
            Expression::StaticMemberExpression(m) => (
                m.property.name.as_str(),
                match m.object.get_inner_expression() {
                    Expression::Identifier(id) => Some(id),
                    _ => None,
                },
            ),
            _ => ("", None),
        };
        is_hook_name(name)
            || from
                .and_then(|id| self.symbol_of(id))
                .is_some_and(|s| self.imports.is_runtime(s))
            || self.creates_state(init).is_some()
    }

    /// Whether an initializer with a live value gives the same one for the
    /// component's whole life: a call without changing arguments (what a
    /// callback reads does not count), or a path to one that is.
    fn is_made_once(&self, init: &Expression<'a>) -> bool {
        match init.without_parentheses() {
            Expression::Identifier(id) => self.symbol_of(id).is_none_or(|s| {
                !self.mutable.contains(&s)
                    && !self.fns.mutable_locals.contains(&s)
                    && matches!(self.binds.get(&s), None | Some(Bind::Source))
            }),
            Expression::StaticMemberExpression(m) => self.is_made_once(&m.object),
            Expression::ComputedMemberExpression(m) => {
                (m.static_property_name().is_some()
                    || matches!(m.expression, Expression::NumericLiteral(_)))
                    && self.is_made_once(&m.object)
            }
            Expression::CallExpression(c) => {
                self.is_made_once(&c.callee)
                    && c.arguments.iter().enumerate().all(|(i, a)| {
                        match a.as_expression().map(|e| e.without_parentheses()) {
                            Some(
                                Expression::ArrowFunctionExpression(_)
                                | Expression::FunctionExpression(_),
                            ) => true,
                            // Its options are read once.
                            Some(_)
                                if i == 2 && self.live.makes_resource(self.scoping, &c.callee) =>
                            {
                                true
                            }
                            Some(e) => !self.follows_state(e),
                            None => false,
                        }
                    })
            }
            _ => false,
        }
    }

    /// The statements from the first one that can return: the render.
    fn render_tail(
        &mut self,
        kind: RenderKind,
        mut tail: Vec<Statement<'a>>,
        out: &mut Vec<Statement<'a>>,
    ) {
        if tail.is_empty() {
            return;
        }
        for s in tail.iter_mut() {
            self.lift_statement(s, out);
        }
        // `if (a) return x; if (b) return y; return z;` renders
        // `a ? x : b ? y : z`: a branch is kept while it stays selected.
        let tail = match if_return_chain(tail, &self.g) {
            Ok(single) => vec![single],
            Err(tail) => tail,
        };
        if tail.len() == 1
            && let Statement::ReturnStatement(_) = &tail[0]
        {
            let Some(Statement::ReturnStatement(mut r)) = tail.into_iter().next() else {
                unreachable!()
            };
            let value = match r.argument.take() {
                Some(e) => match kind {
                    RenderKind::Hook => self.hook_return(e),
                    _ => {
                        let element = is_intrinsic_element(&e);
                        self.list_row_root = std::mem::take(&mut self.row_key_pending);
                        let v = self.child(e);
                        match self.frames.last().and_then(|f| f.form_status) {
                            Some(fs) if element => {
                                let f = self.cl("withStatus");
                                self.g.call(f, vec![v, self.g.id(fs.as_str())])
                            }
                            _ if element => v,
                            _ => self.root(v),
                        }
                    }
                },
                None => self.g.null(),
            };
            out.push(self.g.ret(value));
            return;
        }
        if kind == RenderKind::Hook {
            // A hook with early returns: the result is derived.
            let mut stmts = tail;
            self.runs_again(|lw| {
                for s in stmts.iter_mut() {
                    lw.visit_statement(s);
                }
            });
            let body = self.g.arrow_block(&[], stmts);
            let triggers = self.render_triggers();
            let derived = self.rt("krateDerived");
            out.push(self.g.ret(self.g.call(derived, vec![body, triggers])));
            return;
        }
        // Several returns: the render is a region that runs the statements
        // and renders what they return.
        let mut stmts = tail;
        self.render_returns = self.render_returns.saturating_add(1);
        self.runs_again(|lw| {
            for s in stmts.iter_mut() {
                lw.visit_statement(s);
            }
        });
        self.render_returns -= 1;
        let body = self.g.arrow_block(&[], stmts);
        let dyn_ = self.cl("dyn");
        let region = self.g.call(dyn_, vec![body]);
        let v = self.root(region);
        out.push(self.g.ret(v));
    }

    /// `root(v)`: what a component renders when it is not one element.
    pub fn root(&mut self, v: Expression<'a>) -> Expression<'a> {
        let f = self.cl("root");
        self.g.call(f, vec![v])
    }

    /// The value a custom hook returns: React computes it on every render,
    /// so anything but a constant or a function is derived.
    fn hook_return(&mut self, mut e: Expression<'a>) -> Expression<'a> {
        // `return useContext(Ctx)`: a lifted call is a getter, and stable
        // values (a ref, a callback) are returned as they are.
        match e.without_parentheses_mut() {
            Expression::CallExpression(c) if c.arguments.is_empty() => {
                if let Expression::Identifier(id) = &c.callee
                    && self.lifted.contains(&id.name)
                {
                    let getter = c.callee.take_in(&self.g);
                    let derived = self.rt("krateDerived");
                    return self.g.call(derived, vec![getter]);
                }
            }
            Expression::Identifier(id) if id.reference_id.get().is_none() => return e,
            _ => {}
        }
        // `return createSignal(start)`: the state itself.
        if self.creates_state(&e).is_some() {
            return self.lowered(e);
        }
        let constant = matches!(
            e.without_parentheses(),
            Expression::ArrowFunctionExpression(_)
                | Expression::FunctionExpression(_)
                | Expression::StringLiteral(_)
                | Expression::NumericLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
        );
        if constant {
            return self.lowered(e);
        }
        let e = self.runs_again(|lw| lw.lowered(e));
        let thunk = self.thunk(e);
        let triggers = self.render_triggers();
        let derived = self.rt("krateDerived");
        self.g.call(derived, vec![thunk, triggers])
    }
}

/// Whether a body statement starts the render: it can return or throw.
fn is_render_control(s: &Statement<'_>) -> bool {
    struct Finder {
        found: bool,
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
            self.found = true;
        }
        fn visit_throw_statement(&mut self, _: &ThrowStatement<'a>) {
            self.found = true;
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    if matches!(
        s,
        Statement::VariableDeclaration(_) | Statement::FunctionDeclaration(_)
    ) {
        return false;
    }
    let mut f = Finder { found: false };
    f.visit_statement(s);
    f.found
}

/// Whether a statement can end the render only by throwing.
fn only_throws(s: &Statement<'_>) -> bool {
    struct Returns(bool);
    impl<'a> Visit<'a> for Returns {
        fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
            self.0 = true;
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut r = Returns(false);
    r.visit_statement(s);
    !r.0
}

/// Whether an expression can change after it first ran.
fn root_ident<'a>(mut expr: &'a Expression<'a>) -> Option<&'a IdentifierReference<'a>> {
    loop {
        match expr.without_parentheses() {
            Expression::Identifier(id) => return Some(id),
            Expression::StaticMemberExpression(m) => expr = &m.object,
            Expression::ComputedMemberExpression(m) => expr = &m.object,
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => expr = &m.object,
                ChainElement::ComputedMemberExpression(m) => expr = &m.object,
                _ => return None,
            },
            _ => return None,
        }
    }
}

/// What makes an expression live.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Liveness {
    /// Nothing: it has one value.
    Fixed,
    /// It calls or reads into something the compiler cannot see through.
    Unknown,
    /// It reads state, props or a function of the component.
    State,
}

pub(super) struct Dynamic<'l, 'a, 's> {
    lw: &'l Lower<'a, 's>,
    found: Liveness,
    /// Inside a call or a read that is shown not to change: only what was
    /// bound since then counts.
    shown: bool,
    /// Whether [`Lower::variables`] count.
    variables: bool,
}

impl Dynamic<'_, '_, '_> {
    fn find(&mut self, found: Liveness) {
        self.found = self.found.max(found);
    }

    /// Walks a call or a read of a property, which is live unless it is
    /// shown not to be. `makes`: it creates state, which a read that runs
    /// again would create again, forever.
    fn part(
        &mut self,
        piece: Piece<'_, '_>,
        live: Liveness,
        makes: bool,
        walk: impl FnOnce(&mut Self),
    ) {
        let outer = self.shown;
        if makes && live != Liveness::State {
            self.shown = true;
        } else if !outer {
            let none = FxHashSet::default();
            let given = if self.variables {
                &none
            } else {
                &self.lw.variables
            };
            self.shown = (self.lw.inert).shows(self.lw.scoping, self.lw.fns, piece, given);
            if !self.shown {
                self.find(live);
            }
        }
        walk(self);
        self.shown = outer;
    }
}

impl<'a> Visit<'a> for Dynamic<'_, 'a, '_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let live = |s: SymbolId| {
            self.lw.mutable.contains(&s)
                || self.lw.binds.contains_key(&s)
                    && (self.variables || !self.lw.variables.contains(&s))
        };
        if self.lw.lifted.contains(&id.name) || self.lw.symbol_of(id).is_some_and(live) {
            self.find(Liveness::State);
        }
    }
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        if self.lw.class_depth > 0 {
            self.find(Liveness::State);
        }
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        let name = m.property.name.as_str();
        let live = if self
            .lw
            .live
            .is_live_read(self.lw.scoping, &m.object, Some(name))
        {
            Liveness::State
        } else {
            Liveness::Unknown
        };
        let makes = self.lw.makes_state(&m.object);
        self.part(Piece::Member(m), live, makes, |d| {
            walk::walk_static_member_expression(d, m)
        });
    }
    fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
        let name = m.static_property_name();
        let name = name.as_ref().and_then(|n| n.as_str());
        let live = if self.lw.live.is_live_read(self.lw.scoping, &m.object, name) {
            Liveness::State
        } else {
            Liveness::Unknown
        };
        let makes = self.lw.makes_state(&m.object);
        self.part(Piece::Computed(m), live, makes, |d| {
            walk::walk_computed_member_expression(d, m)
        });
    }
    fn visit_tagged_template_expression(&mut self, t: &TaggedTemplateExpression<'a>) {
        self.part(Piece::Template(t), Liveness::Unknown, false, |d| {
            walk::walk_tagged_template_expression(d, t)
        });
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        // Parts whose attributes follow their own signals.
        if self.lw.imports.api_of(self.lw.scoping, &c.callee) == Some(Api::CssScope) {
            walk::walk_call_expression(self, c);
            return;
        }
        let callee_root = match c.callee.without_parentheses() {
            Expression::Identifier(id) => Some(id.as_ref()),
            Expression::StaticMemberExpression(m) => root_ident(&m.object),
            Expression::ComputedMemberExpression(m) => root_ident(&m.object),
            _ => None,
        };
        // A signal, a function of the component or a method of an object
        // it has (such as `state.cityId()`).
        let own = callee_root
            .and_then(|id| self.lw.symbol_of(id))
            .filter(|sym| self.variables || !self.lw.variables.contains(sym))
            .is_some_and(|sym| {
                self.lw.scoping.symbol_scope_id(sym) != self.lw.scoping.root_scope_id()
                    || self.lw.reactive.contains(&sym)
            });
        let live = if own {
            Liveness::State
        } else {
            Liveness::Unknown
        };
        let makes = self.lw.creates(&c.callee).is_some() || self.lw.makes_state(&c.callee);
        self.part(Piece::Call(c), live, makes, |d| {
            d.visit_expression(&c.callee);
            for a in &c.arguments {
                match a.as_expression().map(|e| e.without_parentheses()) {
                    // A callback argument (`items.filter(x => ...)`) runs now.
                    Some(Expression::ArrowFunctionExpression(f)) => {
                        walk::walk_arrow_function_body(d, &f.body)
                    }
                    Some(Expression::FunctionExpression(f)) => {
                        if let Some(b) = &f.body {
                            walk::walk_function_body(d, b);
                        }
                    }
                    _ => d.visit_argument(a),
                }
            }
        });
    }
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {}
    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
}

impl<'a> VisitMut<'a> for Lower<'a, '_> {
    fn visit_program(&mut self, program: &mut Program<'a>) {
        // Components keep their source names for error messages and
        // component stacks (minification renames the functions).
        let mut names: Vec<String> = Vec::new();
        {
            let fns = self.fns;
            let component =
                |start: u32| fns.by_start.get(&start) == Some(&super::scan::RenderKind::Component);
            let function = |f: &Function<'a>, names: &mut Vec<String>| {
                if let Some(id) = &f.id
                    && component(f.span.start)
                {
                    names.push(id.name.to_string());
                }
            };
            for stmt in &program.body {
                match stmt {
                    Statement::FunctionDeclaration(f) => function(f, &mut names),
                    Statement::ExportDefaultDeclaration(d) => {
                        if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration
                        {
                            function(f, &mut names);
                        }
                    }
                    Statement::ExportDeclaration(e) => {
                        if let Declaration::FunctionDeclaration(f) = &e.declaration {
                            function(f, &mut names);
                        }
                    }
                    _ => {}
                }
            }
        }
        let plain = super::scan::plain_components(program, self.fns);
        walk_mut::walk_program(self, program);
        let named = names.into_iter().map(|n| ("named", n));
        for (helper, name) in named.chain(plain.into_iter().map(|n| ("plain", n))) {
            let f = self.cl(helper);
            let call = self.g.call(f, vec![self.g.id(&name), self.g.str(&name)]);
            program.body.push(self.g.expr_stmt(call));
        }
        // API imports are replaced by the runtime; other names an API module
        // exports (`cn` from @krate/runtime, say) stay imported from it.
        let imports = self.imports;
        let mut uses = NamespaceUses {
            imports,
            scoping: self.scoping,
            found: FxHashSet::default(),
        };
        uses.visit_program(program);
        let namespaces = uses.found;
        program.body.retain_mut(|s| match s {
            Statement::ImportDeclaration(d) => {
                let src = d.source.value.as_str().unwrap_or("");
                if !super::api::is_runtime_api_source(src) || src.ends_with(".css") {
                    return true;
                }
                let Some(specs) = &mut d.specifiers else {
                    return false;
                };
                // The runtime as a value (`K[name]`), once its members are lowered.
                let whole = src == "@krate/runtime";
                specs.retain(|sp| {
                    sp.local().symbol_id.get().is_some_and(|s| {
                        imports.kind(s) == Some(ImportKind::Other)
                            || whole && namespaces.contains(&s)
                    })
                });
                !specs.is_empty()
            }
            _ => true,
        });
    }

    fn visit_expression(&mut self, e: &mut Expression<'a>) {
        if self.class_this.is_some() && self.lower_this_member(e) {
            return;
        }
        if let Expression::ClassExpression(c) = e
            && let Some(pure) = self.fns.classes.get(&c.span.start).copied()
        {
            if let Some(f) = self.class_to_function(c, pure) {
                *e = Expression::FunctionExpression(f);
            }
            return;
        }
        match e {
            Expression::Identifier(id) => {
                if let Some(sym) = self.symbol_of(id) {
                    if let Some(new) = self.read_bind(sym, id) {
                        *e = new;
                    } else if let Some(ImportKind::Api(api)) = self.imports.kind(sym)
                        && let Some(new) = self.api_value(api)
                    {
                        *e = new;
                    }
                }
            }
            Expression::StaticMemberExpression(m)
                if matches!(m.object.without_parentheses(), Expression::Identifier(o)
                    if self.symbol_of(o).and_then(|s| self.imports.kind(s)) == Some(ImportKind::Namespace)) =>
            {
                if let Some(api) = Api::by_name(m.property.name.as_str())
                    && let Some(new) = self.api_value(api)
                {
                    *e = new;
                }
            }
            Expression::JSXElement(_) | Expression::JSXFragment(_) => {
                let v = self.take(e);
                *e = self.jsx(v);
            }
            Expression::CallExpression(_) => {
                if !self.lower_call(e) {
                    walk_mut::walk_expression(self, e);
                }
            }
            _ => {
                // Children that can change are a region; a test of them is
                // one of what it renders now.
                let mut tested = [false; 2];
                match e {
                    Expression::LogicalExpression(l) => tested[0] = self.is_children(&l.left),
                    Expression::ConditionalExpression(c) => tested[0] = self.is_children(&c.test),
                    Expression::UnaryExpression(u) => tested[0] = self.is_children(&u.argument),
                    Expression::BinaryExpression(b) => {
                        tested = [self.is_children(&b.left), self.is_children(&b.right)]
                    }
                    _ => {}
                }
                walk_mut::walk_expression(self, e);
                if tested == [false; 2] {
                    return;
                }
                match e {
                    Expression::LogicalExpression(l) => self.children_value(&mut l.left),
                    Expression::ConditionalExpression(c) => self.children_value(&mut c.test),
                    Expression::UnaryExpression(u) => self.children_value(&mut u.argument),
                    Expression::BinaryExpression(b) => {
                        if tested[0] {
                            self.children_value(&mut b.left);
                        }
                        if tested[1] {
                            self.children_value(&mut b.right);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn visit_object_property(&mut self, p: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, p);
        if p.shorthand && !matches!(p.value, Expression::Identifier(_)) {
            p.shorthand = false;
        }
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        _p: &mut AssignmentTargetPropertyIdentifier<'a>,
    ) {
    }

    fn visit_return_statement(&mut self, r: &mut ReturnStatement<'a>) {
        if self.render_returns > 0 && self.fn_depth_in_render == 0 {
            if let Some(arg) = r.argument.take() {
                r.argument = Some(self.child(arg));
            }
            return;
        }
        walk_mut::walk_return_statement(self, r);
    }

    fn visit_function(&mut self, f: &mut Function<'a>, flags: ScopeFlags) {
        if let Some(kind) = self.fns.by_start.get(&f.span.start).copied()
            && let Some(body) = f.body.as_mut()
        {
            let saved = (
                std::mem::take(&mut self.render_returns),
                std::mem::take(&mut self.fn_depth_in_render),
            );
            self.lower_render_fn(kind, &mut f.params, body);
            (self.render_returns, self.fn_depth_in_render) = saved;
            return;
        }
        self.fn_depth_in_render += 1;
        walk_mut::walk_function(self, f, flags);
        self.fn_depth_in_render -= 1;
    }

    fn visit_arrow_function_expression(&mut self, a: &mut ArrowFunctionExpression<'a>) {
        if let Some(kind) = self.fns.by_start.get(&a.span.start).copied() {
            let saved = (
                std::mem::take(&mut self.render_returns),
                std::mem::take(&mut self.fn_depth_in_render),
            );
            let mut body = match a.body.take_in(&self.g) {
                ArrowFunctionBody::FunctionBody(b) => b,
                other => {
                    let e = other.into_expression();
                    let ret = self.g.ret(e);
                    FunctionBody::boxed(SPAN, self.g.vec(), self.g.vec_from([ret]), &self.g)
                }
            };
            self.lower_render_fn(kind, &mut a.params, &mut body);
            a.body = ArrowFunctionBody::FunctionBody(body);
            (self.render_returns, self.fn_depth_in_render) = saved;
            return;
        }
        self.fn_depth_in_render += 1;
        walk_mut::walk_arrow_function_expression(self, a);
        self.fn_depth_in_render -= 1;
    }

    fn visit_variable_declarator(&mut self, d: &mut VariableDeclarator<'a>) {
        if let Some(init) = &mut d.init
            && self.keep_state(init, true)
        {
            return;
        }
        walk_mut::walk_variable_declarator(self, d);
    }

    fn visit_statement(&mut self, s: &mut Statement<'a>) {
        // Each turn of a loop creates its own.
        if self.reruns
            && matches!(
                s,
                Statement::ForStatement(_)
                    | Statement::ForInStatement(_)
                    | Statement::ForOfStatement(_)
                    | Statement::WhileStatement(_)
                    | Statement::DoWhileStatement(_)
            )
        {
            self.runs_once(|lw| walk_mut::walk_statement(lw, s));
            return;
        }
        match s {
            Statement::ClassDeclaration(c) => {
                if let Some(pure) = self.fns.classes.get(&c.span.start).copied()
                    && let Some(f) = self.class_to_function(c, pure)
                {
                    *s = Statement::FunctionDeclaration(f);
                    return;
                }
            }
            Statement::ExportDefaultDeclaration(d) => {
                if let ExportDefaultDeclarationKind::ClassDeclaration(c) = &mut d.declaration
                    && let Some(pure) = self.fns.classes.get(&c.span.start).copied()
                    && let Some(f) = self.class_to_function(c, pure)
                {
                    d.declaration = ExportDefaultDeclarationKind::FunctionDeclaration(f);
                    return;
                }
            }
            Statement::ExportDeclaration(d) => {
                if let Declaration::ClassDeclaration(c) = &mut d.declaration
                    && let Some(pure) = self.fns.classes.get(&c.span.start).copied()
                    && let Some(f) = self.class_to_function(c, pure)
                {
                    d.declaration = Declaration::FunctionDeclaration(f);
                    return;
                }
            }
            _ => {}
        }
        walk_mut::walk_statement(self, s);
    }
}

impl<'a> Lower<'a, '_> {
    /// Whether a binding is a context: None when only its value tells (it
    /// is imported from a package, a prop, the result of a call).
    pub(super) fn context_of(&self, sym: Option<SymbolId>) -> Option<bool> {
        let sym = sym?;
        if self.contexts.contains(&sym) {
            Some(true)
        } else if self.plain.contains(&sym) {
            Some(false)
        } else {
            None
        }
    }

    /// Whether `e` reads a component's children: `props.children`,
    /// `this.props.children` or the destructured prop.
    pub(super) fn is_children(&self, e: &Expression<'a>) -> bool {
        match e.without_parentheses() {
            Expression::Identifier(id) => self
                .symbol_of(id)
                .and_then(|s| self.binds.get(&s))
                .is_some_and(|b| matches!(b, Bind::Prop { key, .. } if key == "children")),
            Expression::StaticMemberExpression(m) if m.property.name == "children" => {
                match m.object.without_parentheses() {
                    Expression::Identifier(id) => self
                        .symbol_of(id)
                        .and_then(|s| self.binds.get(&s))
                        .is_some_and(|b| matches!(b, Bind::Source)),
                    Expression::StaticMemberExpression(p) => {
                        p.property.name == "props"
                            && matches!(p.object, Expression::ThisExpression(_))
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Wraps a lowered read of the children in their current value.
    pub(super) fn children_value(&mut self, e: &mut Expression<'a>) {
        let read = self.take(e);
        let f = self.cl("kids");
        *e = self.g.call(f, vec![read]);
    }

    /// Lowers the test of a conditional or logical child.
    pub(super) fn test(&mut self, e: Expression<'a>) -> Expression<'a> {
        let children = self.is_children(&e);
        let mut e = self.lowered(e);
        if children {
            self.children_value(&mut e);
        }
        e
    }

    /// Lowers API calls outside hook positions. Returns false to walk the
    /// call normally.
    fn lower_call(&mut self, e: &mut Expression<'a>) -> bool {
        let Expression::CallExpression(c) = e else {
            return false;
        };
        let api = self.imports.api_of(self.scoping, &c.callee);
        match api {
            Some(Api::CreateContext) => {
                // createContext (not createScope) calls are keyed as the
                // island builds key them, so a context crosses from a
                // Preact provider into a Krate island in its server children.
                let scope = matches!(
                    c.callee.without_parentheses(),
                    Expression::Identifier(id) if id.name.starts_with("createScope")
                );
                let site = (!scope)
                    .then(|| self.context_site.clone())
                    .flatten()
                    .map(|s| {
                        let k = format!("{s}:{}", self.context_calls);
                        self.context_calls += 1;
                        k
                    });
                let f = self.cl("context");
                c.callee = f;
                for a in c.arguments.iter_mut() {
                    if let Some(x) = a.as_expression_mut() {
                        self.visit_expression(x);
                    }
                }
                if let Some(k) = site {
                    if c.arguments.is_empty() {
                        c.arguments.push(Argument::from(self.g.id("undefined")));
                    }
                    c.arguments.push(Argument::from(self.g.str(&k)));
                }
                true
            }
            Some(Api::CreateRef) => {
                let current = self.g.prop("current", self.g.null());
                *e = self.g.object(vec![current]);
                true
            }
            Some(Api::Memo | Api::ForwardRef) => {
                // The wrapped component is lowered where it stands; memo
                // has nothing to skip in a component that runs once.
                let mut arg = c
                    .arguments
                    .first_mut()
                    .and_then(|a| a.as_expression_mut())
                    .map(|x| x.take_in(&self.g))
                    .unwrap_or_else(|| self.g.null());
                self.visit_expression(&mut arg);
                *e = arg;
                true
            }
            Some(Api::Lazy) => {
                let f = self.cl("lazy");
                c.callee = f;
                walk_mut::walk_arguments(self, &mut c.arguments);
                true
            }
            Some(Api::StartTransition) => {
                c.callee = self.rt("startTransition");
                walk_mut::walk_arguments(self, &mut c.arguments);
                true
            }
            Some(Api::FlushSync) => {
                c.callee = self.cl("flushSync");
                walk_mut::walk_arguments(self, &mut c.arguments);
                true
            }
            Some(Api::RequestFormReset) => {
                c.callee = self.rt("requestFormReset");
                walk_mut::walk_arguments(self, &mut c.arguments);
                true
            }
            Some(Api::CreatePortal) => {
                let v = self.take(e);
                *e = self.child(v);
                true
            }
            Some(Api::FindDomNode) => {
                self.error(
                    "KR8001",
                    c.span,
                    "findDOMNode was removed in React 19: attach a ref to the element instead",
                );
                walk_mut::walk_arguments(self, &mut c.arguments);
                true
            }
            Some(Api::Use) => {
                let v = self.take(e);
                *e = self.use_call(v);
                true
            }
            Some(Api::UseId) => {
                let call = self.use_id_call(c.span.start);
                // A surrounding expression can be a derived getter. Allocate
                // the ID once per instance, outside any reactive reads.
                *e = if self.nested_ids.is_some() && self.fn_depth_in_render == 0 {
                    let id = self.fresh("id");
                    let decl = self.g.const_decl(id.as_str(), call);
                    self.nested_ids.as_mut().expect("render body").push(decl);
                    self.g.id(id.as_str())
                } else {
                    call
                };
                true
            }
            _ => {
                // A custom hook outside a declaration (`useLogger(x);`).
                if self.in_render() && self.is_custom_hook_callee(&c.callee) {
                    self.hook_call_args(c);
                    let v = self.take(e);
                    let f = self.rt("krateHook");
                    *e = self.g.call(f, vec![v]);
                    return true;
                }
                self.keep_state(e, false)
            }
        }
    }

    /// Lowers a class component into a function (declaration form; the
    /// caller places it).
    fn class_to_function(
        &mut self,
        c: &mut Class<'a>,
        pure: bool,
    ) -> Option<oxc_allocator::ArenaBox<'a, Function<'a>>> {
        let members: FxHashSet<String> = c
            .body
            .body
            .iter()
            .filter_map(|el| match el {
                ClassElement::MethodDefinition(m)
                    if !m.r#static && m.kind == MethodDefinitionKind::Method =>
                {
                    m.key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_owned))
                }
                ClassElement::PropertyDefinition(p)
                    if !p.r#static
                        && matches!(
                            p.value.as_ref().map(|v| v.without_parentheses()),
                            Some(
                                Expression::ArrowFunctionExpression(_)
                                    | Expression::FunctionExpression(_)
                            )
                        ) =>
                {
                    p.key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_owned))
                }
                _ => None,
            })
            .filter(|n| {
                !matches!(
                    n.as_str(),
                    "render"
                        | "componentDidMount"
                        | "componentDidUpdate"
                        | "componentWillUnmount"
                        | "componentDidCatch"
                        | "shouldComponentUpdate"
                        | "getSnapshotBeforeUpdate"
                        | "componentWillReceiveProps"
                        | "componentWillUpdate"
                        | "UNSAFE_componentWillReceiveProps"
                        | "UNSAFE_componentWillUpdate"
                )
            })
            .collect();
        let saved_members = std::mem::replace(&mut self.class_members, members);
        let saved_fn = self.class_fn.take();
        self.lower_class(c, pure);
        self.class_members = saved_members;
        let (span, params, body) = std::mem::replace(&mut self.class_fn, saved_fn)?;
        let id = c.id.take();
        Some(Function::boxed(
            span,
            FunctionType::FunctionDeclaration,
            id,
            false,
            false,
            false,
            None,
            None,
            params,
            None,
            Some(body),
            &self.g,
        ))
    }

    /// An API used as a value (not called where it stands).
    fn api_value(&mut self, api: Api) -> Option<Expression<'a>> {
        Some(match api {
            Api::Image => self.cl("image"),
            Api::CssScope => self.cl("cssScope"),
            Api::Slot => self.cl("Slot"),
            Api::Icon => self.cl("iconNamed"),
            Api::SyntaxHighlight => self.cl("syntaxHighlight"),
            Api::Children => self.cl("Children"),
            Api::CloneElement => self.cl("cloneElement"),
            Api::IsValidElement => self.cl("isValidElement"),
            Api::CreateContext => self.cl("context"),
            Api::StartTransition => self.rt("startTransition"),
            Api::FlushSync => self.cl("flushSync"),
            Api::RequestFormReset => self.rt("requestFormReset"),
            Api::CreateRef => self.cl("createRef"),
            _ => return None,
        })
    }

    /// Whether a callee is a custom hook compiled with the thunk-argument
    /// convention (declared here or imported from a local module).
    pub fn is_custom_hook_callee(&self, callee: &Expression<'a>) -> bool {
        self.hook_arguments(callee).is_some()
    }

    /// The arguments a call of a custom hook must pass; None for another
    /// callee.
    fn hook_arguments(&self, callee: &Expression<'a>) -> Option<usize> {
        let id = match callee.without_parentheses() {
            Expression::Identifier(id) => id,
            // `cart.useCart()` of a namespace import.
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = m.object.without_parentheses() else {
                    return None;
                };
                let members = self.hook_imports.members.get(&self.symbol_of(ns)?)?;
                return members.get(m.property.name.as_str()).copied();
            }
            _ => return None,
        };
        let sym = self.symbol_of(id)?;
        if let Some(n) = self.hook_imports.named.get(&sym) {
            return Some(*n);
        }
        if !is_hook_name(id.name.as_str()) {
            return None;
        }
        // A runtime router hook returns a getter (Go's routerHooks).
        let router = self.imports.is_router_hook(sym);
        let imported = self
            .scoping
            .symbol_flags(sym)
            .contains(oxc_syntax::symbol::SymbolFlags::Import);
        (router || !imported).then(|| self.fns.hook_arguments.get(&sym).copied().unwrap_or(0))
    }

    /// Wraps a custom hook call's arguments in getters.
    pub fn hook_call_args(&mut self, c: &mut CallExpression<'a>) {
        // A router hook takes its arguments as values.
        if let Expression::Identifier(id) = c.callee.without_parentheses()
            && self
                .symbol_of(id)
                .is_some_and(|s| self.imports.is_router_hook(s))
        {
            for a in c.arguments.iter_mut() {
                if let Some(x) = a.as_expression_mut() {
                    let v = x.take_in(&self.g);
                    *x = self.lowered(v);
                }
            }
            return;
        }
        let needed = self.hook_arguments(&c.callee).unwrap_or(0);
        for a in c.arguments.iter_mut() {
            if let Some(x) = a.as_expression_mut() {
                let v = x.take_in(&self.g);
                let v = self.lowered(v);
                *x = self.thunk(v);
            }
        }
        // The hook calls every parameter without a default.
        if !c.arguments.iter().any(Argument::is_spread) {
            while c.arguments.len() < needed {
                let none = self.thunk(self.g.undefined());
                c.arguments.push(Argument::from(none));
            }
        }
    }

    /// `use(value)`: a context read or a promise.
    fn use_call(&mut self, e: Expression<'a>) -> Expression<'a> {
        let Expression::CallExpression(mut c) = e else {
            return e;
        };
        let arg = c
            .arguments
            .first_mut()
            .and_then(|a| a.as_expression_mut())
            .map(|x| x.take_in(&self.g))
            .unwrap_or_else(|| self.g.undefined());
        let is_ctx = matches!(arg.without_parentheses(), Expression::Identifier(id)
            if self.symbol_of(id).is_some_and(|s| self.contexts.contains(&s)));
        let arg = self.lowered(arg);
        if is_ctx {
            let f = self.cl("useContext");
            return self.g.call(self.g.call(f, vec![arg]), vec![]);
        }
        let f = self.cl("use");
        self.g.call(f, vec![arg])
    }
}

/// The symbol of a `let x` (or `let x = init`) declaration.
fn render_variable(s: &Statement<'_>) -> Option<SymbolId> {
    let Statement::VariableDeclaration(d) = s else {
        return None;
    };
    if d.kind == VariableDeclarationKind::Const || d.declarations.len() != 1 {
        return None;
    }
    match &d.declarations[0].id {
        BindingPattern::BindingIdentifier(id) => id.symbol_id.get(),
        _ => None,
    }
}

// Only move local declarations that cannot run setup work or hooks.
fn literal_local(s: &Statement<'_>) -> Option<SymbolId> {
    let sym = render_variable(s)?;
    let Statement::VariableDeclaration(d) = s else {
        return None;
    };
    (d.kind == VariableDeclarationKind::Let
        && matches!(
            d.declarations[0].init,
            None | Some(
                Expression::NumericLiteral(_)
                    | Expression::StringLiteral(_)
                    | Expression::BooleanLiteral(_)
                    | Expression::NullLiteral(_)
            )
        ))
    .then_some(sym)
}

/// Whether a statement assigns `sym` outside nested functions.
fn assigns(s: &Statement<'_>, sym: SymbolId, scoping: &Scoping) -> bool {
    assignment_count(s, sym, scoping) != 0
}

fn assignment_count(s: &Statement<'_>, sym: SymbolId, scoping: &Scoping) -> usize {
    struct Finder<'s> {
        sym: SymbolId,
        scoping: &'s Scoping,
        found: usize,
    }
    impl<'a> Visit<'a> for Finder<'_> {
        fn visit_simple_assignment_target(&mut self, t: &SimpleAssignmentTarget<'a>) {
            if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = t
                && id
                    .reference_id
                    .get()
                    .and_then(|r| self.scoping.get_reference(r).symbol_id())
                    == Some(self.sym)
            {
                self.found += 1;
            }
            walk::walk_simple_assignment_target(self, t);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    let mut f = Finder {
        sym,
        scoping,
        found: 0,
    };
    f.visit_statement(s);
    f.found
}

/// Whether a rendered expression is one intrinsic element (`<div>`), whose
/// node carries the instance.
fn is_intrinsic_element(e: &Expression<'_>) -> bool {
    let Expression::JSXElement(el) = e.without_parentheses() else {
        return false;
    };
    let intrinsic = matches!(&el.opening_element.name, JSXElementName::Identifier(id)
        if !super::api::is_component_name(id.name.as_str()));
    let keyed = el.opening_element.attributes.iter().any(|a| {
        matches!(a, JSXAttributeItem::Attribute(at) if at.name.as_identifier().is_some_and(|n| n.name == "key"))
    });
    intrinsic && !keyed
}

/// Folds `if (t) return a; ... return z;` into one `return t ? a : ...`.
/// Gives the statements back when they are not such a chain.
fn if_return_chain<'a>(
    tail: Vec<Statement<'a>>,
    g: &super::build::Gen<'a>,
) -> Result<Statement<'a>, Vec<Statement<'a>>> {
    if tail.len() < 2
        || !matches!(tail.last(), Some(Statement::ReturnStatement(r)) if r.argument.is_some())
    {
        return Err(tail);
    }
    let ok = tail[..tail.len() - 1].iter().all(|s| match s {
        Statement::IfStatement(i) => i.alternate.is_none() && returned(&i.consequent).is_some(),
        _ => false,
    });
    if !ok {
        return Err(tail);
    }
    let mut stmts = tail;
    let Some(Statement::ReturnStatement(mut last)) = stmts.pop() else {
        unreachable!()
    };
    let mut acc = last.argument.take().expect("a value");
    for s in stmts.into_iter().rev() {
        let Statement::IfStatement(mut i) = s else {
            unreachable!()
        };
        let test = i.test.take_in(g);
        let value = take_returned(&mut i.consequent).expect("a return");
        acc = Expression::new_conditional_expression(SPAN, test, value, acc, g);
    }
    Ok(g.ret(acc))
}

fn returned<'b, 'a>(s: &'b Statement<'a>) -> Option<&'b Expression<'a>> {
    match s {
        Statement::ReturnStatement(r) => r.argument.as_ref(),
        Statement::BlockStatement(b) if b.body.len() == 1 => returned(&b.body[0]),
        _ => None,
    }
}

fn take_returned<'a>(s: &mut Statement<'a>) -> Option<Expression<'a>> {
    match s {
        Statement::ReturnStatement(r) => r.argument.take(),
        Statement::BlockStatement(b) if b.body.len() == 1 => take_returned(&mut b.body[0]),
        _ => None,
    }
}

/// The API namespaces a lowered module still reads.
struct NamespaceUses<'s> {
    imports: &'s ApiImports,
    scoping: &'s Scoping,
    found: FxHashSet<SymbolId>,
}

impl<'a> Visit<'a> for NamespaceUses<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(sym) = it
            .reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
            && self.imports.kind(sym) == Some(ImportKind::Namespace)
        {
            self.found.insert(sym);
        }
    }
}
