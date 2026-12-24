//! Selection, commands and transfers of compiled pages: the natives their
//! part stands on (`Host::editing`), and the events an edit says.

use super::events::{dispatch, make_event, trust};
use super::web::{bytes, bytes_of};
use super::{H, dom, host, id_of, node};
use crate::object::{Kind, Obj};
use crate::object::E;
use crate::rt::{FnInfo, FnKind};
use crate::{Cx, R, V};
use krate_logic_abi::{Node, pack, unpack};
use std::borrow::Cow;

/// `editing(name, ...args)`. Numbers, booleans and nodes go to the host as
/// numbers, strings and arrays of bytes as strings. The answer is a list of
/// strings when the host gave any, else a list of numbers.
fn editing<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g> {
    let name = cx.to_string(args.first().copied().unwrap_or(V::Undef))?;
    let mut numbers = Vec::new();
    let mut strings: Vec<Vec<u8>> = Vec::new();
    for v in args.iter().skip(1) {
        match *v {
            V::Undef => {}
            V::Null => numbers.push(-1.0),
            V::Num(n) => numbers.push(n),
            V::Bool(on) => numbers.push(f64::from(u8::from(on))),
            V::Obj(Obj {
                kind: Kind::Host(super::HostKind::Node(id)),
                ..
            }) => numbers.push(id.0 as f64),
            V::Obj(_) => match id_of(cx, *v) {
                // The document and other nodes that are objects of their own.
                Ok(id) => numbers.push(id.0 as f64),
                Err(_) => {
                    cx.caught();
                    strings.push(bytes_of(cx, *v)?);
                }
            },
            _ => strings.push(cx.to_string(*v)?.into_bytes()),
        }
    }
    let items: Vec<&[u8]> = strings.iter().map(Vec::as_slice).collect();
    let answer = host(cx).editing(&name, &numbers, &pack(&[], &items));
    let (numbers, items) = unpack(&answer);
    if name == "dtFileBytes" || name == "clipReadFormat" {
        return Ok(items.first().map_or(V::Undef, |b| bytes(cx, b)));
    }
    if items.is_empty() {
        return Ok(cx.array(numbers.iter().map(|n| V::Num(*n)).collect()));
    }
    let all = items
        .iter()
        .map(|b| cx.str(&String::from_utf8_lossy(b)))
        .collect();
    Ok(cx.array(all))
}

fn of_number<'g>(cx: Cx<'g>, n: f64) -> V<'g> {
    if n < 0.0 {
        V::Null
    } else {
        node(cx, Node(n as u64))
    }
}

pub(super) fn install<'g>(cx: Cx<'g>, native: &'g Obj<'g>) {
    static EDITING: FnInfo = FnInfo::new(
        "editing",
        |cx, _, _, a| editing(cx, a),
        1,
        FnKind::Arrow,
    );
    static NODE_OF: FnInfo = FnInfo::new(
        "nodeOf",
        |cx, _, _, a| {
            let n = cx.to_num(a.first().copied().unwrap_or(V::Null))?;
            Ok(of_number(cx, n))
        },
        1,
        FnKind::Arrow,
    );
    static ON_USER: FnInfo = FnInfo::new(
        "onUser",
        |cx, _, _, a| {
            dom(cx)
                .hooks
                .user
                .set(a.first().copied().unwrap_or(V::Undef));
            Ok(V::Undef)
        },
        1,
        FnKind::Arrow,
    );
    static ON_POPOVER: FnInfo = FnInfo::new(
        "onPopover",
        |cx, _, _, a| {
            dom(cx)
                .hooks
                .popover
                .set(a.first().copied().unwrap_or(V::Undef));
            Ok(V::Undef)
        },
        1,
        FnKind::Arrow,
    );
    for f in [&EDITING, &NODE_OF, &ON_USER, &ON_POPOVER] {
        cx.define(native, cx.atom(f.name), cx.func(f, &[]), E);
    }
}

