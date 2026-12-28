//! Port of Go internal/csssignals: the compiler-side analysis for the
//! zero-JS CSS primitives (`createCSSChoice`, `createCSSToggle`,
//! `createCSSFlags`, `createCSSGroup`, `createCSSRange`, `createCSSStack`).
//!
//! They compile to hidden `<input>` controllers, `<label>` triggers and
//! `:has()` CSS. This module owns the analysis (which declarations are
//! transformable, the option universe, matching triggers and panels) and
//! the generated stylesheet. It never mutates the AST. A declaration that
//! cannot be expressed in CSS is a hard error.
//!
//! The analysis runs on oxc nodes: a component body ([`Body`]), JSX
//! elements and expressions. [`view`] maps them onto the shapes the Go
//! analysis was written against, so results match Go exactly.

mod css;
mod mode;
mod refs;
mod roles;
pub mod sigutil;
mod validate;
mod view;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use oxc_ast::ast::{Expression, JSXElement};

pub use css::{
    HIDDEN_CSS, LIVE_TEXT_CSS, no_has_fallback, reveal_css, stylesheet, stylesheet_mode,
    uses_live_text,
};
pub use mode::{COMPAT_LEGACY_PREFIX, COMPAT_MODERN_PREFIX, StyleMode, parse_style_mode};
pub use roles::{Role, known_role};
pub use sigutil::{CssKind, Vars};
pub use validate::can_be_label;
pub use view::Body;

use refs::{Names, walk_expr, walk_stmts};
use roles::role_for;
use validate::{find_return, is_on_event};
use view::{Child, Cx, Ex, LitKind, N, Stmts, attrs, children};

/// The shared prefix of every generated class and identifier.
pub const CLASS_PREFIX: &str = "krc";

/// Marks the visually hidden controller inputs.
pub const HIDDEN_CLASS: &str = "krc-h";

/// The CSS signal primitive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    /// A radio group (`createCSSChoice`).
    Choice = 0,
    /// A single checkbox (`createCSSToggle`).
    Toggle = 1,
    /// Independent checkboxes (`createCSSFlags`).
    Flags = 2,
    /// An optional radio group with a closed sentinel (`createCSSGroup`).
    Group = 3,
    /// A discrete radio chain over integers (`createCSSRange`).
    Range = 4,
    /// A declared navigation tree (`createCSSStack`).
    Stack = 5,
}

impl Kind {
    /// Whether the kind compiles to a radio group rather than checkboxes.
    pub fn is_choice_like(self) -> bool {
        matches!(self, Kind::Choice | Kind::Group | Kind::Range | Kind::Stack)
    }
}

/// One CSS signal declaration within a component, shared by every instance.
#[derive(Clone, Debug)]
pub struct Scope {
    pub kind: Kind,
    /// The getter identifier (the flags object for flags).
    pub var: String,
    pub setter: String,
    /// The initial selection for choice-like scopes and toggles.
    pub initial: String,
    /// The ordered option universe.
    pub options: Vec<String>,
    /// Namespace of the root class for scopes built by independent units.
    pub ns: String,
    /// The page-unique scope index.
    pub index: usize,
    /// The root class shared by every instance.
    pub class: String,
    pub role: Role,
    pub label: String,
    pub form_name: String,
    pub disabled: Vec<String>,
    pub anchor: String,
    pub transition: bool,
    /// The explicit closed option (always "" in Go).
    pub sentinel: String,
    pub num_min: String,
    pub num_max: String,
    pub num_step: String,
    /// The number of levels of a stack.
    pub levels: usize,
    /// Stack node to parent node ("" for the root).
    pub tree: BTreeMap<String, String>,
    pub root: String,
    pub vars: Option<Vars>,
    /// A bare `{getter()}` text read was found.
    pub live_text: bool,
}

impl Scope {
    fn new(kind: Kind, var: &str, setter: &str) -> Scope {
        Scope {
            kind,
            var: var.into(),
            setter: setter.into(),
            initial: String::new(),
            options: Vec::new(),
            ns: String::new(),
            index: 0,
            class: String::new(),
            role: Role::default(),
            label: String::new(),
            form_name: String::new(),
            disabled: Vec::new(),
            anchor: String::new(),
            transition: false,
            sentinel: String::new(),
            num_min: String::new(),
            num_max: String::new(),
            num_step: String::new(),
            levels: 0,
            tree: BTreeMap::new(),
            root: String::new(),
            vars: None,
            live_text: false,
        }
    }

    /// Whether the scope compiles to a radio group.
    pub fn is_choice_like(&self) -> bool {
        self.kind.is_choice_like()
    }

    /// Whether an option's controller input is disabled.
    pub fn is_disabled(&self, option: &str) -> bool {
        self.disabled.iter().any(|d| d == option)
    }

    fn base(&self) -> String {
        format!("{CLASS_PREFIX}{}{}", self.ns, encode_index(self.index))
    }

    /// The class marking the radio controller for a choice option.
    pub fn radio_class(&self, option: &str) -> String {
        format!("{}-r-{}", self.class, sanitize_token(option))
    }

    /// The class marking the checkbox controller for a toggle or flag.
    pub fn checkbox_class(&self, option: &str) -> String {
        if self.kind == Kind::Toggle {
            return format!("{}-c", self.class);
        }
        format!("{}-c-{}", self.class, sanitize_token(option))
    }

    /// The class applied to a trigger label for an option.
    pub fn trigger_class(&self, option: &str) -> String {
        if self.kind == Kind::Toggle {
            return format!("{}-t", self.class);
        }
        format!("{}-t-{}", self.class, sanitize_token(option))
    }

    /// The class of the alternate (closing) trigger label.
    pub fn trigger_alt_class(&self, option: &str) -> String {
        format!("{}-ta-{}", self.class, sanitize_token(option))
    }

    /// The DOM id of the panel shown for an option.
    pub fn panel_id(&self, token: &str, option: &str) -> String {
        format!(
            "{}--{}",
            self.control_name(token, option),
            sanitize_token(option)
        )
    }

    /// The class the builder adds to the scope anchor.
    pub fn scope_class(&self) -> &str {
        &self.class
    }

    /// The controller input's `name` for one instance.
    pub fn control_name(&self, token: &str, option: &str) -> String {
        if self.is_choice_like() {
            return format!("{token}-r{}", encode_index(self.index));
        }
        format!(
            "{token}-c{}-{}",
            encode_index(self.index),
            sanitize_token(option)
        )
    }

