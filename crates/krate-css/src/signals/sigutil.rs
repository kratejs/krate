//! Port of Go internal/sigutil: detection of reactive declarations
//! (`createSignal`, `createResource`, the `createCSS*` primitives).

use std::collections::BTreeMap;

use oxc_ast::ast::{Argument, VariableDeclaration};

use super::view::{Body, Cx, Ex, LitKind, N, St, Stmts, pattern_names};

/// Which zero-JS CSS primitive a declaration uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CssKind {
    /// A non-CSS reactive declaration (createSignal/createResource).
    #[default]
    None,
    Choice,
    Toggle,
    Flags,
    Group,
    Range,
    Stack,
}

/// Per-option custom property values: indexed by property and option.
pub type Vars = BTreeMap<String, BTreeMap<String, String>>;

/// One detected reactive declaration.
#[derive(Default)]
pub struct Decl<'b, 'a> {
    pub name: String,
    /// The second destructured name ("" for a handle-form declaration).
    pub setter: String,
    /// The initial value argument (None for flags, stacks and resources
    /// without one).
    pub initial: Option<&'b Argument<'a>>,
    pub is_resource: bool,
    /// createSignal or createReducer; empty for resources and CSS primitives.
    pub factory: &'static str,
    pub args: &'b [Argument<'a>],
    pub css_kind: CssKind,
    pub options: Vec<String>,
    pub as_: String,
    pub aria: String,
    pub aria_attrs: Option<BTreeMap<String, String>>,
    pub label: String,
    pub form_name: String,
    pub disabled: Vec<String>,
    pub anchor: String,
    pub transition: bool,
    pub min: String,
    pub max: String,
    pub step: String,
    /// Every destructured name in order.
    pub names: Vec<String>,
    pub rest_name: String,
    pub vars: Option<Vars>,
    /// Set when `vars` was present but not all-literal.
    pub var_err: String,
}

/// Walks a body for reactive declarations. With `recurse`, control-flow
/// bodies and nested blocks are walked too.
pub fn find<'b, 'a>(body: Body<'b, 'a>, recurse: bool) -> Vec<Decl<'b, 'a>> {
    let cx = Cx { ts: body.ts };
    let mut out = Vec::new();
    walk(cx, body.stmts, recurse, &mut out);
    out
}

pub(crate) fn find_in<'b, 'a>(cx: Cx, stmts: Stmts<'b, 'a>, recurse: bool) -> Vec<Decl<'b, 'a>> {
    let mut out = Vec::new();
    walk(cx, stmts, recurse, &mut out);
    out
}

fn walk<'b, 'a>(cx: Cx, stmts: Stmts<'b, 'a>, recurse: bool, out: &mut Vec<Decl<'b, 'a>>) {
    for (_, s) in stmts.iter() {
        match s {
            St::Var(v) => var_decls(cx, v, out),
            St::Block(b) if recurse => walk(cx, b, recurse, out),
            St::For(f) if recurse => walk(cx, Stmts::one(&f.body), recurse, out),
            St::ForIn(..) => {}
            St::While(_, b) if recurse => walk(cx, b, recurse, out),
            St::DoWhile(b, _) if recurse => walk(cx, b, recurse, out),
            St::Switch(sw) if recurse => {
                for c in &sw.cases {
                    walk(cx, Stmts::List(&c.consequent), recurse, out);
                }
            }
            St::Try(t) if recurse => {
                walk(cx, super::view::block(&t.block), recurse, out);
                if let Some(h) = &t.handler {
                    walk(cx, super::view::block(&h.body), recurse, out);
                }
                if let Some(f) = &t.finalizer {
                    walk(cx, super::view::block(f), recurse, out);
                }
            }
            St::If(_, c, a) if recurse => {
                walk(cx, c, recurse, out);
                walk(cx, a, recurse, out);
            }
            _ => {}
        }
    }
}

