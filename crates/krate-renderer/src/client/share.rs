//! What pages with different runtimes can do with the same module.
//!
//! Each page is written directly, or has the compact runtime, or the whole
//! one, and has its modules in a copy for that. A visitor who goes from one
//! page to another without a new document keeps the state of the modules both
//! have, so that state has to be one: a module that only has signals gets them
//! from state.js, which keeps their values and lets the page's runtime do the
//! rest. Pages that share any other state get the same runtime.

use std::collections::{BTreeMap, BTreeSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use rustc_hash::FxHashMap;

use super::compact::runtime_names;
use super::direct::{Sources, specifiers};
use super::{CLIENT_SPECIFIER, RUNTIME_SPECIFIER};

/// The signals of modules that pages with different runtimes share.
pub const STATE: &str = include_str!("state.js");
pub const STATE_SPECIFIER: &str = "krate:state";

/// A module that gives [`STATE`] the signals of `runtime`, another module.
pub fn tier_module(runtime: &str) -> String {
    format!(
        "import {{ createMemo, createRoot, createSignal, krateGetOwner, krateSetOwner, untrack }} from {runtime:?};
export const tier = {{
  signal: createSignal,
  memo: createMemo,
  untrack,
  owner: krateGetOwner,
  root(fn) {{
    const prev = krateSetOwner(null);
    let out;
    try {{
      createRoot(() => {{
        out = fn();
      }});
      return out;
    }} finally {{
      krateSetOwner(prev);
    }}
  }},
}};
"
    )
}

/// What [`STATE`] has.
const SIGNALS: &[&str] = &["createSignal", "createMemo", "untrack"];

/// What a module is to pages with different runtimes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Share {
    /// It uses the runtime, itself or through what it imports: each of them
    /// has its own copy.
    pub runtime: bool,
    /// It has state, which a copy would have again.
    pub state: bool,
    /// It can have the signals of [`STATE`].
    pub neutral: bool,
    /// What it imports, and what it loads later.
    pub imports: BTreeSet<String>,
    pub loads: BTreeSet<String>,
}

/// Reads `paths` and all that they import or load.
pub fn shares(
    paths: impl IntoIterator<Item = String>,
    sources: &dyn Sources,
) -> BTreeMap<String, Share> {
    let mut out: BTreeMap<String, Share> = BTreeMap::new();
    let mut queue: Vec<String> = paths.into_iter().collect();
    while let Some(path) = queue.pop() {
        if out.contains_key(&path) {
            continue;
        }
        // One that is not compiled here is bundled once, as it is.
        let share = match sources.code(&path) {
            Ok(Some(code)) => {
                let mut share = of(code);
                let (now, later) = specifiers(code);
                let paths = |all: Vec<String>| {
                    all.iter()
                        .filter_map(|s| sources.resolve(&path, s))
                        .collect()
                };
                share.imports = paths(now);
                share.loads = paths(later);
                share
            }
            _ => Share::default(),
        };
        queue.extend(share.imports.iter().chain(&share.loads).cloned());
        out.insert(path, share);
    }
    loop {
        let runtime = |p: &String| out.get(p).is_some_and(|s| s.runtime);
        let foreign = |p: &String| out.get(p).is_some_and(|s| s.runtime && !s.neutral);
        let more: Vec<String> = out
            .iter()
            .filter(|(_, s)| {
                (!s.runtime && s.imports.iter().any(runtime))
                    || (s.neutral && s.imports.iter().chain(&s.loads).any(foreign))
            })
            .map(|(p, _)| p.clone())
            .collect();
        if more.is_empty() {
            return out;
        }
        for p in more {
            let all: Vec<String> = out[&p].imports.iter().cloned().collect();
            let runtime = all.iter().any(|p| out.get(p).is_some_and(|s| s.runtime));
            let foreign = all
                .iter()
                .chain(&out[&p].loads)
                .any(|p| out.get(p).is_some_and(|s| s.runtime && !s.neutral));
            let share = out.get_mut(&p).expect("its own");
            share.runtime |= runtime;
            share.neutral &= !foreign;
        }
    }
}

/// The modules that have to get their signals from [`STATE`] when `path`
/// does: those it imports that use the runtime.
pub fn neutral(path: &str, shares: &BTreeMap<String, Share>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut queue = vec![path];
    while let Some(p) = queue.pop() {
        let Some((p, share)) = shares.get_key_value(p).filter(|(_, s)| s.runtime) else {
            continue;
        };
        if out.insert(p.clone()) {
            queue.extend(share.imports.iter().chain(&share.loads).map(String::as_str));
        }
    }
    out
}

