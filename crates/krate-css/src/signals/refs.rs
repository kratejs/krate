//! Call walking and state reference detection (Go refs.go).

use std::collections::HashSet;

use oxc_ast::ast::{
    Argument, BindingPattern, ForStatementInit, ForStatementLeft, JSXElement, JSXFragment,
};

use super::view::{Child, Cx, Ex, N, St, Stmts, attrs, block, children};

/// A call expression as the walkers see it.
#[derive(Clone, Copy)]
pub(crate) struct CallRef<'b, 'a> {
    pub callee: N<'b, 'a>,
    pub args: &'b [Argument<'a>],
}

pub(crate) type Visit<'v, 'b, 'a> = dyn FnMut(CallRef<'b, 'a>) + 'v;

/// Visits every call in a body, through control flow and nested functions.
pub(crate) fn walk_stmts<'b, 'a>(cx: Cx, stmts: Stmts<'b, 'a>, f: &mut Visit<'_, 'b, 'a>) {
    for (_, s) in stmts.iter() {
        walk_stmt(cx, s, f);
    }
}

fn walk_stmt<'b, 'a>(cx: Cx, s: St<'b, 'a>, f: &mut Visit<'_, 'b, 'a>) {
    match s {
        St::Expr(e) => walk_expr(cx, e, f),
        St::Return(e) => {
            if let Some(e) = e {
                walk_expr(cx, e, f)
            }
        }
        St::Var(v) => {
            for d in &v.declarations {
                if let Some(init) = &d.init {
                    walk_expr(cx, N::E(init), f);
                }
            }
        }
        St::If(test, c, a) => {
            walk_expr(cx, test, f);
            walk_stmts(cx, c, f);
            walk_stmts(cx, a, f);
        }
        St::Block(b) => walk_stmts(cx, b, f),
        St::For(fs) => {
            match &fs.init {
                Some(ForStatementInit::VariableDeclaration(v)) => {
                    for d in &v.declarations {
                        if let Some(init) = &d.init {
                            walk_expr(cx, N::E(init), f);
                        }
                    }
                }
                Some(init) => {
                    if let Some(e) = init.as_expression() {
                        walk_expr(cx, N::E(e), f);
                    }
                }
                None => {}
            }
            if let Some(t) = &fs.test {
                walk_expr(cx, N::E(t), f);
            }
            if let Some(u) = &fs.update {
                walk_expr(cx, N::E(u), f);
            }
            walk_stmts(cx, Stmts::one(&fs.body), f);
        }
        St::ForIn(left, right, body) => {
            match left {
                ForStatementLeft::VariableDeclaration(v) => {
                    if let Some(d) = v.declarations.first() {
                        walk_pattern(cx, &d.id, f);
                    }
                }
                _ => {
                    if let Some(t) = left.as_assignment_target() {
                        walk_expr(cx, N::Target(t), f);
                    }
                }
            }
            walk_expr(cx, right, f);
            walk_stmts(cx, body, f);
        }
        St::While(t, b) => {
            walk_expr(cx, t, f);
            walk_stmts(cx, b, f);
        }
        St::DoWhile(b, t) => {
            walk_stmts(cx, b, f);
            walk_expr(cx, t, f);
        }
        St::Switch(sw) => {
            walk_expr(cx, N::E(&sw.discriminant), f);
            for c in &sw.cases {
                if let Some(t) = &c.test {
                    walk_expr(cx, N::E(t), f);
                }
                walk_stmts(cx, Stmts::List(&c.consequent), f);
            }
        }
        St::Try(t) => {
            walk_stmts(cx, block(&t.block), f);
            if let Some(h) = &t.handler {
                walk_stmts(cx, block(&h.body), f);
            }
            if let Some(fin) = &t.finalizer {
                walk_stmts(cx, block(fin), f);
            }
        }
        St::Fn(_, body) => walk_stmts(cx, body, f),
        St::Throw(e) => walk_expr(cx, e, f),
        St::Other => {}
    }
}

