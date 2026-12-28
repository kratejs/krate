//! Which values a binding or expression reads reactively.
//!
//! The analysis is a summary per symbol, computed on demand through
//! `oxc_semantic`: a binding's dependencies are those of its initializer
//! and of every value assigned to it; a function's are those of everything
//! its body reads. Reactive sources are state hook calls (identified by
//! their call span, so each call site is a separate source), `useContext`
//! calls and component props. Shadowing needs no handling: every read goes
//! through its reference's symbol.
//!
//! The result is abstract. Lowering turns it into concrete cells for one
//! component instance (see `lower`).

use std::cell::RefCell;
use std::rc::Rc;

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Semantic;
use oxc_span::Span;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use super::api::{Api, Imports};
use super::components::{ComponentId, Components, FunctionRef};

/// One abstract reactive source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DepAtom<'a> {
    /// The value of a state hook or `useContext` call.
    Hook(Span),
    /// A prop of a component (None: any prop).
    Prop {
        component: ComponentId,
        name: Option<&'a str>,
    },
}

/// Per-module dependency summaries, memoized per symbol.
#[derive(Debug, Default)]
pub struct Reactivity<'a> {
    memo: RefCell<FxHashMap<SymbolId, Rc<[DepAtom<'a>]>>>,
}

/// What the analysis reads.
#[derive(Clone, Copy)]
pub struct Cx<'s, 'a> {
    pub semantic: &'s Semantic<'a>,
    pub imports: &'s Imports<'a>,
    pub components: &'s Components<'a>,
    pub reactivity: &'s Reactivity<'a>,
}

/// How a binding relates to a component's props parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PropBinding<'a> {
    pub component: ComponentId,
    /// The top-level prop it destructures (None: the whole props object or
    /// a rest element).
    pub name: Option<&'a str>,
}

impl<'s, 'a> Cx<'s, 'a> {
    /// The abstract dependencies of an expression, sorted and unique.
    pub fn expr_deps(&self, e: &Expression<'a>) -> Vec<DepAtom<'a>> {
        let mut c = Collector {
            cx: *self,
            out: Vec::new(),
        };
        c.visit_expression(e);
        finish(c.out)
    }

    /// The abstract dependencies of a JSX attribute value or child.
    pub fn jsx_child_deps(&self, child: &JSXChild<'a>) -> Vec<DepAtom<'a>> {
        let mut c = Collector {
            cx: *self,
            out: Vec::new(),
        };
        c.visit_jsx_child(child);
        finish(c.out)
    }

    /// The abstract dependencies of a symbol's value.
    pub fn symbol_deps(&self, sym: SymbolId) -> Rc<[DepAtom<'a>]> {
        if let Some(d) = self.reactivity.memo.borrow().get(&sym) {
            return d.clone();
        }
        // A cycle (a recursive function) reads as no dependencies.
        self.reactivity
            .memo
            .borrow_mut()
            .insert(sym, Rc::from(Vec::new()));
        let deps: Rc<[DepAtom<'a>]> = Rc::from(finish(self.compute(sym)));
        self.reactivity.memo.borrow_mut().insert(sym, deps.clone());
        deps
    }

    fn compute(&self, sym: SymbolId) -> Vec<DepAtom<'a>> {
        let nodes = self.semantic.nodes();
        let scoping = self.semantic.scoping();
        let decl_id = scoping.symbol_declaration(sym);
        let mut out = Vec::new();
        match nodes.kind(decl_id) {
            AstKind::VariableDeclarator(d) => {
                if let Some(init) = &d.init
                    && !self.is_setter(d, sym)
                {
                    out.extend(self.expr_deps(init));
                }
            }
            AstKind::Function(f) => {
                if let Some(body) = &f.body {
                    let mut c = Collector {
                        cx: *self,
                        out: Vec::new(),
                    };
                    c.visit_function_body(body);
                    out.extend(c.out);
                }
            }
            AstKind::FormalParameter(_) => {
                if let Some(p) = self.prop_binding(sym) {
                    out.push(DepAtom::Prop {
                        component: p.component,
                        name: p.name,
                    });
                }
            }
            _ => {}
        }
        // Values assigned later.
        for r in scoping.get_resolved_references(sym) {
            if !r.is_write() {
                continue;
            }
            for anc in nodes.ancestors(r.node_id()).skip(1).take(4) {
                if let AstKind::AssignmentExpression(a) = anc.kind() {
                    out.extend(self.expr_deps(&a.right));
                    break;
                }
            }
        }
        out
    }

    /// Whether `sym` is the setter (or dispatch) a state hook returns:
    /// `const [value, setValue] = useState(..)`.
    fn is_setter(&self, d: &VariableDeclarator<'a>, sym: SymbolId) -> bool {
        let (BindingPattern::ArrayPattern(p), Some(init)) = (&d.id, &d.init) else {
            return false;
        };
        let Expression::CallExpression(c) = init.without_parentheses() else {
            return false;
        };
        let Some(api) = self.imports.api_of(self.semantic.scoping(), &c.callee) else {
            return false;
        };
        if !(api.is_state() || api == Api::UseTransition) {
            return false;
        }
        p.elements
            .iter()
            .enumerate()
            .any(|(i, el)| i >= 1 && el.as_binding_pattern().is_some_and(|bp| binds(bp, sym)))
    }

    /// Whether a call reads a Krate context: `Ctx.use()` or
    /// `Ctx.useContext()` where `Ctx` is bound to `createContext(..)`.
    pub fn is_context_read(&self, c: &CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else {
            return false;
        };
        if !matches!(m.property.name.as_str(), "use" | "useContext") {
            return false;
        }
        let Expression::Identifier(id) = m.object.without_parentheses() else {
            return false;
        };
        let scoping = self.semantic.scoping();
        let Some(sym) = id
            .reference_id
            .get()
            .and_then(|r| scoping.get_reference(r).symbol_id())
        else {
            return false;
        };
        let AstKind::VariableDeclarator(d) =
            self.semantic.nodes().kind(scoping.symbol_declaration(sym))
        else {
            return false;
        };
        matches!(
            d.init.as_ref().map(|e| e.without_parentheses().get_inner_expression()),
            Some(Expression::CallExpression(call))
                if matches!(self.imports.api_of(scoping, &call.callee), Some(Api::CreateContext | Api::CreateScope))
        )
    }

    /// The component prop a parameter binding reads, when `sym` is bound
    /// by the first parameter of a component.
    pub fn prop_binding(&self, sym: SymbolId) -> Option<PropBinding<'a>> {
        let nodes = self.semantic.nodes();
        let decl_id = self.semantic.scoping().symbol_declaration(sym);
        let AstKind::FormalParameter(param) = nodes.kind(decl_id) else {
            return None;
        };
        let params_id = nodes.parent_id(decl_id);
        let AstKind::FormalParameters(params) = nodes.kind(params_id) else {
            return None;
        };
        if params.items.first().map(|p| p.span) != Some(param.span) {
            return None;
        }
        let f = match nodes.parent_kind(params_id) {
            AstKind::Function(f) => FunctionRef::Function(f),
            AstKind::ArrowFunctionExpression(a) => FunctionRef::Arrow(a),
            _ => return None,
        };
        let component = self.components.by_function(f.span())?;
        let name = match &param.pattern {
            BindingPattern::BindingIdentifier(_) => None,
            BindingPattern::AssignmentPattern(a) => top_prop(&a.left, sym),
            p => top_prop(p, sym),
        };
        Some(PropBinding { component, name })
    }
}

/// The top-level property of an object pattern under which `sym` is bound.
fn top_prop<'a>(p: &BindingPattern<'a>, sym: SymbolId) -> Option<&'a str> {
    let p: &BindingPattern<'a> = p;
    match p {
        BindingPattern::ObjectPattern(o) => o.properties.iter().find_map(|prop| {
            if !binds(&prop.value, sym) {
                return None;
            }
            match &prop.key {
                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                PropertyKey::StringLiteral(s) => s.value.as_str(),
                _ => None,
            }
        }),
        BindingPattern::AssignmentPattern(a) => top_prop(&a.left, sym),
        _ => None,
    }
}

