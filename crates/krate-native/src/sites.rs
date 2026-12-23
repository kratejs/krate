//! The functions of a module: which mark each has, and what it is.

use std::collections::HashMap;

use krate_frontend::graph::directives::{body_directive_tier, body_is_use_server};
use krate_jseval::tiers::TierScan;
use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, ConditionalExpression, Declaration,
    ExportDefaultDeclarationKind, Expression, Function, FunctionBody, JSXElement, JSXFragment,
    LogicalExpression, MethodDefinition, Program, ReturnStatement, Statement, VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::Span;
use oxc_syntax::scope::{ScopeFlags, ScopeId};

#[derive(Clone, Copy)]
pub enum Fun<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

impl<'a> Fun<'a> {
    /// The body between braces.
    pub fn block(self) -> Option<&'a FunctionBody<'a>> {
        match self {
            Self::Function(f) => f.body.as_deref(),
            Self::Arrow(f) => match &f.body {
                ArrowFunctionBody::FunctionBody(body) => Some(body),
                _ => None,
            },
        }
    }

    pub fn is_async(self) -> bool {
        match self {
            Self::Function(f) => f.r#async,
            Self::Arrow(f) => f.r#async,
        }
    }

    pub fn span(self) -> Span {
        match self {
            Self::Function(f) => f.span,
            Self::Arrow(f) => f.span,
        }
    }

    pub fn scope(self) -> Option<ScopeId> {
        match self {
            Self::Function(f) => f.scope_id.get(),
            Self::Arrow(f) => f.scope_id.get(),
        }
    }
}

/// A function declaration, or a function that a name is bound to.
pub struct Site<'a> {
    /// Empty for one that has none, `default` for such a default export.
    pub name: String,
    pub fun: Fun<'a>,
    /// Where messages point.
    pub at: u32,
    /// The whole declaration, with its decorator and `export`.
    pub range: Span,
    /// Declared by the module and not inside of a function.
    pub top: bool,
    pub exported: bool,
    /// The name of its decorator, without the `@`.
    pub decorator: String,
}

impl Site<'_> {
    /// The mark in the first statement of the body: `host`, `build` or a tier.
    pub fn body_mark(&self) -> &'static str {
        let Some(body) = self.fun.block() else {
            return "";
        };
        let first = body
            .directives
            .first()
            .and_then(|d| d.expression.value.as_str());
        match first.map(str::trim) {
            Some("@host") => "host",
            Some("@build") => "build",
            _ => body_directive_tier(body),
        }
    }

    /// The mark that counts: a decorator comes before the body.
    pub fn mark(&self) -> &str {
        if self.decorator.is_empty() {
            self.body_mark()
        } else {
            &self.decorator
        }
    }

    pub fn is_host(&self) -> bool {
        is_host_mark(self.mark())
    }

    pub fn is_action(&self) -> bool {
        self.fun.block().is_some_and(body_is_use_server)
    }

    /// Whether it renders: it returns JSX, or it has the name of a component
    /// and JSX anywhere.
    pub fn is_component(&self) -> bool {
        let mut seen = Rendering::default();
        match self.fun {
            Fun::Function(f) => {
                if let Some(body) = &f.body {
                    seen.visit_function_body(body);
                }
            }
            Fun::Arrow(f) => {
                if let Some(e) = f.body.as_expression() {
                    seen.returns |= is_jsx(e);
                }
                seen.visit_arrow_function_body(&f.body);
            }
        }
        seen.returns || seen.any && self.name.starts_with(char::is_uppercase)
    }
}

pub fn is_host_mark(mark: &str) -> bool {
    matches!(mark, "host" | "build")
}

pub fn is_jsx(e: &Expression<'_>) -> bool {
    match e {
        Expression::JSXElement(_) | Expression::JSXFragment(_) => true,
        Expression::ConditionalExpression(c) => {
            let ConditionalExpression {
                consequent,
                alternate,
                ..
            } = &**c;
            is_jsx(consequent) || is_jsx(alternate)
        }
        Expression::LogicalExpression(l) => {
            let LogicalExpression { left, right, .. } = &**l;
            is_jsx(left) || is_jsx(right)
        }
        Expression::ParenthesizedExpression(p) => is_jsx(&p.expression),
        _ => false,
    }
}

#[derive(Default)]
struct Rendering {
    /// JSX in a `return` of the function itself.
    returns: bool,
    any: bool,
    depth: u32,
}

impl<'a> Visit<'a> for Rendering {
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, f, flags);
        self.depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, f);
        self.depth -= 1;
    }

    fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
        self.returns |= self.depth == 0 && r.argument.as_ref().is_some_and(is_jsx);
        walk::walk_return_statement(self, r);
    }

    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
        self.any = true;
    }

    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
        self.any = true;
    }
}

/// What a top-level declaration tells about its function.
struct Top {
    name: String,
    at: u32,
    range: Span,
    exported: bool,
    is_default: bool,
}

struct Tops(HashMap<u32, Top>);