fn var_decls<'b, 'a>(cx: Cx, v: &'b VariableDeclaration<'a>, out: &mut Vec<Decl<'b, 'a>>) {
    for decl in &v.declarations {
        let Some(init) = &decl.init else { continue };
        let Ex::Call { callee, args } = cx.view(N::E(init)) else {
            continue;
        };
        let Ex::Ident(factory) = cx.view(callee) else {
            continue;
        };
        let (names, rest) = match pattern_names(&decl.id) {
            Some(p) => p,
            None => match decl.id.get_binding_identifier() {
                Some(id) if !id.name.is_empty() => (vec![id.name.to_string()], String::new()),
                _ => continue,
            },
        };
        let tail = args.get(1..).unwrap_or(&[]);
        match factory {
            "createSignal" => {
                if names.len() >= 2 && !args.is_empty() {
                    out.push(Decl {
                        name: names[0].clone(),
                        setter: names[1].clone(),
                        initial: Some(&args[0]),
                        factory: "createSignal",
                        args,
                        ..Decl::default()
                    });
                }
            }
            "createReducer" => {
                if names.len() >= 2 && args.len() >= 2 {
                    out.push(Decl {
                        name: names[0].clone(),
                        setter: names[1].clone(),
                        initial: Some(&args[1]),
                        factory: "createReducer",
                        args,
                        ..Decl::default()
                    });
                }
            }
            "createResource" => {
                if !names.is_empty() && !args.is_empty() {
                    out.push(Decl {
                        name: names[0].clone(),
                        initial: Some(&args[0]),
                        is_resource: true,
                        ..Decl::default()
                    });
                }
            }
            "createCSSChoice" | "createCSSToggle" | "createCSSFlags" | "createCSSGroup"
            | "createCSSRange" | "createCSSStack" => {
                if names.is_empty() || args.is_empty() {
                    continue;
                }
                let mut d = Decl {
                    name: names[0].clone(),
                    setter: names.get(1).cloned().unwrap_or_default(),
                    names: names.clone(),
                    rest_name: rest.clone(),
                    ..Decl::default()
                };
                match factory {
                    "createCSSChoice" | "createCSSGroup" => {
                        d.css_kind = if factory == "createCSSChoice" {
                            CssKind::Choice
                        } else {
                            CssKind::Group
                        };
                        d.initial = Some(&args[0]);
                        if args.len() >= 2 {
                            let o = parse_css_options(cx, N::Arg(&args[1]), true);
                            d.options = o.options;
                            set_aria(&mut d, o.rest);
                        }
                        (d.vars, d.var_err) = literal_vars_in_args(cx, tail);
                    }
                    "createCSSToggle" => {
                        d.css_kind = CssKind::Toggle;
                        d.initial = Some(&args[0]);
                        d.options = vec!["on".into()];
                        if args.len() >= 2 {
                            set_aria(&mut d, parse_css_options(cx, N::Arg(&args[1]), false).rest);
                        }
                        (d.vars, d.var_err) = literal_vars_in_args(cx, tail);
                    }
                    "createCSSFlags" => {
                        d.css_kind = CssKind::Flags;
                        let o = parse_css_options(cx, N::Arg(&args[0]), true);
                        d.options = o.options;
                        set_aria(&mut d, o.rest);
                        if args.len() >= 2 {
                            set_aria(&mut d, parse_css_options(cx, N::Arg(&args[1]), false).rest);
                        }
                        (d.vars, d.var_err) = literal_vars_in_args(cx, args);
                    }
                    "createCSSRange" => {
                        d.css_kind = CssKind::Range;
                        d.initial = Some(&args[0]);
                        if args.len() >= 2 {
                            set_aria(&mut d, parse_css_options(cx, N::Arg(&args[1]), false).rest);
                            d.min = literal_num_prop(cx, N::Arg(&args[1]), "min");
                            d.max = literal_num_prop(cx, N::Arg(&args[1]), "max");
                            d.step = literal_num_prop(cx, N::Arg(&args[1]), "step");
                        }
                        (d.vars, d.var_err) = literal_vars_in_args(cx, tail);
                    }
                    _ => {
                        d.css_kind = CssKind::Stack;
                        d.options =
                            literal_string_options(cx, N::Arg(&args[0])).unwrap_or_default();
                        if args.len() >= 2 {
                            set_aria(&mut d, parse_css_options(cx, N::Arg(&args[1]), false).rest);
                        }
                        (d.vars, d.var_err) = literal_vars_in_args(cx, tail);
                    }
                }
                d.form_name = object_string_prop(cx, tail, "name");
                d.disabled = object_string_array_prop(cx, tail, "disabled");
                d.anchor = object_string_prop(cx, tail, "anchor");
                d.transition = object_bool_prop(cx, tail, "transition");
                out.push(d);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct AriaOpts {
    as_: String,
    aria: String,
    attrs: Option<BTreeMap<String, String>>,
    label: String,
}

struct CssOptions {
    options: Vec<String>,
    rest: AriaOpts,
}

fn set_aria(d: &mut Decl<'_, '_>, o: AriaOpts) {
    d.as_ = o.as_;
    d.aria = o.aria;
    d.aria_attrs = o.attrs;
    d.label = o.label;
}

/// The string/number values of a literal array, or None when the argument
/// is not an all-literal array.
pub(crate) fn literal_string_options(cx: Cx, n: N<'_, '_>) -> Option<Vec<String>> {
    let Ex::Array(elems) = cx.view(n) else {
        return None;
    };
    let mut out = Vec::new();
    for el in elems {
        match cx.view(N::El(el)) {
            Ex::Lit(LitKind::Str | LitKind::Num, v) => out.push(v.into_owned()),
            _ => return None,
        }
    }
    Some(out)
}

fn parse_css_options(cx: Cx, n: N<'_, '_>, allow_array: bool) -> CssOptions {
    let mut out = CssOptions {
        options: Vec::new(),
        rest: AriaOpts::default(),
    };
    match cx.view(n) {
        Ex::Array(_) => {
            if allow_array {
                out.options = literal_string_options(cx, n).unwrap_or_default();
            }
        }
        Ex::Object(props) => {
            for (key, value) in cx.props(props) {
                match key.as_ref() {
                    "options" => {
                        if let Ex::Array(_) = cx.view(value) {
                            out.options = literal_string_options(cx, value).unwrap_or_default();
                        }
                    }
                    "as" => {
                        if let Some(v) = literal_string_value(cx, value) {
                            out.rest.as_ = v;
                        }
                    }
                    "aria" => match cx.view(value) {
                        Ex::Lit(LitKind::Bool, v) => {
                            if v == "false" {
                                out.rest.aria = "off".into();
                            }
                        }
                        Ex::Lit(..) => {
                            if let Some(s) = literal_string_value(cx, value) {
                                out.rest.aria = s;
                            }
                        }
                        Ex::Object(p) => {
                            out.rest.aria = "full".into();
                            out.rest.attrs = Some(literal_object_attrs(cx, p));
                        }
                        _ => {}
                    },
                    "label" => {
                        if let Some(v) = literal_string_value(cx, value) {
                            out.rest.label = v;
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

fn literal_num_prop(cx: Cx, n: N<'_, '_>, key: &str) -> String {
    let Ex::Object(props) = cx.view(n) else {
        return String::new();
    };
    for (k, v) in cx.props(props) {
        if k == key
            && let Some(s) = literal_string_value(cx, v)
        {
            return s;
        }
    }
    String::new()
}

fn literal_object_attrs(
    cx: Cx,
    props: &[oxc_ast::ast::ObjectPropertyKind<'_>],
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in cx.props(props) {
        if k.is_empty() {
            continue;
        }
        if let Some(s) = literal_string_value(cx, v) {
            out.insert(k.into_owned(), s);
        }
    }
    out
}

/// A string, number or boolean literal's value.
pub(crate) fn literal_string_value(cx: Cx, n: N<'_, '_>) -> Option<String> {
    match cx.view(n) {
        Ex::Lit(LitKind::Str | LitKind::Num | LitKind::Bool, v) => Some(v.into_owned()),
        _ => None,
    }
}

fn literal_vars_prop(cx: Cx, n: N<'_, '_>) -> (Option<Vars>, String) {
    let Ex::Object(props) = cx.view(n) else {
        return (None, String::new());
    };
    let Some((_, vars)) = cx.props(props).find(|(k, _)| k == "vars") else {
        return (None, String::new());
    };
    let Ex::Object(vprops) = cx.view(vars) else {
        return (
            None,
            "vars must be an object of { '--property': { option: value } }".into(),
        );
    };
    let mut out = Vars::new();
    for (key, value) in cx.props(vprops) {
        if key.is_empty() {
            continue;
        }
        let Ex::Object(oprops) = cx.view(value) else {
            return (
                None,
                format!("vars property {key} must map options to string literals"),
            );
        };
        let mut vals = BTreeMap::new();
        for (ok, ov) in cx.props(oprops) {
            let Some(v) = literal_string_value(cx, ov) else {
                return (
                    None,
                    format!("vars property {key} option {ok} must be a string literal"),
                );
            };
            vals.insert(ok.into_owned(), v);
        }
        out.insert(key.into_owned(), vals);
    }
    (Some(out), String::new())
}

fn objects<'b, 'a>(
    cx: Cx,
    args: &'b [Argument<'a>],
) -> impl Iterator<Item = &'b [oxc_ast::ast::ObjectPropertyKind<'a>]> {
    args.iter().filter_map(move |a| match cx.view(N::Arg(a)) {
        Ex::Object(p) => Some(p),
        _ => None,
    })
}

fn object_string_prop(cx: Cx, args: &[Argument<'_>], key: &str) -> String {
    for props in objects(cx, args) {
        for (k, v) in cx.props(props) {
            if k == key
                && let Some(s) = literal_string_value(cx, v)
            {
                return s;
            }
        }
    }
    String::new()
}

fn object_bool_prop(cx: Cx, args: &[Argument<'_>], key: &str) -> bool {
    for props in objects(cx, args) {
        for (k, v) in cx.props(props) {
            if k == key
                && let Ex::Lit(LitKind::Bool, b) = cx.view(v)
            {
                return b == "true";
            }
        }
    }
    false
}

fn object_string_array_prop(cx: Cx, args: &[Argument<'_>], key: &str) -> Vec<String> {
    for props in objects(cx, args) {
        for (k, v) in cx.props(props) {
            if k == key {
                return literal_string_options(cx, v).unwrap_or_default();
            }
        }
    }
    Vec::new()
}

fn literal_vars_in_args(cx: Cx, args: &[Argument<'_>]) -> (Option<Vars>, String) {
    for a in args {
        let (v, err) = literal_vars_prop(cx, N::Arg(a));
        if v.is_some() || !err.is_empty() {
            return (v, err);
        }
    }
    (None, String::new())
}
