//! Host functions for the component model.
//!
//! Imports of React and Krate APIs are bound to these while the page's
//! components run at build time. Each implements the API's initial-render
//! behaviour: `useState(init)` returns `[init, setter]` and registers a
//! reactive cell, `useContext` reads the nearest provider, effects do not
//! run, and so on. Setters and dispatchers decline when called during
//! render, so a component that updates state while rendering is not
//! folded.

use std::cell::RefCell;
use std::rc::Rc;

use krate_eval::{Abort, Evaluator, HostCall, HostFunction, Obj, Value, to_js_source};
use oxc_span::Span;
use rustc_hash::FxHashMap;

use super::tree::{TreeContext, server_id};
use crate::analysis::{Api, RouteHook};
use crate::ir::{BuiltinKind, Cell, CellId, CellKind, InstanceId};

/// A value with a role in lowering, recognized by object identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Special {
    /// `Ctx.Provider`, or the context object itself (React 19).
    Provider(usize),
    Consumer(usize),
    Fragment,
    Show,
    For,
    Builtin(BuiltinKind),
    /// `Slot` (asChild).
    Slot,
    /// Where a layout renders the page below it.
    PageSlot,
    /// A `lazy(load)` component (an index into [`HostState::lazies`]).
    Lazy(usize),
}

/// A `lazy(load)` component.
pub(crate) struct LazyDef<'a> {
    /// The module `lazy` was called in.
    pub module: usize,
    pub load: Value<'a>,
    pub status: LazyStatus<'a>,
}

/// React's lazy payload status at build time.
#[derive(Clone)]
pub(crate) enum LazyStatus<'a> {
    /// `load` has not been called.
    Uninitialized,
    /// The promise `load` returned has not settled during the render (a
    /// promise never settles synchronously). `source` is the specifier
    /// when `load` is `() => import(source)`.
    Pending { source: Option<&'a str> },
    /// The thenable settled synchronously with this module.
    Resolved(Value<'a>),
    /// `load` threw or the thenable rejected: rendering throws.
    Rejected,
    /// The build cannot tell.
    Unknown,
}

/// A class instance in `componentWillMount`, where `setState` queues.
pub(crate) struct Mounting<'a> {
    pub instance: Obj<'a>,
    pub queue: Vec<Value<'a>>,
    /// `replaceState` semantics for the first entry (the state was
    /// assigned directly).
    pub replace: bool,
}

pub(crate) struct ContextDef<'a> {
    pub default: Value<'a>,
}

/// One provider being lowered.
pub(crate) struct Provided<'a> {
    pub context: usize,
    pub value: Value<'a>,
    pub deps: Vec<CellId>,
}

/// State shared by the host functions and the lowering of one page.
#[derive(Default)]
pub(crate) struct HostState<'a> {
    /// The instance whose body or JSX is being lowered.
    pub current: Option<InstanceId>,
    pub cells: Vec<Cell<'a>>,
    /// Cells by (instance, module, call start); instance None for a
    /// module-level signal.
    cell_keys: FxHashMap<(Option<InstanceId>, usize, u32), CellId>,
    /// Reactive cells each hook call of an instance reads: its own cell for
    /// state, the provider's dependencies for `useContext`.
    pub hook_deps: FxHashMap<(InstanceId, usize, u32), Vec<CellId>>,
    pub contexts: Vec<ContextDef<'a>>,
    pub providers: Vec<Provided<'a>>,
    specials: Vec<(Obj<'a>, Special)>,
    /// Whether each module has calls outside functions, by start offset.
    pub module_calls: Vec<rustc_hash::FxHashSet<u32>>,
    /// Values of module-level calls that create identities (contexts,
    /// signals): module code runs once, however often the evaluator
    /// re-reads the binding.
    module_values: FxHashMap<(usize, u32), Value<'a>>,
    /// React's tree context where lowering is (see [`super::tree`]).
    pub tree: TreeContext,
    /// `useId` calls of the component being run.
    pub local_ids: u32,
    /// Every id `useId` returned, in call order.
    pub ids: Vec<String>,
    /// The id each `useId` call of an instance returned: the evaluator can
    /// run a binding's initializer again where a value is read, and a
    /// hook returns the same id on every run, as React's does.
    id_keys: FxHashMap<(Option<InstanceId>, usize, u32), String>,
    pub id_sites: Vec<FxHashMap<u32, String>>,
    pub lazies: Vec<LazyDef<'a>>,
    pub mounting: Option<Mounting<'a>>,
    /// `Component` and `PureComponent`, created once per page.
    class_bases: Option<(Value<'a>, Value<'a>)>,
    /// CSS scopes whose parts are in other components, as the render
    /// used them.
    pub css_scopes: Vec<CssScopeUse>,
    /// Paths of the page's modules with their sources (for positions).
    pub sources: Vec<(&'a str, &'a str)>,
    /// Diagnostics the render reports.
    pub diagnostics: Vec<krate_diag::Diagnostic>,
    /// Where the data of loading resources was read (module and call), until
    /// the `<Suspense>` around the read takes it and shows its fallback.
    pub loading_reads: Vec<(usize, Span)>,
    /// All of them: what they leave out of the page is not reported.
    pub pending_reads: rustc_hash::FxHashSet<(usize, Span)>,
    /// Whether what the browser renders called the getter of a signal.
    pub signal_read: bool,
    /// The page's route, for the router hooks (None: unknown, a dynamic
    /// route's template or a status page).
    pub route: Option<crate::lower::PageRoute>,
}

