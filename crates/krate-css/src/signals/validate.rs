//! Validation: where CSS signal state may be read and written (Go
//! validate.go).

use oxc_ast::ast::{JSXElement, JSXFragment};

use super::Analyzer;
use super::refs::{Names, references_css};
use super::view::{Child, Ex, N, St, StmtId, Stmts, attrs, block, children, tag_name};

/// Whether a tag can be rewritten into a `<label>`.
pub fn can_be_label(tag: &str) -> bool {
    matches!(tag, "button" | "label" | "a" | "span" | "li" | "div")
}

/// Whether a JSX attribute name is an event handler (`onX`).
pub(crate) fn is_on_event(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() > 2 && b[0] == b'o' && b[1] == b'n' && b[2].is_ascii_uppercase()
}

fn is_intrinsic(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_lowercase())
}

/// Whether a callee name is one of the CSS signal factories.
pub(crate) fn is_css_factory(name: &str) -> bool {
    matches!(
        name,
        "createCSSChoice"
            | "createCSSToggle"
            | "createCSSFlags"
            | "createCSSGroup"
            | "createCSSRange"
            | "createCSSStack"
    )
}

/// The first top-level return statement of a body and its value.
pub(crate) fn find_return<'b, 'a>(stmts: Stmts<'b, 'a>) -> Option<(StmtId, Option<N<'b, 'a>>)> {
    stmts.iter().find_map(|(s, v)| match v {
        St::Return(e) => Some((s, e)),
        _ => None,
    })
}

impl Analyzer {
    /// The first reason the component cannot be compiled, or "".
    pub(crate) fn validate(&self, body: Stmts<'_, '_>) -> String {
        let names = self.names();
        let Some((ret, Some(value))) = find_return(body) else {
            return "component has no return statement".into();
        };
        let reason = self.validate_jsx_value(value, &names);
        if !reason.is_empty() {
            return reason;
        }
        self.validate_stmts(body, ret, &names)
    }

    fn validate_jsx_value(&self, n: N<'_, '_>, names: &Names) -> String {
        match self.cx.view(n) {
            Ex::Jsx(el) => self.validate_jsx(el, names),
            Ex::Frag(f) => self.validate_fragment(f, names),
            _ => "component return value must be JSX".into(),
        }
    }

    fn validate_jsx(&self, el: &JSXElement<'_>, names: &Names) -> String {
        let tag = tag_name(el);
        if !is_intrinsic(&tag) {
            return String::new();
        }
        let is_trigger = self.match_trigger_idx(el).is_some();
        let is_panel = self.parse_panel_idx(el).is_some();
        if is_trigger && !can_be_label(&tag) {
            return format!(
                "trigger <{tag}> cannot become a <label>; use <button> (or switch to createSignal)"
            );
        }
        for a in attrs(el) {
            if a.spread {
                continue;
            }
            if is_on_event(&a.name) {
                if is_trigger {
                    continue;
                }
                if references_css(self.cx, a.value, names) {
                    if a.name != "onClick" {
                        return format!(
                            "the setter is used in {}; CSS state can only be set from an onClick trigger (hover, focus and key events need client JS)",
                            a.name
                        );
                    }
                    return "the setter is called outside a recognised `() => set(...)` handler"
                        .into();
                }
                continue;
            }
            if a.name == "showIf" || a.name == "visibleIf" {
                if is_panel {
                    continue;
                }
                if references_css(self.cx, a.value, names) {
                    return "the state is used in showIf without a supported condition (combine get()==='x', get(), or flags.x() with &&, ||, !, ===/!==)".into();
                }
                continue;
            }
            if references_css(self.cx, a.value, names) {
                return "the state is used in a dynamic attribute; only showIf panels and onClick triggers are supported".into();
            }
        }
        for c in children(&el.children) {
            match c {
                Child::Elem(e) => {
                    let r = self.validate_jsx(e, names);
                    if !r.is_empty() {
                        return r;
                    }
                }
                Child::Frag(f) => {
                    let r = self.validate_fragment(f, names);
                    if !r.is_empty() {
                        return r;
                    }
                }
                Child::Expr(e) => {
                    if self.match_text_idx(e).is_some() {
                        continue;
                    }
                    if self.is_scope_helper_call(e, names) {
                        continue;
                    }
                    if let Some(body) = self.map_callback_jsx(e) {
                        let r = self.validate_jsx_value(body, names);
                        if !r.is_empty() {
                            return r;
                        }
                        continue;
                    }
                    if references_css(self.cx, e, names) {
                        return "the state is rendered as text; only showIf panels and onClick triggers are supported".into();
                    }
                }
            }
        }
        String::new()
    }

    /// The JSX a `list.map(item => <jsx/>)` callback returns.
    fn map_callback_jsx<'b, 'a>(&self, n: N<'b, 'a>) -> Option<N<'b, 'a>> {
        let cx = self.cx;
        let Ex::Call { callee, args } = cx.view(n) else {
            return None;
        };
        let first = args.first()?;
        let Ex::Member {
            prop,
            computed: false,
            ..
        } = cx.view(callee)
        else {
            return None;
        };
        if !matches!(cx.view(prop), Ex::Ident("map")) {
            return None;
        }
        let Ex::Arrow(body) = cx.view(N::Arg(first)) else {
            return None;
        };
        if body.len() != 1 {
            return None;
        }
        let (_, s) = body.iter().next()?;
        let value = match s {
            St::Return(v) => v,
            St::Expr(e) => Some(e),
            _ => None,
        }?;
        match cx.view(value) {
            Ex::Jsx(_) | Ex::Frag(_) => Some(value),
            _ => None,
        }
    }

