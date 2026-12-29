//! `__krateCssScope(scope, descriptor, token, props, label)`: the markup
//! helpers of a CSS scope whose parts live in other components (see
//! krate-bundler's `scope_parts`). The client helper `cssScope` in
//! krate-renderer's prelude.js returns the same attributes; the options
//! the render used are recorded for the page's stylesheet.

use std::cell::RefCell;
use std::rc::Rc;

use krate_eval::{Abort, HostCall, HostFunction, Value};

use super::{Shared, arg};

/// One scope class as a page's render used it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CssScopeUse {
    pub class: String,
    /// "choice", "group", "flags" or "toggle".
    pub kind: String,
    /// The `as` preset.
    pub as_: String,
    pub label: String,
    pub initial: String,
    /// Options in first-use order ("" is a group's closed sentinel); a
    /// range's whole grid, in order.
    pub options: Vec<String>,
    /// `current()` is shown as live text (`.krc-live`).
    pub live: bool,
    /// Options that cannot be chosen.
    pub disabled: Vec<String>,
}

#[derive(Default)]
struct Desc {
    kind: String,
    class: String,
    as_: String,
    kz: String,
    trigger_role: String,
    item_role: String,
    panel_role: String,
    haspopup: String,
    sync_expanded: bool,
    modal: bool,
    needs_runtime: bool,
    /// A range's options, min to max.
    options: Vec<String>,
    /// The name the choice is submitted under, or "".
    name: String,
    disabled: Vec<String>,
}

struct Instance<'a> {
    d: Desc,
    token: String,
    /// None: the first option used (`defaultOpen`).
    initial: Option<String>,
    flags: Vec<String>,
    label: Option<String>,
    /// Which part renders each option's input: a trigger (false) or, for
    /// an option no trigger rendered before it, its panel (true).
    owners: Vec<(String, bool)>,
    state: Shared<'a>,
}

/// An option as a CSS-safe class suffix (krate-css `sanitize_token`).
fn san(s: &str) -> String {
    let mut b = String::with_capacity(s.len());
    for c in s.chars() {
        let mut low = c.to_lowercase();
        let l = match (low.next(), low.next()) {
            (Some(l), None) => l,
            _ => c,
        };
        b.push(if l.is_ascii_lowercase() || l.is_ascii_digit() {
            l
        } else {
            '-'
        });
    }
    let t = b.trim_matches('-');
    if t.is_empty() {
        "x".into()
    } else {
        t.to_owned()
    }
}

