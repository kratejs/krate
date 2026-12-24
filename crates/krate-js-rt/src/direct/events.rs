//! `packages/runtime/src/events.ts`: from the listener on the root to the
//! handlers, and what `onChange` does to a text field.
//!
//! The event object a handler gets is only made when a handler reads its
//! arguments. Handlers stay in the table the compiled code puts on the node.

use super::signals::{during_event, flush_now};
use super::{Core, Fun, Var, own_slot as own};
use crate::dom::direct::{event_data, host_of, marked, node_id};
use crate::object::{Kind, Obj};
use crate::rt::{Cx, FnInfo, FnKind, Module, P, arg};
use crate::value::{Atom, R, V};
use krate_logic_abi::Node;
use smallvec::SmallVec;
use std::cell::Cell;

static HANDLER: FnInfo = FnInfo::new(
    "",
    |cx, env, this, args| match cx.call(env[0], V::Undef, &[])? {
        f @ V::Obj(o) if o.func().is_some() => cx.call(f, this, &[arg(args, 0)]),
        _ => Ok(V::Undef),
    },
    1,
    FnKind::Function,
);

/// `dispatch` of the client helpers: a handler that is looked up when it runs.
pub fn handler<'g>(cx: Cx<'g>, _: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    Ok(cx.func(&HANDLER, &[arg(args, 0)]))
}

/// The event as handlers see it, made for the first that looks.
struct Synthetic<'g> {
    c: Core<'g>,
    native: V<'g>,
    target: V<'g>,
    kind: &'static str,
    /// The object, and the proxy handlers get.
    made: Cell<Option<(&'g Obj<'g>, V<'g>)>>,
}

impl<'g> Synthetic<'g> {
    fn get(&self) -> R<'g, (&'g Obj<'g>, V<'g>)> {
        if let Some(m) = self.made.get() {
            return Ok(m);
        }
        let cx = self.c.cx;
        let (V::Obj(proto), V::Obj(traps)) = (self.c.v(Var::EventProto), self.c.v(Var::EventTraps))
        else {
            return cx.type_error("the event layer has not started");
        };
        let o = cx.alloc_with(proto, Kind::Plain);
        let Some(e) = event_data(self.native) else {
            return cx.type_error("not an event");
        };
        let kind = if self.kind.is_empty() {
            let own = e.kind.get();
            match cx.atom_name(own).as_str() {
                "focusin" => cx.str("focus"),
                "focusout" => cx.str("blur"),
                _ => cx.atom_value(own),
            }
        } else {
            cx.str(self.kind)
        };
        for (name, v) in [
            ("type", kind),
            ("target", self.target),
            ("currentTarget", V::Null),
            ("nativeEvent", self.native),
            ("defaultPrevented", V::Bool(e.prevented.get())),
        ] {
            cx.define(o, cx.atom(name), v, 7);
        }
        let made = (
            o,
            V::Obj(cx.alloc(P::Object, Kind::Proxy(o, Cell::new(traps)))),
        );
        self.made.set(Some(made));
        Ok(made)
    }

    fn stopped(&self) -> bool {
        let stopped = self
            .made
            .get()
            .and_then(|m| own(m.0, self.c.known().stopped));
        stopped.is_some_and(V::truthy)
    }

    /// Calls one handler with the node it is on.
    fn call(&self, f: V<'g>, on: V<'g>) -> R<'g> {
        let cx = self.c.cx;
        let mut f = f;
        if let V::Obj(o) = f
            && let Some(h) = o.func()
            && std::ptr::eq(h.info, &HANDLER)
        {
            // What it gets may look at the event, the lookup does not.
            f = cx.call(h.env[0], V::Undef, &[])?;
            match f {
                V::Obj(o) if o.func().is_some() => {}
                _ => return Ok(V::Undef),
            }
        }
        if let V::Obj(o) = f
            && o.func().is_some_and(|f| f.info.quiet)
        {
            return cx.call(f, V::Undef, &[]);
        }
        let (e, seen) = self.get()?;
        cx.define(e, self.c.known().current_target, on, 7);
        cx.call(f, V::Undef, &[seen])
    }

    fn end(&self) {
        if let Some((e, _)) = self.made.get() {
            let cx = self.c.cx;
            cx.define(e, self.c.known().current_target, V::Null, 7);
        }
    }
}