impl<'a> HostState<'a> {
    pub fn special(&self, v: &Value<'a>) -> Option<Special> {
        let Value::Object(o) = v else { return None };
        self.specials
            .iter()
            .find(|(obj, _)| obj.ptr_eq(o))
            .map(|(_, s)| *s)
    }

    pub fn register(&mut self, v: &Value<'a>, s: Special) {
        if let Value::Object(o) = v {
            self.specials.push((o.clone(), s));
        }
    }

    fn is_module_level(&self, module: usize, span: Span) -> bool {
        self.module_calls
            .get(module)
            .is_some_and(|s| s.contains(&span.start))
    }

    pub fn module_cell(&self, module: usize, span: Span) -> Option<CellId> {
        self.cell_keys.get(&(None, module, span.start)).copied()
    }

    /// The cell for a state hook call, created on first use. Calls outside
    /// functions belong to the module; others to the current instance.
    fn cell(
        &mut self,
        module: usize,
        span: Span,
        kind: CellKind,
        initial: &Value<'a>,
        alloc: &'a oxc_allocator::Allocator,
    ) -> CellId {
        let module_level = self.is_module_level(module, span);
        let owner = if module_level { None } else { self.current };
        let key = (owner, module, span.start);
        if let Some(id) = self.cell_keys.get(&key) {
            return *id;
        }
        let id = CellId(self.cells.len() as u32);
        self.cells.push(Cell {
            id,
            kind,
            name: "",
            instance: owner,
            module: module as u32,
            span,
            initial: to_js_source(initial).map(|s| alloc.alloc_str(&s)),
        });
        self.cell_keys.insert(key, id);
        if let Some(inst) = owner {
            self.hook_deps.insert((inst, module, span.start), vec![id]);
        }
        id
    }
}

pub(crate) type Shared<'a> = Rc<RefCell<HostState<'a>>>;

/// A host implementation of one API.
pub(crate) struct ApiFn<'a> {
    pub api: Api,
    pub module: usize,
    pub state: Shared<'a>,
    pub alloc: &'a oxc_allocator::Allocator,
}

fn arg<'a>(args: &[Value<'a>], i: usize) -> Value<'a> {
    args.get(i).cloned().unwrap_or(Value::Undefined)
}

impl<'a> ApiFn<'a> {
    fn cell(&self, cx: &HostCall<'a, '_, '_>, kind: CellKind, initial: &Value<'a>) -> CellId {
        self.state
            .borrow_mut()
            .cell(self.module, cx.span(), kind, initial, self.alloc)
    }