    /// The controller input's DOM id for one instance and option.
    pub fn control_id(&self, token: &str, option: &str) -> String {
        if self.is_choice_like() {
            return format!(
                "{}-{}",
                self.control_name(token, option),
                sanitize_token(option)
            );
        }
        self.control_name(token, option)
    }

    /// The class on the display:contents wrapper around a panel.
    pub fn panel_wrapper_class(&self, option: &str, negated: bool) -> String {
        if negated {
            return format!("{}-n-{}", self.class, sanitize_token(option));
        }
        format!("{}-p-{}", self.class, sanitize_token(option))
    }
}

/// A scope built from the options its parts used during a render (a
/// component that provides the handle to parts in other components): the
/// class is fixed by the caller, the role comes from the `as` preset.
pub fn parts_scope(
    kind: Kind,
    class: &str,
    as_: &str,
    label: &str,
    initial: &str,
    parts: &[String],
) -> Scope {
    let mut s = Scope::new(kind, "", "");
    s.class = class.to_owned();
    s.role = role_for(kind, as_, "", None);
    s.label = label.to_owned();
    s.initial = initial.to_owned();
    let mut options: Vec<String> = Vec::new();
    for p in parts {
        if !options.contains(p) {
            options.push(p.clone());
        }
    }
    match kind {
        Kind::Group => {
            options.retain(|o| o != CLOSED);
            if initial == CLOSED {
                options.insert(0, CLOSED.into());
            } else {
                options.push(CLOSED.into());
                if !options.contains(&s.initial) {
                    options.insert(0, s.initial.clone());
                }
            }
            s.sentinel = CLOSED.into();
        }
        Kind::Toggle => options = vec!["on".into()],
        Kind::Choice if !initial.is_empty() && !options.iter().any(|o| o == initial) => {
            options.insert(0, initial.to_owned());
        }
        _ => {}
    }
    s.options = options;
    s
}

/// The ARIA surface of an `as` preset ("" for none).
pub fn preset_role(kind: Kind, as_: &str) -> Role {
    role_for(kind, as_, "", None)
}

/// A matched setter call.
#[derive(Clone, Debug)]
pub struct Trigger {
    pub scope: Rc<Scope>,
    /// The option ("on" for a toggle).
    pub option: String,
    /// "push", "pop", "clear", "inc" or "dec" for stack and range steppers.
    pub stack_action: String,
}

/// One state predicate.
#[derive(Clone, Debug)]
pub struct Atom {
    pub scope: Rc<Scope>,
    pub option: String,
    pub negated: bool,
}

/// A panel's test in DNF: an OR of AND-terms of atoms.
#[derive(Clone, Debug)]
pub struct Condition {
    /// Distinct scopes referenced, first-appearance order.
    pub scopes: Vec<Rc<Scope>>,
    pub terms: Vec<Vec<Atom>>,
    /// The wrapper class ("" until registered).
    pub class: String,
    /// Component-local index for compound wrapper classes.
    pub expr_idx: usize,
}

impl Condition {
    pub(crate) fn simple(&self) -> bool {
        self.terms.len() == 1 && self.terms[0].len() == 1
    }

    /// The referenced scope with the lowest page index.
    pub fn owning_scope(&self) -> Option<&Rc<Scope>> {
        let mut owner: Option<&Rc<Scope>> = None;
        for s in &self.scopes {
            if owner.is_none_or(|o| s.index < o.index) {
                owner = Some(s);
            }
        }
        owner
    }

    /// The ARIA role of the panel wrapper, from the owning scope.
    pub fn panel_role(&self) -> &str {
        self.owning_scope().map_or("", |o| o.role.panel.as_str())
    }

    /// The stack node this condition selects, or "".
    pub fn stack_node(&self) -> &str {
        for term in &self.terms {
            for at in term {
                if at.scope.kind == Kind::Stack && !at.negated {
                    return &at.option;
                }
            }
        }
        ""
    }
}

/// A matched showIf/visibleIf panel.
#[derive(Clone, Debug)]
pub struct Panel {
    pub cond: Rc<Condition>,
}

#[derive(Clone)]
struct IAtom {
    scope: usize,
    option: String,
    negated: bool,
}

type Terms = Vec<Vec<IAtom>>;

struct ITrigger {
    scope: usize,
    option: String,
    action: &'static str,
}

#[derive(Default)]
struct Registry {
    conditions: Vec<Rc<Condition>>,
    by_key: HashMap<String, Rc<Condition>>,
    expr_idx: usize,
}

/// The CSS signal scopes of one component plus the validation result.
pub struct Analyzer {
    cx: Cx,
    scopes: Vec<Rc<Scope>>,
    by_setter: HashMap<String, usize>,
    by_var: HashMap<String, usize>,
    by_stack_method: HashMap<String, usize>,
    have_any: bool,
    errs: Vec<String>,
    parts_options: Option<Vec<String>>,
    parts_initial: String,
    parts_applied: bool,
    reg: RefCell<Registry>,
}

/// Resolves a stable page-unique index for a (component, variable) pair.
pub type IndexFor<'f> = dyn FnMut(&str, &str) -> usize + 'f;

const CLOSED: &str = "";

/// Inspects a component body for CSS signal declarations.
pub fn analyze(component: &str, body: Body<'_, '_>, index: &mut IndexFor<'_>) -> Analyzer {
    analyze_body("", component, body, index, None, "")
}

/// [`analyze`] with the scope classes namespaced by `ns`.
pub fn analyze_in(
    ns: &str,
    component: &str,
    body: Body<'_, '_>,
    index: &mut IndexFor<'_>,
) -> Analyzer {
    analyze_body(ns, component, body, index, None, "")
}

/// [`analyze`] with an option universe and initial value supplied by a
/// compound component's call-site parts.
pub fn analyze_parts(
    component: &str,
    body: Body<'_, '_>,
    index: &mut IndexFor<'_>,
    options: &[String],
    initial: &str,
) -> Analyzer {
    analyze_body("", component, body, index, Some(options.to_vec()), initial)
}

/// [`analyze_parts`] with namespaced scope classes.
pub fn analyze_parts_in(
    ns: &str,
    component: &str,
    body: Body<'_, '_>,
    index: &mut IndexFor<'_>,
    options: &[String],
    initial: &str,
) -> Analyzer {
    analyze_body(ns, component, body, index, Some(options.to_vec()), initial)
}

fn contains(list: &[String], v: &str) -> bool {
    list.iter().any(|x| x == v)
}

fn move_to_front(list: &[String], v: &str) -> Vec<String> {
    let mut out = vec![v.to_string()];
    out.extend(list.iter().filter(|x| *x != v).cloned());
    out
}