/// The first error of a handler is kept until the dispatch is over.
fn keep<'g>(c: Core<'g>, r: R<'g>) {
    if r.is_err() {
        let e = c.cx.caught();
        if !c.on(Var::HasCaught) {
            c.s(Var::HasCaught, V::Bool(true));
            c.s(Var::Caught, e);
        }
    }
}

fn rethrow<'g>(c: Core<'g>) -> R<'g, ()> {
    if c.on(Var::HasCaught) {
        c.s(Var::HasCaught, V::Bool(false));
        return c.cx.throw(c.swap(Var::Caught, V::Undef));
    }
    Ok(())
}

/// `emit`: the handlers named `name` along the path of `target`. Phases: 1
/// capture, 2 bubble, 3 both.
fn emit<'g>(
    c: Core<'g>,
    native: V<'g>,
    name: Atom,
    target: V<'g>,
    phases: u8,
    kind: &'static str,
) -> R<'g, ()> {
    let cx = c.cx;
    let captured = match c.v(Var::Captured) {
        o @ V::Obj(_) => cx.get_atom(o, name)?.truthy(),
        // A runtime that does not know which names have one.
        _ => true,
    };
    let capture =
        (phases & 1 != 0 && captured).then(|| cx.atom(&format!("{}$", cx.atom_name(name))));
    let bubble = (phases & 2 != 0).then_some(name);
    if capture.is_none() && bubble.is_none() {
        return Ok(());
    }
    let (table, portal) = (c.known().handlers, c.known().portal);
    let host = host_of(cx);
    let mut down: SmallVec<[(V<'g>, V<'g>); 4]> = SmallVec::new();
    let mut up: SmallVec<[(V<'g>, V<'g>); 4]> = SmallVec::new();
    let mut at = node_id(target);
    while let Some(id) = at {
        let mut next = None;
        if let Some(o) = marked(cx, id) {
            if let Some(V::Obj(t)) = own(o, table) {
                let find = |a: Option<Atom>, to: &mut SmallVec<[(V<'g>, V<'g>); 4]>| {
                    if let Some(f) = a.and_then(|a| own(t, a)).filter(|f| f.truthy()) {
                        to.push((V::Obj(o), f));
                    }
                };
                find(capture, &mut down);
                find(bubble, &mut up);
            }
            // The content of a portal goes on at its anchor.
            next = own(o, portal).and_then(node_id);
        }
        at = next.or_else(|| host.parent(id));
    }
    if down.is_empty() && up.is_empty() {
        return Ok(());
    }
    // Events of a text are reported for its element.
    let mut target = target;
    if let Some(id) = node_id(target)
        && host.node_type(id) == 3
        && let Some(p) = host.parent(id)
    {
        target = crate::dom::node(cx, p);
    }
    let e = Synthetic {
        c,
        native,
        target,
        kind,
        made: Cell::new(None),
    };
    for (on, f) in down.iter().rev().chain(&up) {
        if e.stopped() {
            break;
        }
        keep(c, e.call(*f, *on));
    }
    e.end();
    Ok(())
}