    /// The getter of a signal.
    fn signal(&self, value: Value<'a>) -> Getter<'a> {
        Getter {
            value,
            signal: Some(self.state.clone()),
        }
    }

    /// Calls `f` where what it reads does not make its caller follow it.
    fn unread(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        f: &Value<'a>,
    ) -> Result<Value<'a>, Abort<'a>> {
        let read = self.state.borrow().signal_read;
        let v = cx.call(f, Value::Undefined, &[]);
        self.state.borrow_mut().signal_read = read;
        v
    }

    fn setter(&self, cx: &mut HostCall<'a, '_, '_>) -> Value<'a> {
        cx.host_function(Rc::new(Inert { name: "setState" }))
    }

    /// Calls `f` when it is a function, else returns it (lazy initial
    /// state).
    fn init(cx: &mut HostCall<'a, '_, '_>, f: Value<'a>) -> Result<Value<'a>, Abort<'a>> {
        if cx.is_callable(&f) {
            cx.call(&f, Value::Undefined, &[])
        } else {
            Ok(f)
        }
    }
}

impl<'a> HostFunction<'a> for ApiFn<'a> {
    fn name(&self) -> &str {
        "api"
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let key = (self.module, cx.span().start);
        let once = matches!(
            self.api,
            Api::CreateContext
                | Api::CreateScope
                | Api::CreateSignal
                | Api::CreateMemo
                | Api::Lazy
                | Api::CreateResource
                | Api::CreateReducer
                | Api::CreateExternalStore
                | Api::CreateDeferredValue
        ) && self.state.borrow().is_module_level(self.module, cx.span());
        if once {
            if let Some(v) = self.state.borrow().module_values.get(&key) {
                return Ok(v.clone());
            }
            let v = self.run(cx, args)?;
            self.state.borrow_mut().module_values.insert(key, v.clone());
            return Ok(v);
        }
        self.run(cx, args)
    }
}

impl<'a> ApiFn<'a> {
    fn run(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        match self.api {
            Api::UseOptimistic => {
                // The passthrough value is the state as given: a function
                // stays a function (useOptimistic has no lazy initializer).
                let v = arg(args, 0);
                self.cell(cx, CellKind::State, &v);
                let set = self.setter(cx);
                cx.array(vec![v, set])
            }
            Api::UseState => {
                let v = Self::init(cx, arg(args, 0))?;
                self.cell(cx, CellKind::State, &v);
                let set = self.setter(cx);
                cx.array(vec![v, set])
            }
            Api::UseReducer => {
                let init = arg(args, 2);
                let v = if cx.is_callable(&init) {
                    cx.call(&init, Value::Undefined, &[arg(args, 1)])?
                } else {
                    arg(args, 1)
                };
                self.cell(cx, CellKind::Reducer, &v);
                let dispatch = self.setter(cx);
                cx.array(vec![v, dispatch])
            }
            Api::UseActionState => {
                let v = arg(args, 1);
                self.cell(cx, CellKind::State, &v);
                // A server action (its import folds to the endpoint URL):
                // the dispatch renders as the no-JS POST target, the
                // initial state as the leading argument and a literal
                // permalink as the return path (Go's actionStateURL).
                let dispatch = match arg(args, 0) {
                    Value::String(url) if url.to_string().contains("/__krate/action/") => {
                        let initial = cx
                            .evaluator()
                            .to_json(&v, 0)
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| "null".into());
                        let mut q =
                            format!("__krate_args={}", query_escape(&format!("[{initial}]")));
                        if let Value::String(p) = arg(args, 2) {
                            let p = p.to_string();
                            if p.starts_with('/') && !p.starts_with("//") {
                                q.push_str("&__krate_return=");
                                q.push_str(&query_escape(&p));
                            }
                        }
                        Value::str(format!("{url}?{q}"))
                    }
                    _ => self.setter(cx),
                };
                cx.array(vec![v, dispatch, Value::Bool(false)])
            }
            Api::UseSyncExternalStore => {
                // React's server render reads getServerSnapshot and fails
                // without one: the build cannot know the initial value.
                let get = match args.get(2) {
                    Some(g) if cx.is_callable(g) => g.clone(),
                    _ => return Err(cx.decline("useSyncExternalStore without getServerSnapshot")),
                };
                let v = cx.call(&get, Value::Undefined, &[])?;
                self.cell(cx, CellKind::Store, &v);
                Ok(v)
            }
            Api::CloneElement | Api::JsxFactory => elements::element(self, cx, args),
            Api::ClassHelper(h) => class_helpers::Helper(h).call(cx, args),
            Api::Route(hook) => {
                let route = self.state.borrow().route.clone();
                let v = route::value(hook, route.as_ref(), cx, args)?;
                if hook != RouteHook::Router {
                    self.cell(cx, CellKind::Store, &v);
                }
                Ok(v)
            }
            Api::CreateResource => {
                // Nothing is fetched at build time: the resource shows its
                // initialData, or is loading with no data, as the runtime's
                // signals start. Initial data the build does not know leaves
                // the loading state.
                let initial = match arg(args, 2) {
                    o @ Value::Object(_) => cx.get(&o, "initialData")?,
                    _ => Value::Undefined,
                };
                let ready = !matches!(initial, Value::Undefined | Value::Unknown);
                let value = if ready { initial } else { Value::Undefined };
                self.cell(cx, CellKind::Store, &value);
                let read = if ready {
                    cx.host_function(Rc::new(self.signal(value)))
                } else {
                    cx.host_function(Rc::new(LoadingGetter {
                        state: self.state.clone(),
                    }))
                };
                cx.set(&read, "loading", Value::Bool(!ready))?;
                cx.set(&read, "error", Value::Undefined)?;
                let state = if ready { "ready" } else { "unresolved" };
                cx.set(&read, "state", Value::str(state))?;
                let mutate = cx.host_function(Rc::new(Inert { name: "mutate" }));
                let refetch = cx.host_function(Rc::new(Inert { name: "refetch" }));
                let optimistic = cx.host_function(Rc::new(Inert { name: "optimistic" }));
                let actions = cx.object(vec![
                    ("mutate".into(), mutate),
                    ("refetch".into(), refetch),
                    ("optimistic".into(), optimistic),
                ]);
                cx.array(vec![read, actions])
            }
            Api::CreateReducer => {
                // An options object may take the init function's place.
                let init = arg(args, 2);
                let v = if cx.is_callable(&init) {
                    cx.call(&init, Value::Undefined, &[arg(args, 1)])?
                } else {
                    arg(args, 1)
                };
                self.cell(cx, CellKind::Reducer, &v);
                let get = cx.host_function(Rc::new(self.signal(v)));
                let dispatch = self.setter(cx);
                cx.array(vec![get, dispatch])
            }
            Api::CreateExternalStore => {
                // The server snapshot when there is one (as React's server
                // render reads), else the snapshot. One that cannot run at
                // build time (it reads the browser) leaves the value to it.
                let get = [2, 1]
                    .into_iter()
                    .map(|i| arg(args, i))
                    .find(|f| cx.is_callable(f))
                    .ok_or_else(|| cx.decline("external store without a snapshot"))?;
                let v = match cx.call(&get, Value::Undefined, &[]) {
                    Err(Abort::Throw(_)) => {
                        return Err(cx.decline("store snapshot throws at build time"));
                    }
                    r => r?,
                };
                self.cell(cx, CellKind::Store, &v);
                Ok(cx.host_function(Rc::new(self.signal(v))))
            }
            Api::CreateDeferredValue => {
                let v = if args.len() > 1 {
                    arg(args, 1)
                } else {
                    Self::init(cx, arg(args, 0))?
                };
                self.cell(cx, CellKind::State, &v);
                Ok(cx.host_function(Rc::new(self.signal(v))))
            }
            Api::CreateEffectEvent => Ok(arg(args, 0)),
            Api::CreateMemoDeps => {
                let v = self.unread(cx, &arg(args, 0))?;
                Ok(cx.host_function(Rc::new(self.signal(v))))
            }
            Api::CreateCallbackDeps => Ok(cx.host_function(Rc::new(Getter {
                value: arg(args, 0),
                signal: None,
            }))),
            Api::Untrack => self.unread(cx, &arg(args, 0)),
            Api::KrateCssScope => css_scope::decorate(&self.state, cx, args),
            // Rendered as a tag (see `lower_slot`); called directly it is not known.
            Api::Slot => Ok(Value::Unknown),
            Api::CreateCssFlags => {
                let Value::Object(flags) = arg(args, 0) else {
                    return Ok(Value::Unknown);
                };
                let Some(keys) = flags.array_elements() else {
                    return Ok(Value::Unknown);
                };
                let mut getters = Vec::new();
                for key in keys {
                    let Some(Value::String(key)) = key else {
                        return Ok(Value::Unknown);
                    };
                    getters.push((
                        key.as_str().to_owned(),
                        cx.host_function(Rc::new(Getter {
                            value: Value::Bool(false),
                            signal: None,
                        })),
                    ));
                }
                let get = cx.object(getters);
                let set = self.setter(cx);
                let scope = cx.array(vec![get, set])?;
                let is = cx.host_function(Rc::new(Getter {
                    value: Value::Bool(false),
                    signal: None,
                }));
                cx.set(&scope, "is", is)?;
                for name in ["trigger", "panel", "close"] {
                    let method = cx.host_function(Rc::new(ScopeMethod {
                        name,
                        initial: Value::Undefined,
                    }));
                    cx.set(&scope, name, method)?;
                }
                Ok(scope)
            }
            Api::CreateCssScope => {
                let initial = arg(args, 0);
                let get = cx.host_function(Rc::new(Getter {
                    value: initial.clone(),
                    signal: None,
                }));
                let set = self.setter(cx);
                let scope = cx.array(vec![get.clone(), set])?;
                cx.set(&scope, "current", get)?;
                for name in ["trigger", "panel", "close", "is", "on", "off"] {
                    let method = cx.host_function(Rc::new(ScopeMethod {
                        name,
                        initial: initial.clone(),
                    }));
                    cx.set(&scope, name, method)?;
                }
                Ok(scope)
            }
            Api::CreateSignal => {
                let v = arg(args, 0);
                self.cell(cx, CellKind::Signal, &v);
                let get = cx.host_function(Rc::new(self.signal(v)));
                let set = self.setter(cx);
                cx.array(vec![get, set])
            }
            Api::CreateMemo => {
                let v = self.unread(cx, &arg(args, 0))?;
                Ok(cx.host_function(Rc::new(self.signal(v))))
            }
            Api::UseRef => {
                let v = arg(args, 0);
                Ok(cx.object(vec![("current".into(), v)]))
            }
            Api::CreateRef => Ok(cx.object(vec![("current".into(), Value::Null)])),
            Api::UseFormStatus => Ok(cx.object(vec![
                ("pending".into(), Value::Bool(false)),
                ("data".into(), Value::Null),
                ("method".into(), Value::Null),
                ("action".into(), Value::Null),
            ])),
            Api::UseMemo => {
                let f = arg(args, 0);
                cx.call(&f, Value::Undefined, &[])
            }
            Api::UseDeferredValue if args.len() > 1 && !matches!(args[1], Value::Undefined) => {
                Ok(arg(args, 1))
            }
            Api::UseCallback | Api::UseDeferredValue | Api::Memo | Api::ForwardRef => {
                Ok(arg(args, 0))
            }
            Api::UseEffect
            | Api::CreateEffect
            | Api::UseImperativeHandle
            | Api::StartTransition => Ok(Value::Undefined),
            Api::UseTransition => {
                let start = cx.host_function(Rc::new(Inert {
                    name: "startTransition",
                }));
                cx.array(vec![Value::Bool(false), start])
            }
            Api::UseContext | Api::Use => {
                let ctx = arg(args, 0);
                let Some(Special::Provider(id)) = self.state.borrow().special(&ctx) else {
                    if self.api == Api::Use {
                        // React reads a fulfilled thenable or suspends the nearest boundary.
                        if !ctx.is_unknown()
                            && !ctx.is_nullish()
                            && let Value::String(status) = cx.get(&ctx, "status")?
                        {
                            match status.as_str() {
                                "fulfilled" => return cx.get(&ctx, "value"),
                                "rejected" => return Err(Abort::Throw(cx.get(&ctx, "reason")?)),
                                _ => {}
                            }
                        } else if matches!(ctx, Value::Object(_)) {
                            let then = cx.get(&ctx, "then")?;
                            if !cx.is_callable(&then) {
                                for mark in ["$$typeof", "Provider", "useContext"] {
                                    if !matches!(cx.get(&ctx, mark)?, Value::Undefined) {
                                        return Err(cx.decline("unrecognized React context"));
                                    }
                                }
                                // A plain value reads as itself, as in the
                                // browser: `use(params)`.
                                return Ok(ctx);
                            }
                        }
                        return Err(Abort::Throw(Value::Unknown));
                    }
                    return Err(cx.decline("context from another module"));
                };
                Ok(read_context(&self.state, self.module, id, cx.span()))
            }
            Api::CreateContext | Api::CreateScope => {
                let default = if self.api == Api::CreateScope {
                    css_scope::unbound(&self.state, cx)?
                } else {
                    arg(args, 0)
                };
                let default_value = default.clone();
                let id = {
                    let mut st = self.state.borrow_mut();
                    st.contexts.push(ContextDef { default });
                    st.contexts.len() - 1
                };
                let provider = cx.host_function(Rc::new(Inert { name: "Provider" }));
                let consumer = cx.host_function(Rc::new(Inert { name: "Consumer" }));
                // Krate contexts also read through `Ctx.use()` and
                // `Ctx.useContext()`.
                let read = cx.host_function(Rc::new(ContextRead {
                    id,
                    module: self.module,
                    state: self.state.clone(),
                }));
                let obj = cx.object(vec![
                    ("Provider".into(), provider.clone()),
                    ("Consumer".into(), consumer.clone()),
                    ("use".into(), read.clone()),
                    ("useContext".into(), read),
                    ("defaultValue".into(), default_value),
                ]);
                let mut st = self.state.borrow_mut();
                st.register(&obj, Special::Provider(id));
                st.register(&provider, Special::Provider(id));
                st.register(&consumer, Special::Consumer(id));
                Ok(obj)
            }
            Api::UseId => {
                let mut st = self.state.borrow_mut();
                let key = (st.current, self.module, cx.span().start);
                if let Some(id) = st.id_keys.get(&key) {
                    return Ok(Value::str(id.clone()));
                }
                let local = st.local_ids;
                st.local_ids += 1;
                let id = server_id(&st.tree, local);
                if let Some(site) = st.id_sites[self.module].get(&cx.span().start) {
                    let entry = format!("{site}:{id}");
                    st.ids.push(entry);
                }
                st.id_keys.insert(key, id.clone());
                Ok(Value::str(id))
            }
            Api::Lazy => {
                let load = arg(args, 0);
                let obj = cx.host_function(Rc::new(Inert { name: "lazy" }));
                let mut st = self.state.borrow_mut();
                st.lazies.push(LazyDef {
                    module: self.module,
                    load,
                    status: LazyStatus::Uninitialized,
                });
                let id = st.lazies.len() - 1;
                st.register(&obj, Special::Lazy(id));
                Ok(obj)
            }
            // The class bases are bound by `class_base`; a call is
            // `Component()` without `new`.
            Api::Component | Api::PureComponent => {
                Err(cx.decline("Component called as a function"))
            }
            Api::Children
            | Api::Fragment
            | Api::StrictMode
            | Api::Show
            | Api::For
            | Api::Builtin(_) => Err(cx.decline("component called as a function")),
            // A portal is lowered where it is a child (see lower_portal);
            // anywhere else its content is left to the client.
            Api::CreatePortal => Err(cx.decline("createPortal outside a child position")),
        }
    }
}

