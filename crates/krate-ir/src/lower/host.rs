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

use krate_eval::{Abort, HostCall, HostFunction, Obj, Value, to_js_source};
use oxc_span::Span;
use rustc_hash::FxHashMap;

use crate::analysis::Api;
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
    /// Where a layout renders the page below it.
    PageSlot,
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
            Api::CreateContext | Api::CreateScope | Api::CreateSignal | Api::CreateMemo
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
                let dispatch = self.setter(cx);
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
            Api::CreateSignal => {
                let v = arg(args, 0);
                self.cell(cx, CellKind::Signal, &v);
                let get = cx.host_function(Rc::new(Getter { value: v }));
                let set = self.setter(cx);
                cx.array(vec![get, set])
            }
            Api::CreateMemo => {
                let f = arg(args, 0);
                let v = cx.call(&f, Value::Undefined, &[])?;
                Ok(cx.host_function(Rc::new(Getter { value: v })))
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
            Api::UseContext => {
                let ctx = arg(args, 0);
                let Some(Special::Provider(id)) = self.state.borrow().special(&ctx) else {
                    return Err(cx.decline("context from another module"));
                };
                Ok(read_context(&self.state, self.module, id, cx.span()))
            }
            Api::CreateContext | Api::CreateScope => {
                let default = if self.api == Api::CreateScope {
                    cx.object(Vec::new())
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
            Api::UseId => Err(cx.decline("useId")),
            Api::Fragment | Api::StrictMode | Api::Show | Api::For | Api::Builtin(_) => {
                Err(cx.decline("component called as a function"))
            }
        }
    }
}

/// The value of a context where it is read: the nearest provider's, or the
/// default. Records the provider's dependencies for the calling instance.
fn read_context<'a>(state: &Shared<'a>, module: usize, id: usize, span: Span) -> Value<'a> {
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

/// Returns a fixed value (a signal or memo getter at build time).
struct Getter<'a> {
    value: Value<'a>,
}

impl<'a> HostFunction<'a> for Getter<'a> {
    fn name(&self) -> &str {
        "get"
    }

    fn call(&self, _: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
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
    "createScopeFlags",
    "memo",
    "forwardRef",
    "Fragment",
    "StrictMode",
    "Suspense",
    "createSignal",
    "createMemo",
    "createEffect",
    "onMount",
    "onCleanup",
    "Show",
    "For",
];
