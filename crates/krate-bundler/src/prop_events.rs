//! Components that need the browser only for the event handlers their props
//! give them: `<Button>` puts its `onClick` on a button, and has nothing to
//! run without one.
//!
//! A server component cannot pass a function, so most of its `<Button>` tags
//! are markup, not islands. [`Needs`] says which props turn a handler on, and
//! a tag is asked with the props it has: `onClick={loading === undefined ?
//! onClick : guard}` is on with `loading`, or with an `onClick` of its own.
//!
//! The same goes for a `"use client"` file of plain markup (a styled table):
//! the directive says where the module may run, and a component that only
//! draws has nothing to do in the browser.

use krate_ir::analysis::{Component, TierSource};
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

/// When a client component needs the browser.
#[derive(Clone, Debug)]
pub(crate) enum Needs {
    Always,
    /// When one of these handlers is there.
    Handlers(Vec<Value>),
    /// Not here: nothing can give it a handler.
    Never,
}

/// What an expression is, as far as absent props decide it.
#[derive(Clone, Debug)]
pub(crate) enum Value {
    Undefined,
    Null,
    Prop(String),
    Unknown,
    If(Box<Test>, Box<Value>, Box<Value>),
    /// `a || b` and `a ?? b`.
    Or(Box<Value>, Box<Value>),
}

#[derive(Clone, Debug)]
pub(crate) enum Test {
    IsUndefined(Value),
    IsTruthy(Value),
    Not(Box<Test>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Is {
    Undefined,
    Null,
    Unknown,
}

impl Needs {
    pub(crate) fn of(c: &Component<'_>, program: &Program<'_>, scoping: &Scoping) -> Needs {
        let i = c.interactivity;
        let marked = match c.tier_source {
            TierSource::Decorator | TierSource::BodyDirective => true,
            TierSource::UseClient => i.context || !only_draws(c, program, scoping),
            _ => false,
        };
        if marked || i.state || i.effects || i.refs || i.custom_hooks {
            return Needs::Always;
        }
        let mut v = Handlers {
            scoping,
            props: FxHashMap::default(),
            whole: None,
            found: Vec::new(),
        };
        v.parameters(c.function.params());
        if let Some(body) = c.function.body() {
            v.destructured(body);
            v.visit_function_body(body);
        } else if let Some(e) = c.function.expression_body() {
            v.visit_expression(e);
        }
        Needs::Handlers(v.found)
    }

    /// Whether a tag with these props has something to run in the browser.
    pub(crate) fn browser(&self, passed: &[&str]) -> bool {
        match self {
            Needs::Always => true,
            Needs::Never => false,
            Needs::Handlers(handlers) => {
                // Also one that reaches an element with the rest of the props.
                passed.iter().any(|p| is_event(p) || *p == "ref")
                    || handlers.iter().any(|h| h.is(passed) == Is::Unknown)
            }
        }
    }
}

/// Globals only a browser has.
const BROWSER: &[&str] = &[
    "window",
    "document",
    "navigator",
    "location",
    "history",
    "screen",
    "localStorage",
    "sessionStorage",
    "matchMedia",
    "self",
    "globalThis",
];

/// Whether a component of a `"use client"` module only draws elements: it
/// renders no component (one may have state, and its place is the island's)
/// and calls no hook, and its module reads nothing of the browser and does
/// nothing when it loads.
fn only_draws(c: &Component<'_>, program: &Program<'_>, scoping: &Scoping) -> bool {
    let quiet = program.body.iter().all(|s| match s {
        // `import "./setup"`: what it does is meant for the browser.
        Statement::ImportDeclaration(i) => {
            i.specifiers.is_some() || i.source.value.ends_with(".css")
        }
        s => {
            s.is_module_declaration()
                || matches!(
                    s,
                    Statement::VariableDeclaration(_)
                        | Statement::FunctionDeclaration(_)
                        | Statement::ClassDeclaration(_)
                )
                || s.is_typescript_syntax()
        }
    });
    let mut module = Browserless {
        scoping,
        only: quiet,
    };
    module.visit_program(program);
    if !module.only {
        return false;
    }
    let mut v = Draws { only: true };
    v.visit_formal_parameters(c.function.params());
    if let Some(body) = c.function.body() {
        v.visit_function_body(body);
    } else if let Some(e) = c.function.expression_body() {
        v.visit_expression(e);
    }
    v.only
}

/// Whether a module names no global of the browser.
struct Browserless<'s> {
    scoping: &'s Scoping,
    only: bool,
}

impl<'a> Visit<'a> for Browserless<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let global = id
            .reference_id
            .get()
            .is_none_or(|r| self.scoping.get_reference(r).symbol_id().is_none());
        self.only &= !(global && BROWSER.contains(&id.name.as_str()));
    }
}

struct Draws {
    only: bool,
}