/// The value of a context where it is read: the nearest provider's, or the
/// default. Records the provider's dependencies for the calling instance.
pub(crate) fn read_context<'a>(
    state: &Shared<'a>,
    module: usize,
    id: usize,
    span: Span,
) -> Value<'a> {
    let mut st = state.borrow_mut();
    let (value, deps) = match st.providers.iter().rev().find(|p| p.context == id) {
        Some(p) => (p.value.clone(), p.deps.clone()),
        None => (st.contexts[id].default.clone(), Vec::new()),
    };
    if let Some(inst) = st.current {
        st.hook_deps.insert((inst, module, span.start), deps);
    }
    value
}

/// `Ctx.use()` / `Ctx.useContext()` of a Krate context.
struct ContextRead<'a> {
    id: usize,
    module: usize,
    state: Shared<'a>,
}

impl<'a> HostFunction<'a> for ContextRead<'a> {
    fn name(&self) -> &str {
        "useContext"
    }

    fn call(&self, cx: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
        Ok(read_context(&self.state, self.module, self.id, cx.span()))
    }
}

mod class_helpers;
mod class_merge;
mod route;
mod css_scope;
pub use css_scope::CssScopeUse;
pub(crate) use route::params_prop;
pub use route::{PARAM_PLACEHOLDER, PageRoute, RouteParam, layout_takes_params};
mod elements;

