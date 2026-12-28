//! The evaluator: public API, abstract operations and property access.

mod expr;
mod func;
mod lazy;
pub(crate) mod link;
mod pattern;
mod stmt;

use std::rc::Rc;

use num_bigint::BigInt;
use oxc_ast::ast::{ArrowFunctionExpression, Expression, Function, IdentifierReference};
use oxc_semantic::{Scoping, Semantic};
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::builtins::{self, ErrorKind, Intrinsic, Lookup, Native};
use crate::context::EvalContext;
use crate::host::{HostCall, HostFn, HostFunction};
use crate::number::{array_index, string_to_number, to_js_string};
use crate::strings::{code_unit_at, utf16_len};
use crate::value::{
    BoundFunction, Env, FuncNode, IterKind, IterState, JsStr, JsxNode, ModuleId, Obj, ObjectData,
    ObjectKind, Prop, PropMap, Scope, Slot, Value,
};

/// Why an evaluation declined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decline {
    pub reason: &'static str,
}

/// Abrupt completion of an evaluation step.
#[derive(Clone, Debug)]
pub enum Abort<'a> {
    /// A JavaScript exception.
    Throw(Value<'a>),
    /// The evaluator cannot be sure of the result.
    Decline(Decline),
}

pub(crate) type R<'a, T = Value<'a>> = Result<T, Abort<'a>>;

/// The result of a top-level evaluation.
#[derive(Clone, Debug)]
pub enum Outcome<'a> {
    /// The value. It may still contain [`Value::Unknown`] parts (for example
    /// an array literal with an unknown element).
    Value(Value<'a>),
    /// The code throws this value.
    Threw(Value<'a>),
    /// The evaluator declined.
    Declined(Decline),
}

impl<'a> Outcome<'a> {
    /// The value when it is known, including partially unknown containers.
    pub fn value(self) -> Option<Value<'a>> {
        match self {
            Outcome::Value(v) if !v.is_unknown() => Some(v),
            _ => None,
        }
    }

    /// The value when it is fully known.
    pub fn known(self) -> Option<Value<'a>> {
        self.value().filter(|v| !v.contains_unknown())
    }

    fn from_result(r: R<'a>) -> Self {
        match r {
            Ok(v) => Outcome::Value(v),
            Err(Abort::Throw(v)) => Outcome::Threw(v),
            Err(Abort::Decline(d)) => Outcome::Declined(d),
        }
    }
}

/// ToPrimitive hints.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hint {
    Default,
    Number,
    String,
}

/// A per-page evaluator: one realm (one set of intrinsics and one
/// identity space for objects) over the page's modules. It borrows their
/// ASTs (`'a`) and semantic analyses, plus the build-wide [`EvalContext`]
/// (`'s`). It is cheap to create and single-threaded; create one per page
/// on the worker thread that owns the page's arena.
///
/// Code runs in the module it belongs to: a closure, a JSX value and a
/// scope remember their module, so a function imported from another
/// module resolves its free names there. Import bindings resolve through
/// [`Evaluator::link`] to the exports of the linked module.
pub struct Evaluator<'a, 's> {
    pub(crate) ctx: &'s EvalContext,
    arena: Option<&'a oxc_allocator::Allocator>,
    page_prototypes: Option<crate::value::PagePrototypes<'a>>,
    instantiated: bool,
    modules: Vec<ModuleRec<'a, 's>>,
    /// The module whose code is running.
    pub(crate) cur: ModuleId,
    bound: FxHashMap<(ModuleId, SymbolId), Value<'a>>,
    unknown: FxHashSet<(ModuleId, SymbolId)>,
    /// Imported functions whose body leaves its arguments as they were.
    pub(crate) arg_keeping_imports: FxHashSet<(ModuleId, SymbolId)>,
    /// Lazily resolved outer `const` bindings; None while resolving.
    lazy: FxHashMap<(ModuleId, SymbolId), Option<Value<'a>>>,
    steps: u64,
    depth: u32,
    alloc: u64,
    epoch: u64,
    /// Inside a callback whose call order is implementation-defined (sort
    /// comparators): writes to state older than this epoch decline.
    pure_since: Option<u64>,
    /// Arrays being joined, for cycle detection.
    pub(crate) joining: Vec<*const ()>,
    /// Text that stands for a value known later (see [`Self::set_stand_in`]).
    stand_in: Option<(&'static str, bool)>,
    examined: std::cell::Cell<bool>,
    /// The call expression being evaluated, reported to host functions.
    pub(crate) call_span: oxc_span::Span,
    /// Symbols whose calls never mutate their arguments.
    pub(crate) pure_callees: FxHashSet<(ModuleId, SymbolId)>,
    /// Where the code that ran read `process` or `import.meta`.
    pub(crate) env_reads: std::collections::BTreeSet<(ModuleId, u32)>,
    /// `process.env.X` and `import.meta.env.X` are undefined.
    pub(crate) no_env: bool,
    /// How often code read data that is still loading ([`Self::read_pending`]).
    pub(crate) pending_reads: u32,
    /// Bindings that are unknown only because such data is.
    pub(crate) pending_bindings: FxHashSet<(ModuleId, SymbolId)>,
    /// Initializers of module constants being evaluated.
    loading: u32,
    /// `globalThis`, with what the page's code put on it.
    global_this: Option<Obj<'a>>,
}

/// One module of the realm.
pub(crate) struct ModuleRec<'a, 's> {
    pub(crate) semantic: &'s Semantic<'a>,
    /// Import specifiers to the modules they resolve to.
    pub(crate) links: FxHashMap<String, ModuleId>,
    cells: FxHashMap<link::Binding, Value<'a>>,
    /// Exports other modules may change: true when one may write to it,
    /// false when it only calls a method that changes a collection.
    unsafe_exports: FxHashMap<link::Binding, bool>,
    /// Symbols other modules import: true when all of them use it only in
    /// code that runs after the first render.
    imported_later: FxHashMap<SymbolId, bool>,
    cyclic: bool,
    /// The module's exports, scanned on first use.
    pub(crate) exports: Option<Rc<crate::interp::link::Exports<'a>>>,
}

// The `to_*` methods are the spec's abstract operations (ToNumber, ...);
// they need the evaluator for calls into user code.
#[allow(clippy::wrong_self_convention)]
impl<'a, 's> Evaluator<'a, 's> {
    /// Creates an evaluator for one module (module 0); more can be added
    /// with [`Evaluator::add_module`].
    pub fn new(ctx: &'s EvalContext, semantic: &'s Semantic<'a>) -> Self {
        let mut ev = Self {
            ctx,
            arena: None,
            page_prototypes: None,
            instantiated: false,
            modules: Vec::new(),
            cur: ModuleId(0),
            bound: FxHashMap::default(),
            unknown: FxHashSet::default(),
            arg_keeping_imports: FxHashSet::default(),
            lazy: FxHashMap::default(),
            steps: 0,
            depth: 0,
            alloc: 0,
            epoch: 0,
            pure_since: None,
            joining: Vec::new(),
            stand_in: None,
            examined: Default::default(),
            call_span: oxc_span::Span::default(),
            pure_callees: FxHashSet::default(),
            env_reads: Default::default(),
            no_env: false,
            pending_reads: 0,
            pending_bindings: FxHashSet::default(),
            loading: 0,
            global_this: None,
        };
        ev.add_module(semantic);
        ev
    }