/// Whether a pattern binds `sym`.
pub fn binds(p: &BindingPattern<'_>, sym: SymbolId) -> bool {
    match p {
        BindingPattern::BindingIdentifier(id) => id.symbol_id.get() == Some(sym),
        BindingPattern::ObjectPattern(o) => {
            o.properties.iter().any(|pr| binds(&pr.value, sym))
                || o.rest.as_ref().is_some_and(|r| binds(&r.argument, sym))
        }
        BindingPattern::ArrayPattern(a) => {
            a.elements
                .iter()
                .filter_map(|el| el.as_binding_pattern())
                .any(|bp| binds(bp, sym))
                || a.rest.as_ref().is_some_and(|r| binds(&r.argument, sym))
        }
        BindingPattern::AssignmentPattern(a) => binds(&a.left, sym),
    }
}

fn finish(mut v: Vec<DepAtom<'_>>) -> Vec<DepAtom<'_>> {
    v.sort();
    v.dedup();
    v
}

struct Collector<'s, 'a> {
    cx: Cx<'s, 'a>,
    out: Vec<DepAtom<'a>>,
}

impl<'a> Visit<'a> for Collector<'_, 'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let scoping = self.cx.semantic.scoping();
        if let Some(sym) = it
            .reference_id
            .get()
            .and_then(|r| scoping.get_reference(r).symbol_id())
        {
            self.out.extend(self.cx.symbol_deps(sym).iter().copied());
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        match self
            .cx
            .imports
            .api_of(self.cx.semantic.scoping(), &it.callee)
        {
            Some(api) if api.is_state() || api == Api::UseContext => {
                // The value read is the cell; the arguments only seed it.
                self.out.push(DepAtom::Hook(it.span));
            }
            Some(Api::UseRef | Api::UseId | Api::CreateContext | Api::CreateScope) => {}
            _ if self.cx.is_context_read(it) => self.out.push(DepAtom::Hook(it.span)),
            _ => walk::walk_call_expression(self, it),
        }
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        // `props.title` reads only that prop.
        if let Expression::Identifier(id) = it.object.without_parentheses() {
            let scoping = self.cx.semantic.scoping();
            if let Some(sym) = id
                .reference_id
                .get()
                .and_then(|r| scoping.get_reference(r).symbol_id())
                && let Some(p) = self.cx.prop_binding(sym)
                && p.name.is_none()
                && matches!(
                    &self.cx.semantic.nodes().kind(scoping.symbol_declaration(sym)),
                    AstKind::FormalParameter(fp) if matches!(fp.pattern, BindingPattern::BindingIdentifier(_))
                )
            {
                self.out.push(DepAtom::Prop {
                    component: p.component,
                    name: Some(it.property.name.as_str()),
                });
                return;
            }
        }
        walk::walk_static_member_expression(self, it);
    }

    // Type annotations read nothing at run time.
    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
}