struct ScopeMethod<'a> {
    name: &'static str,
    initial: Value<'a>,
}

impl<'a> HostFunction<'a> for ScopeMethod<'a> {
    fn name(&self) -> &str {
        self.name
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let value = arg(args, 0);
        match self.name {
            "is" | "on" | "off" if self.initial.is_unknown() => Ok(Value::Unknown),
            "is" if value.is_unknown() => Ok(Value::Unknown),
            "is" => Ok(Value::Bool(self.initial.strict_equals(&value))),
            "on" | "off" => Ok(Value::Bool(
                super::jsx::is_truthy(&self.initial) == (self.name == "on"),
            )),
            _ => {
                let mut props = vec![("data-krate-scope".into(), Value::str(self.name))];
                if self.name != "close" {
                    props.push(("value".into(), value));
                }
                Ok(cx.object(props))
            }
        }
    }
}

struct Getter<'a> {
    value: Value<'a>,
    /// Set for a signal: its reads are noted.
    signal: Option<Shared<'a>>,
}

/// The getter of a resource that is loading: undefined, as in the browser
/// until it has loaded.
struct LoadingGetter<'a> {
    state: Shared<'a>,
}

impl<'a> HostFunction<'a> for LoadingGetter<'a> {
    fn name(&self) -> &str {
        "get"
    }

    fn call(&self, cx: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
        let read = (cx.evaluator().module().index(), cx.span());
        cx.evaluator().read_pending();
        let mut state = self.state.borrow_mut();
        state.loading_reads.push(read);
        state.pending_reads.insert(read);
        Ok(Value::Undefined)
    }
}