/// Default values in a binding pattern (Go keeps them as `x = default`).
fn walk_pattern<'b, 'a>(cx: Cx, p: &'b BindingPattern<'a>, f: &mut Visit<'_, 'b, 'a>) {
    match p {
        BindingPattern::BindingIdentifier(_) => {}
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                walk_pattern(cx, &prop.value, f);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().filter_map(|e| e.as_binding_pattern()) {
                walk_pattern(cx, el, f);
            }
            if let Some(r) = &a.rest {
                walk_pattern(cx, &r.argument, f);
            }
        }
        BindingPattern::AssignmentPattern(a) => {
            walk_pattern(cx, &a.left, f);
            walk_expr(cx, N::E(&a.right), f);
        }
    }
}

pub(crate) fn walk_expr<'b, 'a>(cx: Cx, n: N<'b, 'a>, f: &mut Visit<'_, 'b, 'a>) {
    match cx.view(n) {
        Ex::Call { callee, args } => {
            f(CallRef { callee, args });
            walk_expr(cx, callee, f);
            for a in args {
                walk_expr(cx, N::Arg(a), f);
            }
        }
        Ex::Member { object, prop, .. } => {
            walk_expr(cx, object, f);
            walk_expr(cx, prop, f);
        }
        Ex::Binary { left, right, .. } => {
            walk_expr(cx, left, f);
            walk_expr(cx, right, f);
        }
        Ex::Seq(list) => {
            for e in list {
                walk_expr(cx, N::E(e), f);
            }
        }
        Ex::Unary { arg, .. } => {
            if let Some(a) = arg {
                walk_expr(cx, a, f);
            }
        }
        Ex::Cond(t, c, a) => {
            walk_expr(cx, t, f);
            walk_expr(cx, c, f);
            walk_expr(cx, a, f);
        }
        Ex::Array(els) => {
            for el in els {
                walk_expr(cx, N::El(el), f);
            }
        }
        Ex::Object(props) => {
            for (_, v) in cx.props(props) {
                walk_expr(cx, v, f);
            }
        }
        Ex::Template(parts) => {
            for p in parts {
                walk_expr(cx, N::E(p), f);
            }
        }
        Ex::Arrow(body) => walk_stmts(cx, body, f),
        Ex::Await(a) => walk_expr(cx, a, f),
        Ex::New { callee, args } => {
            walk_expr(cx, callee, f);
            for a in args {
                walk_expr(cx, N::Arg(a), f);
            }
        }
        Ex::Jsx(el) => {
            for a in attrs(el) {
                walk_expr(cx, a.value, f);
            }
            walk_children(cx, &el.children, f);
        }
        Ex::Frag(fr) => walk_children(cx, &fr.children, f),
        Ex::Ident(_) | Ex::Lit(..) | Ex::Other => {}
    }
}

fn walk_children<'b, 'a>(
    cx: Cx,
    list: &'b [oxc_ast::ast::JSXChild<'a>],
    f: &mut Visit<'_, 'b, 'a>,
) {
    for c in children(list) {
        match c {
            Child::Elem(e) => walk_expr(cx, N::Jsx(e), f),
            Child::Frag(fr) => walk_expr(cx, N::Frag(fr), f),
            Child::Expr(e) => walk_expr(cx, e, f),
        }
    }
}

pub(crate) type Names = HashSet<String>;

