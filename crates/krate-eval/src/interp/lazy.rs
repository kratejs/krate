//! On-demand resolution of outer bindings.
//!
//! When evaluation reads a symbol that no running scope holds and the caller
//! did not pre-bind, the evaluator may evaluate its declaration: a function
//! declaration, or a `const` declared at the top of a function or module
//! whose every reference comes after the declaration. Object-valued
//! constants must also be stable: every reference reads them (member reads,
//! non-mutating builtin methods, iteration, spread, JSX), and the declaring
//! function or module contains no mutation syntax at all (member
//! assignment, captured writes, updates, deletes or mutating calls).
//! Fresh literal arrays with only read-only uses need no scope-wide check.
//! Linked module bindings retain identity for the life of the realm.
//!
//! What runs only after the first render (event handlers, refs, effects,
//! timers, and functions used by nothing else) cannot change what that render reads
//! and is left out of these checks. So are writes to an object the writing
//! code has just made.
//!
//! Residual assumptions: unlinked functions and components receiving these
//! values as props do not mutate them, and the array-copying methods
//! (`slice`, `filter`, `map`, ...) return a new array, so `xs.slice().sort()`
//! reorders only the copy.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::symbol::{SymbolFlags, SymbolId};

use super::{Evaluator, R};
use crate::value::{FuncNode, ObjectKind, Slot, Value};

const MUTATORS: &[&str] = &[
    "next",
    "push",
    "pop",
    "shift",
    "unshift",
    "splice",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
    "set",
    "add",
    "delete",
    "clear",
    "assign",
    "defineProperty",
    "defineProperties",
    "setPrototypeOf",
    "freeze",
    "seal",
    "preventExtensions",
    "setDate",
    "setTime",
    "setFullYear",
    "setMonth",
    "setHours",
    "setMinutes",
    "setSeconds",
    "setMilliseconds",
    "setUTCDate",
    "setUTCFullYear",
    "setUTCMonth",
    "setUTCHours",
    "setUTCMinutes",
    "setUTCSeconds",
    "setUTCMilliseconds",
    "exec",
    "test",
];

/// Object statics that mutate their first argument.
const ARG_MUTATORS: &[&str] = &[
    "assign",
    "defineProperty",
    "defineProperties",
    "setPrototypeOf",
    "freeze",
    "seal",
    "preventExtensions",
];

/// True when the expression always evaluates to a newly created object.
fn is_fresh(e: &Expression<'_>) -> bool {
    // A user-defined slice or constructor may return an existing object.
    matches!(
        unwrap_expr(e),
        Expression::ArrayExpression(_) | Expression::ObjectExpression(_)
    )
}

/// True when a call of a mutating method name can only mutate a fresh
/// object (`[...xs].sort()`, `Object.freeze({ .. })`).
fn mutates_fresh_only(c: &CallExpression<'_>) -> bool {
    let callee = unwrap_expr(&c.callee);
    let (object, name) = match callee {
        Expression::StaticMemberExpression(m) => (&m.object, m.property.name.as_str()),
        Expression::ComputedMemberExpression(m) => match member_name(callee) {
            Some(n) => (&m.object, n),
            None => return false,
        },
        _ => return false,
    };
    if ARG_MUTATORS.contains(&name)
        && let Expression::Identifier(id) = unwrap_expr(object)
        && matches!(id.name.as_str(), "Object" | "Reflect")
    {
        return c
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .is_some_and(is_fresh);
    }
    is_fresh(object) || reorders_copy(c)
}

/// Array methods that return a new array.
const ARRAY_COPIES: &[&str] = &[
    "filter",
    "map",
    "slice",
    "concat",
    "flat",
    "flatMap",
    "toSorted",
    "toReversed",
];

/// True when a call reorders an array that a copying method just made
/// (`xs.slice().sort(..)`, `data.items.filter(..).reverse()`): the copy
/// changes, the array it came from does not.
fn reorders_copy(c: &CallExpression<'_>) -> bool {
    let callee = unwrap_expr(&c.callee);
    let (Expression::StaticMemberExpression(m), Some(name)) = (callee, member_name(callee)) else {
        return false;
    };
    if !matches!(name, "sort" | "reverse") {
        return false;
    }
    match unwrap_expr(&m.object) {
        Expression::CallExpression(inner) => {
            member_name(unwrap_expr(&inner.callee)).is_some_and(|n| ARRAY_COPIES.contains(&n))
        }
        _ => false,
    }
}

/// Builtin methods that do not mutate their receiver or arguments.
const BUILTIN_METHODS: &[&str] = &[
    "map",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "some",
    "every",
    "reduce",
    "reduceRight",
    "forEach",
    "flatMap",
    "includes",
    "indexOf",
    "lastIndexOf",
    "join",
    "concat",
    "slice",
    "at",
    "flat",
    "toSorted",
    "toReversed",
    "toSpliced",
    "with",
    "keys",
    "values",
    "entries",
    "get",
    "has",
    "toString",
    "toLocaleString",
    "toFixed",
    "padStart",
    "padEnd",
    "replace",
    "replaceAll",
    "split",
    "startsWith",
    "endsWith",
    "trim",
    "toUpperCase",
    "toLowerCase",
    "localeCompare",
    "charAt",
    "charCodeAt",
    "codePointAt",
    "substring",
    "repeat",
    "trimStart",
    "trimEnd",
    "normalize",
    "match",
    "matchAll",
    "search",
    "toPrecision",
    "format",
    "formatToParts",
    "toISOString",
    "toLocaleDateString",
    "toLocaleTimeString",
    "getTime",
    "getFullYear",
    "getMonth",
    "getDate",
    "getDay",
    "getHours",
    "getMinutes",
    "getSeconds",
    "getUTCFullYear",
    "getUTCMonth",
    "getUTCDate",
    "getUTCDay",
    "getUTCHours",
    "getUTCMinutes",
    "getUTCSeconds",
];

const PURE_NAMESPACES: &[&str] = &[
    "Object", "JSON", "Array", "Math", "Number", "String", "Boolean",
];

/// Builtin constructors that only read their arguments.
const PURE_CONSTRUCTORS: &[&str] = &[
    "Map",
    "Set",
    "Array",
    "Date",
    "RegExp",
    "URL",
    "URLSearchParams",
    "Error",
    "TypeError",
    "RangeError",
];

/// Global functions that only read their arguments.
const PURE_GLOBALS: &[&str] = &[
    "String",
    "Number",
    "Boolean",
    "parseInt",
    "parseFloat",
    "isNaN",
    "isFinite",
    "encodeURIComponent",
    "encodeURI",
    "decodeURIComponent",
    "decodeURI",
    "atob",
    "btoa",
];

/// True for an argument that is not a function, as in
/// `text.replace(pattern, ",")` or `JSON.stringify(value, null, 2)`.
fn is_no_function(arg: &Argument<'_>) -> bool {
    arg.as_expression().is_some_and(|e| {
        matches!(
            unwrap_expr(e),
            Expression::StringLiteral(_)
                | Expression::TemplateLiteral(_)
                | Expression::NumericLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
                | Expression::ArrayExpression(_)
        )
    })
}

fn member_name<'a>(e: &Expression<'a>) -> Option<&'a str> {
    match e {
        Expression::StaticMemberExpression(m) => Some(m.property.name.as_str()),
        Expression::ComputedMemberExpression(m) => match &m.expression {
            Expression::StringLiteral(s) => s.value.as_str(),
            _ => None,
        },
        _ => None,
    }
}