impl<'a> HostFunction<'a> for Getter<'a> {
    fn name(&self) -> &str {
        "get"
    }

    fn call(&self, cx: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
        // A constant of a module reads it once, when the module loads.
        if let Some(state) = &self.signal
            && !cx.evaluator().loads_module()
        {
            state.borrow_mut().signal_read = true;
        }
        Ok(self.value.clone())
    }
}

/// A function that must not run during render (setters, dispatchers,
/// providers called directly).
pub(crate) struct Inert {
    pub name: &'static str,
}

impl<'a> HostFunction<'a> for Inert {
    fn name(&self) -> &str {
        self.name
    }

    fn call(&self, cx: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
        Err(cx.decline(super::RENDER_UPDATE))
    }
}

/// Names a namespace import (`import * as React from "react"`) exposes.
pub(crate) const NAMESPACE_APIS: &[&str] = &[
    "Children",
    "cloneElement",
    "useState",
    "useReducer",
    "useRef",
    "createRef",
    "useMemo",
    "useCallback",
    "useEffect",
    "useLayoutEffect",
    "useInsertionEffect",
    "useContext",
    "use",
    "useId",
    "useTransition",
    "useDeferredValue",
    "useSyncExternalStore",
    "useImperativeHandle",
    "useOptimistic",
    "useActionState",
    "startTransition",
    "createContext",
    "createScope",
    "Component",
    "PureComponent",
    "lazy",
    "createScopeFlags",
    "memo",
    "forwardRef",
    "Fragment",
    "StrictMode",
    "Suspense",
    "cn",
    "cva",
    "clsx",
    "twMerge",
    "createSignal",
    "createCSSChoice",
    "createCSSGroup",
    "createCSSFlags",
    "createCSSToggle",
    "createCSSRange",
    "__krateCssScope",
    "createMemo",
    "createEffect",
    "onMount",
    "onCleanup",
    "Show",
    "For",
    "createEffectDeps",
    "usePathname",
    "useParams",
    "useSearchParams",
    "useRouter",
    "krateCurrentRoute",
    "useSelectedLayoutSegments",
    "useSelectedLayoutSegment",
    "createResource",
    "createReducer",
    "createExternalStore",
    "createDeferredValue",
    "createEffectEvent",
    "createMemoDeps",
    "createCallbackDeps",
    "untrack",
];