/// The options of a range: `min` to `max` by `step` (integer literals).
pub fn range_options(min: &str, max: &str, step: &str) -> Option<Vec<String>> {
    let lo: i64 = min.parse().ok()?;
    let hi: i64 = max.parse().ok()?;
    let st: i64 = step.parse().ok()?;
    if st <= 0 || hi < lo {
        return None;
    }
    let mut out = Vec::new();
    let mut v = lo;
    while v <= hi {
        out.push(v.to_string());
        v += st;
    }
    Some(out)
}

fn analyze_body(
    ns: &str,
    component: &str,
    body: Body<'_, '_>,
    index: &mut IndexFor<'_>,
    parts_options: Option<Vec<String>>,
    parts_initial: &str,
) -> Analyzer {
    let cx = Cx { ts: body.ts };
    let stmts = body.stmts;
    let mut a = Analyzer {
        cx,
        scopes: Vec::new(),
        by_setter: HashMap::new(),
        by_var: HashMap::new(),
        by_stack_method: HashMap::new(),
        have_any: false,
        errs: Vec::new(),
        parts_options,
        parts_initial: parts_initial.to_string(),
        parts_applied: false,
        reg: RefCell::new(Registry::default()),
    };
    let decls: Vec<_> = sigutil::find_in(cx, stmts, true)
        .into_iter()
        .filter(|d| d.css_kind != CssKind::None)
        .collect();
    if decls.is_empty() {
        return a;
    }
    a.have_any = true;

    for d in &decls {
        if !d.as_.is_empty() && !known_role(&d.as_) {
            a.errs.push(format!(
                "unknown `as` role preset \"{}\"; see the ARIA role presets in the docs",
                d.as_
            ));
            continue;
        }
        let initial_n = d.initial.map(N::Arg);
        let base = |kind: Kind| {
            let mut s = Scope::new(kind, &d.name, &d.setter);
            s.role = role_for(kind, &d.as_, &d.aria, d.aria_attrs.as_ref());
            s.label = d.label.clone();
            s.form_name = d.form_name.clone();
            s.disabled = d.disabled.clone();
            s.anchor = d.anchor.clone();
            s.transition = d.transition;
            s.vars = d.vars.clone();
            s
        };
        match d.css_kind {
            CssKind::Choice => {
                if !d.var_err.is_empty() {
                    a.errs.push(format!("createCSSChoice: {}", d.var_err));
                    continue;
                }
                let Some(init) = initial_n else {
                    a.errs
                        .push("createCSSChoice needs a literal initial value".into());
                    continue;
                };
                let Some(initial) = literal_value(cx, init) else {
                    a.errs.push(
                        "createCSSChoice's initial value must be a string or number literal".into(),
                    );
                    continue;
                };
                let mut options = d.options.clone();
                if options.is_empty() {
                    options = infer_options(cx, stmts, &d.name, &d.setter, &initial);
                } else if !contains(&options, &initial) {
                    options.insert(0, initial.clone());
                }
                let (initial, options) =
                    a.use_parts(initial, options, false, !d.options.is_empty());
                let mut s = base(Kind::Choice);
                s.initial = initial;
                s.options = options;
                a.add_scope(s);
            }
            CssKind::Toggle => {
                if !d.var_err.is_empty() {
                    a.errs.push(format!("createCSSToggle: {}", d.var_err));
                    continue;
                }
                let Some(init) = initial_n else {
                    a.errs
                        .push("createCSSToggle needs a literal initial value".into());
                    continue;
                };
                let Some(initial) = literal_value(cx, init) else {
                    a.errs
                        .push("createCSSToggle's initial value must be true or false".into());
                    continue;
                };
                if initial != "true" && initial != "false" {
                    a.errs
                        .push("createCSSToggle's initial value must be true or false".into());
                    continue;
                }
                let mut s = base(Kind::Toggle);
                s.initial = initial;
                s.options = vec!["on".into()];
                a.add_scope(s);
            }
            CssKind::Flags => {
                if !d.var_err.is_empty() {
                    a.errs.push(format!("createCSSFlags: {}", d.var_err));
                    continue;
                }
                if d.options.is_empty() && (a.parts_options.is_none() || a.parts_applied) {
                    a.errs.push(
                        "createCSSFlags needs a literal array of flag names and a setter".into(),
                    );
                    continue;
                }
                let (_, options) = a.use_parts(
                    String::new(),
                    d.options.clone(),
                    false,
                    !d.options.is_empty(),
                );
                let mut s = base(Kind::Flags);
                s.options = options;
                a.add_scope(s);
            }
            CssKind::Group => {
                if !d.var_err.is_empty() {
                    a.errs.push(format!("createCSSGroup: {}", d.var_err));
                    continue;
                }
                let mut initial = CLOSED.to_string();
                if let Some(init) = initial_n {
                    if is_null_literal(cx, init) {
                        initial = CLOSED.to_string();
                    } else if let Some(v) = literal_value(cx, init) {
                        initial = v;
                    } else {
                        a.errs.push("createCSSGroup's initial value must be a string, number, or null literal".into());
                        continue;
                    }
                }
                let mut options = d.options.clone();
                for o in infer_options(cx, stmts, &d.name, &d.setter, "") {
                    if o.is_empty() || o == CLOSED {
                        continue;
                    }
                    if !contains(&options, &o) {
                        options.push(o);
                    }
                }
                let (initial, mut options) =
                    a.use_parts(initial, options, true, !d.options.is_empty());
                let closed = initial == CLOSED;
                if !contains(&options, CLOSED) {
                    options.push(CLOSED.into());
                }
                if closed {
                    options = move_to_front(&options, CLOSED);
                } else if !contains(&options, &initial) {
                    options.insert(0, initial.clone());
                }
                let mut s = base(Kind::Group);
                s.initial = initial;
                s.options = options;
                s.sentinel = CLOSED.into();
                a.add_scope(s);
            }
            CssKind::Range => {
                if !d.var_err.is_empty() {
                    a.errs.push(format!("createCSSRange: {}", d.var_err));
                    continue;
                }
                let Some(init) = initial_n else {
                    a.errs
                        .push("createCSSRange needs a numeric initial value".into());
                    continue;
                };
                let Some(initial) = literal_value(cx, init) else {
                    a.errs
                        .push("createCSSRange's initial value must be a number literal".into());
                    continue;
                };
                let or = |v: &str, def: &str| {
                    if v.is_empty() {
                        def.to_string()
                    } else {
                        v.to_string()
                    }
                };
                let (min, max, step) = (or(&d.min, "0"), or(&d.max, "10"), or(&d.step, "1"));
                let Some(options) = range_options(&min, &max, &step) else {
                    a.errs
                        .push("createCSSRange needs integer min/max/step literals".into());
                    continue;
                };
                if !contains(&options, &initial) {
                    a.errs.push(
                        "createCSSRange's initial value must be within [min, max] on the step grid"
                            .into(),
                    );
                    continue;
                }
                let mut s = base(Kind::Range);
                s.initial = initial;
                s.options = options;
                s.num_min = min;
                s.num_max = max;
                s.num_step = step;
                a.add_scope(s);
            }
            CssKind::Stack => {
                if !d.var_err.is_empty() {
                    a.errs.push(format!("createCSSStack: {}", d.var_err));
                    continue;
                }
                if d.options.is_empty() || d.setter.is_empty() {
                    a.errs
                        .push("createCSSStack needs a literal array of node names".into());
                    continue;
                }
                if d.names.len() < 2 {
                    a.errs.push(
                        "createCSSStack must destructure [stack, { push, pop, clear }]".into(),
                    );
                    continue;
                }
                let methods = &d.names[1..];
                let mut options = d.options.clone();
                for n in infer_stack_nodes(cx, stmts, methods, &d.name) {
                    if !contains(&options, &n) {
                        options.push(n);
                    }
                }
                let mut s = base(Kind::Stack);
                s.initial = options[0].clone();
                s.levels = options.len();
                s.root = options[0].clone();
                s.tree.insert(options[0].clone(), String::new());
                s.options = options;
                let idx = a.add_scope(s);
                for m in methods {
                    if !m.is_empty() {
                        a.by_stack_method.insert(m.clone(), idx);
                    }
                }
            }
            CssKind::None => {}
        }
    }

    let ret = find_return(stmts).and_then(|(_, v)| v);

    // Infer each stack's tree from where its pushes appear.
    if a.errs.is_empty()
        && let Some(ret) = ret
    {
        for i in 0..a.scopes.len() {
            if a.scopes[i].kind == Kind::Stack {
                let mut tree = std::mem::take(&mut a.scope_mut(i).tree);
                let root = a.scopes[i].root.clone();
                a.infer_stack_tree(ret, i, &root, &mut tree);
                a.scope_mut(i).tree = tree;
            }
        }
    }

    if a.errs.is_empty() {
        let r = a.validate(stmts);
        if !r.is_empty() {
            a.errs.push(r);
        }
    }
    if !a.errs.is_empty() {
        return a;
    }

    for i in 0..a.scopes.len() {
        let var = a.scopes[i].var.clone();
        let idx = index(component, &var);
        let s = a.scope_mut(i);
        s.index = idx;
        s.ns = ns.to_string();
        s.class = s.base();
        if s.anchor.is_empty() && s.kind == Kind::Group && s.role.anchored {
            s.anchor = "bottom-start".into();
        }
    }

    if let Some(ret) = ret {
        let mut live = Vec::new();
        a.collect_live_text(ret, &mut live);
        for i in live {
            a.scope_mut(i).live_text = true;
        }
        a.register_panels(ret);
    }
    a
}