fn is_function(e: &Expression<'_>) -> bool {
    matches!(
        unwrap_expr(e),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
}

fn unwrap_expr<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => unwrap_expr(&p.expression),
        Expression::TSAsExpression(t) => unwrap_expr(&t.expression),
        Expression::TSNonNullExpression(t) => unwrap_expr(&t.expression),
        Expression::TSSatisfiesExpression(t) => unwrap_expr(&t.expression),
        e => e,
    }
}

/// Whether a value is a function of the embedder (the getter or setter of a
/// signal), or an array or object of nothing but those.
/// Unrelated writes in its module do not change it.
pub(super) fn holds_state(v: &Value<'_>) -> bool {
    let Value::Object(o) = v else { return false };
    let data = o.borrow();
    match &data.kind {
        ObjectKind::Host(_) => true,
        ObjectKind::Array(items) => {
            !items.is_empty() && items.iter().all(|i| i.as_ref().is_some_and(holds_state))
        }
        ObjectKind::Ordinary => {
            let mut values = data.props.values();
            !data.props.is_empty()
                && values.all(|p| matches!(&p.slot, Slot::Data(v) if holds_state(v)))
        }
        _ => false,
    }
}

/// Calls whose function argument runs after the render that makes them.
const LATER: &[&str] = &[
    "useEffect",
    "useLayoutEffect",
    "useInsertionEffect",
    "useImperativeHandle",
    "createEffect",
    "createEffectDeps",
    "createRenderEffect",
    "onMount",
    "onCleanup",
    "setTimeout",
    "setInterval",
    "requestAnimationFrame",
    "requestIdleCallback",
    "queueMicrotask",
];

/// `onClick`: a prop that takes an event handler.
fn is_event_name(name: &str) -> bool {
    name.strip_prefix("on")
        .and_then(|s| s.chars().next())
        .is_some_and(|c| c.is_ascii_uppercase())
}