impl<'g> crate::rt::Ctx<'g> {
    /// Tells the part that has popovers, when the page has it; whether it
    /// did something.
    pub(super) fn popover(&'g self, kind: &str, target: Option<Node>) -> bool {
        let hook = dom(self).hooks.popover.get();
        if !matches!(hook, V::Obj(_)) {
            return false;
        }
        let at = target.map_or(V::Null, |t| node(self, t));
        match self.call(hook, V::Undef, &[self.str(kind), at]) {
            Ok(done) => done.truthy(),
            Err(_) => {
                self.report();
                false
            }
        }
    }

    /// What the renderer says of an edit, the clipboard, a drag or the
    /// selection (`krate_doc::editing::script::Scripted::told`). True when a
    /// listener prevented what comes next.
    pub fn told(&'g self, name: &str, numbers: &[f64], strings: &[Cow<'_, str>]) -> bool {
        let n = |i: usize| numbers.get(i).copied().unwrap_or(-1.0);
        let kind = n(0) as u32;
        let target = Node(n(1).max(0.0) as u64);
        match kind {
            100 => {
                self.css_event(name, target, numbers, strings);
                return false;
            }
            5 => {
                self.edited(numbers.get(3..).unwrap_or_default(), strings);
                return false;
            }
            6 => {
                self.submit_implicitly(target);
                return false;
            }
            _ => {}
        }
        // A `change` that was said: not again when a script takes the focus.
        let held = dom(self).held.borrow().as_ref().map(|h| h.0);
        if name == "change" && held == Some(target) {
            super::element::hold(self, target);
        }
        let hook = dom(self).hooks.user.get();
        if !matches!(hook, V::Obj(_)) {
            return self.told_plainly(name, numbers, strings);
        }
        let o = self.object();
        let set = |name: &str, v: V<'g>| self.define(o, self.atom(name), v, 7);
        let flags = n(2) as u32;
        set("kind", V::Num(kind.into()));
        set("type", self.str(name));
        set("target", V::Num(n(1)));
        set("bubbles", V::Bool(flags & 1 != 0));
        set("cancelable", V::Bool(flags & 2 != 0));
        set("top", V::Bool(flags & 4 != 0));
        let text = |i: usize| strings.get(i).map_or("", |s| &**s);
        match kind {
            2 => {
                set("composing", V::Bool(n(3) != 0.0));
                set("inputType", self.str(text(0)));
                set(
                    "data",
                    if n(4) != 0.0 {
                        self.str(text(1))
                    } else {
                        V::Null
                    },
                );
                set(
                    "transfer",
                    if n(5) < 0.0 { V::Null } else { V::Num(n(5)) },
                );
                let ranges = numbers.get(6..).unwrap_or_default();
                set(
                    "ranges",
                    self.array(ranges.iter().map(|r| V::Num(*r)).collect()),
                );
            }
            3 => set("transfer", V::Num(n(3))),
            4 => {
                for (i, name) in ["transfer", "x", "y", "buttons", "mods", "related"]
                    .iter()
                    .enumerate()
                {
                    set(name, V::Num(n(3 + i)));
                }
            }
            _ => {}
        }
        match self.call(hook, V::Undef, &[V::Obj(o)]) {
            Ok(prevented) => prevented.truthy(),
            Err(_) => {
                self.report();
                false
            }
        }
    }

    /// The same for a page whose scripts name nothing an event could carry:
    /// one without transfers and ranges, made here.
    /// Tells what a host on its own has of CSS animations and transitions;
    /// a renderer says each by `user_event`. Whether there was any.
    pub(crate) fn hear_animations(&'g self) -> bool {
        let answer = host(self).editing("animHear", &[], &pack(&[], &[]));
        let (numbers, items) = unpack(&answer);
        for (n, s) in numbers.chunks_exact(3).zip(items.chunks_exact(2)) {
            let kind = String::from_utf8_lossy(&s[0]);
            let said = [String::from_utf8_lossy(&s[1])];
            self.told(&kind, &[100.0, n[0], 3.0, n[1], n[2]], &said);
        }
        !numbers.is_empty()
    }

    pub(crate) fn next_animation_event(&'g self) -> Option<f64> {
        let answer = host(self).editing("animNext", &[], &pack(&[], &[]));
        unpack(&answer).0.first().copied()
    }

    /// An event of a CSS animation or transition: `name` is its type, the
    /// numbers have the elapsed seconds and the pseudo-element after the
    /// target, the string the animation's name or the property.
    fn css_event(&'g self, name: &str, target: Node, numbers: &[f64], strings: &[Cow<'_, str>]) {
        let init = self.object();
        let set = |name: &str, v: V<'g>| self.define(init, self.atom(name), v, 7);
        let said = strings.first().map_or("", |s| &**s);
        let animation = name.starts_with("animation");
        set(if animation { "animationName" } else { "propertyName" }, self.str(said));
        set("elapsedTime", V::Num(numbers.get(3).copied().unwrap_or(0.0)));
        let pseudo = numbers.get(4).copied().unwrap_or(0.0) as usize;
        set("pseudoElement", self.str(["", "::before", "::after"][pseudo.min(2)]));
        let atom = self.atom(name);
        let ev = make_event(self, H::UiEvent, atom, true, true, V::Obj(init));
        let target = node(self, target);
        if ev.and_then(|ev| dispatch(self, target, trust(self, ev)?)).is_err() {
            self.report();
        }
        self.run_jobs();
    }

    fn told_plainly(&'g self, name: &str, numbers: &[f64], strings: &[Cow<'_, str>]) -> bool {
        let n = |i: usize| numbers.get(i).copied().unwrap_or(0.0);
        let flags = n(2) as u32;
        let init = self.object();
        if n(0) == 2.0 {
            let set = |name: &str, v: V<'g>| self.define(init, self.atom(name), v, 7);
            let text = |i: usize| strings.get(i).map_or("", |s| &**s);
            set("inputType", self.str(text(0)));
            let data = if n(4) != 0.0 {
                self.str(text(1))
            } else {
                V::Null
            };
            set("data", data);
            set("isComposing", V::Bool(n(3) != 0.0));
        }
        let ev = make_event(
            self,
            H::UiEvent,
            self.atom(name),
            flags & 1 != 0,
            flags & 2 != 0,
            V::Obj(init),
        );
        let target = node(self, Node(n(1).max(0.0) as u64));
        match ev.and_then(|ev| dispatch(self, target, trust(self, ev)?)) {
            Ok(go) => !go,
            Err(_) => {
                self.report();
                false
            }
        }
    }

    /// What an edit of the user did to the document: trees it put back are no
    /// longer detached ones, and observers hear of it.
    fn edited(&'g self, changes: &[f64], strings: &[Cow<'_, str>]) {
        let to = dom(self).hooks.mutation.get();
        for (change, texts) in changes.chunks_exact(6).zip(strings.chunks_exact(2)) {
            let (kind, id) = (change[0] as u32, Node(change[1] as u64));
            if kind == 0 {
                dom(self).detached.borrow_mut().remove(&id);
            }
            if !matches!(to, V::Obj(_)) {
                continue;
            }
            let none = || self.array(Vec::new());
            let one = || self.array(vec![node(self, id)]);
            let old = |on: bool, i: usize| if on { self.str(&texts[i]) } else { V::Null };
            let (name, target, added, removed, attribute, was) = match kind {
                0 | 1 => (
                    "childList",
                    of_number(self, change[2]),
                    if kind == 0 { one() } else { none() },
                    if kind == 1 { one() } else { none() },
                    V::Null,
                    V::Null,
                ),
                2 => (
                    "characterData",
                    node(self, id),
                    none(),
                    none(),
                    V::Null,
                    old(true, 0),
                ),
                _ => (
                    "attributes",
                    node(self, id),
                    none(),
                    none(),
                    old(true, 0),
                    old(change[5] != 0.0, 1),
                ),
            };
            let args = [
                self.str(name),
                target,
                added,
                removed,
                of_number(self, change[3]),
                of_number(self, change[4]),
                attribute,
                was,
            ];
            if self.call(to, V::Undef, &args).is_err() {
                self.report();
            }
        }
    }
}