fn primitive(v: &Value<'_>) -> Option<String> {
    match v {
        Value::String(s) => Some(s.as_str().to_owned()),
        Value::Number(n) => Some(krate_eval::number_to_string(*n)),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The option a part names: none is the default part option "on".
fn option(v: &Value<'_>) -> Option<String> {
    match v {
        Value::Undefined | Value::Null => Some("on".into()),
        v => primitive(v),
    }
}

enum Attr {
    S(String),
    B(bool),
}

impl Instance<'_> {
    fn record(&self, option: &str) {
        self.with_use(|u| {
            if !u.options.iter().any(|o| o == option) {
                u.options.push(option.to_owned());
            }
        });
    }

    fn with_use(&self, f: impl FnOnce(&mut CssScopeUse)) {
        let mut st = self.state.borrow_mut();
        let uses = &mut st.css_scopes;
        let i = match uses.iter().position(|u| u.class == self.d.class) {
            Some(i) => i,
            None => {
                uses.push(CssScopeUse {
                    class: self.d.class.clone(),
                    kind: self.d.kind.clone(),
                    as_: self.d.as_.clone(),
                    label: self.label.clone().unwrap_or_default(),
                    initial: self.initial.clone().unwrap_or_default(),
                    options: Vec::new(),
                    live: false,
                    disabled: self.d.disabled.clone(),
                });
                uses.len() - 1
            }
        };
        f(&mut uses[i]);
    }

    fn current(&self) -> Option<&str> {
        self.initial.as_deref()
    }

    fn radio_id(&self, o: &str) -> String {
        format!("{}-r-{}", self.token, san(o))
    }

    fn check_id(&self, o: &str) -> String {
        if self.d.kind == "toggle" {
            format!("{}-c", self.token)
        } else {
            format!("{}-c-{}", self.token, san(o))
        }
    }

    fn panel_id(&self, o: &str) -> String {
        format!("{}-p-{}", self.token, san(o))
    }

    /// The controller input leaves the tab order and the accessibility
    /// tree when the enhancer makes the labels focusable.
    fn hidden(&self, out: &mut Vec<(&'static str, Attr)>) {
        if !self.d.trigger_role.is_empty() {
            out.push(("aria-hidden", Attr::S("true".into())));
            out.push(("tabindex", Attr::S("-1".into())));
        }
    }

    fn control_name(&self, own: String) -> Attr {
        Attr::S(if self.d.name.is_empty() {
            own
        } else {
            self.d.name.clone()
        })
    }

    fn is_disabled(&self, o: &str) -> bool {
        self.d.disabled.iter().any(|d| d == o)
    }

    fn choice_like(&self) -> bool {
        matches!(self.d.kind.as_str(), "choice" | "group" | "range")
    }

    /// Whether the part (a panel or not) renders the input of option `o`:
    /// the first kind of part that asks owns it, so an option only a panel
    /// uses still gets the input that opens it.
    fn owns(&mut self, o: &str, panel: bool) -> bool {
        match self.owners.iter().find(|(x, _)| x == o) {
            Some((_, p)) => *p == panel,
            None => {
                self.owners.push((o.to_owned(), panel));
                true
            }
        }
    }

    /// The hidden input of option `o`: a radio of a choice or group, a
    /// checkbox of flags.
    fn input(&mut self, o: &str, out: &mut Vec<(&'static str, Attr)>) {
        let c = self.d.class.clone();
        self.record(o);
        if self.initial.is_none() {
            self.initial = Some(o.to_owned());
        }
        if self.choice_like() {
            out.push(("type", Attr::S("radio".into())));
            out.push(("class", Attr::S(format!("krc-h {c}-r-{}", san(o)))));
            out.push(("name", self.control_name(format!("{}-r", self.token))));
            out.push(("id", Attr::S(self.radio_id(o))));
            out.push(("value", Attr::S(o.to_owned())));
            self.hidden(out);
            out.push(("checked", Attr::B(self.current() == Some(o))));
        } else {
            out.push(("type", Attr::S("checkbox".into())));
            out.push(("class", Attr::S(format!("krc-h {c}-c-{}", san(o)))));
            out.push(("name", self.control_name(self.check_id(o))));
            out.push(("id", Attr::S(self.check_id(o))));
            out.push(("value", Attr::S(o.to_owned())));
            self.hidden(out);
            out.push(("checked", Attr::B(self.flags.iter().any(|f| f == o))));
        }
        out.push(("disabled", Attr::B(self.is_disabled(o))));
    }
}

/// A method of the scope object.
struct Method<'a> {
    name: &'static str,
    inst: Rc<RefCell<Instance<'a>>>,
}

fn join(user: Option<String>, own: String) -> String {
    match user {
        Some(u) if !u.trim().is_empty() => format!("{u} {own}"),
        _ => own,
    }
}

impl<'a> HostFunction<'a> for Method<'a> {
    fn name(&self) -> &str {
        self.name
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let a0 = arg(args, 0);
        let mut inst = self.inst.borrow_mut();
        let c = inst.d.class.clone();
        let mut out: Vec<(&'static str, Attr)> = Vec::new();
        let s = |v: &str| Attr::S(v.to_owned());
        match self.name {
            "$root" => {
                out.push(("class", s(&c)));
                out.push(("style", s("display:contents")));
                if !inst.d.kz.is_empty() {
                    out.push(("data-kz", s(&inst.d.kz)));
                }
            }
            "$sentinel" => match inst.d.kind.as_str() {
                "group" => {
                    inst.record("");
                    out.push(("type", s("radio")));
                    out.push(("class", Attr::S(format!("krc-h {c}-r-x"))));
                    out.push(("name", inst.control_name(format!("{}-r", inst.token))));
                    out.push(("id", Attr::S(inst.radio_id(""))));
                    out.push(("value", s("")));
                    inst.hidden(&mut out);
                    if inst.d.needs_runtime {
                        out.push(("data-ka", s("x")));
                    }
                    out.push(("checked", Attr::B(inst.current() == Some(""))));
                }
                "toggle" => {
                    inst.record("on");
                    out.push(("type", s("checkbox")));
                    out.push(("class", Attr::S(format!("krc-h {c}-c"))));
                    out.push(("name", inst.control_name(inst.check_id("on"))));
                    out.push(("id", Attr::S(inst.check_id("on"))));
                    inst.hidden(&mut out);
                    out.push(("checked", Attr::B(inst.current() == Some("true"))));
                }
                _ => return Ok(Value::Null),
            },
            "$radio" | "$own" => {
                let Some(o) = option(&a0) else {
                    return Ok(Value::Null);
                };
                let panel = self.name == "$own";
                if inst.d.kind == "toggle"
                    || (panel && o.is_empty() && inst.d.kind == "group")
                    || !inst.owns(&o, panel)
                {
                    return Ok(Value::Null);
                }
                inst.input(&o, &mut out);
            }
            "$label" | "$alt" => {
                let Some(o) = option(&a0) else {
                    return Ok(Value::Null);
                };
                let alt = self.name == "$alt";
                if alt && (inst.d.kind != "group" || o.is_empty()) {
                    return Ok(Value::Null);
                }
                let target = if alt {
                    inst.radio_id("")
                } else if inst.choice_like() {
                    inst.radio_id(&o)
                } else {
                    inst.check_id(&o)
                };
                let key = if matches!(arg(args, 1), Value::Bool(true)) {
                    "data-kfor"
                } else {
                    "for"
                };
                out.push((key, Attr::S(target)));
                if !alt && inst.is_disabled(&o) {
                    out.push(("aria-disabled", s("true")));
                }
                if !inst.d.trigger_role.is_empty() {
                    out.push(("data-ka", s(if alt { "a" } else { "t" })));
                    out.push(("role", s(&inst.d.trigger_role)));
                    if !inst.d.haspopup.is_empty() {
                        out.push(("aria-haspopup", s(&inst.d.haspopup)));
                    }
                    if inst.d.sync_expanded {
                        let on = alt || inst.current() == Some(o.as_str());
                        out.push(("aria-expanded", s(if on { "true" } else { "false" })));
                    }
                    if inst.choice_like() {
                        out.push(("aria-controls", Attr::S(inst.panel_id(&o))));
                    }
                }
            }
            "$cls" | "$altCls" => {
                let o = option(&a0).unwrap_or_default();
                let user = primitive(&arg(args, 1));
                let own = if inst.d.kind == "toggle" {
                    format!("{c}-t")
                } else if self.name == "$altCls" {
                    format!("{c}-t-{0} {c}-ta-{0}", san(&o))
                } else {
                    format!("{c}-t-{}", san(&o))
                };
                return Ok(Value::str(join(user, own)));
            }
            "$close" => {
                let target = if inst.d.kind == "toggle" {
                    inst.check_id("on")
                } else {
                    inst.radio_id("")
                };
                let key = if matches!(a0, Value::Bool(true)) {
                    "data-kfor"
                } else {
                    "for"
                };
                out.push((key, Attr::S(target)));
                if !inst.d.trigger_role.is_empty() {
                    out.push(("data-ka", s("c")));
                    let item = if inst.d.item_role.is_empty() {
                        "button".to_owned()
                    } else {
                        inst.d.item_role.clone()
                    };
                    out.push(("role", Attr::S(item)));
                }
            }
            "$closeCls" => {
                let user = primitive(&a0);
                let own = if inst.d.kind == "toggle" {
                    format!("{c}-t")
                } else {
                    format!("{c}-t-x")
                };
                return Ok(Value::str(join(user, own)));
            }
            "$wrap" => {
                if inst.d.kind == "toggle" {
                    let negated = matches!(a0, Value::Bool(false));
                    return Ok(Value::str(format!(
                        "{c}-{}-on",
                        if negated { "n" } else { "p" }
                    )));
                }
                let o = option(&a0).unwrap_or_default();
                inst.record(&o);
                return Ok(Value::str(format!("{c}-p-{}", san(&o))));
            }
            "$live" => {
                inst.with_use(|u| u.live = true);
                out.push((
                    "class",
                    Attr::S(join(primitive(&a0), "krc-live".to_owned())),
                ));
            }
            "$panel" => {
                if inst.d.needs_runtime {
                    let o = option(&a0).unwrap_or_default();
                    out.push(("id", Attr::S(inst.panel_id(&o))));
                    out.push(("data-ka", s("p")));
                    let pr = inst.d.panel_role.clone();
                    if !pr.is_empty() {
                        out.push(("role", Attr::S(pr.clone())));
                        if inst.d.modal && (pr == "dialog" || pr == "alertdialog") {
                            out.push(("aria-modal", s("true")));
                        }
                        if matches!(pr.as_str(), "dialog" | "alertdialog" | "menu") {
                            out.push(("tabindex", s("-1")));
                            if let Some(l) = inst.label.clone().filter(|l| !l.is_empty()) {
                                out.push(("aria-label", Attr::S(l)));
                            }
                        }
                    }
                }
            }
            _ => return Ok(Value::Unknown),
        }
        drop(inst);
        let entries = out
            .into_iter()
            .filter(|(_, v)| !matches!(v, Attr::B(false)))
            .map(|(k, v)| {
                (
                    k.to_owned(),
                    match v {
                        Attr::S(s) => Value::str(s),
                        Attr::B(b) => Value::Bool(b),
                    },
                )
            })
            .collect();
        Ok(cx.object(entries))
    }
}

fn get_str<'a>(cx: &mut HostCall<'a, '_, '_>, v: &Value<'a>, key: &str) -> String {
    cx.get(v, key)
        .ok()
        .and_then(|x| primitive(&x))
        .unwrap_or_default()
}

/// Adds the markup helpers to a scope object.
pub(super) fn decorate<'a>(
    state: &Shared<'a>,
    cx: &mut HostCall<'a, '_, '_>,
    args: &[Value<'a>],
) -> Result<Value<'a>, Abort<'a>> {
    let scope = arg(args, 0);
    let desc = arg(args, 1);
    if !matches!(scope, Value::Object(_)) || !matches!(desc, Value::Object(_)) {
        return Ok(scope);
    }
    let token = primitive(&arg(args, 2)).unwrap_or_else(|| "k".into());
    let props = arg(args, 3);
    let label = primitive(&arg(args, 4));
    let mut d = Desc {
        kind: get_str(cx, &desc, "k"),
        class: get_str(cx, &desc, "c"),
        as_: get_str(cx, &desc, "as"),
        kz: get_str(cx, &desc, "kz"),
        trigger_role: get_str(cx, &desc, "tr"),
        item_role: get_str(cx, &desc, "it"),
        panel_role: get_str(cx, &desc, "pr"),
        haspopup: get_str(cx, &desc, "hp"),
        name: get_str(cx, &desc, "n"),
        ..Default::default()
    };
    d.sync_expanded = matches!(cx.get(&desc, "se"), Ok(Value::Bool(true)));
    d.modal = matches!(cx.get(&desc, "m"), Ok(Value::Bool(true)));
    d.needs_runtime = matches!(cx.get(&desc, "nr"), Ok(Value::Bool(true)));
    for (key, list) in [("o", &mut d.options), ("d", &mut d.disabled)] {
        if let Value::Object(o) = cx.get(&desc, key)? {
            *list = o
                .array_elements()
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .filter_map(|v| primitive(&v))
                .collect();
        }
    }
    let mut initial = Some(get_str(cx, &desc, "i"));
    let mut flags = Vec::new();
    if matches!(props, Value::Object(_)) {
        let mut chosen = cx.get(&props, "defaultValue")?;
        if matches!(chosen, Value::Undefined) {
            chosen = cx.get(&props, "value")?;
        }
        let list = match &chosen {
            Value::Object(o) => o.array_elements(),
            _ => None,
        };
        if let Some(list) = list {
            flags = list
                .into_iter()
                .flatten()
                .filter_map(|v| primitive(&v))
                .collect();
        } else if let Some(v) = primitive(&chosen) {
            initial = Some(v);
        } else if matches!(cx.get(&props, "defaultOpen")?, Value::Bool(true)) {
            initial = if d.kind == "toggle" {
                Some("true".into())
            } else {
                None
            };
        }
    }
    if d.kind == "flags"
        && let Some(i) = initial.take().filter(|i| !i.is_empty())
    {
        flags.push(i);
    }
    let range = d.options.clone();
    let inst = Rc::new(RefCell::new(Instance {
        d,
        token,
        initial,
        flags,
        label,
        owners: Vec::new(),
        state: state.clone(),
    }));
    // A range's stylesheet places every option on its grid.
    for o in &range {
        inst.borrow().record(o);
    }
    for name in [
        "$root",
        "$sentinel",
        "$radio",
        "$own",
        "$label",
        "$alt",
        "$cls",
        "$altCls",
        "$close",
        "$closeCls",
        "$wrap",
        "$panel",
        "$live",
    ] {
        let f = cx.host_function(Rc::new(Method {
            name,
            inst: inst.clone(),
        }));
        cx.set(&scope, name, f)?;
    }
    Ok(scope)
}

/// The default of a `createScope` context: a scope part rendered with no
/// provider above it (or a handle that is not passed down) reads it.
/// Its markup helpers report Go's error, so the part does not silently
/// render as a plain element.
pub(super) fn unbound<'a>(
    state: &Shared<'a>,
    cx: &mut HostCall<'a, '_, '_>,
) -> Result<Value<'a>, Abort<'a>> {
    let scope = cx.object(Vec::new());
    for name in [
        "$radio",
        "$own",
        "$label",
        "$alt",
        "$cls",
        "$altCls",
        "$close",
        "$closeCls",
        "$wrap",
        "$panel",
        "$live",
    ] {
        let f = cx.host_function(Rc::new(Unbound {
            name,
            state: state.clone(),
        }));
        cx.set(&scope, name, f)?;
    }
    Ok(scope)
}