/// `dispatchRoot`: an event that reached the listener on the root.
fn dispatch_root<'g>(c: Core<'g>, native: V<'g>, capture: bool) -> R<'g, ()> {
    let cx = c.cx;
    if c.num(Var::Muted) > 0.0 {
        return Ok(());
    }
    let (V::Obj(o), Some(e)) = (native, event_data(native)) else {
        return cx.type_error("not an event");
    };
    // Several roots can be on the path: the first takes the whole of it.
    let known = c.known();
    let flag = if capture {
        known.captured_flag
    } else {
        known.bubbled_flag
    };
    if own(o, flag).is_some_and(V::truthy) {
        return Ok(());
    }
    cx.define(o, flag, V::Num(1.0), 7);
    let kind = cx.atom_name(e.kind.get());
    let name = match kind.as_str() {
        "dblclick" => cx.atom("doubleclick"),
        "focusin" => cx.atom("focus"),
        "focusout" => cx.atom("blur"),
        _ => e.kind.get(),
    };
    let plugin = matches!(&*kind, "change" | "beforeinput");
    if capture {
        if plugin {
            return Ok(());
        }
        if let known @ V::Obj(_) = c.v(Var::Captured)
            && !cx.get_atom(known, name)?.truthy()
        {
            return Ok(());
        }
    }
    let target = e.target();
    during_event(c, e.kind.get(), !capture, || {
        if !plugin {
            emit(c, native, name, target, if capture { 1 } else { 2 }, "")?;
        }
        if !capture {
            match &*kind {
                "change" | "input" | "click" => change(c, native, &kind)?,
                "compositionend" | "beforeinput" if c.fun(Fun::BeforeInputPlugin).is_some() => {
                    c.call(Fun::BeforeInputPlugin, &[native])?;
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    rethrow(c)
}

pub fn on_root_capture<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    dispatch_root(Core::new(cx, m), arg(args, 0), true).map(|()| V::Undef)
}

pub fn on_root_bubble<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    dispatch_root(Core::new(cx, m), arg(args, 0), false).map(|()| V::Undef)
}

pub fn dispatch_both<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    dispatch_root(c, arg(args, 0), arg(args, 1).truthy()).map(|()| V::Undef)
}

const TEXT_TYPES: &[&str] = &[
    "",
    "text",
    "email",
    "password",
    "search",
    "tel",
    "url",
    "number",
    "date",
    "datetime",
    "datetime-local",
    "month",
    "week",
    "time",
    "color",
];

/// A text field or a text area: its value is what the user types.
fn text_field(cx: Cx<'_>, id: Node) -> bool {
    let host = host_of(cx);
    match host.local_name(id).as_str() {
        "textarea" => true,
        "input" => {
            let kind = host.attribute(id, "type").unwrap_or_default();
            // Of a type nobody knows the source reads what the DOM gives.
            TEXT_TYPES.contains(&kind.as_str())
        }
        _ => false,
    }
}

/// `changePlugin`: `onChange` of the field an event came from.
fn change<'g>(c: Core<'g>, native: V<'g>, kind: &str) -> R<'g, ()> {
    let cx = c.cx;
    // A build without form controls has no `onChange` either.
    if c.fun(Fun::ChangePlugin).is_none() {
        return Ok(());
    }
    let Some(target) = event_data(native).map(|e| e.target()) else {
        return Ok(());
    };
    let Some(id) = node_id(target) else {
        return Ok(());
    };
    let host = host_of(cx);
    if host.node_type(id) != 1 {
        return Ok(());
    }
    if !text_field(cx, id) {
        if matches!(&*host.local_name(id), "input" | "select") {
            c.call(Fun::ChangePlugin, &[native])?;
        }
        return Ok(());
    }
    let V::Obj(field) = target else {
        return Ok(());
    };
    if kind == "click" {
        return Ok(());
    }
    // Once for each value it gets.
    let now = host.value(id).unwrap_or_default();
    let known = c.known().value;
    if let Some(V::Str(s)) = own(field, known)
        && s.utf8() == now
    {
        return Ok(());
    }
    cx.define(field, known, cx.str(&now), 7);
    emit(c, native, cx.atom("change"), target, 3, "change")?;
    restore(c, field, id)
}

/// `restore`: a controlled field shows its state after `onChange`.
fn restore<'g>(c: Core<'g>, field: &'g Obj<'g>, id: Node) -> R<'g, ()> {
    let cx = c.cx;
    let Some(controls @ V::Obj(_)) = own(field, c.known().controls) else {
        return Ok(());
    };
    flush_now(c)?;
    let value = cx.get_named(controls, "value")?;
    if value.truthy() {
        let v = cx.call(value, controls, &[])?;
        set_text_value(cx, field, id, v)?;
    }
    let checked = cx.get_named(controls, "checked")?;
    if checked.truthy() {
        let v = cx.call(checked, controls, &[])?;
        if !v.nullish() {
            cx.set_named(V::Obj(field), "checked", V::Bool(v.truthy()))?;
            cx.define(field, cx.atom("__kv"), cx.str(&v.truthy().to_string()), 7);
        }
    }
    Ok(())
}

