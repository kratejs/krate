//! The safety net of the compiled DOM: a page whose scripts read a member
//! that the engine's DOM has and the compiled one lacks stays on the engine.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::symbol::SymbolId;
use std::collections::BTreeSet;

/// What compiled pages lack: `lacks <interface> <member>` lines, or `refuses`. The test of
/// the two DOMs (krate-native-renderer, tests/it/surface.rs) keeps it true.
pub const LIST: &str = include_str!("lacks.txt");

/// The members of `LIST`, as interface and name.
pub fn table() -> BTreeSet<(&'static str, &'static str)> {
    let entry = |l: &'static str| {
        let mut words = l.split_whitespace();
        let side = words.next();
        matches!(side, Some("lacks" | "refuses")).then(|| Some((words.next()?, words.next()?)))?
    };
    LIST.lines().filter_map(entry).collect()
}

/// What a global is compared with.
enum Compared {
    Nothing,
    Kind,
    /// "u", which "undefined" comes behind and every other kind before.
    Short,
}

/// A read of a property.
#[derive(Debug)]
struct Read {
    name: String,
    /// The interfaces of the receiver, when the text says what it is.
    of: Option<&'static [&'static str]>,
    at: u32,
    /// Globals the script asked for before: it only runs where they are.
    behind: Vec<String>,
}

#[derive(Debug, Default)]
struct Reads {
    reads: Vec<Read>,
    /// Names the script gives to properties of its own.
    own: BTreeSet<String>,
    /// Names taken apart of a value.
    taken: BTreeSet<String>,
    /// The text was not this kind of script.
    failed: bool,
}

/// What a script reads of the DOM that compiled pages lack.
#[derive(Debug, Default)]
pub struct Found {
    /// Each is certain to be a member of the DOM: the page stays on the engine.
    pub stays: Vec<String>,
    /// Names that may as well be ordinary properties.
    pub may: Vec<String>,
}

struct Walk<'s, 'a> {
    out: Reads,
    /// The globals that are there where the walk is, as the script asked.
    behind: Vec<String>,
    /// The variables that may be the registry of custom elements.
    registries: BTreeSet<SymbolId>,
    semantic: &'s Semantic<'a>,
}

/// Variables that get the registry of custom elements, for `define` on them.
struct Registries<'w, 's, 'a>(&'w mut Walk<'s, 'a>);

impl<'a> Registries<'_, '_, 'a> {
    fn gives(&mut self, id: Option<SymbolId>, e: &Expression<'a>) {
        if self.0.receiver(e) == Some(REGISTRY) {
            self.0.registries.extend(id);
        }
    }
}

impl<'a> Visit<'a> for Registries<'_, '_, 'a> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(e)) = (&d.id, &d.init) {
            self.gives(Some(id.symbol_id()), e);
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
            let scoping = self.0.semantic.scoping();
            let id = scoping.get_reference(id.reference_id()).symbol_id();
            self.gives(id, &a.right);
        }
        walk::walk_assignment_expression(self, a);
    }
}

const DOCUMENT: &[&str] = &["Document", "Node", "EventTarget"];
const WINDOW: &[&str] = &["window", "Window", "EventTarget"];
const REGISTRY: &[&str] = &["CustomElementRegistry"];
const ELEMENT: &[&str] = &[
    "Element",
    "HTMLElement",
    "Node",
    "EventTarget",
    "HTMLBodyElement",
    "HTMLHtmlElement",
    "HTMLHeadElement",
];