/// A string, number or boolean literal's value.
fn literal_value(cx: Cx, n: N<'_, '_>) -> Option<String> {
    match cx.view(n) {
        Ex::Lit(LitKind::Str | LitKind::Num | LitKind::Bool, v) => Some(v.into_owned()),
        _ => None,
    }
}

fn literal_bool(cx: Cx, n: N<'_, '_>) -> Option<bool> {
    match cx.view(n) {
        Ex::Lit(LitKind::Bool, v) => Some(v == "true"),
        _ => None,
    }
}

fn is_null_literal(cx: Cx, n: N<'_, '_>) -> bool {
    matches!(cx.view(n), Ex::Lit(LitKind::Null, _))
}

/// `!flags.<x>()`.
fn is_not_flag_call(cx: Cx, n: N<'_, '_>) -> bool {
    let Ex::Unary {
        op: "!",
        arg: Some(arg),
    } = cx.view(n)
    else {
        return false;
    };
    let Ex::Call { callee, args } = cx.view(arg) else {
        return false;
    };
    args.is_empty() && matches!(cx.view(callee), Ex::Member { .. })
}

/// `!getter()`.
fn is_not_getter_call(cx: Cx, n: N<'_, '_>, getter: &str) -> bool {
    let Ex::Unary {
        op: "!",
        arg: Some(arg),
    } = cx.view(n)
    else {
        return false;
    };
    let Ex::Call { callee, args } = cx.view(arg) else {
        return false;
    };
    args.is_empty() && matches!(cx.view(callee), Ex::Ident(id) if id == getter)
}

/// `getter() + n` / `getter() - n`: "inc" or "dec".
fn stepper_direction(cx: Cx, n: N<'_, '_>, getter: &str) -> Option<&'static str> {
    let Ex::Binary { op, left, .. } = cx.view(n) else {
        return None;
    };
    if op != "+" && op != "-" {
        return None;
    }
    let Ex::Call { callee, args } = cx.view(left) else {
        return None;
    };
    if !args.is_empty() || !matches!(cx.view(callee), Ex::Ident(id) if id == getter) {
        return None;
    }
    Some(if op == "+" { "inc" } else { "dec" })
}

/// The scope getter behind a call callee: `get()` or `stack.top()`.
fn getter_name<'b>(cx: Cx, callee: N<'b, '_>) -> Option<&'b str> {
    match cx.view(callee) {
        Ex::Ident(name) => Some(name),
        Ex::Member { object, prop, .. } => {
            if let Ex::Ident(obj) = cx.view(object)
                && matches!(cx.view(prop), Ex::Ident("top" | "peek"))
            {
                return Some(obj);
            }
            None
        }
        _ => None,
    }
}

/// Every literal the setter (or `scope.trigger/panel/is`) is called with,
/// in source order, after the initial value.
fn infer_options(
    cx: Cx,
    body: Stmts<'_, '_>,
    var: &str,
    setter: &str,
    initial: &str,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |v: String| {
        if !out.contains(&v) {
            out.push(v);
        }
    };
    add(initial.to_string());
    walk_stmts(cx, body, &mut |call| {
        if let Ex::Ident(id) = cx.view(call.callee)
            && id == setter
            && call.args.len() == 1
        {
            if let Some(v) = literal_value(cx, N::Arg(&call.args[0])) {
                add(v);
            }
            return;
        }
        let Ex::Member {
            object,
            prop,
            computed: false,
        } = cx.view(call.callee)
        else {
            return;
        };
        if call.args.len() != 1 {
            return;
        }
        let (Ex::Ident(obj), Ex::Ident(p)) = (cx.view(object), cx.view(prop)) else {
            return;
        };
        if obj != var {
            return;
        }
        if matches!(p, "trigger" | "panel" | "is")
            && let Some(v) = literal_value(cx, N::Arg(&call.args[0]))
        {
            add(v);
        }
    });
    out
}

