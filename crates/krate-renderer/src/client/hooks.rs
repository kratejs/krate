//! Hook lowering: React hooks onto the runtime's signals and effects.
//!
//! State is a signal with React semantics (`krateHookState`); effects are
//! hook effects whose dependency array is read through a getter; memos and
//! callbacks recompute when their dependency array changes; context is read
//! live. A call to a custom hook passes its arguments as getters and reads
//! its result through `krateHook`.

use oxc_allocator::TakeIn;
use oxc_ast::ast::*;

use super::api::Api;
use super::lower::{Bind, Lower};

impl<'a> Lower<'a, '_> {
    fn args_of(&self, c: &mut CallExpression<'a>) -> Vec<Expression<'a>> {
        c.arguments
            .iter_mut()
            .filter_map(|a| a.as_expression_mut().map(|x| x.take_in(&self.g)))
            .collect()
    }

    /// Records a getter that makes the render function re-render.
    fn note_getter(&mut self, pat: &BindingPattern<'a>) {
        if let BindingPattern::BindingIdentifier(id) = pat {
            let name = id.name;
            if let Some(sym) = id.symbol_id.get() {
                self.binds.insert(sym, Bind::Getter);
            }
            if let Some(f) = self.frames.last_mut() {
                f.getters.push(name);
            }
        }
    }

    /// `[first, ...]` element `i` of an array pattern.
    fn array_elem<'p>(pat: &'p BindingPattern<'a>, i: usize) -> Option<&'p BindingPattern<'a>> {
        match pat {
            BindingPattern::ArrayPattern(a) => {
                a.elements.get(i).and_then(|e| e.as_binding_pattern())
            }
            _ => None,
        }
    }

    /// `const [value, set] = <signal pair>`. A state whose value is not
    /// bound (`const [, force] = useState(0)`) still makes the component
    /// re-render, so its getter is kept for the re-render triggers.
    fn state_pair(&mut self, id: &BindingPattern<'a>, call: Expression<'a>) -> Vec<Statement<'a>> {
        if let Some(first) = Self::array_elem(id, 0) {
            self.note_getter(first);
            let pat = id.clone_in_with_semantic_ids_pattern(self.alloc());
            return vec![self.g.declare(VariableDeclarationKind::Const, pat, call)];
        }
        let pair = self.fresh("state");
        let getter = self.fresh("s");
        if let Some(f) = self.frames.last_mut() {
            f.getters.push(getter);
        }
        if !matches!(id, BindingPattern::ArrayPattern(_)) {
            let mut out = self.live_tuple(id, call, pair, &[true, false]);
            out.push(
                self.g
                    .const_decl(getter.as_str(), self.g.index(self.g.id(pair.as_str()), 0.0)),
            );
            return out;
        }
        let pat = id.clone_in_with_semantic_ids_pattern(self.alloc());
        vec![
            self.g.const_decl(pair.as_str(), call),
            self.g.declare(
                VariableDeclarationKind::Const,
                pat,
                self.g.id(pair.as_str()),
            ),
            self.g
                .const_decl(getter.as_str(), self.g.index(self.g.id(pair.as_str()), 0.0)),
        ]
    }

    /// `const state = <hook result>` without destructuring: `pair` is the
    /// hook's result, in which the items marked `live` are getters, and the
    /// name reads as an array of their values.
    fn live_tuple(
        &mut self,
        id: &BindingPattern<'a>,
        call: Expression<'a>,
        pair: Ident<'a>,
        live: &[bool],
    ) -> Vec<Statement<'a>> {
        let items = live
            .iter()
            .enumerate()
            .map(|(i, live)| {
                let item = self.g.index(self.g.id(pair.as_str()), i as f64);
                if *live {
                    self.g.call(item, vec![])
                } else {
                    item
                }
            })
            .collect();
        let read = self.thunk(self.g.array(items));
        let name = match id {
            BindingPattern::BindingIdentifier(i) => i.name,
            _ => self.fresh("d"),
        };
        self.bind_pattern_from(id, name, Vec::new());
        vec![
            self.g.const_decl(pair.as_str(), call),
            self.g.const_decl(name.as_str(), read),
        ]
    }

    /// The dependency getter of an effect or memo: `() => [deps]`, or the
    /// re-render triggers when there is no dependency array.
    fn deps_thunk(&mut self, deps: Option<Expression<'a>>) -> Expression<'a> {
        match deps {
            Some(d) => {
                let d = self.lowered(d);
                self.thunk(d)
            }
            None => self.render_triggers(),
        }
    }

    fn lower_custom_hook(&mut self, call: &mut CallExpression<'a>) {
        self.hook_call_args(call);
        let callee = call.callee.take_in(&self.g);
        call.callee = self.lowered(callee);
    }

    /// Match the server's hook site during hydration, including for calls
    /// nested in a larger expression.
    pub(super) fn use_id_call(&mut self, start: u32) -> Expression<'a> {
        let site = self.fns.id_sites.get(&start).map_or("", String::as_str);
        let f = self.cl("krateUseId");
        self.g.call(f, vec![self.g.str(site)])
    }

    /// Lowers `const <id> = <hook call>`. None when `init` is not a hook.
    pub fn hook_declarator(
        &mut self,
        id: &BindingPattern<'a>,
        init: &mut Expression<'a>,
    ) -> Option<Vec<Statement<'a>>> {
        let Expression::CallExpression(call) = init.without_parentheses_mut() else {
            return None;
        };
        // `Ctx.useContext()` / `Ctx.use()` of a Krate context: the owner
        // based lookup that `<Ctx.Provider>` provides to, as useContext.
        if call.arguments.is_empty()
            && let Expression::StaticMemberExpression(m) = call.callee.without_parentheses()
            && let Expression::Identifier(obj) = m.object.without_parentheses()
            && (m.property.name == "useContext"
                || (m.property.name == "use"
                    && self.symbol_of(obj).is_some_and(|s| {
                        self.contexts.contains(&s)
                            || self
                                .scoping
                                .symbol_flags(s)
                                .contains(oxc_syntax::symbol::SymbolFlags::Import)
                    })))
        {
            let ctx = Expression::Identifier(oxc_allocator::CloneIn::clone_in_with_semantic_ids(
                obj,
                self.alloc(),
            ));
            let ctx = self.lowered(ctx);
            let f = self.cl("useContext");
            let live = self.g.call(f, vec![ctx]);
            return Some(match id {
                BindingPattern::BindingIdentifier(_) => {
                    self.note_getter(id);
                    vec![self.g.declare(
                        VariableDeclarationKind::Const,
                        id.clone_in_with_semantic_ids_pattern(self.alloc()),
                        live,
                    )]
                }
                pat => {
                    let base = self.fresh("ctx");
                    self.bind_pattern_from(pat, base, Vec::new());
                    if let Some(f) = self.frames.last_mut() {
                        f.getters.push(base);
                    }
                    vec![self.g.const_decl(base.as_str(), live)]
                }
            });
        }
        let api = self.imports.api_of(self.scoping, &call.callee);
        let g_alloc = self.alloc();
        let id_owned = || id.clone_in_with_semantic_ids_pattern(g_alloc);
        let stmt = |lw: &mut Self, init: Expression<'a>| {
            lw.g.declare(VariableDeclarationKind::Const, id_owned(), init)
        };
        let Some(api) = api else {
            if !self.is_custom_hook_callee(&call.callee) {
                return None;
            }
            // `const x = useCustom(a)`: the result is read through a getter.
            self.lower_custom_hook(call);
            let v = init.take_in(&self.g);
            let f = self.rt("krateHook");
            let wrapped = self.g.call(f, vec![v]);
            return Some(match id {
                BindingPattern::BindingIdentifier(_) => {
                    self.note_getter(id);
                    vec![stmt(self, wrapped)]
                }
                pat => {
                    let base = self.fresh("h");
                    self.bind_pattern_from(pat, base, Vec::new());
                    if let Some(f) = self.frames.last_mut() {
                        f.getters.push(base);
                    }
                    vec![self.g.const_decl(base.as_str(), wrapped)]
                }
            });
        };
        // Not a hook: lowered where it stands.
        if api == Api::CssScope {
            return None;
        }
        let mut args = self.args_of(call);
        let mut arg = |i: usize, lw: &mut Self| -> Option<Expression<'a>> {
            if i < args.len() {
                Some(std::mem::replace(&mut args[i], lw.g.undefined()))
            } else {
                None
            }
        };
        Some(match api {
            Api::UseState => {
                let init = arg(0, self).unwrap_or_else(|| self.g.undefined());
                let init = match init.without_parentheses() {
                    Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                        let f = self.lowered(init);
                        self.g.call(f, vec![])
                    }
                    Expression::Identifier(_)
                    | Expression::StaticMemberExpression(_)
                    | Expression::ComputedMemberExpression(_)
                    | Expression::CallExpression(_) => {
                        // React calls a function initial value.
                        let x = self.lowered(init);
                        let f = self.cl("init");
                        self.g.call(f, vec![x])
                    }
                    _ => self.lowered(init),
                };
                let opts = self.rt("krateHookState");
                let sig = self.rt("createSignal");
                let call = self.g.call(sig, vec![init, opts]);
                self.state_pair(id, call)
            }
            Api::UseReducer => {
                let reducer = arg(0, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let initial = arg(1, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let opts = self.rt("krateHookState");
                let mut a = vec![reducer, initial];
                if let Some(initf) = arg(2, self) {
                    a.push(self.lowered(initf));
                } else {
                    a.push(self.g.null());
                }
                a.push(opts);
                let f = self.rt("createReducer");
                let call = self.g.call(f, a);
                self.state_pair(id, call)
            }
            Api::UseRef => {
                if let BindingPattern::BindingIdentifier(i) = id
                    && let Some(sym) = i.symbol_id.get()
                {
                    self.ref_symbols.insert(sym);
                }
                let init = arg(0, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let obj = self.g.object(vec![self.g.prop("current", init)]);
                vec![stmt(self, obj)]
            }
            Api::UseMemo | Api::UseCallback => {
                let deps = arg(1, self);
                let snapshot = api == Api::UseCallback && deps.is_some();
                let f = arg(0, self)
                    .map(|e| {
                        if snapshot {
                            self.capture_render_values(e)
                        } else if api == Api::UseMemo {
                            self.snapshot_call(e)
                        } else {
                            self.lowered(e)
                        }
                    })
                    .unwrap_or_else(|| self.g.undefined());
                let call = match (api, deps) {
                    (Api::UseMemo, Some(d)) => {
                        let dt = self.deps_thunk(Some(d));
                        let m = self.cl("callbackDeps");
                        self.g.call(m, vec![f, dt])
                    }
                    (Api::UseMemo, None) => {
                        let body = self.g.call(f, vec![]);
                        let thunk = self.thunk(body);
                        let triggers = self.render_triggers();
                        let d = self.rt("krateDerived");
                        self.g.call(d, vec![thunk, triggers])
                    }
                    (_, Some(d)) => {
                        let dt = self.deps_thunk(Some(d));
                        let m = self.cl("callbackDeps");
                        self.g.call(m, vec![f, dt])
                    }
                    (_, None) => return Some(vec![stmt(self, f)]),
                };
                match id {
                    BindingPattern::BindingIdentifier(i) => {
                        if let Some(sym) = i.symbol_id.get() {
                            self.binds.insert(sym, Bind::Getter);
                        }
                        vec![stmt(self, call)]
                    }
                    pat => {
                        let base = self.fresh("m");
                        self.bind_pattern_from(pat, base, Vec::new());
                        vec![self.g.const_decl(base.as_str(), call)]
                    }
                }
            }
            Api::UseContext => {
                let ctx = arg(0, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let f = self.cl("useContext");
                let live = self.g.call(f, vec![ctx]);
                match id {
                    BindingPattern::BindingIdentifier(_) => {
                        self.note_getter(id);
                        vec![stmt(self, live)]
                    }
                    pat => {
                        let base = self.fresh("ctx");
                        self.bind_pattern_from(pat, base, Vec::new());
                        if let Some(f) = self.frames.last_mut() {
                            f.getters.push(base);
                        }
                        vec![self.g.const_decl(base.as_str(), live)]
                    }
                }
            }
            Api::UseId => {
                let call = self.use_id_call(call.span.start);
                vec![stmt(self, call)]
            }
            Api::UseTransition => {
                let f = self.rt("useTransition");
                let call = self.g.call(f, vec![]);
                if !matches!(id, BindingPattern::ArrayPattern(_)) {
                    let pair = self.fresh("tr");
                    return Some(self.live_tuple(id, call, pair, &[true, false]));
                }
                if let Some(first) = Self::array_elem(id, 0) {
                    self.note_getter(first);
                }
                vec![stmt(self, call)]
            }
            Api::UseSyncExternalStore => {
                let sub = arg(0, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let get = arg(1, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let mut a = vec![sub, get];
                if let Some(srv) = arg(2, self) {
                    a.push(self.lowered(srv));
                }
                let f = self.rt("createExternalStore");
                let call = self.g.call(f, a);
                self.note_getter(id);
                vec![stmt(self, call)]
            }
            Api::UseDeferredValue => {
                let v = arg(0, self).unwrap_or_else(|| self.g.undefined());
                if !self.is_dynamic(&v) {
                    let v = self.lowered(v);
                    return Some(vec![stmt(self, v)]);
                }
                let v = self.lowered(v);
                let mut a = vec![self.thunk(v)];
                if let Some(i) = arg(1, self) {
                    a.push(self.lowered(i));
                }
                let f = self.rt("createDeferredValue");
                let call = self.g.call(f, a);
                self.note_getter(id);
                vec![stmt(self, call)]
            }
            Api::UseOptimistic => {
                let base = arg(0, self).unwrap_or_else(|| self.g.undefined());
                let base = self.lowered(base);
                let mut a = vec![self.thunk(base)];
                if let Some(u) = arg(1, self) {
                    a.push(self.lowered(u));
                }
                let f = self.cl("optimistic");
                let call = self.g.call(f, a);
                if !matches!(id, BindingPattern::ArrayPattern(_)) {
                    let pair = self.fresh("opt");
                    return Some(self.live_tuple(id, call, pair, &[true, false]));
                }
                if let Some(first) = Self::array_elem(id, 0) {
                    self.note_getter(first);
                }
                vec![stmt(self, call)]
            }
            Api::UseActionState => {
                let action = arg(0, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let initial = arg(1, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let f = self.cl("actionState");
                let call = self.g.call(f, vec![action, initial]);
                if !matches!(id, BindingPattern::ArrayPattern(_)) {
                    let pair = self.fresh("as");
                    return Some(self.live_tuple(id, call, pair, &[true, false, true]));
                }
                if let Some(first) = Self::array_elem(id, 0) {
                    self.note_getter(first);
                }
                if let Some(third) = Self::array_elem(id, 2) {
                    self.note_getter(third);
                }
                vec![stmt(self, call)]
            }
            Api::UseFormStatus => {
                // The status of the form the component's root element is in.
                let base = self.fresh("fs");
                let f = self.cl("formStatus");
                let call = self.g.call(f, vec![]);
                self.bind_pattern_from(id, base, Vec::new());
                if let BindingPattern::BindingIdentifier(i) = id
                    && let Some(sym) = i.symbol_id.get()
                {
                    self.binds.insert(sym, Bind::Getter);
                }
                if let Some(fr) = self.frames.last_mut() {
                    fr.getters.push(base);
                    fr.form_status = Some(base);
                }
                let decl = self.g.const_decl(base.as_str(), call);
                if let BindingPattern::BindingIdentifier(i) = id {
                    let alias = self.g.const_decl(i.name.as_str(), self.g.id(base.as_str()));
                    return Some(vec![decl, alias]);
                }
                vec![decl]
            }
            Api::Use => {
                // use() reads when the component renders: a pending promise
                // suspends it then, and a later read re-reads.
                let v = arg(0, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let f = self.cl("use");
                let read = self.g.call(f, vec![v]);
                // Read now (during setup), so it re-reads only what it reads.
                let derived = self.rt("krateDerived");
                let call = self.g.call(derived, vec![self.thunk(read)]);
                let base = self.fresh("use");
                self.bind_pattern_from(id, base, Vec::new());
                if let BindingPattern::BindingIdentifier(i) = id
                    && let Some(sym) = i.symbol_id.get()
                {
                    self.binds.insert(sym, Bind::Getter);
                }
                let decl = self.g.const_decl(base.as_str(), call);
                let first = self
                    .g
                    .expr_stmt(self.g.call(self.g.id(base.as_str()), vec![]));
                if let BindingPattern::BindingIdentifier(i) = id {
                    let alias = self.g.const_decl(i.name.as_str(), self.g.id(base.as_str()));
                    return Some(vec![decl, first, alias]);
                }
                vec![decl, first]
            }
            Api::UseEffectEvent => {
                let f = arg(0, self)
                    .map(|e| self.lowered(e))
                    .unwrap_or_else(|| self.g.undefined());
                let ev = self.rt("createEffectEvent");
                let call = self.g.call(ev, vec![f]);
                vec![stmt(self, call)]
            }
            _ => return None,
        })
    }

    fn snapshot_call(&mut self, f: Expression<'a>) -> Expression<'a> {
        let build = self.capture_render_values(f);
        let closure = self.g.call(build, vec![]);
        self.thunk(self.g.call(closure, vec![]))
    }

    /// Lowers a hook call statement (`useEffect(...)`). None when it is not
    /// one.
    pub fn hook_statement(&mut self, e: &mut Expression<'a>) -> Option<Vec<Statement<'a>>> {
        let Expression::CallExpression(call) = e.without_parentheses_mut() else {
            return None;
        };
        let api = self.imports.api_of(self.scoping, &call.callee);
        let api = match api {
            Some(
                a @ (Api::UseEffect
                | Api::UseLayoutEffect
                | Api::UseInsertionEffect
                | Api::UseImperativeHandle
                | Api::UseDebugValue),
            ) => a,
            Some(a) if a.is_hook() => {
                // A hook whose value is unused (`useState(...)`).
                let tmp = self.fresh("u");
                let pat = self.g.binding(tmp.as_str());
                return self.hook_declarator(&pat, e);
            }
            _ => {
                if self.is_custom_hook_callee(&call.callee) {
                    // Preserve setup order and live arguments. An ignored return
                    // value needs no getter: earlier effects can already read
                    // render triggers before this call has run.
                    self.lower_custom_hook(call);
                    return Some(vec![self.g.expr_stmt(e.take_in(&self.g))]);
                }
                return None;
            }
        };
        let mut args = self.args_of(call);
        let mut take = |i: usize, lw: &Self| -> Option<Expression<'a>> {
            if i < args.len() {
                Some(std::mem::replace(&mut args[i], lw.g.undefined()))
            } else {
                None
            }
        };
        Some(match api {
            Api::UseEffect | Api::UseLayoutEffect | Api::UseInsertionEffect => {
                let f = take(0, self)
                    .map(|x| {
                        if matches!(
                            x,
                            Expression::ArrowFunctionExpression(_)
                                | Expression::FunctionExpression(_)
                        ) {
                            self.snapshot_call(x)
                        } else {
                            self.lowered(x)
                        }
                    })
                    .unwrap_or_else(|| self.g.undefined());
                // Errors an effect throws go to the nearest error boundary.
                let guard = self.cl(if api == Api::UseLayoutEffect {
                    "layoutEffect"
                } else {
                    "guard"
                });
                let f = self.g.call(guard, vec![f]);
                let deps = take(1, self);
                let dt = self.deps_thunk(deps);
                let phase = match api {
                    Api::UseLayoutEffect => "layout",
                    Api::UseInsertionEffect => "insertion",
                    _ => "passive",
                };
                let eff = self.rt("createEffectDeps");
                let call = self.g.call(eff, vec![f, dt, self.g.str(phase)]);
                vec![self.g.expr_stmt(call)]
            }
            Api::UseImperativeHandle => {
                let r = take(0, self)
                    .map(|x| self.lowered(x))
                    .unwrap_or_else(|| self.g.undefined());
                let create = take(1, self)
                    .map(|x| self.lowered(x))
                    .unwrap_or_else(|| self.g.undefined());
                let deps = take(2, self);
                let dt = self.deps_thunk(deps);
                let f = self.cl("imperativeHandle");
                let call = self.g.call(f, vec![r, create, dt]);
                vec![self.g.expr_stmt(call)]
            }
            Api::UseDebugValue => vec![],
            _ => return None,
        })
    }
}

/// Cloning a binding pattern with its symbols.
pub(crate) trait ClonePattern<'a> {
    fn clone_in_with_semantic_ids_pattern(
        &self,
        alloc: &'a oxc_allocator::Allocator,
    ) -> BindingPattern<'a>;
}

impl<'a> ClonePattern<'a> for BindingPattern<'a> {
    fn clone_in_with_semantic_ids_pattern(
        &self,
        alloc: &'a oxc_allocator::Allocator,
    ) -> BindingPattern<'a> {
        oxc_allocator::CloneIn::clone_in_with_semantic_ids(self, alloc)
    }
}