/// Whether an expression references any of the given identifiers.
pub(crate) fn references_css(cx: Cx, n: N<'_, '_>, names: &Names) -> bool {
    if names.is_empty() {
        return false;
    }
    match cx.view(n) {
        Ex::Ident(name) => names.contains(name),
        Ex::Call { callee, args } => {
            if let Ex::Ident(id) = cx.view(callee)
                && names.contains(id)
            {
                return true;
            }
            references_css(cx, callee, names)
                || args.iter().any(|a| references_css(cx, N::Arg(a), names))
        }
        Ex::Member { object, .. } => references_css(cx, object, names),
        Ex::Binary { left, right, .. } => {
            references_css(cx, left, names) || references_css(cx, right, names)
        }
        Ex::Seq(list) => list.iter().any(|e| references_css(cx, N::E(e), names)),
        Ex::Unary { arg, .. } => arg.is_some_and(|a| references_css(cx, a, names)),
        Ex::Cond(t, c, a) => {
            references_css(cx, t, names)
                || references_css(cx, c, names)
                || references_css(cx, a, names)
        }
        Ex::Array(els) => els.iter().any(|e| references_css(cx, N::El(e), names)),
        Ex::Object(props) => cx.props(props).any(|(_, v)| references_css(cx, v, names)),
        Ex::Arrow(body) => stmts_reference_css(cx, body, names),
        Ex::Template(parts) => parts.iter().any(|p| references_css(cx, N::E(p), names)),
        Ex::New { callee, args } => {
            references_css(cx, callee, names)
                || args.iter().any(|a| references_css(cx, N::Arg(a), names))
        }
        Ex::Await(a) => references_css(cx, a, names),
        Ex::Jsx(el) => jsx_references(cx, el, names),
        Ex::Frag(fr) => frag_references(cx, fr, names),
        Ex::Lit(..) | Ex::Other => false,
    }
}

fn jsx_references(cx: Cx, el: &JSXElement<'_>, names: &Names) -> bool {
    attrs(el).any(|a| references_css(cx, a.value, names))
        || children_reference(cx, &el.children, names)
}

fn frag_references(cx: Cx, fr: &JSXFragment<'_>, names: &Names) -> bool {
    children_reference(cx, &fr.children, names)
}

fn children_reference(cx: Cx, list: &[oxc_ast::ast::JSXChild<'_>], names: &Names) -> bool {
    children(list).any(|c| match c {
        Child::Elem(e) => jsx_references(cx, e, names),
        Child::Frag(f) => frag_references(cx, f, names),
        Child::Expr(e) => references_css(cx, e, names),
    })
}

pub(crate) fn stmts_reference_css(cx: Cx, stmts: Stmts<'_, '_>, names: &Names) -> bool {
    stmts.iter().any(|(_, s)| stmt_reference_css(cx, s, names))
}

fn stmt_reference_css(cx: Cx, s: St<'_, '_>, names: &Names) -> bool {
    match s {
        St::Expr(e) => references_css(cx, e, names),
        St::Return(e) => e.is_some_and(|e| references_css(cx, e, names)),
        St::Var(v) => v.declarations.iter().any(|d| {
            d.init
                .as_ref()
                .is_some_and(|i| references_css(cx, N::E(i), names))
        }),
        St::If(t, c, a) => {
            references_css(cx, t, names)
                || stmts_reference_css(cx, c, names)
                || stmts_reference_css(cx, a, names)
        }
        St::Block(b) => stmts_reference_css(cx, b, names),
        St::For(fs) => {
            fs.test
                .as_ref()
                .is_some_and(|t| references_css(cx, N::E(t), names))
                || fs
                    .update
                    .as_ref()
                    .is_some_and(|u| references_css(cx, N::E(u), names))
                || stmts_reference_css(cx, Stmts::one(&fs.body), names)
        }
        St::ForIn(_, right, body) => {
            references_css(cx, right, names) || stmts_reference_css(cx, body, names)
        }
        St::While(t, b) => references_css(cx, t, names) || stmts_reference_css(cx, b, names),
        St::DoWhile(b, _) => stmts_reference_css(cx, b, names),
        St::Switch(sw) => {
            references_css(cx, N::E(&sw.discriminant), names)
                || sw
                    .cases
                    .iter()
                    .any(|c| stmts_reference_css(cx, Stmts::List(&c.consequent), names))
        }
        St::Try(t) => stmts_reference_css(cx, block(&t.block), names),
        St::Fn(_, body) => stmts_reference_css(cx, body, names),
        St::Throw(_) | St::Other => false,
    }
}