impl<'a> Visit<'a> for Draws {
    fn visit_jsx_element_name(&mut self, n: &JSXElementName<'a>) {
        self.only &= matches!(n, JSXElementName::Identifier(_));
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        let name = match c.callee.without_parentheses() {
            Expression::Identifier(id) => id.name.as_str(),
            Expression::StaticMemberExpression(m) => m.property.name.as_str(),
            _ => "",
        };
        let hook = name == "use"
            || name
                .strip_prefix("use")
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_uppercase()));
        self.only &= !hook && name != "createElement" && name != "cloneElement";
        walk::walk_call_expression(self, c);
    }
}

impl Value {
    fn is(&self, passed: &[&str]) -> Is {
        match self {
            Value::Undefined => Is::Undefined,
            Value::Null => Is::Null,
            Value::Prop(p) if !passed.contains(&p.as_str()) => Is::Undefined,
            Value::Prop(_) | Value::Unknown => Is::Unknown,
            Value::If(test, a, b) => match test.holds(passed) {
                Some(true) => a.is(passed),
                Some(false) => b.is(passed),
                None => match (a.is(passed), b.is(passed)) {
                    (Is::Unknown, _) | (_, Is::Unknown) => Is::Unknown,
                    (a, _) => a,
                },
            },
            Value::Or(a, b) => match a.is(passed) {
                Is::Unknown => Is::Unknown,
                _ => b.is(passed),
            },
        }
    }
}

impl Test {
    fn holds(&self, passed: &[&str]) -> Option<bool> {
        match self {
            Test::Not(t) => t.holds(passed).map(|b| !b),
            Test::IsUndefined(v) => match v.is(passed) {
                Is::Undefined => Some(true),
                Is::Null => Some(false),
                Is::Unknown => None,
            },
            Test::IsTruthy(v) => (v.is(passed) != Is::Unknown).then_some(false),
        }
    }
}

/// `onX`, as the analysis of components reads it.
fn is_event(name: &str) -> bool {
    name.strip_prefix("on")
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_uppercase()))
}

struct Handlers<'s> {
    scoping: &'s Scoping,
    /// Bindings that are a prop, by symbol.
    props: FxHashMap<SymbolId, String>,
    /// The binding of the props object.
    whole: Option<SymbolId>,
    found: Vec<Value>,
}

impl Handlers<'_> {
    fn parameters(&mut self, params: &FormalParameters<'_>) {
        match params.items.first().map(|p| &p.pattern) {
            Some(BindingPattern::BindingIdentifier(id)) => self.whole = Some(id.symbol_id()),
            Some(BindingPattern::ObjectPattern(o)) => self.pattern(o),
            _ => {}
        }
    }

    /// `const { loading, onClick } = props` at the top of the component.
    fn destructured(&mut self, body: &FunctionBody<'_>) {
        for stmt in &body.statements {
            let Statement::VariableDeclaration(v) = stmt else {
                continue;
            };
            for d in &v.declarations {
                if let BindingPattern::ObjectPattern(o) = &d.id
                    && let Some(Expression::Identifier(id)) = &d.init
                    && self.whole.is_some()
                    && self.symbol(id) == self.whole
                {
                    self.pattern(o);
                }
            }
        }
    }

    /// The bindings of a pattern, but for the ones with a default.
    fn pattern(&mut self, o: &ObjectPattern<'_>) {
        for p in &o.properties {
            if let BindingPattern::BindingIdentifier(id) = &p.value
                && let Some(key) = p.key.static_name()
                && let Some(key) = key.as_str()
            {
                self.props.insert(id.symbol_id(), key.to_owned());
            }
        }
    }

    fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let r = id.reference_id.get()?;
        self.scoping.get_reference(r).symbol_id()
    }

    fn value(&self, e: &Expression<'_>) -> Value {
        match e {
            Expression::ParenthesizedExpression(p) => self.value(&p.expression),
            Expression::TSAsExpression(t) => self.value(&t.expression),
            Expression::TSNonNullExpression(t) => self.value(&t.expression),
            Expression::NullLiteral(_) => Value::Null,
            Expression::Identifier(id) => match self.symbol(id) {
                Some(s) => self
                    .props
                    .get(&s)
                    .filter(|_| !self.scoping.symbol_is_mutated(s))
                    .map_or(Value::Unknown, |p| Value::Prop(p.clone())),
                None if id.name == "undefined" => Value::Undefined,
                None => Value::Unknown,
            },
            Expression::StaticMemberExpression(m) => match &m.object {
                Expression::Identifier(id)
                    if self.whole.is_some() && self.symbol(id) == self.whole =>
                {
                    Value::Prop(m.property.name.to_string())
                }
                _ => Value::Unknown,
            },
            Expression::ConditionalExpression(c) => Value::If(
                Box::new(self.test(&c.test)),
                Box::new(self.value(&c.consequent)),
                Box::new(self.value(&c.alternate)),
            ),
            // What a falsy left side leaves is no handler either.
            Expression::LogicalExpression(l) if l.operator == LogicalOperator::And => Value::If(
                Box::new(self.test(&l.left)),
                Box::new(self.value(&l.right)),
                Box::new(Value::Null),
            ),
            Expression::LogicalExpression(l) => Value::Or(
                Box::new(self.value(&l.left)),
                Box::new(self.value(&l.right)),
            ),
            _ => Value::Unknown,
        }
    }

    fn test(&self, e: &Expression<'_>) -> Test {
        let undefined = |e: &Expression<'_>| matches!(self.value(e), Value::Undefined);
        match e {
            Expression::ParenthesizedExpression(p) => self.test(&p.expression),
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                Test::Not(Box::new(self.test(&u.argument)))
            }
            Expression::BinaryExpression(b)
                if matches!(
                    b.operator,
                    BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
                ) && (undefined(&b.left) || undefined(&b.right)) =>
            {
                let other = if undefined(&b.right) {
                    &b.left
                } else {
                    &b.right
                };
                let is = Test::IsUndefined(self.value(other));
                if b.operator == BinaryOperator::StrictEquality {
                    is
                } else {
                    Test::Not(Box::new(is))
                }
            }
            _ => Test::IsTruthy(self.value(e)),
        }
    }
}