impl<'a> Walk<'_, 'a> {
    /// The interfaces an expression is known to have.
    fn receiver(&self, e: &Expression<'a>) -> Option<&'static [&'static str]> {
        match e.get_inner_expression() {
            Expression::Identifier(id) => {
                let reference = self.semantic.scoping().get_reference(id.reference_id());
                if let Some(id) = reference.symbol_id() {
                    return self.registries.contains(&id).then_some(REGISTRY);
                }
                Some(match id.name.as_str() {
                    "document" => DOCUMENT,
                    "customElements" => REGISTRY,
                    "window" | "globalThis" | "self" => WINDOW,
                    "navigator" => &["navigator", "Navigator"],
                    "location" => &["location", "Location"],
                    "history" => &["history", "History"],
                    "performance" => &["performance", "Performance"],
                    "screen" => &["screen", "Screen"],
                    "crypto" => &["crypto", "Crypto"],
                    _ => return None,
                })
            }
            Expression::StaticMemberExpression(m)
                if m.property.name == "customElements"
                    && self.receiver(&m.object) == Some(WINDOW) =>
            {
                Some(REGISTRY)
            }
            // `typeof customElements < "u" ? customElements : null`
            Expression::ConditionalExpression(c) => {
                let of = [&c.consequent, &c.alternate].map(|e| self.receiver(e));
                of.contains(&Some(REGISTRY)).then_some(REGISTRY)
            }
            Expression::LogicalExpression(l) => {
                let of = [&l.left, &l.right].map(|e| self.receiver(e));
                of.contains(&Some(REGISTRY)).then_some(REGISTRY)
            }
            Expression::AssignmentExpression(a) => self.receiver(&a.right),
            Expression::StaticMemberExpression(m) => {
                let on_document = self.receiver(&m.object) == Some(DOCUMENT);
                let element = matches!(
                    m.property.name.as_str(),
                    "body" | "head" | "documentElement" | "activeElement"
                );
                (on_document && element).then_some(ELEMENT)
            }
            _ => None,
        }
    }

    fn read(&mut self, name: &str, object: &Expression<'a>, at: u32) {
        let of = self.receiver(object);
        let name = name.to_string();
        let behind = self.behind.clone();
        self.out.reads.push(Read {
            name,
            of,
            at,
            behind,
        });
    }

    /// The global that `window.X` or `window["X"]` reads.
    fn of_window(&self, e: &Expression<'a>) -> Option<String> {
        let (object, name) = match e.get_inner_expression() {
            Expression::StaticMemberExpression(m) => (&m.object, m.property.name.as_str()),
            Expression::ComputedMemberExpression(m) => match &m.expression {
                Expression::StringLiteral(s) => (&m.object, s.value.as_str()?),
                _ => return None,
            },
            _ => return None,
        };
        (self.receiver(object) == Some(WINDOW)).then(|| name.to_string())
    }

    /// The global that is asked for when the expression is a condition, a part
    /// of a comparison with nothing or with a kind, or in front of `?.`.
    fn global(&self, e: &Expression<'a>) -> Option<String> {
        match e.get_inner_expression() {
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::Typeof => {
                match u.argument.get_inner_expression() {
                    Expression::Identifier(id) if self.is_global(id) => Some(id.name.to_string()),
                    e => self.of_window(e),
                }
            }
            Expression::BinaryExpression(b) if b.operator.is_in() => match &b.left {
                Expression::StringLiteral(s) if self.receiver(&b.right) == Some(WINDOW) => {
                    s.value.as_str().map(str::to_string)
                }
                _ => None,
            },
            e => self.of_window(e),
        }
    }

    /// The globals that are there when `test` is `yes`.
    fn asked(&self, test: &Expression<'a>, yes: bool, out: &mut Vec<String>) {
        use {BinaryOperator as B, LogicalOperator as L};
        match test.get_inner_expression() {
            Expression::LogicalExpression(l) if l.operator == if yes { L::And } else { L::Or } => {
                self.asked(&l.left, yes, out);
                self.asked(&l.right, yes, out);
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                self.asked(&u.argument, !yes, out);
            }
            Expression::BinaryExpression(b) if !b.operator.is_in() => {
                let (name, with) = match (self.global(&b.left), self.global(&b.right)) {
                    (Some(n), _) => (n, &b.right),
                    (_, Some(n)) => (n, &b.left),
                    _ => return,
                };
                // `"u" > typeof X` is the same the other way round.
                let turned = std::ptr::eq(with, &b.left);
                let operator = match b.operator {
                    B::LessThan if turned => B::GreaterThan,
                    B::GreaterThan if turned => B::LessThan,
                    op => op,
                };
                let there = match (operator, self.compared(with)) {
                    (B::Inequality | B::StrictInequality, Some(Compared::Nothing)) => yes,
                    (B::Equality | B::StrictEquality, Some(Compared::Nothing)) => !yes,
                    (B::Equality | B::StrictEquality, Some(Compared::Kind)) => yes,
                    // `typeof X < "u"`, as minifiers write it.
                    (B::LessThan, Some(Compared::Short)) => yes,
                    (B::GreaterThan, Some(Compared::Short)) => !yes,
                    _ => false,
                };
                if there {
                    out.push(name);
                }
            }
            e if yes => out.extend(self.global(e)),
            _ => {}
        }
    }

    fn compared(&self, with: &Expression<'a>) -> Option<Compared> {
        let text = match with.get_inner_expression() {
            Expression::NullLiteral(_) => return Some(Compared::Nothing),
            Expression::Identifier(id) if id.name == "undefined" => return Some(Compared::Nothing),
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::Void => {
                return Some(Compared::Nothing);
            }
            Expression::StringLiteral(s) => s.value.as_str()?,
            Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                t.quasis.first()?.value.raw.as_str()
            }
            _ => return None,
        };
        Some(match text {
            "undefined" => Compared::Nothing,
            "u" => Compared::Short,
            _ => Compared::Kind,
        })
    }

    fn is_global(&self, id: &IdentifierReference<'a>) -> bool {
        let reference = self.semantic.scoping().get_reference(id.reference_id());
        reference.symbol_id().is_none()
    }

    /// Walks what only runs when `test` is `yes`.
    fn where_asked(&mut self, test: &Expression<'a>, yes: bool, f: impl FnOnce(&mut Self)) {
        let mut names = Vec::new();
        self.asked(test, yes, &mut names);
        self.where_there(names, f);
    }

    /// A condition, or a part of one. A read of a global in it is a question.
    fn test(&mut self, e: &Expression<'a>) {
        let names: Vec<_> = self.of_window(e).into_iter().collect();
        self.where_there(names, |w| w.visit_expression(e));
    }

    fn where_there(&mut self, mut names: Vec<String>, f: impl FnOnce(&mut Self)) {
        let before = self.behind.len();
        self.behind.append(&mut names);
        f(self);
        self.behind.truncate(before);
    }

    fn key(&mut self, key: &PropertyKey<'a>) {
        if let Some(name) = key.static_name()
            && let Some(name) = name.as_str()
        {
            self.out.own.insert(name.to_string());
        }
    }
}