    fn validate_fragment(&self, f: &JSXFragment<'_>, names: &Names) -> String {
        for c in children(&f.children) {
            match c {
                Child::Elem(e) => {
                    let r = self.validate_jsx(e, names);
                    if !r.is_empty() {
                        return r;
                    }
                }
                Child::Frag(f) => {
                    let r = self.validate_fragment(f, names);
                    if !r.is_empty() {
                        return r;
                    }
                }
                Child::Expr(e) => {
                    if self.match_text_idx(e).is_some() {
                        continue;
                    }
                    if references_css(self.cx, e, names) {
                        return "the state is rendered as text; only showIf panels and onClick triggers are supported".into();
                    }
                }
            }
        }
        String::new()
    }

    fn validate_stmts(&self, stmts: Stmts<'_, '_>, skip: StmtId, names: &Names) -> String {
        let cx = self.cx;
        for (id, s) in stmts.iter() {
            if id == skip {
                continue;
            }
            let r: String = match s {
                St::Var(v) => {
                    let mut r = String::new();
                    for d in &v.declarations {
                        if let Some(init) = &d.init
                            && let Ex::Call { callee, .. } = cx.view(N::E(init))
                            && let Ex::Ident(id) = cx.view(callee)
                            && is_css_factory(id)
                        {
                            continue;
                        }
                        if let Some(init) = &d.init
                            && references_css(cx, N::E(init), names)
                        {
                            r = "the state is assigned to a variable; only showIf panels and onClick triggers are supported".into();
                            break;
                        }
                    }
                    r
                }
                St::Return(v) => {
                    if v.is_some_and(|v| references_css(cx, v, names)) {
                        "the state is returned outside the main JSX".into()
                    } else {
                        String::new()
                    }
                }
                St::Expr(e) => {
                    if references_css(cx, e, names) {
                        "the state is used in a statement; only showIf panels and onClick triggers are supported".into()
                    } else {
                        String::new()
                    }
                }
                St::If(t, c, a) => {
                    if references_css(cx, t, names) {
                        "the state is used in a condition outside showIf".into()
                    } else {
                        first(&[&|| self.validate_stmts(c, skip, names), &|| {
                            self.validate_stmts(a, skip, names)
                        }])
                    }
                }
                St::Block(b) => self.validate_stmts(b, skip, names),
                St::For(fs) => {
                    if fs
                        .test
                        .as_ref()
                        .is_some_and(|t| references_css(cx, N::E(t), names))
                        || fs
                            .update
                            .as_ref()
                            .is_some_and(|u| references_css(cx, N::E(u), names))
                    {
                        "the state is used in a loop header outside showIf".into()
                    } else {
                        self.validate_stmts(Stmts::one(&fs.body), skip, names)
                    }
                }
                St::ForIn(_, right, body) => {
                    if references_css(cx, right, names) {
                        "the state is used in a loop header outside showIf".into()
                    } else {
                        self.validate_stmts(body, skip, names)
                    }
                }
                St::While(t, b) => {
                    if references_css(cx, t, names) {
                        "the state is used in a loop header outside showIf".into()
                    } else {
                        self.validate_stmts(b, skip, names)
                    }
                }
                St::DoWhile(b, _) => self.validate_stmts(b, skip, names),
                St::Switch(sw) => {
                    if references_css(cx, N::E(&sw.discriminant), names) {
                        "the state is used in a switch outside showIf".into()
                    } else {
                        let mut r = String::new();
                        for c in &sw.cases {
                            r = self.validate_stmts(Stmts::List(&c.consequent), skip, names);
                            if !r.is_empty() {
                                break;
                            }
                        }
                        r
                    }
                }
                St::Try(t) => first(&[
                    &|| self.validate_stmts(block(&t.block), skip, names),
                    &|| match &t.handler {
                        Some(h) => self.validate_stmts(block(&h.body), skip, names),
                        None => String::new(),
                    },
                    &|| match &t.finalizer {
                        Some(f) => self.validate_stmts(block(f), skip, names),
                        None => String::new(),
                    },
                ]),
                St::Fn(name, body) => {
                    if names.contains(name) {
                        "the state is captured by a nested function".into()
                    } else {
                        self.validate_stmts(body, skip, names)
                    }
                }
                St::Throw(_) | St::Other => String::new(),
            };
            if !r.is_empty() {
                return r;
            }
        }
        String::new()
    }

    /// `X.<helper>(...)` where X is one of the component's scope names.
    fn is_scope_helper_call(&self, n: N<'_, '_>, names: &Names) -> bool {
        let cx = self.cx;
        let Ex::Call { callee, .. } = cx.view(n) else {
            return false;
        };
        let Ex::Member {
            object,
            prop,
            computed: false,
        } = cx.view(callee)
        else {
            return false;
        };
        let Ex::Ident(id) = cx.view(object) else {
            return false;
        };
        if !names.contains(id) {
            return false;
        }
        matches!(
            cx.view(prop),
            Ex::Ident("current" | "trigger" | "panel" | "close" | "is" | "on" | "off")
        )
    }
}

fn first(fs: &[&dyn Fn() -> String]) -> String {
    for f in fs {
        let r = f();
        if !r.is_empty() {
            return r;
        }
    }
    String::new()
}
