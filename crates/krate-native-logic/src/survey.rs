//! Counts the JavaScript features, globals and members scripts use.

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::SourceType;
use oxc_syntax::scope::ScopeFlags;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
pub struct Uses {
    pub bytes: usize,
    pub nodes: usize,
    pub features: BTreeMap<String, usize>,
    pub globals: BTreeMap<String, usize>,
    pub members: BTreeMap<String, usize>,
    pub imports: BTreeSet<String>,
    pub dynamic: BTreeSet<String>,
    pub errors: Vec<String>,
}

struct Survey<'s, 'a> {
    uses: Uses,
    semantic: &'s Semantic<'a>,
    source: &'a str,
    /// Inside the block of this many `try` statements that catch.
    caught: u32,
}

impl Survey<'_, '_> {
    fn add(&mut self, name: &str) {
        *self.uses.features.entry(name.to_string()).or_default() += 1;
    }

    /// Uses of `Function` that do the same where it only makes the function
    /// that returns the global object: that one, and the probe for whether
    /// text can be made into code, where a `catch` takes the answer.
    fn harmless(&self, arguments: &[Argument<'_>]) -> bool {
        let text = |a: &Argument<'_>| match a {
            Argument::StringLiteral(s) => s.value.as_str().map(str::to_string),
            Argument::TemplateLiteral(t) if t.expressions.is_empty() => {
                t.quasis.first().map(|q| q.value.raw.to_string())
            }
            _ => None,
        };
        match arguments {
            [] => self.caught > 0,
            [a] => text(a).is_some_and(|t| {
                t.trim().trim_end_matches(';') == "return this" || (t.is_empty() && self.caught > 0)
            }),
            _ => false,
        }
    }

    fn regex(&mut self, pattern: &str, flags: &str) {
        self.add("regex literal");
        for (what, name) in [
            ("(?=", "regex lookahead"),
            ("(?!", "regex lookahead"),
            ("(?<=", "regex lookbehind"),
            ("(?<!", "regex lookbehind"),
            ("\\p{", "regex unicode property"),
            ("\\P{", "regex unicode property"),
        ] {
            if pattern.contains(what) {
                self.add(name);
            }
        }
        if pattern
            .match_indices("(?<")
            .any(|(i, _)| !matches!(pattern.as_bytes().get(i + 3), Some(b'=' | b'!')))
        {
            self.add("regex named group");
        }
        let bytes = pattern.as_bytes();
        if (1..bytes.len()).any(|i| {
            bytes[i - 1] == b'\\'
                && (b'1'..=b'9').contains(&bytes[i])
                && (i < 2 || bytes[i - 2] != b'\\')
        }) {
            self.add("regex backreference");
        }
        for f in flags.chars() {
            self.add(&format!("regex flag {f}"));
        }
    }
}

impl<'a> Visit<'a> for Survey<'_, 'a> {
    fn enter_node(&mut self, _: AstKind<'a>) {
        self.uses.nodes += 1;
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        match (f.r#async, f.generator) {
            (true, true) => self.add("async generator"),
            (true, false) => self.add("async function"),
            (false, true) => self.add("generator"),
            _ => self.add("function"),
        }
        walk::walk_function(self, f, flags);
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.add(if f.r#async { "async arrow" } else { "arrow" });
        walk::walk_arrow_function_expression(self, f);
    }

    fn visit_object_method_property(&mut self, p: &ObjectMethodProperty<'a>) {
        match p.kind {
            ObjectMethodKind::Get => self.add("object getter"),
            ObjectMethodKind::Set => self.add("object setter"),
            ObjectMethodKind::Method => self.add("object method"),
        }
        walk::walk_object_method_property(self, p);
    }

    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        if p.key.static_name().as_ref().and_then(|n| n.as_str()) == Some("__proto__") {
            self.add("__proto__ key");
        }
        walk::walk_object_property(self, p);
    }