impl<'a> HostState<'a> {
    /// React's `Component` and `PureComponent` (see [`ClassBase`]).
    pub fn class_bases(state: &Shared<'a>, ev: &mut Evaluator<'a, '_>) -> (Value<'a>, Value<'a>) {
        if let Some(b) = &state.borrow().class_bases {
            return b.clone();
        }
        let set_state = ev.host_function(Rc::new(SetState {
            state: state.clone(),
        }));
        let force_update = ev.host_function(Rc::new(ForceUpdate));
        let marker = ev.object(Vec::new());
        let methods = vec![
            ("isReactComponent".to_owned(), marker),
            ("setState".to_owned(), set_state),
            ("forceUpdate".to_owned(), force_update),
        ];
        let proto = ev.object(methods.clone());
        let component = ev.host_function(Rc::new(ClassBase { name: "Component" }));
        let _ = ev.set_property(&component, "prototype", proto.clone());
        // React copies Component's methods onto PureComponent's prototype,
        // which inherits from Component's.
        let mut pure_methods = methods;
        pure_methods.push(("isPureReactComponent".to_owned(), Value::Bool(true)));
        let pure_proto = ev.object_with_proto(pure_methods, proto);
        let pure = ev.host_function(Rc::new(ClassBase {
            name: "PureComponent",
        }));
        let _ = ev.set_property(&pure, "prototype", pure_proto);
        let bases = (component, pure);
        state.borrow_mut().class_bases = Some(bases.clone());
        bases
    }
}