/// The code of such a module.
pub fn with_state(code: &str) -> String {
    let mut out = code.to_owned();
    for from in [CLIENT_SPECIFIER, RUNTIME_SPECIFIER] {
        for q in ['"', '\''] {
            out = out.replace(
                &format!("from {q}{from}{q}"),
                &format!("from {q}{STATE_SPECIFIER}{q}"),
            );
        }
    }
    out
}

fn of(code: &str) -> Share {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    let names = runtime_names(&ret.program);
    let mut uses = Uses {
        names: &names,
        runtime: false,
        neutral: true,
        changed: BTreeSet::new(),
    };
    uses.visit_program(&ret.program);
    let mut harmless = Harmless {
        names: &names,
        pure: BTreeSet::new(),
        changed: &uses.changed,
    };
    let state = !ret.program.body.iter().all(|s| harmless.statement(s));
    Share {
        runtime: uses.runtime,
        state,
        neutral: uses.neutral,
        ..Share::default()
    }
}

/// How a module uses the runtime, and the names whose values it changes.
struct Uses<'n> {
    names: &'n FxHashMap<String, String>,
    runtime: bool,
    neutral: bool,
    changed: BTreeSet<String>,
}

/// The variable a value is in.
fn base<'e>(e: &'e Expression<'_>) -> Option<&'e str> {
    match e.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(m) => base(&m.object),
        Expression::ComputedMemberExpression(m) => base(&m.object),
        _ => None,
    }
}

const CHANGES: &[&str] = &[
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
];

impl<'a> Visit<'a> for Uses<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(name) = self.names.get(id.name.as_str()) {
            self.runtime = true;
            self.neutral &= SIGNALS.contains(&name.as_str());
        }
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &c.callee
            && self
                .names
                .get(id.name.as_str())
                .is_some_and(|n| n == "createSignal")
        {
            // Options ask for more than state.js has.
            self.neutral &= c.arguments.len() <= 1 && !c.arguments.iter().any(Argument::is_spread);
        }
        if let Expression::StaticMemberExpression(m) = &c.callee
            && CHANGES.contains(&m.property.name.as_str())
            && let Some(name) = base(&m.object)
        {
            self.changed.insert(name.to_owned());
        }
        // `Object.assign(a, ...)` and the like.
        if let Expression::StaticMemberExpression(m) = &c.callee
            && base(&m.object) == Some("Object")
            && m.property.name != "freeze"
            && let Some(name) = c
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .and_then(base)
            && matches!(
                m.property.name.as_str(),
                "assign" | "defineProperty" | "defineProperties" | "setPrototypeOf"
            )
        {
            self.changed.insert(name.to_owned());
        }
        walk::walk_call_expression(self, c);
    }
    fn visit_simple_assignment_target(&mut self, t: &SimpleAssignmentTarget<'a>) {
        let name = match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
            SimpleAssignmentTarget::StaticMemberExpression(m) => base(&m.object),
            SimpleAssignmentTarget::ComputedMemberExpression(m) => base(&m.object),
            _ => None,
        };
        self.changed.extend(name.map(str::to_owned));
        walk::walk_simple_assignment_target(self, t);
    }
    fn visit_assignment_target_property_identifier(
        &mut self,
        p: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.changed.insert(p.binding.name.to_string());
        walk::walk_assignment_target_property_identifier(self, p);
    }
    fn visit_unary_expression(&mut self, u: &UnaryExpression<'a>) {
        if u.operator == UnaryOperator::Delete {
            self.changed.extend(
                match &u.argument {
                    Expression::StaticMemberExpression(m) => base(&m.object),
                    Expression::ComputedMemberExpression(m) => base(&m.object),
                    _ => None,
                }
                .map(str::to_owned),
            );
        }
        walk::walk_unary_expression(self, u);
    }
}

/// Finds the top-level statements that can be there twice: what they make
/// never changes, and only its identity would tell.
struct Harmless<'n> {
    names: &'n FxHashMap<String, String>,
    pure: BTreeSet<String>,
    changed: &'n BTreeSet<String>,
}

/// Functions of the runtime that make no state where they are called.
const MAKERS: &[&str] = &[
    "context",
    "createContext",
    "named",
    "plain",
    "lazy",
    "cssScope",
    "cva",
    "clsx",
    "cn",
    "twMerge",
];