/// `krateSetControl` for the value of a text field or a text area.
pub(super) fn set_text_value<'g>(cx: Cx<'g>, field: &'g Obj<'g>, id: Node, v: V<'g>) -> R<'g, ()> {
    if v.nullish() {
        return Ok(());
    }
    let host = host_of(cx);
    let s = cx.to_js(v)?;
    let text = s.utf8();
    if host.value(id).as_deref() != Some(&*text) {
        host.set_value(id, &text);
    }
    if host.local_name(id) == "textarea" {
        // Its default is its content.
        let was = cx.get_named(V::Obj(field), "defaultValue")?;
        if !was.strict_eq(V::Str(s)) {
            cx.set_named(V::Obj(field), "defaultValue", V::Str(s))?;
        }
    } else {
        // The attribute follows, except in a number field being edited.
        let editing =
            || host.attribute(id, "type").as_deref() == Some("number") && host.active() == Some(id);
        if host.attribute(id, "value").unwrap_or_default() != text && !editing() {
            cx.set_named(V::Obj(field), "defaultValue", V::Str(s))?;
        }
    }
    cx.define(field, cx.atom("__kv"), V::Str(s), 7);
    Ok(())
}

/// The part of `krateSetControl` that is here; the rest stays compiled.
pub fn set_control<'g>(cx: Cx<'g>, _: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let V::Str(what) = arg(args, 1) else {
        return None;
    };
    let V::Obj(field) = arg(args, 0) else {
        return None;
    };
    let id = node_id(arg(args, 0))?;
    if what.ascii() != Some("value") || !text_field(cx, id) {
        return None;
    }
    let r = set_text_value(cx, field, id, arg(args, 2));
    Some(r.map(|()| V::Undef))
}

/// What the name of a property says about the handler it has.
#[derive(Clone, Copy)]
pub struct Named {
    /// The name in the table of the element, with a `$` for the capture phase.
    key: Atom,
    /// What the root listens to; none leaves it to the compiled function.
    listens: Option<Atom>,
    change: bool,
}

// Events that are listened to on the element.
const DIRECT: &[&str] = &[
    "scroll",
    "scrollend",
    "load",
    "error",
    "abort",
    "cancel",
    "close",
    "invalid",
    "toggle",
    "beforetoggle",
    "mouseenter",
    "mouseleave",
    "pointerenter",
    "pointerleave",
    "canplay",
    "canplaythrough",
    "durationchange",
    "emptied",
    "encrypted",
    "ended",
    "loadeddata",
    "loadedmetadata",
    "loadstart",
    "pause",
    "play",
    "playing",
    "progress",
    "ratechange",
    "resize",
    "seeked",
    "seeking",
    "stalled",
    "suspend",
    "timeupdate",
    "volumechange",
    "waiting",
];