    fn visit_spread_element(&mut self, e: &SpreadElement<'a>) {
        self.add("spread");
        walk::walk_spread_element(self, e);
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        self.add("class");
        if let Some(s) = &c.heritage {
            self.add("class extends");
            if let Expression::Identifier(id) = &s.expression
                && self
                    .semantic
                    .scoping()
                    .get_reference(id.reference_id())
                    .symbol_id()
                    .is_none()
                {
                    self.add(&format!("extends builtin {}", id.name));
                }
        }
        walk::walk_class(self, c);
    }

    fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
        match m.kind {
            MethodDefinitionKind::Get => self.add("class getter"),
            MethodDefinitionKind::Set => self.add("class setter"),
            _ => {}
        }
        walk::walk_method_definition(self, m);
    }

    fn visit_private_identifier(&mut self, p: &PrivateIdentifier<'a>) {
        self.add("private name");
        walk::walk_private_identifier(self, p);
    }

    fn visit_static_block(&mut self, b: &StaticBlock<'a>) {
        self.add("static block");
        walk::walk_static_block(self, b);
    }

    fn visit_tagged_template_expression(&mut self, t: &TaggedTemplateExpression<'a>) {
        self.add("tagged template");
        walk::walk_tagged_template_expression(self, t);
    }

    fn visit_labeled_statement(&mut self, s: &LabeledStatement<'a>) {
        self.add("label");
        walk::walk_labeled_statement(self, s);
    }

    fn visit_with_statement(&mut self, s: &WithStatement<'a>) {
        self.add("with");
        walk::walk_with_statement(self, s);
    }

    fn visit_await_expression(&mut self, e: &AwaitExpression<'a>) {
        self.add("await");
        walk::walk_await_expression(self, e);
    }

    fn visit_yield_expression(&mut self, e: &YieldExpression<'a>) {
        self.add(if e.delegate { "yield*" } else { "yield" });
        walk::walk_yield_expression(self, e);
    }

    fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
        self.add(if s.r#await { "for await" } else { "for of" });
        walk::walk_for_of_statement(self, s);
    }

    fn visit_for_in_statement(&mut self, s: &ForInStatement<'a>) {
        self.add("for in");
        walk::walk_for_in_statement(self, s);
    }

    fn visit_switch_statement(&mut self, s: &SwitchStatement<'a>) {
        self.add("switch");
        walk::walk_switch_statement(self, s);
    }

    fn visit_try_statement(&mut self, s: &TryStatement<'a>) {
        self.add(if s.finalizer.is_some() {
            "try finally"
        } else {
            "try catch"
        });
        self.caught += u32::from(s.handler.is_some());
        self.visit_block_statement(&s.block);
        self.caught -= u32::from(s.handler.is_some());
        if let Some(handler) = &s.handler {
            self.visit_catch_clause(handler);
        }
        if let Some(finalizer) = &s.finalizer {
            self.visit_block_statement(finalizer);
        }
    }

    fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
        if e.operator == UnaryOperator::Delete {
            self.add("delete");
        }
        walk::walk_unary_expression(self, e);
    }

    fn visit_big_int_literal(&mut self, _: &BigIntLiteral<'a>) {
        self.add("BigInt literal");
    }

    fn visit_reg_exp_literal(&mut self, r: &RegExpLiteral<'a>) {
        let text = r.span.source_text(self.source);
        let end = text.rfind('/').unwrap_or(0).max(1);
        let (pattern, flags) = (text[1..end].to_string(), text[end + 1..].to_string());
        self.regex(&pattern, &flags);
    }

    fn visit_import_expression(&mut self, e: &ImportExpression<'a>) {
        match &e.source {
            Expression::StringLiteral(s) => {
                self.add("import() of a literal");
                self.uses.dynamic.insert(s.value.display().to_string());
            }
            Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                self.add("import() of a literal");
                if let Some(s) = t.quasis.first().and_then(|q| q.value.cooked.as_ref()) {
                    self.uses.dynamic.insert(s.display().to_string());
                }
            }
            _ => self.add("import() of a value"),
        }
        walk::walk_import_expression(self, e);
    }

    fn visit_import_declaration(&mut self, d: &ImportDeclaration<'a>) {
        self.uses
            .imports
            .insert(d.source.value.display().to_string());
        walk::walk_import_declaration(self, d);
    }

    fn visit_export_all_declaration(&mut self, d: &ExportAllDeclaration<'a>) {
        self.uses
            .imports
            .insert(d.source.value.display().to_string());
        walk::walk_export_all_declaration(self, d);
    }

    fn visit_import_meta(&mut self, _: &ImportMeta) {
        self.add("import.meta");
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.add("new.target");
    }

    fn visit_export_from_declaration(&mut self, d: &ExportFromDeclaration<'a>) {
        self.uses
            .imports
            .insert(d.source.value.display().to_string());
        walk::walk_export_from_declaration(self, d);
    }

    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        let name = m.property.name.as_str();
        *self.uses.members.entry(name.to_string()).or_default() += 1;
        if name == "prototype" {
            self.add(".prototype");
        }
        if name == "__proto__" {
            self.add(".__proto__");
        }
        walk::walk_static_member_expression(self, m);
    }

    fn visit_assignment_expression(&mut self, e: &AssignmentExpression<'a>) {
        if let AssignmentTarget::StaticMemberExpression(m) = &e.left {
            let on_proto = matches!(&m.object, Expression::StaticMemberExpression(o) if o.property.name == "prototype");
            if on_proto || m.property.name == "prototype" || m.property.name == "__proto__" {
                self.add("prototype write");
            }
        }
        walk::walk_assignment_expression(self, e);
    }

    fn visit_new_expression(&mut self, e: &NewExpression<'a>) {
        if let Expression::Identifier(id) = &e.callee
            && matches!(
                id.name.as_str(),
                "Function" | "RegExp" | "Proxy" | "WeakRef"
            )
            && !(id.name == "Function" && self.harmless(&e.arguments)) {
                self.add(&format!("new {}", id.name));
            }
        walk::walk_new_expression(self, e);
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if e.optional {
            self.add("optional call");
        }
        match &e.callee {
            Expression::Identifier(id) if matches!(id.name.as_str(), "eval" | "Function") => {
                let free = self
                    .semantic
                    .scoping()
                    .get_reference(id.reference_id())
                    .symbol_id()
                    .is_none();
                if free && !(id.name == "Function" && self.harmless(&e.arguments)) {
                    self.add(&format!("{}()", id.name));
                }
            }
            Expression::StaticMemberExpression(m) => {
                if let Expression::Identifier(o) = &m.object
                    && matches!(o.name.as_str(), "Reflect" | "Object" | "Symbol") {
                        self.add(&format!("{}.{}", o.name, m.property.name));
                    }
            }
            _ => {}
        }
        walk::walk_call_expression(self, e);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self
            .semantic
            .scoping()
            .get_reference(id.reference_id())
            .symbol_id()
            .is_none()
        {
            let name = id.name.as_str();
            if name == "arguments" {
                self.add("arguments");
            } else {
                *self.uses.globals.entry(name.to_string()).or_default() += 1;
            }
        }
    }
}

pub fn survey(source: &str, module: bool) -> Uses {
    let allocator = Allocator::default();
    let kind = if module {
        SourceType::mjs()
    } else {
        SourceType::cjs()
    };
    let parsed = oxc_parser::Parser::new(&allocator, source, kind).parse();
    let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
    let mut s = Survey {
        uses: Uses {
            bytes: source.len(),
            errors: parsed.diagnostics.iter().map(|e| e.to_string()).collect(),
            ..Uses::default()
        },
        semantic: &semantic,
        source,
        caught: 0,
    };
    s.visit_program(&parsed.program);
    s.uses
}