impl<'a> Visit<'a> for Walk<'_, 'a> {
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        self.read(m.property.name.as_str(), &m.object, m.property.span.start);
        walk::walk_static_member_expression(self, m);
    }

    fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
        if let Expression::StringLiteral(s) = &m.expression
            && let Some(name) = s.value.as_str()
        {
            self.read(name, &m.object, s.span.start);
        }
        walk::walk_computed_member_expression(self, m);
    }

    fn visit_binary_expression(&mut self, e: &BinaryExpression<'a>) {
        // `window.X !== undefined` asks, and `"X" in window`.
        for (side, with) in [(&e.left, &e.right), (&e.right, &e.left)] {
            if self.of_window(side).is_some() && self.compared(with).is_some() {
                return self.test(side);
            }
        }
        if e.operator.is_in()
            && self.receiver(&e.right) != Some(WINDOW)
            && let Expression::StringLiteral(s) = &e.left
            && let Some(name) = s.value.as_str()
        {
            self.read(name, &e.right, s.span.start);
        }
        walk::walk_binary_expression(self, e);
    }

    fn visit_conditional_expression(&mut self, c: &ConditionalExpression<'a>) {
        self.test(&c.test);
        self.where_asked(&c.test, true, |w| w.visit_expression(&c.consequent));
        self.where_asked(&c.test, false, |w| w.visit_expression(&c.alternate));
    }

    fn visit_if_statement(&mut self, i: &IfStatement<'a>) {
        self.test(&i.test);
        self.where_asked(&i.test, true, |w| w.visit_statement(&i.consequent));
        if let Some(e) = &i.alternate {
            self.where_asked(&i.test, false, |w| w.visit_statement(e));
        }
    }

    fn visit_logical_expression(&mut self, l: &LogicalExpression<'a>) {
        self.test(&l.left);
        match l.operator {
            LogicalOperator::Coalesce => self.visit_expression(&l.right),
            op => {
                let yes = op == LogicalOperator::And;
                self.where_asked(&l.left, yes, |w| w.visit_expression(&l.right));
            }
        }
    }

    fn visit_unary_expression(&mut self, u: &UnaryExpression<'a>) {
        // Whoever asks whether a global is there does without it.
        match (u.operator, &u.argument) {
            (UnaryOperator::Typeof, Expression::Identifier(id)) if self.is_global(id) => {}
            (UnaryOperator::Typeof | UnaryOperator::LogicalNot, e) => self.test(e),
            _ => walk::walk_unary_expression(self, u),
        }
    }

    fn visit_chain_expression(&mut self, c: &ChainExpression<'a>) {
        // Behind `window.X?.` nothing runs without it.
        let mut names = Vec::new();
        let mut at = match &c.expression {
            ChainElement::CallExpression(e) => Some((&e.callee, e.optional)),
            e => e.as_member_expression().map(|m| (m.object(), m.optional())),
        };
        while let Some((e, optional)) = at {
            if optional {
                names.extend(self.of_window(e));
            }
            at = match e {
                Expression::CallExpression(e) => Some((&e.callee, e.optional)),
                e => e.as_member_expression().map(|m| (m.object(), m.optional())),
            };
        }
        self.where_there(names, |w| walk::walk_chain_expression(w, c));
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.is_global(id) {
            // A global is a member of the window.
            let name = id.name.to_string();
            let of = Some(WINDOW);
            self.out.reads.push(Read {
                name,
                of,
                at: id.span().start,
                behind: self.behind.clone(),
            });
        }
    }

    fn visit_assignment_expression(&mut self, e: &AssignmentExpression<'a>) {
        if let AssignmentTarget::StaticMemberExpression(m) = &e.left
            && self.receiver(&m.object).is_none()
        {
            self.out.own.insert(m.property.name.to_string());
        }
        walk::walk_assignment_expression(self, e);
    }

    fn visit_binding_property(&mut self, p: &BindingProperty<'a>) {
        if let Some(name) = p.key.static_name()
            && let Some(name) = name.as_str()
        {
            self.out.taken.insert(name.to_string());
        }
        walk::walk_binding_property(self, p);
    }

    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        self.key(&p.key);
        walk::walk_object_property(self, p);
    }

    fn visit_object_method_property(&mut self, p: &ObjectMethodProperty<'a>) {
        self.key(&p.key);
        walk::walk_object_method_property(self, p);
    }

    fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
        self.key(&m.key);
        walk::walk_method_definition(self, m);
    }

    // A type is no read.
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _: &TSInterfaceDeclaration<'a>) {}
    fn visit_ts_class_implements(&mut self, _: &TSClassImplements<'a>) {}

    fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
        self.key(&p.key);
        walk::walk_property_definition(self, p);
    }
}

