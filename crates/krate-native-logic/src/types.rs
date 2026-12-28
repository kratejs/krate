//! Which variables always hold a number, a boolean or a text, and which
//! functions always return one.
//!
//! Everything a variable is ever given is looked at, across the calls of
//! functions that are only called by name. It starts from nothing known and
//! joins until nothing changes. A variable counts only when no read can come
//! before the first thing it is given: it would be `undefined` there.

use crate::analyze::Analysis;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Known {
    /// Nothing was given yet.
    Nothing,
    Num,
    Bool,
    Str,
    Any,
}
use Known::*;

impl Known {
    fn join(self, other: Known) -> Known {
        match (self, other) {
            (Nothing, x) | (x, Nothing) => x,
            (a, b) if a == b => a,
            _ => Any,
        }
    }
}

#[derive(Default)]
pub struct Types {
    vars: HashMap<SymbolId, Known>,
    /// What functions return, by number.
    results: HashMap<usize, Known>,
}

impl Types {
    pub fn var(&self, s: SymbolId) -> Known {
        self.vars.get(&s).copied().unwrap_or(Any)
    }
    pub fn result(&self, f: usize) -> Known {
        self.results.get(&f).copied().unwrap_or(Any)
    }
}

/// How the type of a value follows from others.
enum From {
    Is(Known),
    Var(SymbolId),
    Result(usize),
    Join(Box<From>, Box<From>),
    /// `a + b`
    Sum(Box<From>, Box<From>),
    /// Another operator: a number, unless both may be BigInts.
    Math(Box<From>, Box<From>),
}

/// The first thing that sets a variable.
#[derive(Clone, Copy)]
struct Set {
    /// Where the variable stands in it; that is no read.
    name: u32,
    /// From here on it is set, up to the end of the part of the program that
    /// this is in.
    end: u32,
    part: u32,
}

/// Where a variable is surely set, and everywhere it is named, with the
/// function around.
#[derive(Default)]
struct Uses {
    set: Option<Set>,
    names: Vec<(u32, usize)>,
}

struct Walk<'s> {
    s: &'s Scoping,
    a: &'s Analysis,
    given: Vec<(SymbolId, From)>,
    uses: HashMap<SymbolId, Uses>,
    /// Ends of the parts around, each of which may not run, or not to its end.
    parts: Vec<u32>,
    fns: Vec<usize>,
    /// The parameters of the functions whose calls are all known.
    params: HashMap<usize, Vec<SymbolId>>,
    /// The arguments of each call of those.
    calls: Vec<(usize, Vec<From>)>,
    returns: Vec<(usize, From)>,
    /// A function that a declaration gives to a name and to nothing else.
    named: Option<Span>,
    /// Exported by default, by name.
    outside: HashSet<SymbolId>,
}

/// Whether the end of the block is never reached.
fn returns_always(s: &Statement<'_>) -> bool {
    match s {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(b) => b.body.last().is_some_and(returns_always),
        Statement::IfStatement(i) => {
            returns_always(&i.consequent) && i.alternate.as_ref().is_some_and(returns_always)
        }
        _ => false,
    }
}

impl<'a> Walk<'_> {
    fn part(&mut self, end: u32, f: impl FnOnce(&mut Self)) {
        self.parts.push(end);
        f(self);
        self.parts.pop();
    }

    fn symbol(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        self.s.get_reference(id.reference_id()).symbol_id()
    }

    /// Notes that the variable, named at `name`, is set at `end`.
    fn sets(&mut self, id: SymbolId, name: u32, end: u32, given: From) {
        self.given.push((id, given));
        let part = self.parts.last().copied().unwrap_or(u32::MAX);
        let u = self.uses.entry(id).or_default();
        if u.set.is_none_or(|s| name < s.name) {
            u.set = Some(Set { name, end, part });
        }
    }

    fn returned(&mut self, from: From) {
        let f = self.fns.last().copied().unwrap_or(0);
        self.returns.push((f, from));
    }

    fn unknown(&mut self, ids: impl IntoIterator<Item = SymbolId>) {
        self.given.extend(ids.into_iter().map(|s| (s, From::Is(Any))));
    }

    /// The function a name always has, when it is one.
    fn function(&self, id: &IdentifierReference<'a>) -> Option<usize> {
        let sym = self.a.syms.get(&self.symbol(id)?)?;
        self.a.at.get(&sym.only()?).copied()
    }

