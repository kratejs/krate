//! `React.lazy` components, as React's static server renderers render them.
//!
//! On first render React calls the loader once and subscribes to the
//! thenable it returns; only a thenable that settles synchronously (inside
//! `then`) resolves during that render. A promise never does: its
//! callbacks run as microtasks, after `renderToStaticMarkup` (and
//! `renderToString`) have finished. So a lazy component that loads with
//! `import()` or any promise suspends, and the nearest `<Suspense>`
//! renders its fallback (the boundary is completed on the client); with
//! no boundary the whole render fails, which the build leaves to the
//! client. A loader that throws or rejects behaves like a render error.
//!
//! The specifier of a pending `import()` is recorded in
//! [`crate::ir::PageIr::lazy_imports`]: a streaming renderer would wait for
//! that module, which needs the bundler (Stage 6).

use std::cell::RefCell;
use std::rc::Rc;

use krate_eval::{Abort, FuncNode, HostCall, HostFunction, Outcome, Value};
use oxc_ast::ast::{Expression, Statement};
use oxc_span::Span;

use super::Lowerer;
use super::host::LazyStatus;
use super::jsx::inner;
use crate::ir::{LazyImport, Node};

/// How a thenable settled while `then` ran.
type Settled<'a> = Rc<RefCell<Option<Result<Value<'a>, ()>>>>;

/// The resolve or reject callback handed to a loader's thenable.
struct Settle<'a> {
    settled: Settled<'a>,
    resolve: bool,
}

impl<'a> HostFunction<'a> for Settle<'a> {
    fn name(&self) -> &str {
        ""
    }

    fn call(
        &self,
        _: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let mut s = self.settled.borrow_mut();
        // The first settlement wins.
        if s.is_none() {
            *s = Some(if self.resolve {
                Ok(args.first().cloned().unwrap_or(Value::Undefined))
            } else {
                Err(())
            });
        }
        Ok(Value::Undefined)
    }
}

/// What a lazy element lowers to.
pub(crate) enum LazyRender<'a> {
    /// The loaded module's default export.
    Component(Value<'a>),
    /// It suspended or threw inside `<Suspense>`, which shows its fallback.
    Suspended,
    /// Nothing: the element suspended or threw, or the build cannot tell
    /// (the reason, for a diagnostic).
    Opaque(Option<&'static str>),
}

impl<'a> Lowerer<'a, '_> {
    /// Renders lazy component `id` at `span`: initializes it on first use
    /// and returns its component, or marks the enclosing `<Suspense>`.
    pub(crate) fn lazy_render(&mut self, id: usize, span: Span) -> LazyRender<'a> {
        let status = self.lazy_status(id);
        match status {
            LazyStatus::Resolved(module) => {
                let m = self.host.borrow().lazies[id].module;
                match self.ev(m).get_property(&module, "default") {
                    Outcome::Value(v) if !v.is_unknown() => LazyRender::Component(v),
                    _ => LazyRender::Opaque(Some("lazy module default is not known")),
                }
            }
            LazyStatus::Pending { source } => {
                let in_suspense = match self.suspense.last_mut() {
                    Some(s) => {
                        *s = true;
                        true
                    }
                    None => false,
                };
                self.lazy_imports.push(LazyImport {
                    source,
                    span,
                    in_suspense,
                });
                if in_suspense {
                    LazyRender::Suspended
                } else {
                    LazyRender::Opaque(Some(
                        "lazy component outside <Suspense>: React's static renderer cannot wait for it",
                    ))
                }
            }
            LazyStatus::Rejected => match self.suspense.last_mut() {
                Some(s) => {
                    *s = true;
                    LazyRender::Suspended
                }
                None => LazyRender::Opaque(None),
            },
            LazyStatus::Unknown | LazyStatus::Uninitialized => {
                LazyRender::Opaque(Some("lazy component loader is not known at build time"))
            }
        }
    }

    fn lazy_status(&mut self, id: usize) -> LazyStatus<'a> {
        let (m, load, status) = {
            let host = self.host.borrow();
            let def = &host.lazies[id];
            (def.module, def.load.clone(), def.status.clone())
        };
        if !matches!(status, LazyStatus::Uninitialized) {
            return status;
        }
        let status = self.init_lazy(m, &load);
        self.host.borrow_mut().lazies[id].status = status.clone();
        status
    }

    /// React's `lazyInitializer`: calls the loader and subscribes.
    fn init_lazy(&mut self, m: usize, load: &Value<'a>) -> LazyStatus<'a> {
        let thenable = match self.ev(m).call_value(load, Value::Undefined, &[]) {
            Outcome::Value(v) if !v.is_unknown() => v,
            Outcome::Threw(_) => return LazyStatus::Rejected,
            // Promises and import() are not evaluated; their shape says
            // they are pending.
            _ => return pending_loader(self.module(m), load),
        };
        let then = match self.ev(m).get_property(&thenable, "then") {
            Outcome::Value(v) if !v.is_unknown() => v,
            Outcome::Threw(_) => return LazyStatus::Rejected,
            _ => return LazyStatus::Unknown,
        };
        if !self.ev(m).is_function(&then) {
            // `thenable.then(..)` throws a TypeError.
            return LazyStatus::Rejected;
        }
        let settled: Settled<'a> = Rc::default();
        let resolve = self.ev(m).host_function(Rc::new(Settle {
            settled: settled.clone(),
            resolve: true,
        }));
        let reject = self.ev(m).host_function(Rc::new(Settle {
            settled: settled.clone(),
            resolve: false,
        }));
        match self.ev(m).call_value(&then, thenable, &[resolve, reject]) {
            Outcome::Value(_) => {}
            Outcome::Threw(_) => return LazyStatus::Rejected,
            Outcome::Declined(_) => return LazyStatus::Unknown,
        }
        let s = settled.borrow_mut().take();
        match s {
            Some(Ok(module)) => LazyStatus::Resolved(module),
            Some(Err(())) => LazyStatus::Rejected,
            None => LazyStatus::Pending { source: None },
        }
    }

    /// Lowers a lazy element whose component is not rendered.
    pub(crate) fn lazy_opaque(
        &mut self,
        reason: Option<&'static str>,
        span: Span,
        out: &mut Vec<Node<'a>>,
    ) {
        if let Some(r) = reason {
            self.unsupported(span, r);
        }
        self.opaque_child(None, span, out);
    }
}

