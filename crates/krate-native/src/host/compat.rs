//! What host code uses that the JavaScript runtime in the shell does not have.
//! The list is `compat.json`, which the Go shell shares.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use krate_diag::{Diagnostic, Severity};
use oxc_ast::AstKind;
use oxc_ast::ast::{BinaryExpression, Expression, UnaryExpression};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use super::islands::installed_in;
use crate::project::{SourceFile, is_script, names_of};

const UNSUPPORTED: &str = "KR7193";
/// Larger files are bundles of others and not looked at.
const MAX_SIZE: usize = 4 << 20;

#[derive(serde::Deserialize)]
struct Ledger {
    rows: Vec<Row>,
}

#[derive(serde::Deserialize)]
struct Row {
    api: String,
    status: String,
}

/// Whether each API is there.
static KNOWN: LazyLock<HashMap<String, bool>> = LazyLock::new(|| {
    let json = include_str!("../../../../packages/native/jsruntime/compat.json");
    let ledger: Ledger = serde_json::from_str(json).expect("a valid ledger");
    let known = |r: Row| (r.api, r.status != "not-supported");
    ledger.rows.into_iter().map(known).collect()
});

/// The names that stand for the global object.
fn is_global(name: &str) -> bool {
    matches!(name, "globalThis" | "self" | "window" | "global")
}

/// Reports what a module of the QuickJS bundle uses and will not find. A name
/// that the code looks for first is fine. A package is told of once for each
/// name, so `told` lives as long as the bundle.
pub fn check(f: &SourceFile, told: &mut BTreeSet<(String, String)>) -> Vec<Diagnostic> {
    if !is_script(&f.path) || f.text.len() > MAX_SIZE {
        return Vec::new();
    }
    f.parsed(|parsed, _| {
        if parsed.has_errors() {
            return Vec::new();
        }
        let semantic = names_of(parsed.program);
        let mut guards = Guards::default();
        guards.visit_program(parsed.program);
        let mut found: Vec<(u32, String)> = Vec::new();
        for (name, references) in semantic.scoping().root_unresolved_references() {
            for r in references {
                let node = semantic.scoping().get_reference(*r).node_id();
                if let Some((at, api)) = missing(&semantic, node, name, &guards) {
                    found.push((at, api));
                }
            }
        }
        found.sort_unstable();
        let package = installed_in(&f.rel);
        let who = package.unwrap_or(&f.rel);
        let new = found
            .into_iter()
            .filter(|(_, api)| told.insert((who.to_owned(), api.clone())));
        new.map(|(at, api)| warning(f, package, at, &api)).collect()
    })
}

fn warning(f: &SourceFile, package: Option<&str>, at: u32, api: &str) -> Diagnostic {
    let message = match package {
        Some(name) => format!(
            "dependency {name} uses {api}, which the embedded host runtime does not support (it may only use it after a feature check)"
        ),
        None => format!("{api} is not supported by the embedded host runtime"),
    };
    let hint = "host code runs on the embedded QuickJS runtime by default: implement this in a Go host function, or run this module on a full runtime with native.host.islands";
    f.at(at, UNSUPPORTED, message, hint)
        .with_severity(Severity::Warning)
}