    fn of(&self, e: &Expression<'a>) -> From {
        use {BinaryOperator as B, LogicalOperator as L, UnaryOperator as U};
        let join = |a, b| From::Join(Box::new(a), Box::new(b));
        let math = |a, b| From::Math(Box::new(a), Box::new(b));
        match e {
            Expression::NumericLiteral(_) => From::Is(Num),
            Expression::BooleanLiteral(_) => From::Is(Bool),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => From::Is(Str),
            Expression::ParenthesizedExpression(p) => self.of(&p.expression),
            Expression::Identifier(id) => self.symbol(id).map_or(From::Is(Any), From::Var),
            Expression::SequenceExpression(s) => {
                s.expressions.last().map_or(From::Is(Any), |e| self.of(e))
            }
            Expression::ConditionalExpression(c) => {
                join(self.of(&c.consequent), self.of(&c.alternate))
            }
            Expression::LogicalExpression(l) => match l.operator {
                L::And | L::Or | L::Coalesce => join(self.of(&l.left), self.of(&l.right)),
            },
            Expression::UnaryExpression(u) => match u.operator {
                U::Typeof => From::Is(Str),
                U::LogicalNot | U::Delete => From::Is(Bool),
                U::UnaryPlus => From::Is(Num),
                U::UnaryNegation | U::BitwiseNot => {
                    let x = self.of(&u.argument);
                    math(x, From::Is(Nothing))
                }
                U::Void => From::Is(Any),
            },
            Expression::BinaryExpression(b) => match b.operator {
                B::Addition => From::Sum(Box::new(self.of(&b.left)), Box::new(self.of(&b.right))),
                B::ShiftRightZeroFill
                | B::Subtraction
                | B::Multiplication
                | B::Division
                | B::Remainder
                | B::Exponential
                | B::BitwiseOR
                | B::BitwiseXOR
                | B::BitwiseAnd
                | B::ShiftLeft
                | B::ShiftRight => math(self.of(&b.left), self.of(&b.right)),
                _ => From::Is(Bool),
            },
            Expression::AssignmentExpression(a) => match a.operator {
                AssignmentOperator::Assign => self.of(&a.right),
                _ => From::Is(Any),
            },
            // A number or a BigInt, as the variable was.
            Expression::UpdateExpression(u) => match &u.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => match self.symbol(id) {
                    Some(s) => math(From::Var(s), From::Is(Nothing)),
                    None => From::Is(Any),
                },
                _ => From::Is(Any),
            },
            Expression::CallExpression(c) => match &c.callee {
                Expression::Identifier(id) if !c.optional => {
                    self.function(id).map_or(From::Is(Any), From::Result)
                }
                _ => From::Is(Any),
            },
            _ => From::Is(Any),
        }
    }

    /// A function. `falls` says that it may return without a value.
    fn body(
        &mut self,
        span: Span,
        params: &FormalParameters<'a>,
        falls: bool,
        walk: impl FnOnce(&mut Self),
    ) {
        let f = self.a.at.get(&span).copied().unwrap_or(0);
        let named = self.named.take() == Some(span);
        // Every call is by name, so all the arguments are known.
        let mut names = self.a.syms.iter().filter(|s| s.1.given == Some(span));
        let known = named
            && !self.a.fns[f].args
            && names.all(|(id, s)| {
                !s.as_value
                    && s.only().is_some()
                    && !self.outside.contains(id)
                    && !self.a.exports.iter().any(|e| e.1 == *id)
            });
        let mut plain = Vec::new();
        if known {
            plain.extend(params.items.iter().map_while(|p| {
                match (&p.pattern, &p.initializer) {
                    (BindingPattern::BindingIdentifier(id), None) => Some(id.symbol_id()),
                    _ => None,
                }
            }));
        }
        for id in &plain {
            self.uses.entry(*id).or_default().set = Some(Set {
                name: span.start,
                end: span.start,
                part: span.end,
            });
        }
        for p in params.items.iter().skip(plain.len()) {
            let ids = p.pattern.get_binding_identifiers();
            self.unknown(ids.iter().map(|i| i.symbol_id()));
        }
        if let Some(r) = &params.rest {
            let ids = r.rest.argument.get_binding_identifiers();
            self.unknown(ids.iter().map(|i| i.symbol_id()));
        }
        if known {
            self.params.insert(f, plain);
        }
        self.fns.push(f);
        if falls {
            self.returned(From::Is(Any));
        }
        self.part(span.end, |w| {
            w.visit_formal_parameters(params);
            walk(w);
        });
        self.fns.pop();
    }

    fn solve(self) -> Types {
        let mut t = Types::default();
        for (id, u) in &self.uses {
            let known = u.set.is_some_and(|set| {
                let owner = self.a.syms.get(id).map_or(0, |s| s.owner);
                u.names.iter().all(|(at, f)| {
                    let mut outer = *f;
                    while outer != owner && self.a.fns[outer].parent != owner && outer != 0 {
                        outer = self.a.fns[outer].parent;
                    }
                    // A closure that is made before could run before.
                    let made = outer == owner || self.a.fns[outer].made_at >= set.end;
                    *at == set.name || (*at >= set.end && *at < set.part && made)
                })
            });
            t.vars.insert(*id, if known { Nothing } else { Any });
        }
        for f in self.params.keys() {
            t.results.insert(*f, Nothing);
        }
        for (f, _) in &self.returns {
            t.results.insert(*f, Nothing);
        }
        loop {
            let mut changed = false;
            let mut give = |t: &mut Types, id: SymbolId, k: Known| {
                let old = t.var(id);
                let new = old.join(k);
                changed |= new != old;
                t.vars.insert(id, new);
            };
            for (id, from) in &self.given {
                let k = from.known(&t);
                give(&mut t, *id, k);
            }
            for (f, args) in &self.calls {
                for (i, id) in self.params.get(f).into_iter().flatten().enumerate() {
                    let k = args.get(i).map_or(Any, |a| a.known(&t));
                    give(&mut t, *id, k);
                }
            }
            for (f, from) in &self.returns {
                let old = t.result(*f);
                let new = old.join(from.known(&t));
                changed |= new != old;
                t.results.insert(*f, new);
            }
            if !changed {
                break;
            }
        }
        // What nothing is given to is in code that never runs.
        t.vars.retain(|_, k| *k != Nothing && *k != Any);
        t.results.retain(|_, k| *k != Nothing && *k != Any);
        t
    }
}

