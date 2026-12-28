//! Hook calls inside an expression: `useContext(Ctx) ?? fallback`,
//! `return useState(0)`, `const useCart = () => useContext(Cart)`.
//!
//! A hook runs once, in the component's setup, and what it returns is read
//! through a getter. A call that is not a declaration of its own is lifted
//! into one before the statement it is in, in the order the calls run, and
//! read where it stood.

use oxc_allocator::TakeIn;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_syntax::scope::ScopeFlags;

use super::api::Api;
use super::lower::Lower;

/// How a lifted call is read.
enum Read {
    /// `x()`: the value of this render.
    Getter,
    /// `x`: the same for the component's life (a ref).
    Value,
    /// An effect returns nothing.
    Nothing,
}

impl<'a> Lower<'a, '_> {
    /// How the result of a hook call is read; None for another call.
    fn hook_read(&self, c: &CallExpression<'a>) -> Option<Read> {
        let Some(api) = self.imports.api_of(self.scoping, &c.callee) else {
            let read = self.is_custom_hook_callee(&c.callee) || self.context_use(c).is_some();
            return read.then_some(Read::Getter);
        };
        Some(match api {
            Api::UseEffect
            | Api::UseLayoutEffect
            | Api::UseInsertionEffect
            | Api::UseImperativeHandle
            | Api::UseDebugValue => Read::Nothing,
            Api::UseRef | Api::UseEffectEvent => Read::Value,
            Api::UseCallback if c.arguments.len() < 2 => Read::Value,
            Api::UseDeferredValue
                if !c
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .is_some_and(|a| self.is_dynamic(a)) =>
            {
                Read::Value
            }
            // Lowered where it stands.
            Api::UseId => return None,
            api if api.is_hook() => Read::Getter,
            _ => return None,
        })
    }

    /// Whether a call is `Ctx.use()` or `Ctx.useContext()`: Some(true) of a
    /// context, Some(false) of an import that may be one.
    pub(super) fn context_use(&self, c: &CallExpression<'a>) -> Option<bool> {
        let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else {
            return None;
        };
        let Expression::Identifier(id) = m.object.without_parentheses() else {
            return None;
        };
        let method = m.property.name.as_str();
        if !c.arguments.is_empty() || !matches!(method, "use" | "useContext") {
            return None;
        }
        let sym = self.symbol_of(id);
        match self.context_of(sym) {
            Some(true) => Some(true),
            None if method == "useContext"
                || sym.is_some_and(|s| {
                    self.scoping
                        .symbol_flags(s)
                        .contains(oxc_syntax::symbol::SymbolFlags::Import)
                }) =>
            {
                Some(false)
            }
            _ => None,
        }
    }

    /// Whether an expression calls a hook when it is evaluated.
    fn calls_hook(&self, visit: impl FnOnce(&mut Finder<'_, 'a, '_>)) -> bool {
        let mut f = Finder {
            lw: self,
            found: false,
        };
        visit(&mut f);
        f.found
    }

    /// Whether a statement calls a hook when it runs.
    pub(super) fn statement_calls_hook(&self, s: &Statement<'a>) -> bool {
        self.calls_hook(|f| f.visit_statement(s))
    }

    /// Lifts the hook calls inside an initializer or a statement's
    /// expression. A call that is the whole expression stays: the
    /// declaration it is in is lowered as one.
    pub(super) fn lift_arguments(&mut self, e: &mut Expression<'a>, out: &mut Vec<Statement<'a>>) {
        if !self.calls_hook(|f| f.visit_expression(e)) {
            return;
        }
        let mut lift = Lift { lw: self, out };
        match e.without_parentheses_mut() {
            Expression::CallExpression(c) if lift.lw.hook_read(c).is_some() => {
                walk_mut::walk_call_expression(&mut lift, c);
            }
            e => lift.visit_expression(e),
        }
    }

    /// Lifts every hook call of a statement.
    pub(super) fn lift_statement(&mut self, s: &mut Statement<'a>, out: &mut Vec<Statement<'a>>) {
        if self.statement_calls_hook(s) {
            Lift { lw: self, out }.visit_statement(s);
        }
    }
}

struct Finder<'l, 'a, 's> {
    lw: &'l Lower<'a, 's>,
    found: bool,
}

impl<'a> Visit<'a> for Finder<'_, 'a, '_> {
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        self.found |= self.lw.hook_read(c).is_some();
        walk::walk_call_expression(self, c);
    }
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
}

struct Lift<'l, 'a, 's> {
    lw: &'l mut Lower<'a, 's>,
    out: &'l mut Vec<Statement<'a>>,
}

impl<'a> VisitMut<'a> for Lift<'_, 'a, '_> {
    fn visit_expression(&mut self, e: &mut Expression<'a>) {
        // The arguments run first.
        walk_mut::walk_expression(self, e);
        let Expression::CallExpression(c) = &*e else {
            return;
        };
        let Some(read) = self.lw.hook_read(c) else {
            return;
        };
        let mut call = e.take_in(&self.lw.g);
        if let Read::Nothing = read {
            self.out
                .extend(self.lw.hook_statement(&mut call).unwrap_or_default());
            *e = self.lw.g.undefined();
            return;
        }
        let name = self.lw.fresh("hook");
        let pat = self.lw.g.binding(name.as_str());
        let Some(setup) = self.lw.hook_declarator(&pat, &mut call) else {
            *e = call;
            return;
        };
        self.out.extend(setup);
        *e = self.lw.g.id(name.as_str());
        if let Read::Getter = read {
            self.lw.lifted.insert(name);
            *e = self.lw.g.call(e.take_in(&self.lw.g), vec![]);
        }
    }
    fn visit_function(&mut self, _: &mut Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &mut ArrowFunctionExpression<'a>) {}
    fn visit_class(&mut self, _: &mut Class<'a>) {}
}