/// Methods that give something new, and change nothing.
const PURE: &[&str] = &[
    "map",
    "filter",
    "flatMap",
    "flat",
    "slice",
    "concat",
    "join",
    "split",
    "trim",
    "replace",
    "replaceAll",
    "toSorted",
    "toReversed",
    "reduce",
    "find",
    "includes",
    "toLowerCase",
    "toUpperCase",
    "repeat",
    "padStart",
    "padEnd",
    "keys",
    "values",
    "entries",
    "fromEntries",
    "freeze",
    "parse",
    "stringify",
    "from",
    "of",
    "for",
    "raw",
    "min",
    "max",
    "round",
    "floor",
    "ceil",
];

const PURE_OBJECTS: &[&str] = &[
    "Object", "Array", "JSON", "Math", "String", "Number", "Symbol", "Boolean", "BigInt",
];

/// Classes whose objects stay as they were made, unless a method changes them.
const PURE_CLASSES: &[&str] = &["RegExp", "URL", "Set", "Map", "TextEncoder", "TextDecoder"];

/// Packages whose functions make class names.
const PURE_PACKAGES: &[&str] = &[
    "class-variance-authority",
    "clsx",
    "tailwind-variants",
    "tailwind-merge",
];

impl Harmless<'_> {
    fn statement(&mut self, s: &Statement<'_>) -> bool {
        match s {
            Statement::ImportDeclaration(d) => {
                if d.source
                    .value
                    .as_str()
                    .is_some_and(|s| PURE_PACKAGES.contains(&s))
                {
                    let names = d.specifiers.iter().flatten();
                    self.pure.extend(names.map(|s| s.local().name.to_string()));
                }
                true
            }
            Statement::ExportAllDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::FunctionDeclaration(_)
            | Statement::EmptyStatement(_) => true,
            Statement::VariableDeclaration(v) => self.variables(v),
            Statement::ClassDeclaration(c) => class(c),
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(v) => {
                    // Another module may fill it.
                    self.variables(v)
                        && !v
                            .declarations
                            .iter()
                            .any(|d| d.init.as_ref().is_some_and(empty))
                }
                Declaration::FunctionDeclaration(_) => true,
                Declaration::ClassDeclaration(c) => class(c),
                _ => false,
            },
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(_) => true,
                ExportDefaultDeclarationKind::ClassDeclaration(c) => class(c),
                d => d.as_expression().is_some_and(|e| self.value(e)),
            },
            // `named(Component, "Component")`, `Dialog.Title = Title`.
            Statement::ExpressionStatement(e) => match e.expression.without_parentheses() {
                Expression::AssignmentExpression(a) => {
                    matches!(&a.left, AssignmentTarget::StaticMemberExpression(m) if matches!(&m.object, Expression::Identifier(_)))
                        && matches!(
                            a.right.without_parentheses(),
                            Expression::Identifier(_) | Expression::StringLiteral(_)
                        )
                }
                Expression::StringLiteral(_) => true,
                e @ Expression::CallExpression(_) => self.value(e),
                _ => false,
            },
            _ => false,
        }
    }

    fn variables(&mut self, v: &VariableDeclaration<'_>) -> bool {
        v.declarations.iter().all(|d| {
            let BindingPattern::BindingIdentifier(id) = &d.id else {
                return false;
            };
            let function = d.init.as_ref().is_some_and(|e| {
                matches!(
                    e.without_parentheses(),
                    Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                )
            });
            // Parts are put on components: `Dialog.Title = Title`.
            (function || !self.changed.contains(id.name.as_str()))
                && d.init.as_ref().is_some_and(|e| self.value(e))
        })
    }

    fn arguments(&self, all: &[Argument<'_>]) -> bool {
        all.iter().all(|a| match a {
            Argument::SpreadElement(s) => self.value(&s.argument),
            a => a.as_expression().is_some_and(|e| self.value(e)),
        })
    }

    fn value(&self, e: &Expression<'_>) -> bool {
        match e.without_parentheses() {
            Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::Identifier(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_) => true,
            Expression::ClassExpression(c) => class(c),
            Expression::TemplateLiteral(t) => t.expressions.iter().all(|e| self.value(e)),
            Expression::UnaryExpression(u) => {
                u.operator != UnaryOperator::Delete && self.value(&u.argument)
            }
            Expression::BinaryExpression(b) => self.value(&b.left) && self.value(&b.right),
            Expression::LogicalExpression(b) => self.value(&b.left) && self.value(&b.right),
            Expression::ConditionalExpression(c) => {
                self.value(&c.test) && self.value(&c.consequent) && self.value(&c.alternate)
            }
            Expression::StaticMemberExpression(m) => self.value(&m.object),
            Expression::ComputedMemberExpression(m) => {
                self.value(&m.object) && self.value(&m.expression)
            }
            Expression::ChainExpression(_) => false,
            Expression::ArrayExpression(a) => a.elements.iter().all(|e| match e {
                ArrayExpressionElement::SpreadElement(s) => self.value(&s.argument),
                ArrayExpressionElement::Elision(_) => true,
                e => e.as_expression().is_some_and(|e| self.value(e)),
            }),
            Expression::ObjectExpression(o) => o.properties.iter().all(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => self.value(&p.value),
                ObjectPropertyKind::SpreadProperty(s) => self.value(&s.argument),
                _ => true,
            }),
            Expression::NewExpression(n) => {
                let known = match &n.callee {
                    Expression::Identifier(id) => PURE_CLASSES.contains(&id.name.as_str()),
                    Expression::StaticMemberExpression(m) => base(&m.object) == Some("Intl"),
                    _ => false,
                };
                known && self.arguments(&n.arguments)
            }
            Expression::CallExpression(c) => {
                let known = match &c.callee {
                    Expression::Identifier(id) => {
                        let name = id.name.as_str();
                        match self.names.get(name) {
                            Some(n) => MAKERS.contains(&n.as_str()),
                            None => self.pure.contains(name) || PURE_OBJECTS.contains(&name),
                        }
                    }
                    // What it fills is new.
                    Expression::StaticMemberExpression(m)
                        if m.property.name == "assign"
                            && c.arguments
                                .first()
                                .and_then(Argument::as_expression)
                                .is_some_and(|e| base(e).is_none()) =>
                    {
                        base(&m.object) == Some("Object")
                    }
                    Expression::StaticMemberExpression(m) => {
                        PURE.contains(&m.property.name.as_str()) && self.value(&m.object)
                    }
                    _ => false,
                };
                known && self.arguments(&c.arguments)
            }
            _ => false,
        }
    }
}