impl From {
    fn known(&self, t: &Types) -> Known {
        match self {
            From::Is(k) => *k,
            From::Var(s) => t.var(*s),
            From::Result(f) => t.result(*f),
            From::Join(a, b) => a.known(t).join(b.known(t)),
            From::Sum(a, b) => match (a.known(t), b.known(t)) {
                (Str, _) | (_, Str) => Str,
                (Nothing, _) | (_, Nothing) => Nothing,
                (Num, Num) => Num,
                // `true + 1` is a number too.
                (Num | Bool, Num | Bool) => Num,
                _ => Any,
            },
            From::Math(a, b) => match (a.known(t), b.known(t)) {
                // A BigInt with one of these throws.
                (Num | Bool | Str, _) | (_, Num | Bool | Str) => Num,
                (Nothing, Nothing) => Nothing,
                _ => Any,
            },
        }
    }
}

impl<'a> Visit<'a> for Walk<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(s) = self.symbol(id) {
            let f = self.fns.last().copied().unwrap_or(0);
            let names = &mut self.uses.entry(s).or_default().names;
            names.push((id.span.start, f));
        }
    }

    fn visit_function(&mut self, f: &Function<'a>, _: ScopeFlags) {
        if let Some(id) = &f.id {
            self.unknown([id.symbol_id()]);
            if f.r#type == FunctionType::FunctionDeclaration {
                self.named = Some(f.span);
            }
        }
        let last = f.body.as_ref().and_then(|b| b.statements.last());
        let falls = f.r#async || f.generator || !last.is_some_and(returns_always);
        self.body(f.span, &f.params, falls, |w| {
            if let Some(b) = &f.body {
                walk::walk_function_body(w, b);
            }
        });
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        let value = f.get_expression();
        let last = f.body.as_function_body().and_then(|b| b.statements.last());
        let falls = f.r#async || (value.is_none() && !last.is_some_and(returns_always));
        self.body(f.span, &f.params, falls, |w| {
            if let Some(e) = value {
                let from = w.of(e);
                w.returned(from);
            }
            walk::walk_arrow_function_body(w, &f.body);
        });
    }

    fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
        let from = r.argument.as_ref().map_or(From::Is(Any), |e| self.of(e));
        self.returned(from);
        walk::walk_return_statement(self, r);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        match (&d.id, &d.init) {
            (BindingPattern::BindingIdentifier(id), Some(e)) => {
                if let Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) =
                    e
                {
                    self.named = Some(e.span());
                }
                let from = self.of(e);
                self.sets(id.symbol_id(), id.span.start, d.span.end, from);
            }
            // `undefined`, which no read sees when something else comes first.
            (BindingPattern::BindingIdentifier(_), None) => {}
            (p, _) => {
                let ids = p.get_binding_identifiers();
                self.unknown(ids.iter().map(|i| i.symbol_id()));
            }
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_assignment_expression(&mut self, e: &AssignmentExpression<'a>) {
        use AssignmentOperator as O;
        let id = match &e.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.symbol(id).map(|s| (s, id.span.start))
            }
            _ => None,
        };
        let old = |s| Box::new(From::Var(s));
        if let Some((s, name)) = id {
            let new = Box::new(self.of(&e.right));
            match e.operator {
                O::Assign => self.sets(s, name, e.span.end, *new),
                O::Addition => self.given.push((s, From::Sum(old(s), new))),
                O::LogicalAnd | O::LogicalOr | O::LogicalNullish => {
                    self.given.push((s, From::Join(old(s), new)));
                }
                _ => self.given.push((s, From::Math(old(s), new))),
            }
        } else if matches!(
            e.left,
            AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_)
        ) {
            self.pattern(&e.left);
        }
        self.visit_assignment_target(&e.left);
        if matches!(e.operator, O::LogicalAnd | O::LogicalOr | O::LogicalNullish) {
            self.part(e.right.span().end, |w| w.visit_expression(&e.right));
        } else {
            self.visit_expression(&e.right);
        }
    }

    fn visit_update_expression(&mut self, u: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument
            && let Some(s) = self.symbol(id)
        {
            let old = Box::new(From::Var(s));
            self.given
                .push((s, From::Math(old, Box::new(From::Is(Nothing)))));
        }
        walk::walk_update_expression(self, u);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &c.callee
            && let Some(f) = self.function(id)
        {
            // Behind a spread nobody knows.
            let args = c.arguments.iter().map_while(|a| a.as_expression());
            let args = args.map(|e| self.of(e)).collect();
            self.calls.push((f, args));
        }
        walk::walk_call_expression(self, c);
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        self.unknown(c.id.iter().map(|i| i.symbol_id()));
        self.part(c.span.end, |w| walk::walk_class(w, c));
    }

    fn visit_export_default_declaration(&mut self, d: &ExportDefaultDeclaration<'a>) {
        if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration {
            self.outside.extend(f.id.iter().map(|i| i.symbol_id()));
        }
        walk::walk_export_default_declaration(self, d);
    }

    // What may not run, or not to its end.

    fn visit_block_statement(&mut self, b: &BlockStatement<'a>) {
        self.part(b.span.end, |w| walk::walk_block_statement(w, b));
    }

    fn visit_if_statement(&mut self, i: &IfStatement<'a>) {
        self.visit_expression(&i.test);
        self.part(i.consequent.span().end, |w| w.visit_statement(&i.consequent));
        if let Some(a) = &i.alternate {
            self.part(a.span().end, |w| w.visit_statement(a));
        }
    }

    fn visit_for_statement(&mut self, f: &ForStatement<'a>) {
        if let Some(i) = &f.init {
            self.visit_for_statement_init(i);
        }
        self.part(f.span.end, |w| {
            // The body before the update, as it runs.
            if let Some(t) = &f.test {
                w.visit_expression(t);
            }
            if let Some(u) = &f.update {
                w.part(u.span().end, |w| w.visit_expression(u));
            }
            w.part(f.body.span().end, |w| w.visit_statement(&f.body));
        });
    }

    fn visit_for_in_statement(&mut self, f: &ForInStatement<'a>) {
        self.each(&f.left);
        self.part(f.span.end, |w| walk::walk_for_in_statement(w, f));
    }

    fn visit_for_of_statement(&mut self, f: &ForOfStatement<'a>) {
        self.each(&f.left);
        self.part(f.span.end, |w| walk::walk_for_of_statement(w, f));
    }

    fn visit_while_statement(&mut self, l: &WhileStatement<'a>) {
        self.part(l.span.end, |w| walk::walk_while_statement(w, l));
    }

    fn visit_do_while_statement(&mut self, l: &DoWhileStatement<'a>) {
        self.part(l.span.end, |w| walk::walk_do_while_statement(w, l));
    }

    fn visit_labeled_statement(&mut self, l: &LabeledStatement<'a>) {
        self.part(l.span.end, |w| walk::walk_labeled_statement(w, l));
    }

    fn visit_switch_statement(&mut self, s: &SwitchStatement<'a>) {
        self.visit_expression(&s.discriminant);
        self.part(s.span.end, |w| w.visit_switch_cases(&s.cases));
    }

    fn visit_switch_case(&mut self, c: &SwitchCase<'a>) {
        self.part(c.span.end, |w| walk::walk_switch_case(w, c));
    }

    fn visit_try_statement(&mut self, t: &TryStatement<'a>) {
        self.part(t.block.span.end, |w| w.visit_block_statement(&t.block));
        if let Some(h) = &t.handler {
            self.part(h.span.end, |w| w.visit_catch_clause(h));
        }
        if let Some(f) = &t.finalizer {
            self.part(f.span.end, |w| w.visit_block_statement(f));
        }
    }

    fn visit_logical_expression(&mut self, l: &LogicalExpression<'a>) {
        self.visit_expression(&l.left);
        self.part(l.right.span().end, |w| w.visit_expression(&l.right));
    }

    fn visit_conditional_expression(&mut self, c: &ConditionalExpression<'a>) {
        self.visit_expression(&c.test);
        for e in [&c.consequent, &c.alternate] {
            self.part(e.span().end, |w| w.visit_expression(e));
        }
    }

    fn visit_chain_expression(&mut self, c: &ChainExpression<'a>) {
        self.part(c.span.end, |w| walk::walk_chain_expression(w, c));
    }

    fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
        self.part(p.span.end, |w| walk::walk_formal_parameter(w, p));
    }

    fn visit_assignment_pattern(&mut self, p: &AssignmentPattern<'a>) {
        self.part(p.span.end, |w| walk::walk_assignment_pattern(w, p));
    }

    fn visit_assignment_target_with_default(&mut self, p: &AssignmentTargetWithDefault<'a>) {
        self.part(p.span.end, |w| walk::walk_assignment_target_with_default(w, p));
    }
}