impl Tops {
    fn of(program: &Program<'_>, tiers: Option<&TierScan>) -> Self {
        let mut all = Self(HashMap::new());
        for statement in &program.body {
            all.statement(statement);
        }
        // `function a() {} export { a }`.
        for statement in &program.body {
            if let Statement::ExportNamedDeclaration(list) = statement {
                for s in &list.specifiers {
                    let local = s.local.name();
                    for top in all.0.values_mut().filter(|t| *t.name == *local) {
                        top.exported = true;
                    }
                }
            }
        }
        for mark in tiers.iter().flat_map(|t| &t.marks) {
            let after = |t: &&mut Top| t.range.start as usize >= mark.end;
            let next = all.0.values_mut().filter(after);
            if let Some(top) = next.min_by_key(|t| t.range.start) {
                top.range.start = mark.start as u32;
            }
        }
        all
    }

    fn function(&mut self, f: &Function<'_>, range: Span, exported: bool, is_default: bool) {
        let name = f.id.as_ref().map_or("default", |id| &*id.name).to_owned();
        self.0.insert(
            f.span.start,
            Top {
                name,
                at: f.span.start,
                range,
                exported,
                is_default,
            },
        );
    }

    fn variables(&mut self, v: &VariableDeclaration<'_>, range: Span, exported: bool) {
        for d in &v.declarations {
            let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else {
                continue;
            };
            if let Some(start) = function_start(init) {
                let alone = v.declarations.len() == 1;
                self.0.insert(
                    start,
                    Top {
                        name: id.name.to_string(),
                        at: v.span.start,
                        range: if alone { range } else { d.span },
                        exported,
                        is_default: false,
                    },
                );
            }
        }
    }

    fn statement(&mut self, statement: &Statement<'_>) {
        match statement {
            Statement::FunctionDeclaration(f) => self.function(f, f.span, false, false),
            Statement::VariableDeclaration(v) => self.variables(v, v.span, false),
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => self.function(f, e.span, true, false),
                Declaration::VariableDeclaration(v) => self.variables(v, e.span, true),
                _ => {}
            },
            Statement::ExportDefaultDeclaration(e) => {
                if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &e.declaration {
                    self.function(f, e.span, true, true);
                } else if let Some(start) = e.declaration.as_expression().and_then(function_start) {
                    self.0.insert(
                        start,
                        Top {
                            name: "default".into(),
                            at: e.span.start,
                            range: e.span,
                            exported: true,
                            is_default: true,
                        },
                    );
                }
            }
            _ => {}
        }
    }
}

/// Where the function begins that an expression is.
fn function_start(e: &Expression<'_>) -> Option<u32> {
    match e.get_inner_expression() {
        Expression::ArrowFunctionExpression(f) => Some(f.span.start),
        Expression::FunctionExpression(f) => Some(f.span.start),
        _ => None,
    }
}

struct Collector<'a, 's> {
    out: Vec<Site<'a>>,
    tops: HashMap<u32, Top>,
    tiers: Option<&'s TierScan>,
    /// The name and range of a function bound inside of another.
    bound: HashMap<u32, (String, Span)>,
}

/// Every function of a module, outer ones first.
pub fn collect<'a>(program: &Program<'a>, tiers: Option<&TierScan>) -> Vec<Site<'a>> {
    let mut all = Collector {
        out: Vec::new(),
        tops: Tops::of(program, tiers).0,
        tiers,
        bound: HashMap::new(),
    };
    all.visit_program(program);
    all.out
}

impl<'a> Collector<'a, '_> {
    fn add(&mut self, fun: Fun<'a>) {
        let span = fun.span();
        if let Some(top) = self.tops.remove(&span.start) {
            let marks = self.tiers.map_or(&[][..], |t| &t.marks);
            let own = marks.iter().find(|m| {
                m.name == top.name || top.is_default && m.is_default && m.name.is_empty()
            });
            self.out.push(Site {
                name: top.name,
                fun,
                at: top.at,
                range: top.range,
                top: true,
                exported: top.exported,
                decorator: own.map(|m| m.tier.clone()).unwrap_or_default(),
            });
            return;
        }
        let (name, range) = self.bound.remove(&span.start).unwrap_or_else(|| {
            let name = match fun {
                Fun::Function(f) => f.id.as_ref().map(|id| id.name.to_string()),
                Fun::Arrow(_) => None,
            };
            (name.unwrap_or_default(), span)
        });
        self.out.push(Site {
            name,
            fun,
            at: span.start,
            range,
            top: false,
            exported: false,
            decorator: String::new(),
        });
    }
}

impl<'a> Visit<'a> for Collector<'a, '_> {
    fn visit_variable_declaration(&mut self, v: &VariableDeclaration<'a>) {
        for d in &v.declarations {
            if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init)
                && let Some(start) = function_start(init)
            {
                let alone = v.declarations.len() == 1;
                let range = if alone { v.span } else { d.span };
                self.bound.insert(start, (id.name.to_string(), range));
            }
        }
        walk::walk_variable_declaration(self, v);
    }

    // A method cannot move out of its class.
    fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
        walk::walk_function(self, &m.value, ScopeFlags::Function);
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        self.add(Fun::Function(self.alloc(f)));
        walk::walk_function(self, f, flags);
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.add(Fun::Arrow(self.alloc(f)));
        walk::walk_arrow_function_expression(self, f);
    }
}