impl<'a> Evaluator<'a, '_> {
    /// Whether the code at `node` runs only after the first render.
    fn runs_later(&self, node: NodeId, budget: &mut u32) -> bool {
        let nodes = self.semantic().nodes();
        nodes.ancestor_ids(node).any(|id| {
            matches!(
                nodes.kind(id),
                AstKind::ArrowFunctionExpression(_) | AstKind::Function(_)
            ) && self.function_runs_later(id, budget)
        })
    }

    /// Whether every use of the function at `id` is one that calls it later.
    fn function_runs_later(&self, id: NodeId, budget: &mut u32) -> bool {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let nodes = self.semantic().nodes();
        if let AstKind::Function(f) = nodes.kind(id)
            && f.r#type == FunctionType::FunctionDeclaration
        {
            return f
                .id
                .as_ref()
                .and_then(|i| i.symbol_id.get())
                .is_some_and(|s| self.symbol_runs_later(s, id, budget));
        }
        self.used_later(id, budget)
    }

    /// Whether the function-valued expression at `id` is only handed to
    /// something that calls it later.
    fn used_later(&self, id: NodeId, budget: &mut u32) -> bool {
        let nodes = self.semantic().nodes();
        let span = nodes.kind(id).span();
        let parent = nodes.parent_id(id);
        match nodes.kind(parent) {
            AstKind::ParenthesizedExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_) => self.used_later(parent, budget),
            AstKind::JSXExpressionContainer(_) => matches!(
                nodes.parent_kind(parent),
                AstKind::JSXAttribute(a)
                    if matches!(&a.name, JSXAttributeName::Identifier(n)
                        if n.name == "ref" || is_event_name(&n.name))
            ),
            AstKind::CallExpression(c) => {
                let argument = c.arguments.iter().any(|a| a.span() == span);
                let name = match unwrap_expr(&c.callee) {
                    Expression::Identifier(f) => f.name.as_str(),
                    Expression::StaticMemberExpression(m) => m.property.name.as_str(),
                    _ => return false,
                };
                argument
                    && (LATER.contains(&name)
                        || name == "addEventListener"
                        // The function useCallback gives back.
                        || name == "useCallback" && self.used_later(parent, budget))
            }
            AstKind::VariableDeclarator(d) => match &d.id {
                BindingPattern::BindingIdentifier(b) => {
                    self.symbol_runs_later(b.symbol_id(), id, budget)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn symbol_runs_later(&self, sym: SymbolId, function: NodeId, budget: &mut u32) -> bool {
        let scoping = self.scoping();
        let nodes = self.semantic().nodes();
        if scoping.symbol_is_mutated(sym)
            || scoping.symbol_scope_id(sym) == scoping.root_scope_id()
                && !self.module_rec(self.cur).unsafe_exports.is_empty()
        {
            return false;
        }
        let own = nodes.kind(function).span();
        let mut used = match self.module_rec(self.cur).imported_later.get(&sym) {
            Some(false) => return false,
            Some(true) => true,
            None => false,
        };
        let later = scoping.get_resolved_references(sym).all(|r| {
            let id = r.node_id();
            let span = nodes.kind(id).span();
            if span.start >= own.start && span.end <= own.end {
                return true;
            }
            used = true;
            self.used_later(id, budget) || self.runs_later(id, budget)
        });
        later && used
    }

    /// Whether nothing uses an imported symbol before the first render is over.
    pub(super) fn used_only_later(&self, sym: SymbolId) -> bool {
        let nodes = self.semantic().nodes();
        self.scoping().get_resolved_references(sym).all(|r| {
            let id = r.node_id();
            matches!(nodes.parent_kind(id), AstKind::TSTypeQuery(_))
                || self.used_later(id, &mut 64)
                || self.runs_later(id, &mut 64)
        })
    }

    /// Whether a write goes to an object its writer has just made and named:
    /// `const out = {}; out[k] = v; out.list.push(v)` is one only for `out`.
    fn writes_own(&self, target: &Expression<'a>) -> bool {
        let Expression::Identifier(id) = unwrap_expr(target) else {
            return false;
        };
        let scoping = self.scoping();
        let Some(sym) = id
            .reference_id
            .get()
            .and_then(|r| scoping.get_reference(r).symbol_id())
        else {
            return false;
        };
        if scoping.symbol_is_mutated(sym) {
            return false;
        }
        let d = match self
            .semantic()
            .nodes()
            .kind(scoping.symbol_declaration(sym))
        {
            // `Menu.Item = Item`: only the function changes, and what reads
            // it is checked by its own uses.
            AstKind::Function(_) | AstKind::Class(_) => return true,
            AstKind::VariableDeclarator(d) => d,
            _ => return false,
        };
        matches!(d.id, BindingPattern::BindingIdentifier(_))
            && match d.init.as_ref().map(unwrap_expr) {
                Some(
                    Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_),
                ) => true,
                Some(Expression::NewExpression(n)) => self.is_global_ref(
                    &n.callee,
                    &["Map", "Set", "Array", "Date", "WeakMap", "WeakSet", "URL"],
                ),
                Some(Expression::CallExpression(c)) => {
                    matches!(unwrap_expr(&c.callee), Expression::Identifier(f)
                        if matches!(f.name.as_str(), "useRef" | "createRef"))
                }
                Some(e) => is_fresh(e),
                None => false,
            }
    }

    pub(crate) fn resolve_lazy(&mut self, sym: SymbolId) -> R<'a> {
        if let Some(state) = self.lazy.get(&(self.cur, sym)) {
            return match state {
                Some(v) => Ok(v.clone()),
                None => Err(self.decline("cyclic outer binding")),
            };
        }
        if self.semantic().nodes().is_empty() {
            return Ok(Value::Unknown);
        }
        let scoping = self.scoping();
        let flags = scoping.symbol_flags(sym);
        if flags.contains(SymbolFlags::Import) {
            self.lazy.insert((self.cur, sym), None);
            let v = match self.read_import(sym) {
                Some(Ok(v)) => v,
                Some(Err(e)) => {
                    self.lazy.remove(&(self.cur, sym));
                    return Err(e);
                }
                None => Value::Unknown,
            };
            self.lazy.insert((self.cur, sym), Some(v.clone()));
            return Ok(v);
        }
        let decl_kind = self
            .semantic()
            .nodes()
            .kind(scoping.symbol_declaration(sym));
        // A TypeScript enum: its members, in order (numbers count up from
        // the last one; numeric members map back to their names).
        if let AstKind::TSEnumDeclaration(e) = decl_kind
            && !e.declare
            && !scoping.symbol_is_mutated(sym)
        {
            self.lazy.insert((self.cur, sym), None);
            let v = self.eval_enum(e).unwrap_or(Value::Unknown);
            self.lazy.insert((self.cur, sym), Some(v.clone()));
            return Ok(v);
        }
        // A namespace of exported consts and functions.
        if let AstKind::TSNamespaceDeclaration(n) = decl_kind
            && !n.declare
            && !scoping.symbol_is_mutated(sym)
        {
            self.lazy.insert((self.cur, sym), None);
            let v = self.eval_namespace(n).unwrap_or(Value::Unknown);
            self.lazy.insert((self.cur, sym), Some(v.clone()));
            return Ok(v);
        }
        if flags.contains(SymbolFlags::Function) {
            if let AstKind::Function(f) = decl_kind
                && f.body.is_some()
                && f.r#type == FunctionType::FunctionDeclaration
                && !scoping.symbol_is_mutated(sym)
                && self.aliases_safe(sym)
            {
                let env = self.root_env();
                let v = self.make_closure(FuncNode::Function(f), &env, None);
                self.lazy.insert((self.cur, sym), Some(v.clone()));
                return Ok(v);
            }
            return Ok(Value::Unknown);
        }
        if flags.contains(SymbolFlags::Class) {
            // A class declaration behaves like a `let`: it must be declared
            // before every reference, and its statics must not change.
            if let AstKind::Class(c) = decl_kind
                && c.r#type == ClassType::ClassDeclaration
                && !c.declare
                && !scoping.symbol_is_mutated(sym)
                && self.references_follow_except(sym, c.span.end, c.span)
                && (self.only_constructed(sym, c)
                    || (self.scope_is_mutation_free_except(self.declaring_scope_span(sym), c.span)
                        && self.aliases_safe(sym)))
            {
                self.lazy.insert((self.cur, sym), None);
                let env = self.root_env();
                let v = self.eval_class(c, &env, None).unwrap_or(Value::Unknown);
                self.lazy.insert((self.cur, sym), Some(v.clone()));
                return Ok(v);
            }
            return Ok(Value::Unknown);
        }
        // A `let` that is never written after its declaration behaves like
        // a `const`.
        let never_written =
            flags.contains(SymbolFlags::BlockScopedVariable) && !scoping.symbol_is_mutated(sym);
        if !flags.contains(SymbolFlags::ConstVariable) && !never_written {
            return Ok(Value::Unknown);
        }
        let AstKind::VariableDeclarator(decl) = decl_kind else {
            return Ok(Value::Unknown);
        };
        let Some(init) = &decl.init else {
            return Ok(Value::Unknown);
        };
        let scope_flags = scoping.scope_flags(scoping.symbol_scope_id(sym));
        if !(scope_flags.is_top() || scope_flags.is_function()) {
            return Ok(Value::Unknown);
        }
        if !self.references_follow(sym, decl.span.end) {
            return Ok(Value::Unknown);
        }
        self.lazy.insert((self.cur, sym), None);
        let pending = self.pending_reads;
        let of_module = scoping.symbol_scope_id(sym) == scoping.root_scope_id();
        self.loading += u32::from(of_module);
        let result = self.eval_lazy_declarator(decl, init, sym);
        self.loading -= u32::from(of_module);
        match result {
            Ok(v) => {
                let stable = v.is_primitive()
                    || v.is_unknown()
                    || (holds_state(&v) && self.aliases_kept(sym))
                    || (self.is_function_record(init)
                        && self.aliases_safe(sym)
                        && !self.module_rec(self.cur).unsafe_exports.values().any(|w| *w))
                    // As a function declaration: calls do not change it.
                    || (is_function(init)
                        && matches!(decl.id, BindingPattern::BindingIdentifier(_))
                        && self.aliases_safe(sym))
                    || (self.is_stable(sym) && !self.factory_state_used(sym, init))
                    || (self.self_contained(init)
                        && self.aliases_safe(sym)
                        && self.scope_has_no_member_writes(self.declaring_scope_span(sym))
                        && !(self.scoping().symbol_scope_id(sym)
                            == self.scoping().root_scope_id()
                            && !self.module_rec(self.cur).unsafe_exports.is_empty()))
                    || (matches!(&v, Value::Object(o) if o.jsx().is_some())
                        && self.aliases_safe(sym))
                    || self.read_only_literal_array(sym, init);
                let v = if stable { v } else { Value::Unknown };
                self.lazy.insert((self.cur, sym), Some(v.clone()));
                Ok(v)
            }
            Err(e) => {
                // A declaration that throws or declines resolves to unknown:
                // the read itself must not throw on its behalf.
                let _ = e;
                if self.pending_reads != pending {
                    self.pending_bindings.insert((self.cur, sym));
                }
                self.lazy.insert((self.cur, sym), Some(Value::Unknown));
                Ok(Value::Unknown)
            }
        }
    }

    /// Whether an initializer is an object literal of functions and getters
    /// that keep nothing on it, which like a function declaration no other
    /// write in its module changes.
    fn is_function_record(&self, init: &Expression<'a>) -> bool {
        let Expression::ObjectExpression(o) = unwrap_expr(init) else {
            return false;
        };
        o.properties.iter().all(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => {
                p.key.static_name().is_some() && is_function(&p.value)
            }
            ObjectPropertyKind::MethodProperty(p) => p.key.static_name().is_some(),
            ObjectPropertyKind::SpreadProperty(_) => false,
        }) && !self.semantic().nodes().iter().any(|n| {
            matches!(n.kind(), AstKind::ThisExpression(t)
                if t.span.start >= o.span.start && t.span.end <= o.span.end)
        })
    }

    /// Whether an initializer depends on nothing but itself: literals,
    /// callbacks written in it, its own parameters, builtin methods and
    /// pure global functions (`[3, 1, 2].map((x) => ({ id: x }))`).
    fn self_contained(&self, init: &Expression<'a>) -> bool {
        let span = init.span();
        let scoping = self.scoping();
        let inside = |s: Span| s.start >= span.start && s.end <= span.end;
        const GLOBALS: &[&str] = &[
            "Math",
            "JSON",
            "Object",
            "Array",
            "String",
            "Number",
            "Boolean",
            "undefined",
            "NaN",
            "Infinity",
        ];
        self.semantic().nodes().iter().all(|node| {
            let kind = node.kind();
            if !inside(kind.span()) {
                return true;
            }
            match kind {
                AstKind::IdentifierReference(id) => match id
                    .reference_id
                    .get()
                    .and_then(|r| scoping.get_reference(r).symbol_id())
                {
                    Some(sym) => inside(scoping.symbol_span(sym)),
                    None => GLOBALS.contains(&id.name.as_str()),
                },
                AstKind::CallExpression(c) => match c.callee.without_parentheses() {
                    Expression::StaticMemberExpression(m) => {
                        BUILTIN_METHODS.contains(&m.property.name.as_str())
                            || matches!(m.object.without_parentheses(), Expression::Identifier(o)
                                if GLOBALS.contains(&o.name.as_str()))
                    }
                    Expression::Identifier(f) => {
                        matches!(f.name.as_str(), "String" | "Number" | "Boolean")
                    }
                    _ => false,
                },
                AstKind::NewExpression(_)
                | AstKind::AssignmentExpression(_)
                | AstKind::UpdateExpression(_)
                | AstKind::TaggedTemplateExpression(_) => false,
                _ => true,
            }
        })
    }

    fn eval_enum(&mut self, e: &'a TSEnumDeclaration<'a>) -> Option<Value<'a>> {
        let env = self.root_env();
        let mut entries: Vec<(String, Value<'a>)> = Vec::new();
        let mut reverse: Vec<(String, Value<'a>)> = Vec::new();
        let mut next = 0.0f64;
        for m in &e.body.members {
            let name = match &m.id {
                TSEnumMemberName::Identifier(i) => i.name.to_string(),
                TSEnumMemberName::String(s) | TSEnumMemberName::ComputedString(s) => {
                    s.value.as_str()?.to_owned()
                }
                TSEnumMemberName::ComputedTemplateString(_) => return None,
            };
            let v = match &m.initializer {
                None => Value::Number(next),
                Some(init) => {
                    // Earlier members are read by name.
                    let scope = self.new_scope(&env);
                    for (k, v) in &entries {
                        if let Some(sym) = self
                            .scoping()
                            .find_binding(e.body.scope_id.get()?, k.as_str().into())
                        {
                            scope.declare(sym, Some(v.clone()), false);
                        }
                    }
                    self.eval_expr(init, &scope).ok()?
                }
            };
            match &v {
                Value::Number(n) => {
                    next = n + 1.0;
                    reverse.push((crate::number::to_js_string(*n), Value::str(name.clone())));
                }
                Value::String(_) => {}
                _ => return None,
            }
            entries.push((name, v));
        }
        entries.extend(reverse);
        Some(self.object(entries))
    }

    fn eval_namespace(&mut self, n: &'a TSNamespaceDeclaration<'a>) -> Option<Value<'a>> {
        let TSNamespaceDeclarationBody::TSModuleBlock(block) = &n.body else {
            return None;
        };
        let env = self.root_env();
        let mut entries: Vec<(String, Value<'a>)> = Vec::new();
        for stmt in &block.body {
            let Statement::ExportDeclaration(x) = stmt else {
                // Only exported members; anything else could run code.
                match stmt {
                    Statement::FunctionDeclaration(_)
                    | Statement::TSTypeAliasDeclaration(_)
                    | Statement::TSInterfaceDeclaration(_) => continue,
                    _ => return None,
                }
            };
            match &x.declaration {
                Declaration::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const => {
                    for d in &v.declarations {
                        let BindingPattern::BindingIdentifier(id) = &d.id else {
                            return None;
                        };
                        let value = self.eval_expr(d.init.as_ref()?, &env).ok()?;
                        if !value.is_primitive() {
                            return None;
                        }
                        entries.push((id.name.to_string(), value));
                    }
                }
                Declaration::FunctionDeclaration(f) => {
                    let id = f.id.as_ref()?;
                    let v = self.make_closure(FuncNode::Function(f.as_ref()), &env, None);
                    entries.push((id.name.to_string(), v));
                }
                _ => return None,
            }
        }
        Some(self.object(entries))
    }

    fn eval_lazy_declarator(
        &mut self,
        decl: &'a VariableDeclarator<'a>,
        init: &'a Expression<'a>,
        sym: SymbolId,
    ) -> R<'a> {
        let env = self.root_env();
        let v = match &decl.id {
            BindingPattern::BindingIdentifier(id) => {
                self.eval_named(init, &env, id.name.as_str().into())?
            }
            _ => self.eval_expr(init, &env)?,
        };
        let tmp = self.new_scope(&env);
        self.bind_pattern(&decl.id, v, &tmp)?;
        match tmp.get(sym).and_then(|b| b.value) {
            Some(v) => Ok(v),
            None => Err(self.decline("lazy binding")),
        }
    }

    /// True when every reference to `sym` starts after `end`.
    fn references_follow(&self, sym: SymbolId, end: u32) -> bool {
        let nodes = self.semantic().nodes();
        self.scoping()
            .get_resolved_references(sym)
            .all(|r| nodes.kind(r.node_id()).span().start >= end)
    }

    /// A class without a superclass or static blocks that is only ever
    /// instantiated outside its own body (`new A(...)`): nothing else can
    /// change what it is, so the rest of its scope need not be free of
    /// mutation.
    fn only_constructed(&self, sym: SymbolId, c: &Class<'a>) -> bool {
        if c.heritage.is_some()
            || !c.decorators.is_empty()
            || c.body
                .body
                .iter()
                .any(|e| matches!(e, ClassElement::StaticBlock(_)))
        {
            return false;
        }
        // Its own body (a static counter, say) runs through the evaluator
        // on the one class object; elsewhere it is only instantiated.
        let nodes = self.semantic().nodes();
        self.scoping().get_resolved_references(sym).all(|r| {
            let id = r.node_id();
            let span = nodes.kind(id).span();
            (span.start >= c.span.start && span.end <= c.span.end)
                || matches!(nodes.parent_kind(id), AstKind::NewExpression(n) if n.callee.span() == span)
        })
    }

    /// Whether a value made by a call of a user function (which can keep
    /// state in its closure) has a method called on it that is not a known
    /// builtin (`const c = counter(); c.inc()`): replaying the declaration
    /// would lose what those calls changed.
    fn factory_state_used(&self, sym: SymbolId, init: &Expression<'a>) -> bool {
        let made_by_call = match unwrap_expr(init) {
            Expression::CallExpression(c) => !self.is_pure_callee(unwrap_expr(&c.callee)),
            // Builtin classes keep their state in what their (known)
            // methods show; their mutators are checked with the scope.
            Expression::NewExpression(n) => !self.is_global_ref(
                &n.callee,
                &[
                    "Map",
                    "Set",
                    "Array",
                    "Date",
                    "Error",
                    "TypeError",
                    "RangeError",
                    "URL",
                    "URLSearchParams",
                    "RegExp",
                    "WeakMap",
                    "WeakSet",
                ],
            ),
            _ => false,
        };
        if !made_by_call {
            return false;
        }
        let nodes = self.semantic().nodes();
        self.scoping().get_resolved_references(sym).any(|r| {
            let id = r.node_id();
            let AstKind::StaticMemberExpression(m) = nodes.parent_kind(id) else {
                return false;
            };
            if self.runs_later(id, &mut 64) {
                return false;
            }
            let name = m.property.name.as_str();
            matches!(nodes.parent_kind(nodes.parent_id(id)), AstKind::CallExpression(c) if c.callee.span() == m.span)
                && !BUILTIN_METHODS.contains(&name)
        })
    }

    /// [`Self::references_follow`], not counting references inside
    /// `except` (a class's own body runs after the class exists).
    fn references_follow_except(&self, sym: SymbolId, end: u32, except: Span) -> bool {
        let nodes = self.semantic().nodes();
        self.scoping().get_resolved_references(sym).all(|r| {
            let s = nodes.kind(r.node_id()).span();
            s.start >= end || (s.start >= except.start && s.end <= except.end)
        })
    }

    fn declaring_scope_span(&self, sym: SymbolId) -> Span {
        let scoping = self.scoping();
        let scope = scoping.symbol_scope_id(sym);
        self.semantic()
            .nodes()
            .kind(scoping.get_node_id(scope))
            .span()
    }

    /// A fresh literal array can be independent of unrelated writes.
    /// No use may expose the array itself, including to a callback.
    fn read_only_literal_array(&self, sym: SymbolId, init: &Expression<'a>) -> bool {
        let Expression::ArrayExpression(array) = unwrap_expr(init) else {
            return false;
        };
        let mut records = false;
        for element in &array.elements {
            match element {
                ArrayExpressionElement::StringLiteral(_)
                | ArrayExpressionElement::NumericLiteral(_)
                | ArrayExpressionElement::BooleanLiteral(_)
                | ArrayExpressionElement::NullLiteral(_) => {}
                ArrayExpressionElement::ObjectExpression(o) if o.properties.iter().all(|p| {
                    matches!(p, ObjectPropertyKind::ObjectProperty(p)
                        if matches!(p.key, PropertyKey::StaticIdentifier(_)) && matches!(p.value,
                            Expression::StringLiteral(_) | Expression::NumericLiteral(_) | Expression::BooleanLiteral(_) | Expression::NullLiteral(_)))
                }) => records = true,
                _ => return false,
            }
        }
        let nodes = self.semantic().nodes();
        let scopes = self.scoping();
        let decl = scopes.symbol_declaration(sym);
        if !matches!(nodes.kind(decl), AstKind::VariableDeclarator(d) if matches!(d.id, BindingPattern::BindingIdentifier(_)))
            || matches!(
                nodes.parent_kind(nodes.parent_id(decl)),
                AstKind::ExportDeclaration(_)
            )
        {
            return false;
        }
        scopes.get_resolved_references(sym).all(|r| {
            let id = r.node_id();
            let span = nodes.kind(id).span();
            let parent = nodes.parent_id(id);
            if records {
                // A record may escape through a shallow copy or callback.
                // Only allow direct rendering and read-only map callbacks.
                if matches!(nodes.kind(parent), AstKind::JSXExpressionContainer(_)) {
                    return true;
                }
                if !matches!(nodes.kind(parent), AstKind::StaticMemberExpression(m) if m.property.name == "map") {
                    return false;
                }
            }
            match nodes.kind(parent) {
                AstKind::ForOfStatement(f) => f.right.span() == span,
                AstKind::SpreadElement(_) => {
                    matches!(nodes.parent_kind(parent), AstKind::ArrayExpression(_))
                }
                AstKind::VariableDeclarator(d) => {
                    matches!(d.id, BindingPattern::ArrayPattern(_))
                        && d.init.as_ref().is_some_and(|e| e.span() == span)
                }
                AstKind::StaticMemberExpression(m) if m.object.span() == span => {
                    let AstKind::CallExpression(c) = nodes.parent_kind(parent) else {
                        return false;
                    };
                    if c.callee.span() != m.span {
                        return false;
                    }
                    match m.property.name.as_str() {
                        "entries" | "values" | "keys" | "slice" | "join" => true,
                        name @ ("map" | "filter" | "reduce") => {
                            let Some(Argument::ArrowFunctionExpression(cb)) = c.arguments.first()
                            else {
                                return false;
                            };
                            if records && let Some(item) = cb.params.items.first() {
                                let Some(id) = item.pattern.get_binding_identifier() else { return false };
                                if !self.aliases_safe(id.symbol_id()) { return false; }
                            }
                            cb.params.rest.is_none()
                                && cb.params.items.len() <= if name == "reduce" { 3 } else { 2 }
                        }
                        _ => false,
                    }
                }
                _ => false,
            }
        })
    }

    /// True when an object-valued constant cannot be observed in a mutated
    /// state by any reference.
    fn is_stable(&mut self, sym: SymbolId) -> bool {
        // Another exported object can hold this one, even through a
        // destructuring initializer or a helper. Decline possible aliases.
        if self.scoping().symbol_scope_id(sym) == self.scoping().root_scope_id()
            && !self.module_rec(self.cur).unsafe_exports.is_empty()
        {
            return false;
        }
        self.scope_is_mutation_free(self.declaring_scope_span(sym)) && self.aliases_safe(sym)
    }

    /// True when a member assignment or update targets `this` inside a class
    /// constructor or field initializer, where `this` is a fresh instance.
    fn is_constructor_this_write(&self, node: NodeId, target: Option<&Expression<'a>>) -> bool {
        let Some(Expression::ThisExpression(_)) = target.map(unwrap_expr) else {
            return false;
        };
        for kind in self.semantic().nodes().ancestor_kinds(node) {
            match kind {
                AstKind::ArrowFunctionExpression(_) => {}
                AstKind::Function(_) => {
                    let parent = self
                        .semantic()
                        .nodes()
                        .ancestor_kinds(node)
                        .skip_while(|k| !matches!(k, AstKind::Function(_)))
                        .nth(1);
                    return matches!(parent, Some(AstKind::MethodDefinition(m)) if m.kind == MethodDefinitionKind::Constructor);
                }
                AstKind::PropertyDefinition(p) => return !p.r#static,
                AstKind::Program(_) => return false,
                _ => {}
            }
        }
        false
    }

    fn scope_is_mutation_free(&self, span: Span) -> bool {
        self.scope_is_mutation_free_except(span, Span::default())
    }

    fn scope_is_mutation_free_except(&self, span: Span, except: Span) -> bool {
        self.mutation_scan(span, except, true)
    }

    /// No member writes, deletes or mutating calls in the scope (writes
    /// to other variables, `++n` in a counter, do not count).
    fn scope_has_no_member_writes(&self, span: Span) -> bool {
        self.mutation_scan(span, Span::default(), false)
    }

    /// [`Self::scope_is_mutation_free`], not counting what `except` (a
    /// class's own body, which runs through the evaluator) writes.
    fn mutation_scan(&self, span: Span, except: Span, identifier_writes: bool) -> bool {
        let inside = |s: Span| s.start >= span.start && s.end <= span.end;
        let excepted =
            |s: Span| !except.is_empty() && s.start >= except.start && s.end <= except.end;
        // Without identifier writes: a write to `this` or to a class's own
        // statics changes that class's objects, not a value read elsewhere.
        let scoping = self.scoping();
        let own = |o: &Expression<'a>| {
            !identifier_writes
                && match o.without_parentheses() {
                    Expression::ThisExpression(_) => true,
                    Expression::Identifier(id) => id
                        .reference_id
                        .get()
                        .and_then(|r| scoping.get_reference(r).symbol_id())
                        .is_some_and(|s| scoping.symbol_flags(s).contains(SymbolFlags::Class)),
                    _ => false,
                }
        };
        for node in self.semantic().nodes().iter() {
            let kind = node.kind();
            if !inside(kind.span()) || excepted(kind.span()) {
                continue;
            }
            let mutation = match kind {
                // Replaying a factory loses writes made by earlier calls,
                // including implicit calls through getters and setters.
                AstKind::IdentifierReference(id) => {
                    identifier_writes
                        && id.reference_id.get().is_some_and(|rid| {
                            let scopes = self.scoping();
                            let reference = scopes.get_reference(rid);
                            reference.is_write()
                                && reference.symbol_id().is_some_and(|sym| {
                                    scopes
                                        .scope_ancestors(reference.scope_id())
                                        .take_while(|&s| s != scopes.symbol_scope_id(sym))
                                        .any(|s| scopes.scope_flags(s).is_function())
                                })
                        })
                }
                AstKind::AssignmentExpression(a) => match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(_) => false,
                    AssignmentTarget::StaticMemberExpression(m) => {
                        !self.is_constructor_this_write(node.id(), Some(&m.object))
                            && !own(&m.object)
                            && !self.writes_own(&m.object)
                    }
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        !self.is_constructor_this_write(node.id(), Some(&m.object))
                            && !own(&m.object)
                            && !self.writes_own(&m.object)
                    }
                    AssignmentTarget::PrivateFieldExpression(m) => !own(&m.object),
                    _ => true,
                },
                AstKind::UpdateExpression(u) => match &u.argument {
                    SimpleAssignmentTarget::AssignmentTargetIdentifier(_) => false,
                    SimpleAssignmentTarget::StaticMemberExpression(m) => {
                        !self.is_constructor_this_write(node.id(), Some(&m.object))
                            && !own(&m.object)
                            && !self.writes_own(&m.object)
                    }
                    SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                        !self.is_constructor_this_write(node.id(), Some(&m.object))
                            && !own(&m.object)
                            && !self.writes_own(&m.object)
                    }
                    SimpleAssignmentTarget::PrivateFieldExpression(m) => !own(&m.object),
                    _ => true,
                },
                AstKind::UnaryExpression(u) => {
                    u.operator == oxc_syntax::operator::UnaryOperator::Delete
                }
                AstKind::CallExpression(c) => {
                    let callee = unwrap_expr(&c.callee);
                    match member_name(callee) {
                        Some(name) => {
                            MUTATORS.contains(&name)
                                && !mutates_fresh_only(c)
                                && !callee
                                    .as_member_expression()
                                    .is_some_and(|m| self.writes_own(m.object()))
                        }
                        None => matches!(callee, Expression::ComputedMemberExpression(_)),
                    }
                }
                AstKind::ForInStatement(f) => {
                    !matches!(f.left, ForStatementLeft::VariableDeclaration(_))
                }
                AstKind::ForOfStatement(f) => {
                    !matches!(f.left, ForStatementLeft::VariableDeclaration(_))
                }
                _ => false,
            };
            if mutation && !self.runs_later(node.id(), &mut 64) {
                return false;
            }
        }
        true
    }

    fn is_global_ref(&self, e: &Expression<'a>, names: &[&str]) -> bool {
        matches!(unwrap_expr(e), Expression::Identifier(id)
            if names.contains(&id.name.as_str())
                && id.reference_id.get().is_some_and(|r| self.scoping().get_reference(r).symbol_id().is_none()))
    }

    /// True for a builtin constructor that only reads its arguments.
    fn constructor_keeps_args(&self, callee: &Expression<'a>) -> bool {
        self.is_global_ref(callee, PURE_CONSTRUCTORS)
            || matches!(unwrap_expr(callee), Expression::StaticMemberExpression(m)
                if self.is_global_ref(&m.object, &["Intl"]))
    }

    /// True when passing a value as an argument to this call cannot let
    /// unknown code mutate it: non-mutating builtin methods and statics.
    fn call_keeps_args(&self, c: &CallExpression<'a>) -> bool {
        if self.is_pure_callee(unwrap_expr(&c.callee)) {
            return true;
        }
        if let Expression::Identifier(id) = unwrap_expr(&c.callee)
            && self.local_function_keeps_args(id)
        {
            return true;
        }
        match unwrap_expr(&c.callee) {
            callee @ (Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)) => {
                let Some(name) = member_name(callee) else {
                    return false;
                };
                if MUTATORS.contains(&name) || ARG_MUTATORS.contains(&name) {
                    return false;
                }
                let object = match callee {
                    Expression::StaticMemberExpression(m) => &m.object,
                    Expression::ComputedMemberExpression(m) => &m.object,
                    _ => return false,
                };
                if self.is_global_ref(object, PURE_NAMESPACES) {
                    return true;
                }
                // A builtin method on a receiver; a user object with a
                // method of the same name would have its body checked by
                // the scope's mutation scan only if declared in scope.
                BUILTIN_METHODS.contains(&name)
            }
            callee => self.is_global_ref(callee, PURE_GLOBALS),
        }
    }

    /// A callee bound with [`Evaluator::mark_pure_callee`], directly or as
    /// a member of one (`React.useContext`).
    fn is_pure_callee(&self, callee: &Expression<'a>) -> bool {
        let id = match callee {
            Expression::Identifier(id) => id,
            Expression::StaticMemberExpression(m) => match unwrap_expr(&m.object) {
                Expression::Identifier(id) => id,
                _ => return false,
            },
            _ => return false,
        };
        id.reference_id
            .get()
            .and_then(|r| self.scoping().get_reference(r).symbol_id())
            .is_some_and(|s| self.pure_callees.contains(&(self.cur, s)))
    }

    fn local_function_keeps_args(&self, id: &IdentifierReference<'a>) -> bool {
        let scoping = self.scoping();
        let Some(sym) = id
            .reference_id
            .get()
            .and_then(|r| scoping.get_reference(r).symbol_id())
        else {
            return false;
        };
        self.known_function(sym, &mut 32)
    }

    /// Check direct calls and private callbacks with a bounded traversal.
    pub(super) fn function_keeps_args(&self, sym: SymbolId) -> bool {
        self.known_function(sym, &mut 32)
    }

    fn known_function(&self, sym: SymbolId, budget: &mut usize) -> bool {
        if self.arg_keeping_imports.contains(&(self.cur, sym)) {
            return true;
        }
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let scoping = self.scoping();
        let nodes = self.semantic().nodes();
        if scoping.symbol_is_mutated(sym) {
            return false;
        }
        let decl = scoping.symbol_declaration(sym);
        // Only a private arrow called directly at every use has a closed set of callbacks.
        if let AstKind::FormalParameter(param) = nodes.kind(decl) {
            let arrow = nodes.parent_id(nodes.parent_id(decl));
            let AstKind::ArrowFunctionExpression(a) = nodes.kind(arrow) else {
                return false;
            };
            let AstKind::VariableDeclarator(d) = nodes.parent_kind(arrow) else {
                return false;
            };
            let Some(binding) = d.id.get_binding_identifier() else {
                return false;
            };
            let local = binding.symbol_id();
            if scoping.symbol_scope_id(local) == scoping.root_scope_id()
                || scoping.symbol_is_mutated(local)
                || !matches!(param.pattern, BindingPattern::BindingIdentifier(_))
                || param.initializer.is_some()
            {
                return false;
            }
            let Some(index) = a.params.items.iter().position(|p| p.span == param.span) else {
                return false;
            };
            return scoping.get_resolved_references(local).all(|r| {
                let AstKind::CallExpression(call) = nodes.parent_kind(r.node_id()) else {
                    return false;
                };
                if call.callee.span() != nodes.kind(r.node_id()).span()
                    || call.arguments.iter().take(index).any(Argument::is_spread)
                {
                    return false;
                }
                let Some(
                    arg @ (Argument::ArrowFunctionExpression(_) | Argument::FunctionExpression(_)),
                ) = call.arguments.get(index)
                else {
                    return false;
                };
                self.body_keeps_args(arg.span(), budget)
            });
        }
        let span = match nodes.kind(decl) {
            AstKind::Function(f) if f.body.is_some() => f.span,
            AstKind::VariableDeclarator(d) => match d.init.as_ref().map(unwrap_expr) {
                Some(Expression::ArrowFunctionExpression(a)) => a.span,
                Some(Expression::FunctionExpression(f)) => f.span,
                _ => return false,
            },
            _ => return false,
        };
        self.body_keeps_args(span, budget)
    }

    fn body_keeps_args(&self, span: Span, budget: &mut usize) -> bool {
        let nodes = self.semantic().nodes();
        if !self.scope_is_mutation_free(span) {
            return false;
        }
        let inside = |s: Span| s.start >= span.start && s.end <= span.end;
        nodes.iter().all(|node| match node.kind() {
            AstKind::CallExpression(c) if inside(c.span) => {
                let callee = unwrap_expr(&c.callee);
                self.is_pure_callee(callee)
                    || matches!(callee, Expression::Identifier(id) if id.reference_id.get().and_then(|r| self.scoping().get_reference(r).symbol_id()).is_some_and(|sym| self.known_function(sym, budget)))
                    || match callee {
                        Expression::StaticMemberExpression(m) => {
                            // A callback supplied by the caller can mutate array elements.
                            let callback = match m.property.name.as_str() {
                                "sort" | "toSorted" | "map" | "filter" | "flatMap" | "forEach"
                                | "reduce" | "reduceRight" | "some" | "every" | "find" | "findIndex"
                                | "findLast" | "findLastIndex" => c.arguments.first(),
                                "from" | "groupBy" | "parse" | "stringify" | "replace" | "replaceAll" => c.arguments.get(1),
                                _ => None,
                            };
                            if let Some(arg) = callback
                                && !is_no_function(arg)
                                && !arg
                                    .as_expression()
                                    .is_some_and(|e| self.is_global_ref(e, PURE_GLOBALS))
                                && !matches!(
                                    arg,
                                    Argument::ArrowFunctionExpression(_)
                                        | Argument::FunctionExpression(_)
                                )
                            {
                                return false;
                            }
                            mutates_fresh_only(c)
                                || !MUTATORS.contains(&m.property.name.as_str())
                                    && !ARG_MUTATORS.contains(&m.property.name.as_str())
                                    && (self.is_global_ref(&m.object, PURE_NAMESPACES)
                                        || BUILTIN_METHODS.contains(&m.property.name.as_str()))
                        }
                        other => self.is_global_ref(other, PURE_GLOBALS),
                    }
            }
            AstKind::NewExpression(n) if inside(n.span) => self.constructor_keeps_args(&n.callee),
            AstKind::TaggedTemplateExpression(t) if inside(t.span) => false,
            _ => true,
        })
    }

    /// True for a function that cannot hand itself out: every reference to
    /// it inside its own body is a call.
    fn returns_no_alias(&self, sym: SymbolId) -> bool {
        let scoping = self.scoping();
        let nodes = self.semantic().nodes();
        let own = match nodes.kind(scoping.symbol_declaration(sym)) {
            AstKind::Function(f) => f.span,
            AstKind::VariableDeclarator(d)
                if matches!(d.id, BindingPattern::BindingIdentifier(_)) =>
            {
                match &d.init {
                    Some(init) if is_function(init) => init.span(),
                    _ => return false,
                }
            }
            _ => return false,
        };
        scoping.get_resolved_references(sym).all(|r| {
            let id = r.node_id();
            let span = nodes.kind(id).span();
            if span.start < own.start || span.end > own.end {
                return true;
            }
            matches!(nodes.parent_kind(id), AstKind::CallExpression(c)
                if unwrap_expr(&c.callee).span() == span)
        })
    }

    /// True when no use of `sym` before the first render is over can write
    /// to its value.
    pub(super) fn aliases_safe(&self, sym: SymbolId) -> bool {
        self.aliases_unwritten(sym, false)
    }

    /// [`Self::aliases_safe`] for a value that holds only functions of the
    /// embedder: calling one (`store.set(1)`) writes nothing to it, whatever
    /// it is called.
    pub(super) fn aliases_kept(&self, sym: SymbolId) -> bool {
        self.aliases_unwritten(sym, true)
    }

    fn aliases_unwritten(&self, sym: SymbolId, calls_keep: bool) -> bool {
        let nodes = self.semantic().nodes();
        let scoping = self.scoping();
        let mut work: Vec<NodeId> = scoping
            .get_resolved_references(sym)
            .map(|r| r.node_id())
            .collect();
        let mut seen_syms = vec![sym];
        let mut budget = 4096u32;
        let scope_span = self.declaring_scope_span(sym);
        let push_symbol = |s: SymbolId, work: &mut Vec<NodeId>, seen: &mut Vec<SymbolId>| -> bool {
            if seen.contains(&s) {
                return true;
            }
            seen.push(s);
            // Aliases held by bindings outside the scanned scope could be
            // mutated by code the scan did not see.
            let decl_span = scoping.symbol_span(s);
            if decl_span.start < scope_span.start || decl_span.end > scope_span.end {
                return false;
            }
            work.extend(scoping.get_resolved_references(s).map(|r| r.node_id()));
            true
        };
        // A write to a binding that the walk reached, not to `sym` itself.
        let rebinds = |id: NodeId| {
            matches!(nodes.kind(id), AstKind::IdentifierReference(i)
            if i.reference_id.get().is_some_and(|r| {
                let r = scoping.get_reference(r);
                r.is_write() && r.symbol_id() != Some(sym)
            }))
        };
        while let Some(start) = work.pop() {
            if self.runs_later(start, &mut 64) {
                continue;
            }
            let mut child = start;
            loop {
                budget = budget.saturating_sub(1);
                if budget == 0 {
                    return false;
                }
                let child_span = nodes.kind(child).span();
                let parent_id = nodes.parent_id(child);
                let parent = nodes.kind(parent_id);
                let same = |e: &Expression<'a>| {
                    e.span() == child_span || unwrap_expr(e).span() == child_span
                };
                let next = match parent {
                    // A sub-object or method of the value.
                    AstKind::StaticMemberExpression(m) => same(&m.object).then_some(parent_id),
                    AstKind::ComputedMemberExpression(m) => {
                        if same(&m.object) {
                            Some(parent_id)
                        } else {
                            None
                        }
                    }
                    AstKind::CallExpression(c) => {
                        if same(&c.callee) && child == start && self.returns_no_alias(sym) {
                            // A call of the function itself: its result is
                            // a new value, not the function.
                            None
                        } else if same(&c.callee) {
                            let callee = unwrap_expr(&c.callee);
                            match member_name(callee) {
                                None if matches!(
                                    callee,
                                    Expression::ComputedMemberExpression(_)
                                ) =>
                                {
                                    return false;
                                }
                                Some("sort" | "toSorted")
                                    if c.arguments.first().is_some_and(|arg| {
                                        !matches!(
                                            arg,
                                            Argument::ArrowFunctionExpression(_)
                                                | Argument::FunctionExpression(_)
                                        ) || !self.body_keeps_args(arg.span(), &mut 32)
                                    }) =>
                                {
                                    return false;
                                }
                                Some(name)
                                    if !calls_keep
                                        && MUTATORS.contains(&name)
                                        && !mutates_fresh_only(c) =>
                                {
                                    return false;
                                }
                                _ => Some(parent_id),
                            }
                        } else if self.call_keeps_args(c) {
                            Some(parent_id)
                        } else {
                            return false;
                        }
                    }
                    AstKind::NewExpression(n) => {
                        if same(&n.callee) {
                            None
                        } else if self.constructor_keeps_args(&n.callee) {
                            Some(parent_id)
                        } else {
                            return false;
                        }
                    }
                    AstKind::ParenthesizedExpression(_)
                    | AstKind::TSAsExpression(_)
                    | AstKind::TSNonNullExpression(_)
                    | AstKind::TSSatisfiesExpression(_)
                    | AstKind::LogicalExpression(_)
                    | AstKind::ConditionalExpression(_)
                    | AstKind::ChainExpression(_)
                    | AstKind::SequenceExpression(_)
                    | AstKind::ArrayExpression(_)
                    | AstKind::SpreadElement(_)
                    | AstKind::ObjectExpression(_) => Some(parent_id),
                    AstKind::ObjectProperty(p) => {
                        if same(&p.value) {
                            Some(parent_id)
                        } else {
                            None
                        }
                    }
                    AstKind::VariableDeclarator(d) => {
                        let mut ok = true;
                        let mut ids = Vec::new();
                        d.id.all_binding_identifiers(&mut |id: &BindingIdentifier<'a>| {
                            ids.push(id.symbol_id.get());
                            true
                        });
                        for s in ids {
                            match s {
                                Some(s) => ok &= push_symbol(s, &mut work, &mut seen_syms),
                                None => ok = false,
                            }
                        }
                        if !ok {
                            return false;
                        }
                        None
                    }
                    // `n++` and `best = row` give a local that held an alias
                    // a new value. They write nothing to the old one.
                    AstKind::UpdateExpression(_) if rebinds(child) => None,
                    AstKind::AssignmentExpression(a) if !same(&a.right) && rebinds(child) => {
                        a.operator.is_logical().then_some(parent_id)
                    }
                    // `sum += row.n` makes a number or a string.
                    AstKind::AssignmentExpression(a)
                        if same(&a.right)
                            && !a.operator.is_assign()
                            && !a.operator.is_logical() =>
                    {
                        None
                    }
                    AstKind::UpdateExpression(_)
                    | AstKind::AssignmentTargetPropertyIdentifier(_)
                    | AstKind::AssignmentTargetPropertyProperty(_)
                    | AstKind::AssignmentTargetWithDefault(_)
                    | AstKind::ArrayAssignmentTarget(_)
                    | AstKind::ObjectAssignmentTarget(_) => return false,
                    AstKind::AssignmentExpression(a) => {
                        if !same(&a.right) {
                            // Writing through the alias.
                            return false;
                        } else {
                            match &a.left {
                                AssignmentTarget::AssignmentTargetIdentifier(id) => {
                                    match id
                                        .reference_id
                                        .get()
                                        .and_then(|r| scoping.get_reference(r).symbol_id())
                                    {
                                        Some(s) => {
                                            if !push_symbol(s, &mut work, &mut seen_syms) {
                                                return false;
                                            }
                                            Some(parent_id)
                                        }
                                        None => return false,
                                    }
                                }
                                _ => return false,
                            }
                        }
                    }
                    AstKind::ReturnStatement(_) => match self.function_carrier(parent_id) {
                        Carrier::Node(n) => Some(n),
                        Carrier::Symbol(s) => {
                            if !push_symbol(s, &mut work, &mut seen_syms) {
                                return false;
                            }
                            None
                        }
                        Carrier::Unsafe => return false,
                    },
                    // An expression body: the arrow returns the value.
                    AstKind::ArrowFunctionExpression(_) => Some(parent_id),
                    AstKind::ForOfStatement(f) => {
                        if !same(&f.right) {
                            None
                        } else if let ForStatementLeft::VariableDeclaration(d) = &f.left {
                            let mut ok = true;
                            for decl in &d.declarations {
                                decl.id.all_binding_identifiers(
                                    &mut |id: &BindingIdentifier<'a>| {
                                        match id.symbol_id.get() {
                                            Some(s) => {
                                                ok &= push_symbol(s, &mut work, &mut seen_syms)
                                            }
                                            None => ok = false,
                                        }
                                        true
                                    },
                                );
                            }
                            if !ok {
                                return false;
                            }
                            None
                        } else {
                            return false;
                        }
                    }
                    // A JSX tag (`<Card>`, `<ui.Card>`) only renders the
                    // value; the component model never writes to it.
                    AstKind::JSXMemberExpression(_) => Some(parent_id),
                    AstKind::ExportSpecifier(_) | AstKind::ExportDefaultDeclaration(_)
                        if self.modules.len() > 1 =>
                    {
                        None
                    }
                    // `typeof data` in a type is gone when the code runs.
                    AstKind::TSTypeQuery(_) | AstKind::TSQualifiedName(_) => None,
                    AstKind::ForInStatement(_)
                    | AstKind::JSXOpeningElement(_)
                    | AstKind::JSXClosingElement(_)
                    | AstKind::JSXExpressionContainer(_)
                    | AstKind::JSXSpreadAttribute(_)
                    | AstKind::TemplateLiteral(_)
                    | AstKind::BinaryExpression(_)
                    | AstKind::ExpressionStatement(_)
                    | AstKind::IfStatement(_)
                    | AstKind::WhileStatement(_)
                    | AstKind::DoWhileStatement(_)
                    | AstKind::ForStatement(_)
                    | AstKind::SwitchStatement(_)
                    | AstKind::SwitchCase(_)
                    | AstKind::ThrowStatement(_) => None,
                    AstKind::UnaryExpression(u) => {
                        if u.operator == oxc_syntax::operator::UnaryOperator::Delete {
                            return false;
                        }
                        None
                    }
                    _ => return false,
                };
                match next {
                    Some(n) => child = n,
                    None => break,
                }
            }
        }
        true
    }

    /// What carries a value returned from the function containing `node`:
    /// the function expression itself, or a declared function's name.
    fn function_carrier(&self, node: NodeId) -> Carrier {
        let nodes = self.semantic().nodes();
        for id in nodes.ancestor_ids(node) {
            match nodes.kind(id) {
                AstKind::ArrowFunctionExpression(_) => return Carrier::Node(id),
                AstKind::Function(f) => {
                    return match (f.r#type, f.id.as_ref().and_then(|i| i.symbol_id.get())) {
                        (FunctionType::FunctionDeclaration, Some(s)) => Carrier::Symbol(s),
                        (FunctionType::FunctionExpression, _) => {
                            match nodes.kind(nodes.parent_id(id)) {
                                // Methods: the value escapes through the object.
                                AstKind::ObjectMethodProperty(_) | AstKind::MethodDefinition(_) => {
                                    Carrier::Unsafe
                                }
                                _ => Carrier::Node(id),
                            }
                        }
                        _ => Carrier::Unsafe,
                    };
                }
                AstKind::Program(_) | AstKind::StaticBlock(_) | AstKind::PropertyDefinition(_) => {
                    return Carrier::Unsafe;
                }
                _ => {}
            }
        }
        Carrier::Unsafe
    }
}

enum Carrier {
    Node(NodeId),
    Symbol(SymbolId),
    Unsafe,
}