impl<'a> Walk<'_> {
    /// All names an assignment pattern writes. What it only reads, as `i` in
    /// `[a[i], b] = ...`, stays what it is.
    fn pattern(&mut self, t: &AssignmentTarget<'a>) {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.unknown(self.symbol(id)),
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                let parts = a.elements.iter();
                let parts = parts.filter_map(|e| e.as_assignment_target_maybe_default());
                parts.for_each(|e| self.pattern_or_default(e));
                a.rest.iter().for_each(|r| self.pattern(&r.target));
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                for p in &o.properties {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                            self.unknown(self.symbol(&p.binding));
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            self.pattern_or_default(&p.binding);
                        }
                    }
                }
                o.rest.iter().for_each(|r| self.pattern(&r.target));
            }
            // A property of something, or a cast around one.
            _ => {}
        }
    }

    fn pattern_or_default(&mut self, t: &AssignmentTargetMaybeDefault<'a>) {
        match t {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                self.pattern(&d.binding);
            }
            t => {
                if let Some(t) = t.as_assignment_target() {
                    self.pattern(t);
                }
            }
        }
    }

    /// The variables of a loop over something.
    fn each(&mut self, left: &ForStatementLeft<'a>) {
        if let ForStatementLeft::VariableDeclaration(d) = left {
            for d in &d.declarations {
                let ids = d.id.get_binding_identifiers();
                self.unknown(ids.iter().map(|i| i.symbol_id()));
            }
        } else if let Some(t) = left.as_assignment_target() {
            self.pattern(t);
        }
    }
}

pub fn infer<'a>(program: &Program<'a>, s: &Scoping, a: &Analysis) -> Types {
    let mut w = Walk {
        s,
        a,
        given: Vec::new(),
        uses: HashMap::new(),
        parts: vec![u32::MAX],
        fns: vec![0],
        params: HashMap::new(),
        calls: Vec::new(),
        returns: Vec::new(),
        named: None,
        outside: HashSet::new(),
    };
    for st in &program.body {
        w.visit_statement(st);
    }
    w.solve()
}