    /// A temporary compiler realm. Values from it must not be used after
    /// lowering, when the evaluator releases function prototype cycles.
    pub fn for_page(ctx: &'s EvalContext, semantic: &'s Semantic<'a>) -> Self {
        let mut evaluator = Self::new(ctx, semantic);
        evaluator.page_prototypes = Some(Default::default());
        evaluator
    }

    /// A temporary compiler realm backed by the page's oxc bump arena for
    /// evaluated strings.
    pub fn for_page_in(
        ctx: &'s EvalContext,
        semantic: &'s Semantic<'a>,
        arena: &'a oxc_allocator::Allocator,
    ) -> Self {
        let mut evaluator = Self::for_page(ctx, semantic);
        evaluator.arena = Some(arena);
        evaluator
    }

    #[inline]
    pub(crate) fn alloc_str(&self, s: &str) -> JsStr<'a> {
        if s.is_empty() {
            return JsStr::Borrowed("");
        }
        if let Some(a) = self.arena {
            JsStr::Borrowed(a.alloc_str(s))
        } else {
            JsStr::Shared(Rc::from(s))
        }
    }

    #[inline]
    pub(crate) fn alloc_usize(&self, i: usize) -> JsStr<'a> {
        if let Some(s) = JsStr::small_index(i) {
            return s;
        }
        let mut buf = [0u8; 20];
        let mut n = i;
        let mut pos = buf.len();
        while n > 0 {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        let s = std::str::from_utf8(&buf[pos..]).unwrap_or("");
        self.alloc_str(s)
    }

