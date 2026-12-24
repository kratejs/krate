//! The safety net of the compiled DOM: a page whose scripts read a member
//! that the engine's DOM has and the compiled one lacks stays on the engine.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};
use std::collections::BTreeSet;

/// What compiled pages lack: `lacks <interface> <member>` lines. The test of
/// the two DOMs (krate-native-renderer, tests/it/surface.rs) keeps it true.
pub const LIST: &str = include_str!("lacks.txt");

/// The members of `LIST`, as interface and name.
pub fn table() -> BTreeSet<(&'static str, &'static str)> {
    let entry = |l: &'static str| {
        let mut words = l.split_whitespace();
        (words.next() == Some("lacks")).then(|| Some((words.next()?, words.next()?)))?
    };
    LIST.lines().filter_map(entry).collect()
}

/// A read of a property.
#[derive(Debug)]
struct Read {
    name: String,
    /// The interfaces of the receiver, when the text says what it is.
    of: Option<&'static [&'static str]>,
    at: u32,
}

#[derive(Debug, Default)]
struct Reads {
    reads: Vec<Read>,
    /// Names the script gives to properties of its own.
    own: BTreeSet<String>,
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
    semantic: &'s Semantic<'a>,
}

const DOCUMENT: &[&str] = &["Document", "Node", "EventTarget"];
const WINDOW: &[&str] = &["window", "Window", "EventTarget"];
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
                if reference.symbol_id().is_some() {
                    return None;
                }
                Some(match id.name.as_str() {
                    "document" => DOCUMENT,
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
        self.out.reads.push(Read { name, of, at });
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
        if e.operator.is_in()
            && let Expression::StringLiteral(s) = &e.left
            && let Some(name) = s.value.as_str()
        {
            self.read(name, &e.right, s.span.start);
        }
        walk::walk_binary_expression(self, e);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let reference = self.semantic.scoping().get_reference(id.reference_id());
        if reference.symbol_id().is_none() {
            // A global is a member of the window.
            let name = id.name.to_string();
            let of = Some(WINDOW);
            self.out.reads.push(Read {
                name,
                of,
                at: id.span().start,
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

    fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
        self.key(&p.key);
        walk::walk_property_definition(self, p);
    }
}

fn reads(source: &str, module: bool) -> Reads {
    let allocator = Allocator::default();
    let kind = if module {
        SourceType::mjs()
    } else {
        SourceType::cjs()
    };
    let parsed = Parser::new(&allocator, source, kind).parse();
    let built = SemanticBuilder::new().build(&parsed.program);
    let mut walk = Walk {
        out: Reads::default(),
        semantic: &built.semantic,
    };
    walk.visit_program(&parsed.program);
    walk.out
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
    let all: Vec<_> = scripts.iter().map(|s| (s, reads(s.1, s.2))).collect();
    let own: BTreeSet<&String> = all.iter().flat_map(|(_, r)| &r.own).collect();
    let mut seen = BTreeSet::new();
    for ((script, source, _), r) in &all {
        for read in &r.reads {
            let name = read.name.as_str();
            let lacking = table.iter().filter(|(_, member)| *member == name);
            let interfaces: Vec<&str> = match read.of {
                Some(of) => lacking.map(|l| l.0).filter(|c| of.contains(c)).collect(),
                None => lacking.map(|l| l.0).filter(|c| *c != "window").collect(),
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