/// Literal first arguments of `push('x')` calls and of the handle's
/// `stack.trigger('x')` / `stack.panel('x')` spreads, in source order.
fn infer_stack_nodes(cx: Cx, body: Stmts<'_, '_>, methods: &[String], var: &str) -> Vec<String> {
    let push = methods.iter().any(|m| m == "push");
    let mut out: Vec<String> = Vec::new();
    walk_stmts(cx, body, &mut |call| {
        let named = match cx.view(call.callee) {
            Ex::Ident("push") => push,
            _ => matches!(
                stack_helper(cx, call.callee, var),
                Some("trigger" | "panel")
            ),
        };
        if !named || call.args.len() != 1 {
            return;
        }
        if let Some(v) = literal_value(cx, N::Arg(&call.args[0]))
            && !out.contains(&v)
        {
            out.push(v);
        }
    });
    out
}

/// The helper name of a `var.<helper>` callee on a stack handle
/// (`trigger`, `panel`, `close` or `current`).
fn stack_helper<'b>(cx: Cx, callee: N<'b, '_>, var: &str) -> Option<&'b str> {
    let Ex::Member {
        object,
        prop,
        computed: false,
    } = cx.view(callee)
    else {
        return None;
    };
    let (Ex::Ident(obj), Ex::Ident(p)) = (cx.view(object), cx.view(prop)) else {
        return None;
    };
    (obj == var && matches!(p, "trigger" | "panel" | "close" | "current")).then_some(p)
}

impl Analyzer {
    fn scope_mut(&mut self, i: usize) -> &mut Scope {
        Rc::get_mut(&mut self.scopes[i]).expect("scope is shared during analysis")
    }

    fn use_parts(
        &mut self,
        initial: String,
        options: Vec<String>,
        zero_is_closed: bool,
        explicit: bool,
    ) -> (String, Vec<String>) {
        let Some(parts) = &self.parts_options else {
            return (initial, options);
        };
        if self.parts_applied {
            return (initial, options);
        }
        let parts = parts.clone();
        self.parts_applied = true;
        if explicit {
            if !self.parts_initial.is_empty() && contains(&options, &self.parts_initial) {
                return (self.parts_initial.clone(), options);
            }
            return (initial, options);
        }
        let mut opts = parts;
        let mut ini = initial;
        if !self.parts_initial.is_empty() {
            ini = self.parts_initial.clone();
        }
        if ini.is_empty() && !opts.is_empty() && !zero_is_closed {
            ini = opts[0].clone();
        }
        if !ini.is_empty() && !contains(&opts, &ini) {
            opts.insert(0, ini.clone());
        }
        (ini, opts)
    }

    fn add_scope(&mut self, s: Scope) -> usize {
        let i = self.scopes.len();
        if !s.setter.is_empty() {
            self.by_setter.insert(s.setter.clone(), i);
        }
        self.by_var.insert(s.var.clone(), i);
        self.scopes.push(Rc::new(s));
        i
    }

    /// The scope whose handle variable has the given name.
    pub fn scope_by_var(&self, name: &str) -> Option<&Rc<Scope>> {
        self.by_var.get(name).map(|&i| &self.scopes[i])
    }

    /// Whether the component declares any CSS signal.
    pub fn have_any(&self) -> bool {
        self.have_any
    }

    /// Whether the component compiles with no errors.
    pub fn ok(&self) -> bool {
        self.have_any && self.errs.is_empty()
    }

    /// The reasons a CSS signal could not be compiled.
    pub fn errors(&self) -> &[String] {
        &self.errs
    }

    /// The analyzed scopes in declaration order.
    pub fn scopes(&self) -> &[Rc<Scope>] {
        &self.scopes
    }

    /// Whether any scope needs the ARIA enhancer script.
    pub fn needs_aria(&self) -> bool {
        self.scopes.iter().any(|s| s.role.needs_runtime())
    }

    /// Registered conditions in first-match order.
    pub fn conditions(&self) -> Vec<Rc<Condition>> {
        self.reg.borrow().conditions.clone()
    }

    fn names(&self) -> Names {
        let mut set = Names::new();
        for s in &self.scopes {
            set.insert(s.var.clone());
            set.insert(s.setter.clone());
        }
        for m in self.by_stack_method.keys() {
            set.insert(m.clone());
        }
        set
    }

    /// Matches an element whose onClick handler is a setter call.
    pub fn match_trigger(&self, el: &JSXElement<'_>) -> Option<Trigger> {
        self.match_trigger_idx(el).map(|t| Trigger {
            scope: self.scopes[t.scope].clone(),
            option: t.option,
            stack_action: t.action.to_string(),
        })
    }

    fn match_trigger_idx(&self, el: &JSXElement<'_>) -> Option<ITrigger> {
        for a in attrs(el) {
            if a.spread {
                if let Some((s, helper, arg)) = self.stack_spread(a.value) {
                    let sc = &self.scopes[s];
                    match helper {
                        "trigger" => {
                            let v = literal_value(self.cx, N::Arg(arg?))?;
                            return contains(&sc.options, &v).then_some(ITrigger {
                                scope: s,
                                option: v,
                                action: "push",
                            });
                        }
                        "close" => {
                            return Some(ITrigger {
                                scope: s,
                                option: sc.options[0].clone(),
                                action: "clear",
                            });
                        }
                        _ => {}
                    }
                }
                continue;
            }
            if a.name != "onClick" {
                continue;
            }
            if let Some(t) = self.match_handler(a.value) {
                return Some(t);
            }
        }
        None
    }

    /// A `{...stack.<helper>(arg?)}` spread on a stack handle: the scope,
    /// the helper and its first argument.
    fn stack_spread<'b, 'a>(
        &self,
        n: N<'b, 'a>,
    ) -> Option<(usize, &'b str, Option<&'b oxc_ast::ast::Argument<'a>>)> {
        let Ex::Call { callee, args } = self.cx.view(n) else {
            return None;
        };
        let Ex::Member { object, .. } = self.cx.view(callee) else {
            return None;
        };
        let Ex::Ident(var) = self.cx.view(object) else {
            return None;
        };
        let &s = self.by_var.get(var)?;
        if self.scopes[s].kind != Kind::Stack || args.len() > 1 {
            return None;
        }
        let helper = stack_helper(self.cx, callee, var)?;
        Some((s, helper, args.first()))
    }