/// `krateEventName`, and where the handler belongs.
fn named(cx: Cx<'_>, prop: &str) -> Option<Named> {
    let name = prop.get(2..)?;
    let pointer = matches!(name, "GotPointerCapture" | "LostPointerCapture");
    let short = name
        .strip_suffix("Capture")
        .filter(|s| !s.is_empty() && !pointer);
    let mut lower = short.unwrap_or(name).to_ascii_lowercase();
    let listens = match lower.as_str() {
        "beforeinput" => None,
        n if DIRECT.contains(&n) || short.is_some() => None,
        "doubleclick" => Some("dblclick"),
        "focus" => Some("focusin"),
        "blur" => Some("focusout"),
        n => Some(n),
    };
    let listens = listens.map(|n| cx.atom(n));
    let change = lower == "change" && short.is_none();
    if short.is_some() {
        lower.push('$');
    }
    Some(Named {
        key: cx.atom(&lower),
        listens,
        change,
    })
}

/// The root of the page, when all there is listens on it.
fn only_root<'g>(c: Core<'g>) -> Option<Node> {
    let (V::Obj(roots), true) = (c.v(Var::Roots), c.has(Var::Roots)) else {
        return None;
    };
    let Kind::Set(roots) = &roots.kind else {
        return None;
    };
    let roots = roots.borrow();
    if roots.len() != 1 {
        return None;
    }
    let id = node_id(roots.entries().next()?.0)?;
    let host = host_of(c.cx);
    match host.element_by_id("root") {
        Some(now) => now == id,
        None => host.local_name(id) == "body" && host.is_connected(id),
    }
    .then_some(id)
}

/// `krateOn` of an event the root listens to already.
pub fn on<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let c = Core::new(cx, m);
    let (V::Obj(el), V::Str(prop), f) = (arg(args, 0), arg(args, 1), arg(args, 2)) else {
        return None;
    };
    let id = node_id(arg(args, 0))?;
    if !matches!(f, V::Obj(o) if o.func().is_some()) {
        return None;
    }
    let is = c.handler_name(cx.str_atom(prop), || named(cx, prop.ascii()?))?;
    let V::Obj(Obj {
        kind: Kind::Set(all),
        ..
    }) = c.v(Var::AllTypes)
    else {
        return None;
    };
    let known = |a: Atom| all.borrow().has(cx.atom_value(a));
    is.listens.filter(|a| known(*a))?;
    if is.change && !(known(cx.atom("input")) && known(cx.atom("click"))) {
        return None;
    }
    only_root(c)?;
    let host = host_of(cx);
    if host
        .attribute(id, &prop.ascii()?.to_ascii_lowercase())
        .is_some()
    {
        return None;
    }
    let table = match own(el, c.known().handlers) {
        Some(V::Obj(t)) => t,
        Some(_) => return None,
        None => {
            let t = cx.object();
            cx.add(el, c.known().handlers, V::Obj(t), crate::object::DEFAULT);
            t
        }
    };
    let run = || {
        cx.set_atom(V::Obj(table), is.key, f)?;
        if is.change {
            track(c, el, id)?;
        }
        Ok(V::Undef)
    };
    Some(run())
}

/// `track`: what a field has now, to know a change by.
fn track<'g>(c: Core<'g>, el: &'g Obj<'g>, id: Node) -> R<'g, ()> {
    let (cx, a) = (c.cx, c.known().value);
    let field = matches!(host_of(cx).local_name(id).as_str(), "input" | "textarea");
    if !field || own(el, a).is_some_and(|v| !matches!(v, V::Undef)) {
        return Ok(());
    }
    let kind = cx.get_named(V::Obj(el), "type")?;
    let check = matches!(kind, V::Str(s) if matches!(&*s.utf8(), "checkbox" | "radio"));
    let v = cx.get_named(V::Obj(el), if check { "checked" } else { "value" })?;
    let v = cx.str(&cx.to_string(v)?);
    cx.set_atom(V::Obj(el), a, v)
}

/// A handler of an element, which `krateOn` of the runtime sets when it is
/// not one of the usual.
pub fn set_handler<'g>(c: Core<'g>, el: V<'g>, key: V<'g>, f: V<'g>) -> R<'g, ()> {
    match on(c.cx, c.m, &[el, key, f]) {
        Some(r) => r.map(drop),
        None => c.call(Fun::On, &[el, key, f]).map(drop),
    }
}