struct Unbound<'a> {
    name: &'static str,
    state: Shared<'a>,
}

impl<'a> HostFunction<'a> for Unbound<'a> {
    fn name(&self) -> &str {
        self.name
    }

    fn call(&self, cx: &mut HostCall<'a, '_, '_>, _: &[Value<'a>]) -> Result<Value<'a>, Abort<'a>> {
        // The first helper each part's markup calls (krate-bundler's
        // scope_parts) reports, once per element.
        if !matches!(self.name, "$radio" | "$own" | "$close" | "$live") {
            return Ok(Value::Null);
        }
        let span = cx.span();
        let module = cx.evaluator().module().index();
        let mut st = self.state.borrow_mut();
        if let Some(&(path, source)) = st.sources.get(module)
            && !span.is_empty()
        {
            let before = &source[..(span.start as usize).min(source.len())];
            let line = before.matches('\n').count() + 1;
            let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
            let d = krate_diag::Diagnostic::error(format!(
                "CSS scope helper spread at line {line} is not bound to a scope handle: is there a `<Ctx.Provider value={{scope}}>` above it, or is the handle passed as a prop?"
            ))
            .with_span(path, line as i64, col as i64);
            if !st.diagnostics.contains(&d) {
                st.diagnostics.push(d);
            }
        }
        Ok(Value::Null)
    }
}