fn reads(name: &str, source: &str, module: bool) -> Reads {
    let allocator = Allocator::default();
    let kind = if name.ends_with(".ts") {
        SourceType::ts()
    } else if module {
        SourceType::mjs()
    } else {
        SourceType::cjs()
    };
    let parsed = Parser::new(&allocator, source, kind).parse();
    let built = SemanticBuilder::new().build(&parsed.program);
    let mut walk = Walk {
        out: Reads::default(),
        behind: Vec::new(),
        registries: BTreeSet::new(),
        semantic: &built.semantic,
    };
    // Twice, for one that gets it from another that comes later.
    if source.contains("customElements") {
        (0..2).for_each(|_| Registries(&mut walk).visit_program(&parsed.program));
    }
    walk.visit_program(&parsed.program);
    walk.out.failed = !parsed.diagnostics.is_empty();
    walk.out
}

/// The names a script reads or writes as members: `a.name`, `a['name']`,
/// `'name' in a`, `{ name } = a`, and the globals it takes from the window.
pub fn member_names(source: &str) -> BTreeSet<String> {
    let mut read = reads("", source, true);
    if read.failed {
        read = reads("", source, false);
    }
    let mut names: BTreeSet<String> = read.reads.into_iter().map(|r| r.name).collect();
    names.extend(read.taken);
    names
}

/// The globals a script does not declare, and what it reads of the window.
pub fn window_names(source: &str) -> BTreeSet<String> {
    let mut read = reads("", source, true);
    if read.failed {
        read = reads("", source, false);
    }
    let window = read.reads.into_iter().filter(|r| r.of == Some(WINDOW));
    window.map(|r| r.name).collect()
}

/// A name that hardly anything but the DOM uses: camel case and long.
fn distinct(name: &str) -> bool {
    name.len() >= 6 && name.bytes().skip(1).any(|b| b.is_ascii_uppercase())
}

/// The line and column of a byte, from 1.
fn place(source: &str, at: u32) -> (usize, usize) {
    let before = &source[..(at as usize).min(source.len())];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, column)
}

/// What the scripts of a page, by name and source, read that is in `table`.
pub fn check(scripts: &[(&str, &str, bool)], table: &BTreeSet<(&str, &str)>) -> Found {
    let mut found = Found::default();
    if table.is_empty() {
        return found;
    }
    let all: Vec<_> = scripts.iter().map(|s| (s, reads(s.0, s.1, s.2))).collect();
    let own: BTreeSet<&String> = all.iter().flat_map(|(_, r)| &r.own).collect();
    let mut seen = BTreeSet::new();
    for ((script, source, _), r) in &all {
        for read in &r.reads {
            let name = read.name.as_str();
            // This does not run where compiled pages run.
            if read
                .behind
                .iter()
                .any(|b| table.contains(&("window", b.as_str())))
            {
                continue;
            }
            let lacking = table.iter().filter(|(_, member)| *member == name);
            let interfaces: Vec<&str> = match read.of {
                Some(of) => lacking.map(|l| l.0).filter(|c| of.contains(c)).collect(),
                // What may be the registry of custom elements is known as such.
                None => lacking
                    .map(|l| l.0)
                    .filter(|c| *c != "window" && *c != REGISTRY[0])
                    .collect(),
            };
            if interfaces.is_empty() || !seen.insert((name.to_string(), read.of.is_some())) {
                continue;
            }
            let (line, column) = place(source, read.at);
            let said = format!(
                "{script}:{line}:{column} reads `{name}`, which compiled pages lack on {}",
                interfaces.join(", ")
            );
            if read.of.is_some() || (distinct(name) && !own.contains(&read.name)) {
                found.stays.push(said);
            } else {
                found.may.push(said);
            }
        }
    }
    found
}