/// The API that a use of a global name asks for, if it is not there.
fn missing(
    semantic: &Semantic<'_>,
    node: oxc_syntax::node::NodeId,
    name: &str,
    guards: &Guards,
) -> Option<(u32, String)> {
    let nodes = semantic.nodes();
    let mut path = vec![name.to_owned()];
    let mut span = nodes.get_node(node).kind().span();
    let at = span.start;
    let mut above = nodes.ancestor_kinds(node).peekable();
    // `crypto.subtle["encrypt"]`
    while let Some(next) = above.peek() {
        let part = match next {
            AstKind::StaticMemberExpression(m) if m.object.span() == span => {
                m.property.name.to_string()
            }
            AstKind::ComputedMemberExpression(m) if m.object.span() == span => {
                match &m.expression {
                    Expression::StringLiteral(s) => s.value.as_str()?.to_owned(),
                    _ => break,
                }
            }
            _ => break,
        };
        span = next.span();
        path.push(part);
        above.next();
    }
    if let Some(AstKind::UnaryExpression(u)) = above.peek()
        && u.operator == UnaryOperator::Typeof
    {
        return None;
    }
    if name == "globalThis" && path.len() > 1 {
        path.remove(0);
    }
    if guards.cover(span, &path[0]) {
        return None;
    }
    // The longest name that is in the list decides.
    let known = (1..=path.len()).rev().map(|n| path[..n].join("."));
    let (api, there) = known
        .filter_map(|api| KNOWN.get(&api).map(|there| (api, *there)))
        .next()?;
    (!there).then_some((at, api))
}

/// The parts of a program that run after a look at a global name.
#[derive(Default)]
struct Guards(Vec<(Span, BTreeSet<String>)>);

impl Guards {
    fn cover(&self, use_of: Span, name: &str) -> bool {
        let mut around = self.0.iter().filter(|(s, _)| s.contains_inclusive(use_of));
        around.any(|(_, names)| names.contains(name))
    }

    fn add(&mut self, whole: Span, test: &Expression<'_>) {
        let mut looked = LookedFor::default();
        looked.visit_expression(test);
        if !looked.0.is_empty() {
            self.0.push((whole, looked.0));
        }
    }
}

impl<'a> Visit<'a> for Guards {
    fn visit_if_statement(&mut self, s: &oxc_ast::ast::IfStatement<'a>) {
        self.add(s.span, &s.test);
        walk::walk_if_statement(self, s);
    }

    fn visit_conditional_expression(&mut self, e: &oxc_ast::ast::ConditionalExpression<'a>) {
        self.add(e.span, &e.test);
        walk::walk_conditional_expression(self, e);
    }

    fn visit_logical_expression(&mut self, e: &oxc_ast::ast::LogicalExpression<'a>) {
        self.add(e.span, &e.left);
        walk::walk_logical_expression(self, e);
    }
}

/// The global names that a condition looks for.
#[derive(Default)]
struct LookedFor(BTreeSet<String>);

impl LookedFor {
    /// `X.y` is about `X`, and `globalThis.X` too.
    fn root(e: &Expression<'_>) -> Option<(String, bool)> {
        match e.get_inner_expression() {
            Expression::Identifier(id) => Some((id.name.to_string(), false)),
            Expression::StaticMemberExpression(m) => match Self::root(&m.object)? {
                (name, false) if is_global(&name) => Some((m.property.name.to_string(), true)),
                known => Some(known),
            },
            Expression::ChainExpression(c) => {
                let m = c.expression.as_member_expression()?;
                let name = m.static_property_name()?.as_str()?.to_owned();
                match Self::root(m.object())? {
                    (of, false) if is_global(&of) => Some((name, true)),
                    known => Some(known),
                }
            }
            _ => None,
        }
    }
}

impl<'a> Visit<'a> for LookedFor {
    fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
        if e.operator == UnaryOperator::Typeof
            && let Some((name, _)) = Self::root(&e.argument)
        {
            self.0.insert(name);
        }
        walk::walk_unary_expression(self, e);
    }

    fn visit_binary_expression(&mut self, e: &BinaryExpression<'a>) {
        if e.operator == BinaryOperator::In
            && let Expression::StringLiteral(name) = &e.left
            && let Expression::Identifier(of) = e.right.get_inner_expression()
            && is_global(&of.name)
        {
            self.0.extend(name.value.as_str().map(str::to_owned));
        }
        walk::walk_binary_expression(self, e);
    }

    fn visit_expression(&mut self, e: &Expression<'a>) {
        if let Some((name, true)) = Self::root(e) {
            self.0.insert(name);
        }
        walk::walk_expression(self, e);
    }
}