fn empty(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::ArrayExpression(a) => a.elements.is_empty(),
        Expression::ObjectExpression(o) => o.properties.is_empty(),
        Expression::NewExpression(n) => n.arguments.is_empty(),
        _ => false,
    }
}

/// A class without state of its own.
fn class(c: &Class<'_>) -> bool {
    !c.body.body.iter().any(|m| match m {
        ClassElement::StaticBlock(_) => true,
        ClassElement::PropertyDefinition(p) => p.r#static,
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(src: &str) -> Share {
        of(&super::super::compile_module("a.tsx", src)
            .expect("compile")
            .code)
    }

    #[test]
    fn state_is_what_a_copy_would_have_again() {
        for (src, state) in [
            ("export const list = [1, 2].map((n) => ({ n }));", false),
            ("export const text = `a ${1 + 2}`; const re = /a/;", false),
            (
                "const seen = new Set(['a']); export const has = (x) => seen.has(x);",
                false,
            ),
            (
                "const seen = new Set(); export const has = (x) => seen.add(x);",
                true,
            ),
            (
                "const all = []; export const put = (x) => { all.push(x); };",
                true,
            ),
            (
                "const all = {}; export const put = (x) => { all[x] = 1; };",
                true,
            ),
            ("export const all = [];", true),
            ("let n = 0; export const next = () => n++;", true),
            ("let n = 0; export const next = () => n;", false),
            ("addEventListener('x', () => {});", true),
            ("import { make } from './x'; export const a = make();", true),
            (
                "import { createSignal } from '@krate/runtime'; export const [a, setA] = createSignal(1);",
                true,
            ),
            (
                "import { createContext } from 'react'; export const C = createContext(null);",
                false,
            ),
            (
                "export function A() { return <b>x</b>; } A.Part = A;",
                false,
            ),
            (
                "import { cva } from '@krate/runtime'; const look = cva('a', {}); export const A = () => <b class={look()}>x</b>;",
                false,
            ),
        ] {
            assert_eq!(read(src).state, state, "{src}");
        }
    }

    #[test]
    fn signals_alone_need_no_runtime() {
        for (src, neutral) in [
            (
                "export const [a, setA] = createSignal(1); export const b = createMemo(() => a() + 1);",
                true,
            ),
            (
                "export const [a, setA] = createSignal(1, { equals: false });",
                false,
            ),
            (
                "export const [a, setA] = createSignal(1); createEffect(() => { a(); });",
                false,
            ),
            (
                "export const [a] = createSignal(1); export const A = () => <b>{a()}</b>;",
                false,
            ),
        ] {
            let src = format!(
                "import {{ createSignal, createMemo, createEffect }} from '@krate/runtime'; {src}"
            );
            let share = read(&src);
            assert!(share.runtime && share.state, "{src}");
            assert_eq!(share.neutral, neutral, "{src}");
        }
    }
}