/// `Component`/`PureComponent`: the constructor sets `props`, `context`
/// and `refs`, as React's does.
struct ClassBase {
    name: &'static str,
}

impl<'a> HostFunction<'a> for ClassBase {
    fn name(&self) -> &str {
        self.name
    }

    fn call(&self, cx: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
        Err(cx.decline("Component called as a function"))
    }

    fn is_constructor(&self) -> bool {
        true
    }

    fn construct(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
        new_target: &Value<'a>,
    ) -> Result<Value<'a>, Abort<'a>> {
        let this = cx.object_for(new_target)?;
        cx.set(&this, "props", arg(args, 0))?;
        cx.set(&this, "context", arg(args, 1))?;
        let refs = cx.object(Vec::new());
        cx.set(&this, "refs", refs)?;
        Ok(this)
    }
}

/// `this.setState(partial)`: queued while the instance is in
/// `componentWillMount`; otherwise a no-op on the server (React warns).
struct SetState<'a> {
    state: Shared<'a>,
}

impl<'a> HostFunction<'a> for SetState<'a> {
    fn name(&self) -> &str {
        "setState"
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let partial = arg(args, 0);
        let valid = partial.is_nullish()
            || matches!(&partial, Value::Object(_))
            || cx.is_callable(&partial);
        if !valid {
            // React throws an Error with its own message.
            return Err(cx.decline("setState with a primitive"));
        }
        let this = cx.this().clone();
        let mut st = self.state.borrow_mut();
        if let (Some(m), Value::Object(o)) = (&mut st.mounting, &this)
            && m.instance.ptr_eq(o)
        {
            m.queue.push(partial);
        }
        Ok(Value::Undefined)
    }
}

/// `this.forceUpdate()`: a no-op on the server.
struct ForceUpdate;

impl<'a> HostFunction<'a> for ForceUpdate {
    fn name(&self) -> &str {
        "forceUpdate"
    }

    fn call(&self, _: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
        Ok(Value::Undefined)
    }
}

pub(super) fn children_api<'a>(ev: &mut Evaluator<'a, '_>) -> Value<'a> {
    let entries = ["map", "count", "forEach", "toArray", "only"]
        .into_iter()
        .map(|name| {
            (
                name.to_owned(),
                ev.host_function(Rc::new(elements::Children(name))),
            )
        })
        .collect();
    ev.object(entries)
}

/// Go's url.QueryEscape.
fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