    #[inline]
    pub(crate) fn alloc_number_str(&self, n: f64) -> JsStr<'a> {
        if n.fract() == 0.0 && (0.0..256.0).contains(&n) {
            if let Some(s) = JsStr::small_index(n as usize) {
                return s;
            }
        }
        self.alloc_str(&to_js_string(n))
    }

    /// Adds a module to the realm. Build its `Semantic` with
    /// `with_build_nodes(true)` to resolve its exports.
    pub fn add_module(&mut self, semantic: &'s Semantic<'a>) -> ModuleId {
        self.modules.push(ModuleRec {
            semantic,
            links: FxHashMap::default(),
            cells: FxHashMap::default(),
            unsafe_exports: FxHashMap::default(),
            imported_later: FxHashMap::default(),
            cyclic: false,
            exports: None,
        });
        ModuleId(self.modules.len() as u32 - 1)
    }

    /// The modules of the realm.
    pub fn module_count(&self) -> usize {
        self.modules.len()
    }

    /// Declares that `specifier`, imported by `from`, is module `to`.
    /// Imports that are never linked (packages, unresolved files) read as
    /// unknown unless bound with [`Evaluator::bind`].
    pub fn link(&mut self, from: ModuleId, specifier: &str, to: ModuleId) {
        self.instantiated = false;
        self.modules[from.index()]
            .links
            .insert(specifier.to_owned(), to);
    }

    /// Makes `m` the current module: [`Evaluator::bind`] and the
    /// evaluation entry points that take no scope work in it.
    pub fn set_module(&mut self, m: ModuleId) {
        assert!(m.index() < self.modules.len(), "unknown module");
        self.cur = m;
    }

    /// The current module.
    pub fn module(&self) -> ModuleId {
        self.cur
    }

    pub(crate) fn semantic(&self) -> &'s Semantic<'a> {
        self.modules[self.cur.index()].semantic
    }

    pub(crate) fn module_rec(&self, m: ModuleId) -> &ModuleRec<'a, 's> {
        &self.modules[m.index()]
    }

    pub(crate) fn module_rec_mut(&mut self, m: ModuleId) -> &mut ModuleRec<'a, 's> {
        &mut self.modules[m.index()]
    }

    /// Runs `f` with `m` as the current module.
    pub(crate) fn in_module<T>(&mut self, m: ModuleId, f: impl FnOnce(&mut Self) -> T) -> T {
        let prev = std::mem::replace(&mut self.cur, m);
        let r = f(self);
        self.cur = prev;
        r
    }

    /// Pre-binds a symbol of the current module (a prop, a signal's initial
    /// value, an import) to a value. Bindings made by executing code take
    /// precedence.
    pub fn bind(&mut self, symbol: SymbolId, value: Value<'a>) {
        let k = (self.cur, symbol);
        self.unknown.remove(&k);
        self.bound.insert(k, value);
    }

    /// The value [`Evaluator::bind`] gave a symbol of the current module.
    pub fn bound_value(&self, symbol: SymbolId) -> Option<Value<'a>> {
        self.bound.get(&(self.cur, symbol)).cloned()
    }

    /// Declares that calling `symbol` (or a method of it) never mutates or
    /// retains its arguments, so constants passed to it stay foldable. For
    /// bindings of host functions such as `useContext`.
    pub fn mark_pure_callee(&mut self, symbol: SymbolId) {
        self.pure_callees.insert((self.cur, symbol));
    }

    /// Marks a symbol of the current module unknown, so its declaration is
    /// never evaluated.
    pub fn mark_unknown(&mut self, symbol: SymbolId) {
        let k = (self.cur, symbol);
        self.bound.remove(&k);
        self.unknown.insert(k);
    }

    /// Evaluates an expression in the page's module scope. Free bindings
    /// resolve to pre-bound values, to outer `const` declarations that are
    /// safe to evaluate, or to unknown.
    pub fn eval_expression(&mut self, expr: &'a Expression<'a>) -> Outcome<'a> {
        let env = self.root_env();
        self.eval_in_scope(&env, expr)
    }

    /// Evaluates an expression in a captured scope, such as the scope of a
    /// JSX value returned by a `.map` callback.
    pub fn eval_in_scope(&mut self, scope: &Env<'a>, expr: &'a Expression<'a>) -> Outcome<'a> {
        self.reset();
        Outcome::from_result(self.in_module(scope.module, |ev| ev.eval_expr(expr, scope)))
    }

    /// Calls a function value.
    pub fn call_value(
        &mut self,
        callee: &Value<'a>,
        this: Value<'a>,
        args: &[Value<'a>],
    ) -> Outcome<'a> {
        self.reset();
        Outcome::from_result(self.call(callee, this, args))
    }

    /// `new callee(...args)`.
    pub fn construct_value(&mut self, callee: &Value<'a>, args: &[Value<'a>]) -> Outcome<'a> {
        self.reset();
        if !self.is_constructor(callee) {
            return Outcome::from_result(Err(if callee.is_unknown() {
                self.decline("new of unknown constructor")
            } else {
                self.type_error()
            }));
        }
        Outcome::from_result(self.construct(callee, args))
    }

    /// `object[key] = value`, with full JavaScript semantics (setters run).
    /// The outcome's value is `undefined`.
    pub fn set_property(&mut self, object: &Value<'a>, key: &str, value: Value<'a>) -> Outcome<'a> {
        self.reset();
        let key = self.alloc_str(key);
        Outcome::from_result(self.set(object, &key, value).map(|()| Value::Undefined))
    }

    /// Whether a value is callable (`typeof v === "function"`).
    pub fn is_function(&self, v: &Value<'a>) -> bool {
        self.is_callable(v)
    }

    /// Evaluates `expr`, an expression in the body of function value `f`,
    /// as if `f` were running with `this`: names of the enclosing scopes
    /// resolve, the function's parameters and locals are not bound. For
    /// lowering what a function returns when running all of it declines.
    pub fn eval_in_body(
        &mut self,
        f: &Value<'a>,
        this: Value<'a>,
        expr: &'a Expression<'a>,
    ) -> Outcome<'a> {
        self.reset();
        let closure = match f {
            Value::Object(o) => match &o.borrow().kind {
                ObjectKind::Function(c) => Some(c.clone()),
                _ => None,
            },
            _ => None,
        };
        let Some(c) = closure else {
            return Outcome::Declined(Decline {
                reason: "not a closure",
            });
        };
        let frame = Rc::new(crate::value::FuncFrame {
            this: std::cell::RefCell::new(Some(this)),
            home: c.home.borrow().clone(),
            new_target: Value::Undefined,
            callee: None,
        });
        self.epoch += 1;
        let env = Scope::new(c.env.clone(), Some(frame), self.epoch);
        Outcome::from_result(self.in_module(env.module, |ev| ev.eval_expr(expr, &env)))
    }

    /// Reads a property with full JavaScript semantics (getters run).
    pub fn get_property(&mut self, object: &Value<'a>, key: &str) -> Outcome<'a> {
        self.reset();
        let key = self.alloc_str(key);
        Outcome::from_result(self.get(object, &key))
    }

    /// A closure for a function node, closing over the module scope.
    pub fn function_value(&mut self, f: &'a Function<'a>) -> Value<'a> {
        let env = self.root_env();
        self.make_closure(FuncNode::Function(f), &env, None)
    }

    /// The class a class declaration or expression defines, closing over
    /// the module scope (static members are evaluated, as at definition).
    pub fn class_value(&mut self, c: &'a oxc_ast::ast::Class<'a>) -> Outcome<'a> {
        self.reset();
        let env = self.root_env();
        Outcome::from_result(self.eval_class(c, &env, None))
    }

    /// A closure for an arrow function, closing over the module scope.
    pub fn arrow_value(&mut self, f: &'a ArrowFunctionExpression<'a>) -> Value<'a> {
        let env = self.root_env();
        self.make_closure(FuncNode::Arrow(f), &env, None)
    }

    /// A new array value.
    pub fn array(&mut self, items: Vec<Value<'a>>) -> Value<'a> {
        Value::Object(self.alloc(
            ObjectKind::Array(items.into_iter().map(Some).collect()),
            Self::array_proto(),
        ))
    }

    /// A new plain object with the given properties, in order.
    pub fn object(&mut self, entries: Vec<(String, Value<'a>)>) -> Value<'a> {
        let o = self.plain_object();
        {
            let mut d = o.borrow_mut();
            for (k, v) in entries {
                let k = self.alloc_str(&k);
                d.props.insert(k, Prop::data(v));
            }
        }
        Value::Object(o)
    }

    /// A new plain object with data properties and getter properties (a
    /// getter is a function value, typically a host function, called with
    /// the object as `this` on each read). Data properties come first.
    pub fn object_with_getters(
        &mut self,
        data: Vec<(String, Value<'a>)>,
        getters: Vec<(String, Value<'a>)>,
    ) -> Value<'a> {
        let o = self.plain_object();
        {
            let mut d = o.borrow_mut();
            for (k, v) in data {
                let k = self.alloc_str(&k);
                d.props.insert(k, Prop::data(v));
            }
            for (k, get) in getters {
                let k = self.alloc_str(&k);
                d.props.insert(
                    k,
                    Prop {
                        slot: crate::value::Slot::Accessor {
                            get: Some(get),
                            set: None,
                        },
                        enumerable: true,
                        writable: false,
                        configurable: true,
                    },
                );
            }
        }
        Value::Object(o)
    }

    /// A new ordinary object with the given properties and prototype (an
    /// object or null; anything else is `Object.prototype`).
    pub fn object_with_proto(
        &mut self,
        entries: Vec<(String, Value<'a>)>,
        proto: Value<'a>,
    ) -> Value<'a> {
        let proto = match proto {
            Value::Object(_) | Value::Null => proto,
            _ => Value::Intrinsic(Intrinsic::ObjectPrototype),
        };
        let o = self.alloc(ObjectKind::Ordinary, proto);
        {
            let mut d = o.borrow_mut();
            for (k, v) in entries {
                let k = self.alloc_str(&k);
                d.props.insert(k, Prop::data(v));
            }
        }
        Value::Object(o)
    }

    /// A function value implemented by the embedder (see [`HostFunction`]).
    pub fn host_function(&mut self, f: Rc<dyn HostFunction<'a> + 'a>) -> Value<'a> {
        let o = self.alloc(
            ObjectKind::Host(HostFn(f)),
            Value::Intrinsic(Intrinsic::FunctionPrototype),
        );
        Value::Object(o)
    }

    /// A JSX value for a nested part (an attribute's element, the children
    /// a call site passes to a component) of a tree whose expressions
    /// already ran: it shares the tree's creation-time values.
    pub fn jsx_value(
        &mut self,
        node: JsxNode<'a>,
        scope: &Env<'a>,
        values: Rc<crate::value::JsxValues<'a>>,
    ) -> Value<'a> {
        self.jsx_with_values(node, scope, values)
    }

    /// The value of an identifier reference in a scope (a JSX tag name).
    pub fn read_reference(
        &mut self,
        scope: &Env<'a>,
        id: &'a IdentifierReference<'a>,
    ) -> Outcome<'a> {
        self.reset();
        Outcome::from_result(self.in_module(scope.module, |ev| ev.eval_identifier(id, scope)))
    }

    /// The value of a binding (a symbol of the scope's module) as code in
    /// `scope` reads it.
    pub fn read_binding(&mut self, scope: &Env<'a>, symbol: SymbolId) -> Outcome<'a> {
        self.reset();
        Outcome::from_result(self.in_module(scope.module, |ev| ev.read_symbol(symbol, scope)))
    }

    /// ToString, as `"" + value` computes it (methods run).
    pub fn to_js_string(&mut self, v: &Value<'a>) -> Result<String, Decline> {
        self.reset();
        match self.to_string(v) {
            Ok(s) => Ok(s.to_string()),
            Err(Abort::Decline(d)) => Err(d),
            Err(Abort::Throw(_)) => Err(Decline {
                reason: "ToString throws",
            }),
        }
    }

    /// JSON.parse.
    pub fn parse_json(&mut self, text: &str) -> Outcome<'a> {
        self.reset();
        let s = Value::String(JsStr::from(text.to_owned()));
        Outcome::from_result(builtins::json::call(self, Native::JsonParse, &[s]))
    }

    fn reset(&mut self) {
        self.steps = 0;
        self.depth = 0;
        self.alloc = 0;
        self.pure_since = None;
        self.joining.clear();
        self.lazy.clear();
    }

    pub(crate) fn root_env(&mut self) -> Env<'a> {
        Scope::new_in(self.cur, None, None, 0)
    }

    pub(crate) fn scoping(&self) -> &'s Scoping {
        self.semantic().scoping()
    }

    // Limits.

    /// Makes every variable of the environment undefined, as static HTML and
    /// the browser have it, instead of unknown.
    pub fn without_env(&mut self) {
        self.no_env = true;
    }

    /// Where the code that ran read `process` or `import.meta`: each
    /// module, and the offset in it.
    pub fn env_reads(&self) -> impl Iterator<Item = (ModuleId, u32)> + '_ {
        self.env_reads.iter().copied()
    }

    /// A host function gave `undefined` for data that is still loading. A
    /// declaration that throws on it is unknown, and does not end the render:
    /// compiled code reads it only where it is shown.
    pub fn read_pending(&mut self) {
        self.pending_reads += 1;
    }

    /// Whether a binding is unknown only because its data is still loading.
    pub fn is_pending(&self, module: ModuleId, symbol: SymbolId) -> bool {
        self.pending_bindings.contains(&(module, symbol))
    }

    pub(crate) fn decline(&self, reason: &'static str) -> Abort<'a> {
        Abort::Decline(Decline { reason })
    }

    pub(crate) fn tick(&mut self, n: u64) -> R<'a, ()> {
        self.steps += n;
        if self.steps > self.ctx.limits().max_steps {
            Err(self.decline("step limit"))
        } else {
            Ok(())
        }
    }

    pub(crate) fn charge(&mut self, n: usize) -> R<'a, ()> {
        self.alloc += n as u64;
        if self.alloc > self.ctx.limits().max_alloc {
            Err(self.decline("allocation limit"))
        } else {
            Ok(())
        }
    }

    pub(crate) fn enter(&mut self) -> R<'a, ()> {
        self.depth += 1;
        if self.depth > self.ctx.limits().max_depth {
            self.depth -= 1;
            return Err(self.decline("depth limit"));
        }
        Ok(())
    }

    pub(crate) fn leave(&mut self) {
        self.depth -= 1;
    }

    pub(crate) fn check_string_len(&self, len_units: usize) -> R<'a, ()> {
        if len_units > self.ctx.limits().max_string_len {
            Err(self.decline("string too long"))
        } else {
            Ok(())
        }
    }

    pub(crate) fn new_string(&mut self, s: String) -> R<'a> {
        self.check_string_len(s.len())?;
        self.charge(s.len())?;
        Ok(Value::String(self.alloc_str(&s)))
    }

    // Purity tracking for callbacks with implementation-defined call order.

    pub(crate) fn begin_pure(&mut self) -> Option<u64> {
        let prev = self.pure_since;
        if prev.is_none() {
            self.epoch += 1;
            self.pure_since = Some(self.epoch);
        }
        prev
    }

    pub(crate) fn end_pure(&mut self, prev: Option<u64>) {
        self.pure_since = prev;
    }

    pub(crate) fn check_write_born(&self, born: u64) -> R<'a, ()> {
        match self.pure_since {
            Some(since) if born < since => Err(self.decline("side effect in comparator")),
            _ => Ok(()),
        }
    }

    pub(crate) fn writable(&self, o: &Obj<'a>) -> R<'a, ()> {
        self.check_write_born(o.borrow().born)
    }

    // Allocation.

    pub(crate) fn alloc(&mut self, kind: ObjectKind<'a>, proto: Value<'a>) -> Obj<'a> {
        self.epoch += 1;
        Obj::new(ObjectData {
            kind,
            props: PropMap::default(),
            proto,
            extensible: true,
            born: self.epoch,
            frozen: false,
        })
    }

    pub(crate) fn new_scope(&mut self, parent: &Env<'a>) -> Env<'a> {
        self.epoch += 1;
        Scope::new(parent.clone(), None, self.epoch)
    }

    pub(crate) fn plain_object(&mut self) -> Obj<'a> {
        self.alloc(
            ObjectKind::Ordinary,
            Value::Intrinsic(Intrinsic::ObjectPrototype),
        )
    }

    pub(crate) fn array_proto() -> Value<'a> {
        Value::Intrinsic(Intrinsic::ArrayPrototype)
    }

    pub(crate) fn new_array(&mut self, items: Vec<Option<Value<'a>>>) -> R<'a> {
        if items.len() > self.ctx.limits().max_array_len {
            return Err(self.decline("array too long"));
        }
        self.charge(items.len())?;
        Ok(Value::Object(
            self.alloc(ObjectKind::Array(items), Self::array_proto()),
        ))
    }

    pub(crate) fn new_array_values(&mut self, items: Vec<Value<'a>>) -> R<'a> {
        self.new_array(items.into_iter().map(Some).collect())
    }

    pub(crate) fn new_iterator(&mut self, state: IterState<'a>) -> Value<'a> {
        let proto = match &state {
            IterState::Array { .. } => Intrinsic::ArrayIteratorPrototype,
            IterState::String { .. } => Intrinsic::StringIteratorPrototype,
            IterState::Map { .. } => Intrinsic::MapIteratorPrototype,
            IterState::Set { .. } => Intrinsic::SetIteratorPrototype,
            IterState::List { .. } => Intrinsic::RegExpStringIteratorPrototype,
        };
        Value::Object(self.alloc(ObjectKind::Iterator(state), Value::Intrinsic(proto)))
    }

    /// An ordinary Error with a caller-provided message.
    pub fn error_value(&mut self, message: &str) -> Value<'a> {
        self.make_error(ErrorKind::Error, Some(message.to_owned()))
    }

    /// An error object. `message` None means an engine-generated message,
    /// whose text the evaluator does not reproduce (it reads as unknown).
    pub(crate) fn make_error(&mut self, kind: ErrorKind, message: Option<String>) -> Value<'a> {
        let o = self.alloc(
            ObjectKind::Error,
            Value::Intrinsic(Intrinsic::ErrorPrototype(kind)),
        );
        let msg = match message {
            Some(m) => Value::String(JsStr::from(m)),
            None => Value::Unknown,
        };
        o.borrow_mut()
            .props
            .insert(builtins::key("message"), Prop::hidden(msg));
        Value::Object(o)
    }

    pub(crate) fn throw(&mut self, kind: ErrorKind) -> Abort<'a> {
        Abort::Throw(self.make_error(kind, None))
    }

    pub(crate) fn type_error(&mut self) -> Abort<'a> {
        self.throw(ErrorKind::TypeError)
    }

    pub(crate) fn range_error(&mut self) -> Abort<'a> {
        self.throw(ErrorKind::RangeError)
    }

    // Symbols and bindings.

    pub(crate) fn symbol_of(&self, id: &IdentifierReference<'a>) -> R<'a, Option<SymbolId>> {
        let Some(r) = id.reference_id.get() else {
            return Err(self.decline("no semantic reference"));
        };
        Ok(self.scoping().get_reference(r).symbol_id())
    }

    pub(crate) fn read_symbol(&mut self, sym: SymbolId, env: &Env<'a>) -> R<'a> {
        if let Some(scope) = env.find(sym) {
            return match scope.get(sym).and_then(|b| b.value) {
                Some(v) => Ok(v),
                None => Err(self.throw(ErrorKind::ReferenceError)),
            };
        }
        if let Some(v) = self.bound.get(&(self.cur, sym)) {
            return Ok(v.clone());
        }
        if self.unknown.contains(&(self.cur, sym)) {
            return Ok(Value::Unknown);
        }
        let binding = link::Binding::Local(sym);
        if let Some(value) = self.module_rec(self.cur).cells.get(&binding) {
            return Ok(value.clone());
        }
        let value = self.resolve_lazy(sym)?;
        if self.instantiated
            && self.modules.len() > 1
            && self.scoping().symbol_scope_id(sym) == self.scoping().root_scope_id()
        {
            self.module_rec_mut(self.cur)
                .cells
                .insert(binding, value.clone());
        }
        Ok(value)
    }

    pub(crate) fn write_symbol(
        &mut self,
        sym: SymbolId,
        env: &Env<'a>,
        value: Value<'a>,
    ) -> R<'a, ()> {
        let Some(scope) = env.find(sym) else {
            return Err(self.decline("write to outer binding"));
        };
        let b = scope.get(sym).expect("binding exists in its scope");
        if b.value.is_none() {
            return Err(self.throw(ErrorKind::ReferenceError));
        }
        if !b.mutable {
            return Err(self.type_error());
        }
        self.check_write_born(scope.born)?;
        scope.set(sym, value);
        Ok(())
    }

    // Abstract operations.

    /// Declines for JSX values, whose run-time representation depends on
    /// the compiler; only identity and truthiness are observable.
    pub(crate) fn not_jsx(&self, v: &Value<'a>) -> R<'a, ()> {
        match v {
            Value::Object(o) if matches!(o.borrow().kind, ObjectKind::Jsx(_)) => {
                Err(self.decline("JSX value"))
            }
            _ => Ok(()),
        }
    }

    /// Strings containing `mark` stand for a value the build does not know
    /// and that is put in their place later (a param of a route's fallback
    /// template). `maybe_empty`: that value may be the empty string.
    pub fn set_stand_in(&mut self, mark: &'static str, maybe_empty: bool) {
        self.stand_in = Some((mark, maybe_empty));
    }

    /// Whether code did more with a stand-in than write it out or join it
    /// to other text: it compared it, looked it up or took it apart, so
    /// what it made of it is wrong for the value itself.
    pub fn examined_stand_in(&self) -> bool {
        self.examined.get()
    }

    /// Notes that code depends on what a string says.
    #[inline]
    pub(crate) fn examine(&self, v: &Value<'a>) {
        if let Some((mark, _)) = self.stand_in
            && let Value::String(s) = v
            && s.contains(mark)
        {
            self.examined.set(true);
        }
    }

    pub(crate) fn known(&self, v: &Value<'a>) -> R<'a, ()> {
        if v.is_unknown() {
            Err(self.decline("unknown value"))
        } else {
            Ok(())
        }
    }

    pub(crate) fn to_boolean(&self, v: &Value<'a>) -> R<'a, bool> {
        if matches!(self.stand_in, Some((_, true))) {
            self.examine(v);
        }
        Ok(match v {
            Value::Undefined | Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => !(n.is_nan() || *n == 0.0),
            Value::String(s) => !s.is_empty(),
            Value::BigInt(b) => **b != BigInt::from(0),
            Value::Object(_) | Value::Native(_) | Value::Intrinsic(_) => true,
            Value::Unknown => return Err(self.decline("unknown value")),
        })
    }

    pub(crate) fn typeof_str(&self, v: &Value<'a>) -> R<'a, &'static str> {
        Ok(match v {
            Value::Undefined => "undefined",
            Value::Null => "object",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::BigInt(_) => "bigint",
            Value::Native(_) => "function",
            Value::Intrinsic(_) => "object",
            Value::Object(o) => match o.borrow().kind {
                ObjectKind::Jsx(_) => return Err(self.decline("typeof JSX value")),
                ref k if k.is_callable() => "function",
                _ => "object",
            },
            Value::Unknown => return Err(self.decline("unknown value")),
        })
    }

    pub(crate) fn is_callable(&self, v: &Value<'a>) -> bool {
        match v {
            Value::Native(_) => true,
            Value::Object(o) => o.borrow().kind.is_callable(),
            _ => false,
        }
    }

    pub(crate) fn to_primitive(&mut self, v: &Value<'a>, hint: Hint) -> R<'a> {
        match v {
            Value::Unknown => Err(self.decline("unknown value")),
            Value::Object(o) => {
                let hint =
                    if hint == Hint::Default && matches!(o.borrow().kind, ObjectKind::Date(_)) {
                        Hint::String
                    } else {
                        hint
                    };
                let order: [&'static str; 2] = if hint == Hint::String {
                    ["toString", "valueOf"]
                } else {
                    ["valueOf", "toString"]
                };
                for name in order {
                    let m = self.get(v, &builtins::key(name))?;
                    self.known(&m)?;
                    if self.is_callable(&m) {
                        let r = self.call(&m, v.clone(), &[])?;
                        if !matches!(r, Value::Object(_) | Value::Native(_) | Value::Intrinsic(_)) {
                            return Ok(r);
                        }
                    }
                }
                Err(self.type_error())
            }
            Value::Native(_) => Err(self.decline("function source text")),
            Value::Intrinsic(i) => match i {
                Intrinsic::Math => Ok(Value::str("[object Math]")),
                Intrinsic::Json => Ok(Value::str("[object JSON]")),
                _ => Err(self.decline("builtin prototype conversion")),
            },
            _ => Ok(v.clone()),
        }
    }

    pub(crate) fn to_number(&mut self, v: &Value<'a>) -> R<'a, f64> {
        self.examine(v);
        Ok(match v {
            Value::Undefined => f64::NAN,
            Value::Null => 0.0,
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Number(n) => *n,
            Value::String(s) => match string_to_number(s) {
                Some(n) => n,
                None => return Err(self.decline("imprecise numeric literal")),
            },
            Value::BigInt(_) => return Err(self.type_error()),
            Value::Unknown => return Err(self.decline("unknown value")),
            _ => {
                let p = self.to_primitive(v, Hint::Number)?;
                return self.to_number(&p);
            }
        })
    }

    /// ToNumeric: a Number or a BigInt.
    pub(crate) fn to_numeric(&mut self, v: &Value<'a>) -> R<'a> {
        let p = self.to_primitive(v, Hint::Number)?;
        if let Value::BigInt(_) = p {
            return Ok(p);
        }
        Ok(Value::Number(self.to_number(&p)?))
    }

    pub(crate) fn to_string(&mut self, v: &Value<'a>) -> R<'a, JsStr<'a>> {
        Ok(match v {
            Value::String(s) => s.clone(),
            Value::Undefined => builtins::key("undefined"),
            Value::Null => builtins::key("null"),
            Value::Bool(true) => builtins::key("true"),
            Value::Bool(false) => builtins::key("false"),
            Value::Number(n) => self.alloc_number_str(*n),
            Value::BigInt(b) => self.alloc_str(&b.to_string()),
            Value::Unknown => return Err(self.decline("unknown value")),
            _ => {
                let p = self.to_primitive(v, Hint::String)?;
                return self.to_string(&p);
            }
        })
    }

    pub(crate) fn to_property_key(&mut self, v: &Value<'a>) -> R<'a, JsStr<'a>> {
        self.examine(v);
        match v {
            Value::String(s) => Ok(s.clone()),
            Value::Number(n) => Ok(self.alloc_number_str(*n)),
            _ => {
                let p = self.to_primitive(v, Hint::String)?;
                self.to_string(&p)
            }
        }
    }

    /// ToIntegerOrInfinity of an argument.
    pub(crate) fn to_integer(&mut self, v: &Value<'a>) -> R<'a, f64> {
        let n = self.to_number(v)?;
        Ok(crate::number::to_integer_or_infinity(n))
    }

    /// A relative index argument clamped to 0..=len.
    pub(crate) fn relative_index(
        &mut self,
        v: &Value<'a>,
        len: usize,
        default: usize,
    ) -> R<'a, usize> {
        if matches!(v, Value::Undefined) {
            return Ok(default);
        }
        let n = self.to_integer(v)?;
        let len_f = len as f64;
        Ok(if n < 0.0 {
            (len_f + n).max(0.0) as usize
        } else {
            n.min(len_f) as usize
        })
    }

    // Property access.

    /// [[Get]] with full getter semantics.
    pub(crate) fn get(&mut self, base: &Value<'a>, key: &JsStr<'a>) -> R<'a> {
        let proto = match base {
            Value::Undefined | Value::Null => return Err(self.type_error()),
            Value::Unknown => return Err(self.decline("property of unknown value")),
            Value::Bool(_) => Value::Intrinsic(Intrinsic::BooleanPrototype),
            Value::Number(_) => Value::Intrinsic(Intrinsic::NumberPrototype),
            Value::BigInt(_) => Value::Intrinsic(Intrinsic::BigIntPrototype),
            Value::String(s) => {
                if !matches!(key.as_str(), "toString" | "valueOf" | "concat") {
                    self.examine(base);
                }
                if key.as_str() == "length" {
                    return Ok(Value::Number(utf16_len(s) as f64));
                }
                if let Some(i) = array_index(key) {
                    return match code_unit_at(s, i as usize) {
                        None => Ok(Value::Undefined),
                        Some(u) => match char::from_u32(u32::from(u)) {
                            Some(c) => Ok(Value::String(JsStr::from(c.to_string()))),
                            None => Err(self.decline("lone surrogate")),
                        },
                    };
                }
                Value::Intrinsic(Intrinsic::StringPrototype)
            }
            Value::Native(n) => match builtins::native_own(*n, key) {
                Lookup::Value(v) => return Ok(v),
                Lookup::Decline | Lookup::Getter(_) => return Err(self.decline("builtin static")),
                Lookup::NotOwn => Value::Intrinsic(Intrinsic::FunctionPrototype),
            },
            Value::Intrinsic(i) => Value::Intrinsic(*i),
            Value::Object(o) => match self.own_lookup(o, key)? {
                Some(slot) => return self.read_slot(slot, base),
                // Anything else may have put it there.
                None if self.is_global_this(base) => {
                    return Ok(builtins::global(key.as_str()).unwrap_or(Value::Unknown));
                }
                None => o.proto(),
            },
        };
        self.get_from_proto(proto, key, base)
    }

    /// Whether the code that runs is a module's, which runs once.
    pub fn loads_module(&self) -> bool {
        self.loading > 0
    }

    /// The object `globalThis` names.
    pub(crate) fn global_this(&mut self) -> Value<'a> {
        if self.global_this.is_none() {
            let object = self.alloc(ObjectKind::Ordinary, Value::Null);
            self.global_this = Some(object);
        }
        Value::Object(self.global_this.clone().expect("just made"))
    }

    pub(crate) fn is_global_this(&self, v: &Value<'a>) -> bool {
        matches!((v, &self.global_this), (Value::Object(o), Some(g)) if o.ptr_eq(g))
    }

    /// Whether `object.key` is a property of `globalThis` that nothing has
    /// set yet: `globalThis.store ||= make()` makes it on a new page.
    pub(crate) fn is_unset_global(&mut self, object: &Value<'a>, key: &JsStr<'a>) -> R<'a, bool> {
        let Value::Object(o) = object else {
            return Ok(false);
        };
        let name = key.as_str();
        Ok(self.is_global_this(object)
            && builtins::global(name).is_none()
            && !builtins::browser_only_global(name)
            && self.own_lookup(o, key)?.is_none())
    }

    fn get_from_proto(
        &mut self,
        mut proto: Value<'a>,
        key: &JsStr<'a>,
        receiver: &Value<'a>,
    ) -> R<'a> {
        loop {
            self.tick(1)?;
            proto = match proto {
                Value::Null => return Ok(Value::Undefined),
                Value::Intrinsic(i) => match builtins::intrinsic_own(i, key) {
                    Lookup::Value(v) => return Ok(v),
                    Lookup::Getter(n) => return builtins::call(self, n, receiver, &[]),
                    Lookup::Decline => return Err(self.decline("unmodelled builtin member")),
                    Lookup::NotOwn => builtins::intrinsic_proto(i),
                },
                Value::Object(o) => match self.own_lookup(&o, key)? {
                    Some(slot) => return self.read_slot(slot, receiver),
                    None => o.proto(),
                },
                _ => return Err(self.decline("odd prototype")),
            };
        }
    }

    fn read_slot(&mut self, slot: Slot<'a>, receiver: &Value<'a>) -> R<'a> {
        match slot {
            Slot::Data(v) => Ok(v),
            Slot::Accessor { get: Some(g), .. } => self.call(&g, receiver.clone(), &[]),
            Slot::Accessor { get: None, .. } => Ok(Value::Undefined),
        }
    }

    /// An own property, including array elements and `length`.
    pub(crate) fn own_lookup(&mut self, o: &Obj<'a>, key: &JsStr<'a>) -> R<'a, Option<Slot<'a>>> {
        let d = o.borrow();
        match &d.kind {
            ObjectKind::Array(items) => {
                if key.as_str() == "length" {
                    return Ok(Some(Slot::Data(Value::Number(items.len() as f64))));
                }
                if let Some(i) = array_index(key) {
                    return Ok(items.get(i as usize).cloned().flatten().map(Slot::Data));
                }
            }
            ObjectKind::Error if key.as_str() == "stack" => return Err(self.decline("error stack")),
            // What JSX evaluates to at run time depends on the compiler.
            ObjectKind::Jsx(_) => return Err(self.decline("JSX value property")),
            ObjectKind::Bound(b) if matches!(key.as_str(), "name" | "length") => {
                let _ = b;
                return Err(self.decline("bound function metadata"));
            }
            _ => {}
        }
        Ok(d.props.get(key).map(|p| p.slot.clone()))
    }

    /// HasProperty.
    pub(crate) fn has_property(&mut self, base: &Value<'a>, key: &JsStr<'a>) -> R<'a, bool> {
        let mut cur = base.clone();
        loop {
            self.tick(1)?;
            cur = match cur {
                Value::Object(o) => {
                    if self.own_lookup(&o, key)?.is_some() {
                        return Ok(true);
                    }
                    o.proto()
                }
                Value::Intrinsic(i) => match builtins::intrinsic_own(i, key) {
                    Lookup::Value(_) | Lookup::Getter(_) | Lookup::Decline => return Ok(true),
                    Lookup::NotOwn => builtins::intrinsic_proto(i),
                },
                Value::Native(n) => match builtins::native_own(n, key) {
                    Lookup::Value(_) | Lookup::Getter(_) => return Ok(true),
                    Lookup::Decline => return Err(self.decline("builtin static")),
                    Lookup::NotOwn => Value::Intrinsic(Intrinsic::FunctionPrototype),
                },
                Value::Null => return Ok(false),
                _ => return Err(self.decline("odd prototype")),
            };
        }
    }

    /// [[Set]] in strict mode.
    pub(crate) fn set(&mut self, base: &Value<'a>, key: &JsStr<'a>, value: Value<'a>) -> R<'a, ()> {
        match base {
            Value::Object(o) => self.set_on_object(o, key, value, base),
            Value::Unknown => Err(self.decline("write to unknown value")),
            Value::Undefined | Value::Null => Err(self.type_error()),
            Value::Native(_) | Value::Intrinsic(_) => Err(self.decline("write to builtin")),
            // Strict mode: creating a property on a primitive throws.
            _ => Err(self.type_error()),
        }
    }

    fn set_on_object(
        &mut self,
        o: &Obj<'a>,
        key: &JsStr<'a>,
        value: Value<'a>,
        receiver: &Value<'a>,
    ) -> R<'a, ()> {
        self.writable(o)?;
        if matches!(o.borrow().kind, ObjectKind::Jsx(_)) {
            return Err(self.decline("JSX value property"));
        }
        let is_array = matches!(o.borrow().kind, ObjectKind::Array(_));
        if is_array {
            if key.as_str() == "length" {
                return self.set_array_length(o, &value);
            }
            if let Some(i) = array_index(key) {
                let i = i as usize;
                if o.borrow().frozen {
                    return Err(self.type_error());
                }
                let len = match &o.borrow().kind {
                    ObjectKind::Array(items) => items.len(),
                    _ => 0,
                };
                if i >= len {
                    if !o.borrow().extensible {
                        return Err(self.type_error());
                    }
                    if i >= self.ctx.limits().max_array_len {
                        return Err(self.decline("array too long"));
                    }
                    self.charge(i + 1 - len)?;
                }
                if let ObjectKind::Array(items) = &mut o.borrow_mut().kind {
                    if i >= items.len() {
                        items.resize(i + 1, None);
                    }
                    items[i] = Some(value);
                }
                return Ok(());
            }
        }
        if let ObjectKind::Error = o.borrow().kind
            && key.as_str() == "stack"
        {
            return Err(self.decline("error stack"));
        }
        let own = o.borrow().props.get(key).cloned();
        if let Some(p) = own {
            return match p.slot {
                Slot::Data(_) if p.writable => {
                    if let Some(p) = o.borrow_mut().props.get_mut(key) {
                        p.slot = Slot::Data(value);
                    }
                    Ok(())
                }
                Slot::Data(_) => Err(self.type_error()),
                Slot::Accessor { set: Some(s), .. } => {
                    self.call(&s, receiver.clone(), &[value]).map(|_| ())
                }
                Slot::Accessor { set: None, .. } => Err(self.type_error()),
            };
        }
        // Inherited setters and read-only properties.
        let mut proto = o.proto();
        loop {
            proto = match proto {
                Value::Null => break,
                Value::Intrinsic(i) => match builtins::intrinsic_own(i, key) {
                    Lookup::Getter(_) | Lookup::Decline => {
                        return Err(self.decline("write shadows builtin accessor"));
                    }
                    Lookup::Value(_) => break,
                    Lookup::NotOwn => builtins::intrinsic_proto(i),
                },
                Value::Object(p) => {
                    let found = p.borrow().props.get(key).cloned();
                    match found {
                        Some(Prop {
                            slot: Slot::Accessor { set: Some(s), .. },
                            ..
                        }) => {
                            return self.call(&s, receiver.clone(), &[value]).map(|_| ());
                        }
                        Some(Prop {
                            slot: Slot::Accessor { set: None, .. },
                            ..
                        }) => return Err(self.type_error()),
                        Some(Prop {
                            writable: false, ..
                        }) => return Err(self.type_error()),
                        Some(_) => break,
                        None => {
                            if matches!(p.borrow().kind, ObjectKind::Array(_))
                                && (key.as_str() == "length" || array_index(key).is_some())
                            {
                                return Err(self.decline("write through array prototype"));
                            }
                            p.proto()
                        }
                    }
                }
                _ => return Err(self.decline("odd prototype")),
            };
        }
        if !o.borrow().extensible {
            return Err(self.type_error());
        }
        self.charge(1)?;
        o.borrow_mut().props.insert(key.clone(), Prop::data(value));
        Ok(())
    }

    pub(crate) fn set_array_length(&mut self, o: &Obj<'a>, value: &Value<'a>) -> R<'a, ()> {
        let n = self.to_number(value)?;
        let len = crate::number::to_uint32(n);
        if f64::from(len) != n {
            return Err(self.range_error());
        }
        let len = len as usize;
        if len > self.ctx.limits().max_array_len {
            return Err(self.decline("array too long"));
        }
        let cur = match &o.borrow().kind {
            ObjectKind::Array(items) => items.len(),
            _ => 0,
        };
        if len != cur && o.borrow().frozen {
            return Err(self.type_error());
        }
        if len > cur {
            self.charge(len - cur)?;
        }
        if let ObjectKind::Array(items) = &mut o.borrow_mut().kind {
            items.resize(len, None);
        }
        Ok(())
    }

    /// Defines an own data property (CreateDataProperty).
    pub(crate) fn define(&mut self, o: &Obj<'a>, key: JsStr<'a>, value: Value<'a>) -> R<'a, ()> {
        let mut d = o.borrow_mut();
        if let ObjectKind::Array(items) = &mut d.kind
            && let Some(i) = array_index(&key)
        {
            let i = i as usize;
            if i >= self.ctx.limits().max_array_len {
                return Err(self.decline("array too long"));
            }
            if i >= items.len() {
                items.resize(i + 1, None);
            }
            items[i] = Some(value);
            return Ok(());
        }
        d.props.insert(key, Prop::data(value));
        Ok(())
    }

    /// The `delete` operator on a property.
    pub(crate) fn delete_property(&mut self, base: &Value<'a>, key: &JsStr<'a>) -> R<'a, bool> {
        let Value::Object(o) = base else {
            return match base {
                Value::Undefined | Value::Null => Err(self.type_error()),
                Value::Unknown => Err(self.decline("delete on unknown value")),
                _ => Err(self.decline("delete on primitive or builtin")),
            };
        };
        self.writable(o)?;
        if matches!(o.borrow().kind, ObjectKind::Jsx(_)) {
            return Err(self.decline("JSX value property"));
        }
        let mut d = o.borrow_mut();
        if let ObjectKind::Array(items) = &mut d.kind {
            if key.as_str() == "length" {
                drop(d);
                return Err(self.type_error());
            }
            if let Some(i) = array_index(key) {
                let frozen = d.frozen;
                if let ObjectKind::Array(items) = &mut d.kind
                    && let Some(slot) = items.get_mut(i as usize)
                {
                    if frozen && slot.is_some() {
                        drop(d);
                        return Err(self.type_error());
                    }
                    *slot = None;
                }
                return Ok(true);
            }
            let _ = items;
        }
        if matches!(d.kind, ObjectKind::Error) && key.as_str() == "stack" {
            drop(d);
            return Err(self.decline("error stack"));
        }
        match d.props.get(key) {
            Some(p) if !p.configurable => {
                drop(d);
                Err(self.type_error())
            }
            Some(_) => {
                d.props.shift_remove(key);
                Ok(true)
            }
            None => Ok(true),
        }
    }

    /// Own enumerable string keys in order (EnumerableOwnProperties keys).
    pub(crate) fn own_keys(&mut self, o: &Obj<'a>, only_enumerable: bool) -> R<'a, Vec<JsStr<'a>>> {
        let d = o.borrow();
        let mut out: Vec<JsStr<'a>> = Vec::new();
        match &d.kind {
            ObjectKind::Array(items) => {
                for (i, it) in items.iter().enumerate() {
                    if it.is_some() {
                        out.push(self.alloc_usize(i));
                    }
                }
            }
            ObjectKind::Jsx(_) => return Err(self.decline("JSX value keys")),
            ObjectKind::Error
            | ObjectKind::Function(_)
            | ObjectKind::Bound(_)
            | ObjectKind::Host(_)
                if !only_enumerable =>
            {
                return Err(self.decline("own property names of builtin-backed object"));
            }
            _ => {}
        }
        for k in d.ordered_keys() {
            if !only_enumerable || d.props[&k].enumerable {
                out.push(k);
            }
        }
        if !only_enumerable && matches!(d.kind, ObjectKind::Array(_)) {
            out.push(builtins::key("length"));
        }
        drop(d);
        self.tick(out.len() as u64)?;
        Ok(out)
    }

    // Calls.

    pub(crate) fn call(
        &mut self,
        callee: &Value<'a>,
        this: Value<'a>,
        args: &[Value<'a>],
    ) -> R<'a> {
        match callee {
            Value::Native(n) => builtins::call(self, *n, &this, args),
            Value::Object(o) => {
                enum Callee<'a> {
                    Closure(Rc<crate::value::Closure<'a>>),
                    Bound(Rc<BoundFunction<'a>>),
                    Host(HostFn<'a>),
                }
                let kind = {
                    let d = o.borrow();
                    match &d.kind {
                        ObjectKind::Function(c) => Some(Callee::Closure(c.clone())),
                        ObjectKind::Bound(b) => Some(Callee::Bound(b.clone())),
                        ObjectKind::Host(h) => Some(Callee::Host(h.clone())),
                        _ => None,
                    }
                };
                match kind {
                    Some(Callee::Closure(c)) => self.call_closure(&c, o, this, args),
                    Some(Callee::Bound(b)) => {
                        let mut all = b.args.clone();
                        all.extend_from_slice(args);
                        self.call(&b.target, b.this.clone(), &all)
                    }
                    Some(Callee::Host(h)) => {
                        self.enter()?;
                        self.tick(1)?;
                        let span = std::mem::take(&mut self.call_span);
                        let r = h.0.call(
                            &mut HostCall {
                                ev: self,
                                span,
                                this,
                            },
                            args,
                        );
                        self.leave();
                        r
                    }
                    None => Err(self.type_error()),
                }
            }
            Value::Unknown => Err(self.decline("call of unknown function")),
            _ => Err(self.type_error()),
        }
    }

    pub(crate) fn construct(&mut self, callee: &Value<'a>, args: &[Value<'a>]) -> R<'a> {
        match callee {
            Value::Native(n) if n.is_constructor() => builtins::construct(self, *n, args),
            Value::Object(o) => {
                let kind = {
                    let d = o.borrow();
                    match &d.kind {
                        ObjectKind::Bound(_) => return Err(self.decline("new on bound function")),
                        k => k.clone_callee(),
                    }
                };
                match kind {
                    Some(Ok(c)) => self.construct_closure(&c, o, args, o),
                    Some(Err(h)) if h.0.is_constructor() => self.construct_host(&h, args, o),
                    _ => Err(self.type_error()),
                }
            }
            Value::Unknown => Err(self.decline("new of unknown constructor")),
            _ => Err(self.type_error()),
        }
    }

    // Iteration over builtin iterables.

    /// GetIterator for builtin iterables; user-defined iterables decline.
    pub(crate) fn get_iterator(&mut self, v: &Value<'a>) -> R<'a, Obj<'a>> {
        match v {
            Value::String(s) => match self.new_iterator(IterState::String {
                s: s.clone(),
                pos: 0,
            }) {
                Value::Object(o) => Ok(o),
                _ => unreachable!(),
            },
            Value::Object(o) => {
                let state = match &o.borrow().kind {
                    ObjectKind::Array(_) => Some(IterState::Array {
                        target: v.clone(),
                        index: 0,
                        kind: IterKind::Values,
                        done: false,
                    }),
                    ObjectKind::Map(_) => Some(IterState::Map {
                        target: o.clone(),
                        index: 0,
                        kind: IterKind::Entries,
                        done: false,
                    }),
                    ObjectKind::Set(_) => Some(IterState::Set {
                        target: o.clone(),
                        index: 0,
                        kind: IterKind::Values,
                        done: false,
                    }),
                    ObjectKind::Iterator(_) => None,
                    _ => return Err(self.decline("iteration of non-builtin iterable")),
                };
                if !o.props_are_plain() {
                    return Err(self.decline("iterable with own properties"));
                }
                match state {
                    Some(s) => match self.new_iterator(s) {
                        Value::Object(it) => Ok(it),
                        _ => unreachable!(),
                    },
                    None => Ok(o.clone()),
                }
            }
            Value::Unknown => Err(self.decline("iteration of unknown value")),
            Value::Undefined
            | Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::BigInt(_) => Err(self.type_error()),
            _ => Err(self.decline("iteration of builtin")),
        }
    }

    /// IteratorStep: the next value, or None when done.
    pub(crate) fn iter_step(&mut self, it: &Obj<'a>) -> R<'a, Option<Value<'a>>> {
        self.tick(1)?;
        builtins::array::iterator_next(self, it)
    }

    /// Collects every value of an iterable.
    pub(crate) fn iterate_to_vec(&mut self, v: &Value<'a>) -> R<'a, Vec<Value<'a>>> {
        let it = self.get_iterator(v)?;
        let mut out = Vec::new();
        while let Some(x) = self.iter_step(&it)? {
            out.push(x);
            if out.len() > self.ctx.limits().max_array_len {
                return Err(self.decline("array too long"));
            }
        }
        self.charge(out.len())?;
        Ok(out)
    }
}

impl Obj<'_> {
    /// True when the object has no own properties that could shadow the
    /// builtin iteration protocol (none can, without symbols).
    pub(crate) fn props_are_plain(&self) -> bool {
        true
    }
}