/// Whether a loader the evaluator could not run returns a promise: it is
/// `async`, or returns `import(..)`, `new Promise(..)`, `Promise.x(..)` or
/// `x.then(..)`/`.catch(..)`/`.finally(..)`. A promise is still pending
/// when React's static render ends.
fn pending_loader<'a>(module: &crate::Module<'a>, load: &Value<'a>) -> LazyStatus<'a> {
    let Some(node) = load.as_object().and_then(|o| o.function_node()) else {
        return LazyStatus::Unknown;
    };
    let f = match node {
        FuncNode::Arrow(a) => crate::analysis::FunctionRef::Arrow(a),
        FuncNode::Function(f) => crate::analysis::FunctionRef::Function(f),
        FuncNode::Class(_) => return LazyStatus::Unknown,
    };
    let is_async = f.is_async();
    let ret = f
        .expression_body()
        .or_else(|| f.body().and_then(|b| last_return(&b.statements)));
    if is_async {
        return LazyStatus::Pending { source: None };
    }
    let Some(ret) = ret else {
        return LazyStatus::Unknown;
    };
    let scoping = module.semantic.scoping();
    let is_global_promise = |e: &Expression<'a>| match inner(e) {
        Expression::Identifier(id) => {
            id.name == "Promise"
                && id
                    .reference_id
                    .get()
                    .is_none_or(|r| scoping.get_reference(r).symbol_id().is_none())
        }
        _ => false,
    };
    match inner(ret) {
        Expression::ImportExpression(i) => LazyStatus::Pending {
            source: match &i.source {
                Expression::StringLiteral(s) => s.value.as_str(),
                _ => None,
            },
        },
        Expression::NewExpression(n) if is_global_promise(&n.callee) => {
            LazyStatus::Pending { source: None }
        }
        Expression::CallExpression(c) => match c.callee.as_member_expression() {
            Some(mem)
                if is_global_promise(mem.object())
                    || matches!(
                        mem.static_property_name().and_then(|n| n.as_str()),
                        Some("then" | "catch" | "finally")
                    ) =>
            {
                LazyStatus::Pending { source: None }
            }
            _ => LazyStatus::Unknown,
        },
        _ => LazyStatus::Unknown,
    }
}

fn last_return<'b, 'a>(stmts: &'b [Statement<'a>]) -> Option<&'b Expression<'a>> {
    match stmts.last() {
        Some(Statement::ReturnStatement(r)) => r.argument.as_ref(),
        _ => None,
    }
}