    /// Whether an expression is a spread helper call on a stack handle
    /// (`stack.trigger('x')`, `stack.panel('x')`, `stack.close()`), which
    /// the lowering consumes.
    pub fn is_stack_spread(&self, e: &Expression<'_>) -> bool {
        self.stack_spread(N::E(e)).is_some()
    }

    fn match_handler(&self, handler: N<'_, '_>) -> Option<ITrigger> {
        let cx = self.cx;
        let Ex::Arrow(body) = cx.view(handler) else {
            return None;
        };
        if body.len() != 1 {
            return None;
        }
        let (_, s) = body.iter().next()?;
        let expr = match s {
            view::St::Expr(e) => e,
            view::St::Return(v) => v?,
            _ => return None,
        };
        let Ex::Call { callee, args } = cx.view(expr) else {
            return None;
        };
        let Ex::Ident(id) = cx.view(callee) else {
            return None;
        };
        if let Some(&sc) = self.by_stack_method.get(id) {
            return self.match_stack_action(sc, id, args);
        }
        let &s = self.by_setter.get(id)?;
        self.match_setter_args(s, args)
    }

    fn match_stack_action(
        &self,
        s: usize,
        method: &str,
        args: &[oxc_ast::ast::Argument<'_>],
    ) -> Option<ITrigger> {
        let sc = &self.scopes[s];
        match method {
            "clear" if args.is_empty() => Some(ITrigger {
                scope: s,
                option: sc.options[0].clone(),
                action: "clear",
            }),
            "pop" if args.is_empty() => Some(ITrigger {
                scope: s,
                option: String::new(),
                action: "pop",
            }),
            "push" if args.len() == 1 => {
                let v = literal_value(self.cx, N::Arg(&args[0]))?;
                contains(&sc.options, &v).then_some(ITrigger {
                    scope: s,
                    option: v,
                    action: "push",
                })
            }
            _ => None,
        }
    }

    fn match_setter_args(&self, s: usize, args: &[oxc_ast::ast::Argument<'_>]) -> Option<ITrigger> {
        let cx = self.cx;
        let sc = &self.scopes[s];
        let t = |option: String, action: &'static str| {
            Some(ITrigger {
                scope: s,
                option,
                action,
            })
        };
        let lit_in =
            |i: usize| literal_value(cx, N::Arg(&args[i])).filter(|v| contains(&sc.options, v));
        match sc.kind {
            Kind::Choice => {
                if args.len() != 1 {
                    return None;
                }
                lit_in(0).and_then(|v| t(v, ""))
            }
            Kind::Group => {
                if args.len() != 1 {
                    return None;
                }
                if is_null_literal(cx, N::Arg(&args[0])) {
                    return t(CLOSED.into(), "");
                }
                lit_in(0).and_then(|v| t(v, ""))
            }
            Kind::Range => {
                if args.len() != 1 {
                    return None;
                }
                if let Some(v) = lit_in(0) {
                    return t(v, "");
                }
                stepper_direction(cx, N::Arg(&args[0]), &sc.var).and_then(|d| t(String::new(), d))
            }
            Kind::Stack => {
                if args.len() != 1 {
                    return None;
                }
                lit_in(0).and_then(|v| t(v, "push"))
            }
            Kind::Toggle => {
                if args.len() != 1 {
                    return None;
                }
                let arg = N::Arg(&args[0]);
                if is_not_getter_call(cx, arg, &sc.var) || literal_bool(cx, arg).is_some() {
                    return t("on".into(), "");
                }
                None
            }
            Kind::Flags => {
                if args.len() != 2 {
                    return None;
                }
                let name = lit_in(0)?;
                let v = N::Arg(&args[1]);
                if literal_bool(cx, v).is_none() && !is_not_flag_call(cx, v) {
                    return None;
                }
                t(name, "")
            }
        }
    }

    fn infer_stack_tree(
        &self,
        n: N<'_, '_>,
        s: usize,
        cur: &str,
        tree: &mut BTreeMap<String, String>,
    ) {
        match self.cx.view(n) {
            Ex::Jsx(el) => {
                let mut node = cur.to_string();
                if let Some((terms, scopes)) = self.parse_panel_idx(el)
                    && scopes.contains(&s)
                    && let Some(at) = terms
                        .iter()
                        .flatten()
                        .find(|at| at.scope == s && !at.negated)
                    && !at.option.is_empty()
                {
                    node = at.option.clone();
                }
                self.record_stack_pushes(el, s, &node, tree);
                for c in children(&el.children) {
                    self.infer_stack_child(c, s, &node, tree);
                }
            }
            Ex::Frag(f) => {
                for c in children(&f.children) {
                    self.infer_stack_child(c, s, cur, tree);
                }
            }
            _ => {}
        }
    }

    fn infer_stack_child(
        &self,
        c: Child<'_, '_>,
        s: usize,
        cur: &str,
        tree: &mut BTreeMap<String, String>,
    ) {
        match c {
            Child::Elem(e) => self.infer_stack_tree(N::Jsx(e), s, cur, tree),
            Child::Frag(f) => self.infer_stack_tree(N::Frag(f), s, cur, tree),
            Child::Expr(e) => self.infer_stack_tree(e, s, cur, tree),
        }
    }

    fn record_stack_pushes(
        &self,
        el: &JSXElement<'_>,
        s: usize,
        parent: &str,
        tree: &mut BTreeMap<String, String>,
    ) {
        let cx = self.cx;
        let options = &self.scopes[s].options;
        for a in attrs(el) {
            if !is_on_event(&a.name) {
                continue;
            }
            walk_expr(cx, a.value, &mut |call| {
                if !matches!(cx.view(call.callee), Ex::Ident("push")) || call.args.len() != 1 {
                    return;
                }
                if self.by_stack_method.get("push") != Some(&s) {
                    return;
                }
                if let Some(v) = literal_value(cx, N::Arg(&call.args[0]))
                    && contains(options, &v)
                    && !tree.contains_key(&v)
                {
                    tree.insert(v, parent.to_string());
                }
            });
        }
        // `{...stack.trigger('x')}` pushes `x` from the enclosing node.
        if let Some(t) = self.match_trigger_idx(el)
            && t.scope == s
            && t.action == "push"
            && !tree.contains_key(&t.option)
        {
            tree.insert(t.option, parent.to_string());
        }
    }

    /// Matches a bare getter read rendered as JSX text.
    pub fn match_text(&self, expr: &Expression<'_>) -> Option<Rc<Scope>> {
        self.match_text_idx(N::E(expr))
            .map(|i| self.scopes[i].clone())
    }

    fn match_text_idx(&self, n: N<'_, '_>) -> Option<usize> {
        let cx = self.cx;
        let Ex::Call { callee, args } = cx.view(n) else {
            return None;
        };
        if !args.is_empty() {
            return None;
        }
        if let Some((i, "current", None)) = self.stack_spread(n) {
            return Some(i);
        }
        let name = getter_name(cx, callee)?;
        let &i = self.by_var.get(name)?;
        let s = &self.scopes[i];
        (s.is_choice_like() || s.kind == Kind::Toggle).then_some(i)
    }

    /// Matches a showIf/visibleIf panel and registers its condition.
    pub fn match_panel(&self, el: &JSXElement<'_>) -> Option<Panel> {
        let (terms, scopes) = self.parse_panel_idx(el)?;
        Some(Panel {
            cond: self.register_condition(terms, scopes),
        })
    }

    /// Parses a panel's test into a condition without registering it.
    pub fn parse_panel(&self, el: &JSXElement<'_>) -> Option<Condition> {
        let (terms, scopes) = self.parse_panel_idx(el)?;
        Some(self.condition(&terms, &scopes, String::new(), 0))
    }

    fn condition(
        &self,
        terms: &Terms,
        scopes: &[usize],
        class: String,
        expr_idx: usize,
    ) -> Condition {
        Condition {
            scopes: scopes.iter().map(|&i| self.scopes[i].clone()).collect(),
            terms: terms
                .iter()
                .map(|t| {
                    t.iter()
                        .map(|at| Atom {
                            scope: self.scopes[at.scope].clone(),
                            option: at.option.clone(),
                            negated: at.negated,
                        })
                        .collect()
                })
                .collect(),
            class,
            expr_idx,
        }
    }

    fn parse_panel_idx(&self, el: &JSXElement<'_>) -> Option<(Terms, Vec<usize>)> {
        for a in attrs(el) {
            if a.spread {
                // `{...stack.panel('x')}` shows while `x` is the top node.
                if let Some((s, "panel", Some(arg))) = self.stack_spread(a.value)
                    && let Some(v) = literal_value(self.cx, N::Arg(arg))
                    && contains(&self.scopes[s].options, &v)
                {
                    let atom = IAtom {
                        scope: s,
                        option: v,
                        negated: false,
                    };
                    return Some((vec![vec![atom]], vec![s]));
                }
                continue;
            }
            if a.name != "showIf" && a.name != "visibleIf" {
                continue;
            }
            return self.match_panel_test(a.value);
        }
        None
    }

    fn register_condition(&self, terms: Terms, scopes: Vec<usize>) -> Rc<Condition> {
        let key = condition_key(&terms);
        let mut reg = self.reg.borrow_mut();
        if let Some(c) = reg.by_key.get(&key) {
            return c.clone();
        }
        let mut c = self.condition(&terms, &scopes, String::new(), 0);
        if c.simple() {
            let at = &c.terms[0][0];
            c.class = at.scope.panel_wrapper_class(&at.option, at.negated);
        } else {
            c.expr_idx = reg.expr_idx;
            reg.expr_idx += 1;
            let owner = c
                .owning_scope()
                .map(|o| o.class.clone())
                .unwrap_or_default();
            c.class = format!("{owner}-x-{}", c.expr_idx);
        }
        let c = Rc::new(c);
        reg.by_key.insert(key, c.clone());
        reg.conditions.push(c.clone());
        c
    }

    fn collect_live_text(&self, n: N<'_, '_>, out: &mut Vec<usize>) {
        let walk_children = |list, out: &mut Vec<usize>| {
            for c in children(list) {
                match c {
                    Child::Elem(e) => self.collect_live_text(N::Jsx(e), out),
                    Child::Frag(f) => self.collect_live_text(N::Frag(f), out),
                    Child::Expr(e) => {
                        if let Some(i) = self.match_text_idx(e) {
                            out.push(i);
                        }
                        self.collect_live_text(e, out);
                    }
                }
            }
        };
        match self.cx.view(n) {
            Ex::Jsx(el) => {
                for a in attrs(el).filter(|a| a.spread) {
                    if let Some((i, "current", None)) = self.stack_spread(a.value) {
                        out.push(i);
                    }
                }
                walk_children(&el.children, out)
            }
            Ex::Frag(f) => walk_children(&f.children, out),
            _ => {}
        }
    }

    fn register_panels(&self, n: N<'_, '_>) {
        let walk_children = |list| {
            for c in children(list) {
                match c {
                    Child::Elem(e) => self.register_panels(N::Jsx(e)),
                    Child::Frag(f) => self.register_panels(N::Frag(f)),
                    Child::Expr(e) => self.register_panels(e),
                }
            }
        };
        match self.cx.view(n) {
            Ex::Jsx(el) => {
                self.match_panel(el);
                walk_children(&el.children);
            }
            Ex::Frag(f) => walk_children(&f.children),
            _ => {}
        }
    }

    fn match_panel_test(&self, test: N<'_, '_>) -> Option<(Terms, Vec<usize>)> {
        let terms = self.parse_boolean(test)?;
        let terms = normalize_terms(terms);
        if terms.is_empty() {
            return None;
        }
        let mut scopes: Vec<usize> = Vec::new();
        for at in terms.iter().flatten() {
            if !scopes.contains(&at.scope) {
                scopes.push(at.scope);
            }
        }
        Some((terms, scopes))
    }

    fn parse_boolean(&self, n: N<'_, '_>) -> Option<Terms> {
        let cx = self.cx;
        match cx.view(n) {
            Ex::Unary { op: "!", arg } => {
                let terms = self.parse_boolean(arg?)?;
                Some(negate(&terms))
            }
            Ex::Binary { op, left, right } => match op {
                "&&" => {
                    let l = self.parse_boolean(left)?;
                    let r = self.parse_boolean(right)?;
                    Some(and(&l, &r))
                }
                "||" => {
                    let mut l = self.parse_boolean(left)?;
                    let r = self.parse_boolean(right)?;
                    l.extend(r);
                    Some(l)
                }
                "===" | "==" | "!==" | "!=" => {
                    let negated = op == "!==" || op == "!=";
                    self.match_compare_atom(left, right, negated)
                        .or_else(|| self.match_compare_atom(right, left, negated))
                        .map(|at| vec![vec![at]])
                }
                _ => None,
            },
            Ex::Call { .. } => self.match_truthy_atom(n).map(|at| vec![vec![at]]),
            _ => None,
        }
    }

    fn match_compare_atom(
        &self,
        getter: N<'_, '_>,
        lit: N<'_, '_>,
        negated: bool,
    ) -> Option<IAtom> {
        let cx = self.cx;
        let Ex::Call { callee, args } = cx.view(getter) else {
            return None;
        };
        if !args.is_empty() {
            return None;
        }
        let name = getter_name(cx, callee)?;
        let &i = self.by_var.get(name)?;
        let s = &self.scopes[i];
        if !s.is_choice_like() {
            return None;
        }
        let val = literal_value(cx, lit).filter(|v| contains(&s.options, v))?;
        Some(IAtom {
            scope: i,
            option: val,
            negated,
        })
    }

    fn match_truthy_atom(&self, n: N<'_, '_>) -> Option<IAtom> {
        let cx = self.cx;
        let Ex::Call { callee, args } = cx.view(n) else {
            return None;
        };
        let atom = |scope: usize, option: String, negated: bool| {
            Some(IAtom {
                scope,
                option,
                negated,
            })
        };
        if let Ex::Member {
            object,
            prop,
            computed: false,
        } = cx.view(callee)
            && let (Ex::Ident(obj), Ex::Ident(p)) = (cx.view(object), cx.view(prop))
            && let Some(&i) = self.by_var.get(obj)
        {
            let s = &self.scopes[i];
            match p {
                "on" | "off" => {
                    if args.is_empty() && s.kind == Kind::Toggle {
                        return atom(i, "on".into(), p == "off");
                    }
                }
                "is" => {
                    if args.len() != 1 {
                        return None;
                    }
                    let arg = N::Arg(&args[0]);
                    if s.kind == Kind::Toggle {
                        if let Some(b) = literal_bool(cx, arg) {
                            return atom(i, "on".into(), !b);
                        }
                    } else if (s.is_choice_like() || s.kind == Kind::Flags)
                        && let Some(v) = literal_value(cx, arg)
                        && contains(&s.options, &v)
                    {
                        return atom(i, v, false);
                    }
                    return None;
                }
                _ => {}
            }
        }
        if !args.is_empty() {
            return None;
        }
        match cx.view(callee) {
            Ex::Ident(name) => {
                let &i = self.by_var.get(name)?;
                (self.scopes[i].kind == Kind::Toggle).then(|| IAtom {
                    scope: i,
                    option: "on".into(),
                    negated: false,
                })
            }
            Ex::Member { object, prop, .. } => {
                let Ex::Ident(obj) = cx.view(object) else {
                    return None;
                };
                let &i = self.by_var.get(obj)?;
                let s = &self.scopes[i];
                if s.kind != Kind::Flags {
                    return None;
                }
                let Ex::Ident(p) = cx.view(prop) else {
                    return None;
                };
                contains(&s.options, p).then(|| IAtom {
                    scope: i,
                    option: p.to_string(),
                    negated: false,
                })
            }
            _ => None,
        }
    }
}

fn and(x: &Terms, y: &Terms) -> Terms {
    let mut out = Vec::new();
    for tx in x {
        for ty in y {
            let mut merged = tx.clone();
            merged.extend(ty.iter().cloned());
            let term = merge_term(&merged);
            if !term.is_empty() {
                out.push(term);
            }
        }
    }
    out
}

fn negate(terms: &Terms) -> Terms {
    let mut result: Terms = vec![Vec::new()];
    for t in terms {
        let mut next: Terms = Vec::new();
        for lit in t {
            let mut neg = lit.clone();
            neg.negated = !neg.negated;
            for acc in &result {
                let mut cand = acc.clone();
                cand.push(neg.clone());
                let m = merge_term(&cand);
                if !m.is_empty() {
                    next.push(m);
                }
            }
        }
        if next.is_empty() {
            return Vec::new();
        }
        result = next;
    }
    result
}

fn merge_term(atoms: &[IAtom]) -> Vec<IAtom> {
    let mut saw: HashMap<String, bool> = HashMap::new();
    let mut out = Vec::new();
    for at in atoms {
        let abs = atom_abs_key(at);
        if let Some(&neg) = saw.get(&abs) {
            if neg != at.negated {
                return Vec::new();
            }
            continue;
        }
        saw.insert(abs, at.negated);
        out.push(at.clone());
    }
    out
}

fn normalize_terms(terms: Terms) -> Terms {
    let mut seen = std::collections::HashSet::new();
    let mut out: Terms = Vec::new();
    for t in terms {
        let mut t = merge_term(&t);
        if t.is_empty() {
            continue;
        }
        t.sort_by_cached_key(atom_key);
        let key = term_key(&t);
        if !seen.insert(key) {
            continue;
        }
        out.push(t);
    }
    out.sort_by_cached_key(|t| term_key(t));
    out
}

fn condition_key(terms: &Terms) -> String {
    terms
        .iter()
        .map(|t| term_key(t))
        .collect::<Vec<_>>()
        .join(";")
}

fn term_key(t: &[IAtom]) -> String {
    t.iter().map(atom_key).collect::<Vec<_>>().join(",")
}

fn atom_key(at: &IAtom) -> String {
    format!(
        "{}|{}|{}",
        at.scope,
        at.option,
        if at.negated { '1' } else { '0' }
    )
}

fn atom_abs_key(at: &IAtom) -> String {
    format!("{}|{}", at.scope, at.option)
}

/// Converts an option token to a CSS-safe suffix.
pub fn sanitize_token(s: &str) -> String {
    let mut b = String::with_capacity(s.len());
    for c in s.chars() {
        let l = lower_rune(c);
        if l.is_ascii_lowercase() || l.is_ascii_digit() {
            b.push(l);
        } else {
            b.push('-');
        }
    }
    let t = b.trim_matches('-');
    if t.is_empty() {
        return "x".into();
    }
    t.to_string()
}

/// Go's unicode.ToLower: the simple (single rune) case mapping.
fn lower_rune(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    if c == '\u{130}' {
        return 'i';
    }
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

const BASE62: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// A scope index in base62 for compact class names.
pub fn encode_index(mut n: usize) -> String {
    if n == 0 {
        return "0".into();
    }
    let mut buf = Vec::new();
    while n > 0 {
        buf.push(BASE62[n % 62]);
        n /= 62;
    }
    buf.reverse();
    String::from_utf8(buf).unwrap_or_default()
}