impl<'a> Visit<'a> for Handlers<'_> {
    fn visit_jsx_attribute(&mut self, a: &JSXAttribute<'a>) {
        if let JSXAttributeName::Identifier(name) = &a.name
            && is_event(&name.name)
            && let Some(JSXAttributeValue::ExpressionContainer(c)) = &a.value
        {
            let value = c
                .expression
                .as_expression()
                .map_or(Value::Unknown, |e| self.value(e));
            self.found.push(value);
        }
        walk::walk_jsx_attribute(self, a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(source: &str, passed: &[&str]) -> bool {
        krate_frontend::with_allocator(|alloc| {
            let mut set = krate_ir::ModuleSet::new();
            let at = set
                .add_entry(alloc, "/p/c.tsx", source, &Default::default())
                .unwrap();
            let m = set.get(at);
            let c = m.components.iter().next().unwrap();
            assert!(c.hydrates(), "{source}");
            Needs::of(c, m.program, m.semantic.scoping()).browser(passed)
        })
    }

    #[test]
    fn a_handler_from_the_props_needs_the_prop() {
        // With what `loading` alone does: a guard, or nothing.
        for (source, alone) in [
            (
                "export function B(props) { const { loading, onClick, ...rest } = props; function guard(e) { if (props.loading) e.preventDefault(); } return <button {...rest} onClick={loading === undefined ? onClick : guard}>x</button>; }",
                true,
            ),
            (
                "export function B({ loading, onClick }) { const guard = () => {}; return <button onClick={loading ? guard : onClick}>x</button>; }",
                true,
            ),
            (
                "export const B = (props) => <button onClick={props.loading !== undefined && props.onClick}>x</button>;",
                false,
            ),
            (
                "export const B = (props) => <button onClick={(props.loading && props.onClick) || undefined}>x</button>;",
                false,
            ),
        ] {
            assert!(!browser(source, &[]), "{source}");
            assert!(!browser(source, &["type", "variant"]), "{source}");
            assert_eq!(browser(source, &["loading"]), alone, "{source}");
            assert!(browser(source, &["loading", "onClick"]), "{source}");
            assert!(browser(source, &["onClick"]), "{source}");
            assert!(browser(source, &["onMouseEnter"]), "{source}");
        }
    }

    #[test]
    fn a_client_module_that_only_draws_needs_no_browser() {
        let table = "'use client'; import * as React from 'react'; import { cn } from './cn'; import './t.css'; export function T({ className, ...props }) { return <div><table className={cn('t', className)} {...props} /></div>; }";
        assert!(!browser(table, &["className", "children"]));
        assert!(browser(table, &["onClick"]));
        assert!(browser(table, &["ref"]));
        for source in [
            "'use client'; import { X } from './x'; export function T() { return <X />; }",
            "'use client'; import { useId } from 'react'; export function T() { return <p id={useId()} />; }",
            "'use client'; import { C } from './c'; import { useContext } from 'react'; export function T() { return <p>{useContext(C)}</p>; }",
            "'use client'; import { useThing } from './c'; export function T() { return <p>{useThing()}</p>; }",
            "'use client'; export function T() { return <p>{window.innerWidth}</p>; }",
            "'use client'; const client = typeof window !== 'undefined'; export function T({ children }) { return client ? <p /> : children; }",
            "'use client'; import './setup'; export function T() { return <p />; }",
            "'use client'; import { start } from './s'; start(); export function T() { return <p />; }",
            "'use client'; export function T() { return <p onClick={() => {}} />; }",
        ] {
            assert!(browser(source, &[]), "{source}");
        }
    }

    #[test]
    fn a_handler_of_its_own_always_needs_the_browser() {
        for source in [
            "export function B(props) { return <button onClick={() => props.onClick?.()}>x</button>; }",
            "export function B({ onClick = () => {} }) { return <button onClick={onClick}>x</button>; }",
            "export function B({ kind }) { const go = () => {}; return <button onClick={kind ? undefined : go}>x</button>; }",
            "import { useState } from 'react'; export function B({ onClick }) { const [n] = useState(0); return <button onClick={onClick}>{n}</button>; }",
        ] {
            assert!(browser(source, &[]), "{source}");
        }
    }
}
