//! DOM objects in Rust over the document of a [`Host`].
//!
//! A node has one object at a time, made when a script first meets it. It
//! stays while the node is in the document or anything refers to a node of
//! its detached tree; then the tree is freed. Listeners belong to the node,
//! so an event only makes objects for the nodes that listen.
//!
//! What the trial's pages need is here; the rest of the platform is named in
//! the report.

use crate::builtins::{methods, now};
use crate::heap::Tracer;
use crate::object::{C, E, IterState, Kind, Obj};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, ModInfo, P, arg};
use crate::value::*;
use krate_logic_abi::{Host, Node as NodeId, inserted};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;

/// Prototypes of the platform's objects.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum H {
    EventTarget,
    Node,
    Element,
    HtmlElement,
    SvgElement,
    Text,
    Comment,
    Document,
    Fragment,
    Event,
    UiEvent,
    CustomEvent,
    List,
    Style,
    ClassList,
    Dataset,
    Url,
    Params,
    Signal,
    Controller,
    Rect,
}
impl H {
    pub const COUNT: usize = H::Rect as usize + 1;
}

pub enum HostKind<'g> {
    Node(NodeId),
    /// The children of a node as they are now; only elements when set.
    Children(NodeId, bool),
    List(Vec<V<'g>>),
    Dataset(NodeId),
    Style(NodeId),
    ClassList(NodeId),
    Event(Box<EventData<'g>>),
    /// The parts of an address, as `Host::parse_url` gives them.
    Url(RefCell<Vec<String>>),
    Params(RefCell<Vec<(String, String)>>),
    /// Aborted, and why.
    Signal(Cell<bool>, Cell<V<'g>>),
}

pub struct EventData<'g> {
    pub kind: Cell<Atom>,
    pub bubbles: Cell<bool>,
    pub cancelable: Cell<bool>,
    pub prevented: Cell<bool>,
    stop: Cell<u8>,
    phase: Cell<u8>,
    passive: Cell<bool>,
    target: Cell<V<'g>>,
    current: Cell<V<'g>>,
    time: f64,
}

impl<'g> HostKind<'g> {
    /// Has members that no shape knows.
    pub fn exotic(&self) -> bool {
        matches!(
            self,
            HostKind::Children(..) | HostKind::List(_) | HostKind::Dataset(_) | HostKind::Style(_)
        )
    }

    pub fn trace(&self, t: &mut Tracer<'g>) {
        match self {
            HostKind::List(l) => l.iter().for_each(|v| t.value(*v)),
            HostKind::Event(e) => {
                t.value(e.target.get());
                t.value(e.current.get());
            }
            HostKind::Signal(_, r) => t.value(r.get()),
            _ => {}
        }
    }
}

#[derive(Clone)]
struct Listener<'g> {
    kind: Atom,
    f: V<'g>,
    capture: bool,
    once: bool,
    passive: bool,
    id: u64,
}

/// Who listens: nodes by id, everything else by its object.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Who {
    Node(NodeId),
    Object(usize),
}

struct Timer<'g> {
    id: u32,
    at: f64,
    every: Option<f64>,
    f: V<'g>,
    args: Vec<V<'g>>,
}

pub struct Dom<'g> {
    pub host: Box<dyn Host>,
    wrappers: RefCell<FastMap<NodeId, &'g Obj<'g>>>,
    listeners: RefCell<FastMap<Who, Vec<Listener<'g>>>>,
    /// Objects other than nodes that listen, with their marks.
    targets: RefCell<FastMap<usize, &'g Obj<'g>>>,
    /// Roots of trees outside the document.
    detached: RefCell<HashSet<NodeId>>,
    seen: RefCell<HashSet<NodeId>>,
    timers: RefCell<Vec<Timer<'g>>>,
    frames: RefCell<Vec<(u32, V<'g>)>>,
    /// Tasks that are ready, in order.
    tasks: RefCell<std::collections::VecDeque<(V<'g>, V<'g>, Vec<V<'g>>)>>,
    next: Cell<u32>,
    event: Cell<V<'g>>,
    pub known: RefCell<Vec<&'static ModInfo>>,
    state: Cell<V<'g>>,
    ready: Cell<&'static str>,
    /// The names of the handler properties of events.
    on: RefCell<FastMap<Atom, Atom>>,
}

impl<'g> Dom<'g> {
    pub(crate) fn trace_roots(&self, t: &mut Tracer<'g>) {
        self.seen.borrow_mut().clear();
        for (id, o) in self.wrappers.borrow().iter() {
            if self.host.is_connected(*id) {
                t.obj(o);
            }
        }
        for (who, list) in self.listeners.borrow().iter() {
            if matches!(who, Who::Node(id) if self.host.is_connected(*id)) {
                list.iter().for_each(|l| t.value(l.f));
            }
        }
        for x in self.timers.borrow().iter() {
            t.value(x.f);
            x.args.iter().for_each(|v| t.value(*v));
        }
        self.frames.borrow().iter().for_each(|f| t.value(f.1));
        for (f, this, args) in self.tasks.borrow().iter() {
            t.value(*f);
            t.value(*this);
            args.iter().for_each(|v| t.value(*v));
        }
        t.value(self.event.get());
        t.value(self.state.get());
    }

    /// Marks what a reachable object of a detached tree or a listening
    /// object keeps; whether that was anything.
    pub(crate) fn trace_nodes(&self, t: &mut Tracer<'g>) -> bool {
        let mut any = false;
        let wrappers = self.wrappers.borrow();
        let listeners = self.listeners.borrow();
        let mut seen = self.seen.borrow_mut();
        for (id, o) in wrappers.iter() {
            if !o.mark.get() || self.host.is_connected(*id) {
                continue;
            }
            let root = self.host.ancestors(*id).last().copied().unwrap_or(*id);
            if !seen.insert(root) {
                continue;
            }
            any = true;
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                if let Some(w) = wrappers.get(&id) {
                    t.obj(w);
                }
                if let Some(l) = listeners.get(&Who::Node(id)) {
                    l.iter().for_each(|l| t.value(l.f));
                }
                stack.extend(self.host.children(id));
                stack.extend(self.host.template_contents(id));
            }
        }
        for (at, o) in self.targets.borrow().iter() {
            if o.mark.get() {
                for l in listeners.get(&Who::Object(*at)).into_iter().flatten() {
                    if let V::Obj(f) = l.f {
                        any |= !f.mark.get();
                    }
                    t.value(l.f);
                }
            }
        }
        any
    }

    pub(crate) fn sweep(&self) {
        let seen = self.seen.borrow();
        self.detached.borrow_mut().retain(|id| {
            if self.host.node_type(*id) == 0 || self.host.parent(*id).is_some() {
                return false;
            }
            if seen.contains(id) {
                return true;
            }
            self.host.drop_tree(*id);
            false
        });
        self.wrappers.borrow_mut().retain(|_, o| o.mark.get());
        self.targets.borrow_mut().retain(|_, o| o.mark.get());
        let targets = self.targets.borrow();
        self.listeners.borrow_mut().retain(|w, _| match w {
            Who::Node(id) => self.host.node_type(*id) != 0,
            Who::Object(at) => targets.contains_key(at),
        });
    }

    fn id(&self) -> u32 {
        self.next.set(self.next.get() + 1);
        self.next.get()
    }

    pub fn time(&self) -> f64 {
        self.host.now()
    }
}

fn dom<'g>(cx: Cx<'g>) -> &'g Dom<'g> {
    match cx.dom.get() {
        Some(d) => d,
        // `open` runs before any script.
        None => unreachable!("no document"),
    }
}

/// The document and what is around it. It never runs scripts.
fn host<'g>(cx: Cx<'g>) -> &'g dyn Host {
    &*dom(cx).host
}

const HTML: &str = "http://www.w3.org/1999/xhtml";
const SVG: &str = "http://www.w3.org/2000/svg";

pub fn node<'g>(cx: Cx<'g>, id: NodeId) -> V<'g> {
    let dm = dom(cx);
    if let Some(o) = dm.wrappers.borrow().get(&id) {
        return V::Obj(o);
    }
    let h = match host(cx).node_type(id) {
        1 if host(cx).namespace(id) == SVG => H::SvgElement,
        1 => H::HtmlElement,
        3 => H::Text,
        8 => H::Comment,
        9 => H::Document,
        11 => H::Fragment,
        _ => H::Node,
    };
    let o = cx.alloc(P::Host(h), Kind::Host(HostKind::Node(id)));
    dm.wrappers.borrow_mut().insert(id, o);
    V::Obj(o)
}

fn maybe<'g>(cx: Cx<'g>, id: Option<NodeId>) -> V<'g> {
    id.map_or(V::Null, |id| node(cx, id))
}

fn id_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, NodeId> {
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Node(id)),
            ..
        }) => Ok(*id),
        _ => cx.type_error("parameter is not of type 'Node'"),
    }
}

fn list<'g>(cx: Cx<'g>, ids: Vec<NodeId>) -> V<'g> {
    let l = ids.into_iter().map(|id| node(cx, id)).collect();
    V::Obj(cx.alloc(P::Host(H::List), Kind::Host(HostKind::List(l))))
}

fn error<'g, T>(cx: Cx<'g>, name: &str, message: &str) -> R<'g, T> {
    let e = cx.error(P::Error, message);
    if let V::Obj(o) = e {
        cx.define(o, cx.names.name, cx.str(name), C);
    }
    cx.throw(e)
}

/// Takes a node out of its tree. The tree it was may be garbage then.
fn detach(cx: Cx<'_>, id: NodeId) {
    if host(cx).remove(id) {
        dom(cx).detached.borrow_mut().insert(id);
    }
}

fn insert<'g>(cx: Cx<'g>, parent: NodeId, v: V<'g>, before: V<'g>) -> R<'g> {
    let id = id_of(cx, v)?;
    let anchor = if before.nullish() {
        None
    } else {
        Some(id_of(cx, before)?)
    };
    let why = match host(cx).insert(parent, id, anchor) {
        inserted::DONE => {
            dom(cx).detached.borrow_mut().remove(&id);
            return Ok(v);
        }
        inserted::CYCLE => "The new child element contains the parent.",
        inserted::NO_CHILD => {
            "The node before which the new node is to be inserted is not a child of this node."
        }
        _ => "This node type does not support this method.",
    };
    error(cx, "HierarchyRequestError", why)
}

/// `append`, `before` and the like take text as well as nodes.
fn as_node<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g> {
    if id_of(cx, v).is_ok() {
        return Ok(v);
    }
    cx.caught();
    let s = cx.to_string(v)?;
    Ok(new_text(cx, &s))
}

fn new_node<'g>(cx: Cx<'g>, id: NodeId) -> V<'g> {
    dom(cx).detached.borrow_mut().insert(id);
    node(cx, id)
}

fn new_text<'g>(cx: Cx<'g>, s: &str) -> V<'g> {
    new_node(cx, host(cx).create_text(s))
}

fn remove_kids(cx: Cx<'_>, id: NodeId) {
    for c in host(cx).children(id) {
        detach(cx, c);
    }
}

fn set_text<'g>(cx: Cx<'g>, id: NodeId, v: V<'g>) -> R<'g> {
    let s = if v.nullish() {
        String::new()
    } else {
        cx.to_string(v)?
    };
    let host = host(cx);
    if matches!(host.node_type(id), 3 | 8) {
        host.set_data(id, &s);
    } else if !host.set_text(id, &s) {
        remove_kids(cx, id);
        host.set_text(id, &s);
    }
    Ok(V::Undef)
}

fn str_or_null<'g>(cx: Cx<'g>, s: Option<String>) -> V<'g> {
    s.map_or(V::Null, |s| cx.str(&s))
}

fn selected<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], all: bool) -> R<'g> {
    let (id, s) = (id_of(cx, this)?, cx.to_string(arg(args, 0))?);
    match host(cx).query(id, &s, u32::from(!all)) {
        None => error(cx, "SyntaxError", &format!("'{s}' is not a valid selector")),
        Some(l) if all => Ok(list(cx, l)),
        Some(l) => Ok(maybe(cx, l.first().copied())),
    }
}

fn flush(cx: Cx<'_>) {
    host(cx).flush();
}

// Events.

fn who<'g>(cx: Cx<'g>, v: V<'g>) -> Who {
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Node(id)),
            ..
        }) => Who::Node(*id),
        V::Obj(o) => Who::Object(std::ptr::from_ref(o) as usize),
        // A bare `addEventListener` means the window.
        _ => Who::Object(std::ptr::from_ref(cx.global()) as usize),
    }
}

fn listen<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], on: bool) -> R<'g> {
    let kind = cx.to_key(arg(args, 0))?;
    let f = arg(args, 1);
    if f.nullish() {
        return Ok(V::Undef);
    }
    let options = arg(args, 2);
    let flag = |name: &str| match options {
        V::Obj(_) => cx.get_named(options, name).map(|v| v.truthy()),
        v => Ok(name == "capture" && v.truthy()),
    };
    let (capture, once, passive) = (flag("capture")?, flag("once")?, flag("passive")?);
    let dm = dom(cx);
    let who = who(cx, this);
    let same = |l: &Listener<'g>| l.kind == kind && l.capture == capture && l.f.strict_eq(f);
    if !on {
        if let Some(l) = dm.listeners.borrow_mut().get_mut(&who) {
            l.retain(|l| !same(l));
        }
        return Ok(V::Undef);
    }
    if let V::Obj(_) = options {
        let signal = cx.get_named(options, "signal")?;
        if let V::Obj(Obj {
            kind: Kind::Host(HostKind::Signal(aborted, _)),
            ..
        }) = signal
        {
            if aborted.get() {
                return Ok(V::Undef);
            }
            let off = cx.func(&OFF, &[this, arg(args, 0), f, V::Bool(capture)]);
            listen(cx, signal, &[cx.str("abort"), off], true)?;
        }
    }
    if let Who::Object(at) = who {
        dm.targets
            .borrow_mut()
            .insert(at, this.obj().unwrap_or(cx.global()));
    }
    let mut all = dm.listeners.borrow_mut();
    let l = all.entry(who).or_default();
    if !l.iter().any(same) {
        l.push(Listener {
            kind,
            f,
            capture,
            once,
            passive,
            id: dm.id() as u64,
        });
    }
    Ok(V::Undef)
}
static OFF: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| listen(cx, env[0], &env[1..], false),
    0,
    FnKind::Arrow,
);

fn event_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g EventData<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Event(e)),
            ..
        }) => Ok(e),
        _ => cx.type_error("parameter 1 is not of type 'Event'"),
    }
}

pub fn new_event<'g>(cx: Cx<'g>, h: H, kind: Atom, init: V<'g>) -> R<'g> {
    let flag = |name: &str| match init {
        V::Obj(_) => cx.get_named(init, name).map(|v| v.truthy()),
        _ => Ok(false),
    };
    make_event(cx, h, kind, flag("bubbles")?, flag("cancelable")?, init)
}

fn make_event<'g>(
    cx: Cx<'g>,
    h: H,
    kind: Atom,
    bubbles: bool,
    cancelable: bool,
    init: V<'g>,
) -> R<'g> {
    let e = EventData {
        kind: Cell::new(kind),
        bubbles: Cell::new(bubbles),
        cancelable: Cell::new(cancelable),
        prevented: Cell::new(false),
        stop: Cell::new(0),
        phase: Cell::new(0),
        passive: Cell::new(false),
        target: Cell::new(V::Null),
        current: Cell::new(V::Null),
        time: dom(cx).time(),
    };
    let o = cx.alloc_new(P::Host(h), Kind::Host(HostKind::Event(Box::new(e))))?;
    // What the constructor was given and `Event` does not have, as members
    // of the object: `detail`, `key`, `inputType`.
    if let V::Obj(init) = init {
        for a in cx.own_keys(init)? {
            if cx.proto(P::Host(H::Event)).shape.get().find(a).is_none() {
                cx.define(o, a, cx.get_atom(V::Obj(init), a)?, E | C);
            }
        }
    }
    Ok(V::Obj(o))
}

/// Calls the listeners of one target for a phase: 1 capture, 2 target, 3 bubble.
fn invoke<'g>(cx: Cx<'g>, w: Who, ev: V<'g>, e: &EventData<'g>, phase: u8) {
    let dm = dom(cx);
    let on = match w {
        Who::Object(_) => true,
        // A handler property (`onclick`) is on the object of the node.
        Who::Node(id) => dm
            .wrappers
            .borrow()
            .get(&id)
            .is_some_and(|o| !o.slots.is_empty()),
    };
    let mut run: SmallVec<[Listener<'g>; 2]> = SmallVec::new();
    if let Some(l) = dm.listeners.borrow().get(&w) {
        run.extend(l.iter().filter(|l| l.kind == e.kind.get()).cloned());
    }
    if run.is_empty() && !on {
        return;
    }
    let target = match w {
        Who::Node(id) => node(cx, id),
        Who::Object(at) => match dm.targets.borrow().get(&at) {
            Some(o) => V::Obj(o),
            None => V::Obj(cx.global()),
        },
    };
    if on && phase != 1 {
        let kind = e.kind.get();
        let known = dm.on.borrow().get(&kind).copied();
        let a = known.unwrap_or_else(|| {
            let a = cx.atom(&format!("on{}", cx.atom_name(kind)));
            dm.on.borrow_mut().insert(kind, a);
            a
        });
        if let Ok(f @ V::Obj(_)) = cx.get_atom(target, a) {
            run.push(Listener {
                kind: e.kind.get(),
                f,
                capture: false,
                once: false,
                passive: false,
                id: 0,
            });
        }
    }
    e.current.set(target);
    e.phase.set(phase);
    let outer = dm.event.replace(ev);
    for pass in [true, false] {
        for l in run.iter().filter(|l| l.capture == pass) {
            if (phase == 1 && !pass) || (phase == 3 && pass) {
                continue;
            }
            if l.id != 0 {
                let mut all = dm.listeners.borrow_mut();
                let Some(at) = all
                    .get_mut(&w)
                    .and_then(|x| x.iter().position(|x| x.id == l.id).map(|i| (x, i)))
                else {
                    continue;
                };
                if l.once {
                    at.0.remove(at.1);
                }
            }
            e.passive.set(l.passive);
            let r = match l.f {
                V::Obj(f) if f.func().is_some() => cx.call(l.f, target, &[ev]),
                f => cx.call_named(f, "handleEvent", &[ev]),
            };
            if r.is_err() {
                cx.report();
            }
            e.passive.set(false);
            if e.stop.get() == 2 {
                break;
            }
        }
    }
    dm.event.set(outer);
}

/// Sends an event along its path; false when a listener prevented it.
pub fn dispatch<'g>(cx: Cx<'g>, target: V<'g>, ev: V<'g>) -> R<'g, bool> {
    let e = event_of(cx, ev)?;
    let mut path: SmallVec<[Who; 16]> = SmallVec::new();
    path.push(who(cx, target));
    if let Who::Node(id) = path[0] {
        let up = host(cx).ancestors(id);
        let whole = up.last().copied().unwrap_or(id) == host(cx).document();
        path.extend(up.into_iter().map(Who::Node));
        if whole && e.kind.get() != cx.atom("load") {
            path.push(Who::Object(std::ptr::from_ref(cx.global()) as usize));
        }
    }
    e.target.set(target);
    e.stop.set(0);
    for w in path[1..].iter().rev() {
        if e.stop.get() == 0 {
            invoke(cx, *w, ev, e, 1);
        }
    }
    if e.stop.get() == 0 {
        invoke(cx, path[0], ev, e, 2);
    }
    if e.bubbles.get() {
        for w in &path[1..] {
            if e.stop.get() == 0 {
                invoke(cx, *w, ev, e, 3);
            }
        }
    }
    e.phase.set(0);
    e.current.set(V::Null);
    Ok(!e.prevented.get())
}

/// A trusted event of the page itself.
pub fn fire<'g>(cx: Cx<'g>, target: V<'g>, h: H, name: &str, bubbles: bool) -> R<'g, bool> {
    let ev = make_event(cx, h, cx.atom(name), bubbles, bubbles, V::Undef)?;
    dispatch(cx, target, ev)
}

impl<'g> Ctx<'g> {
    /// An event of the user, as `Logic::event` gets it. Answers with the bits
    /// of `krate_logic_abi::outcome`.
    pub fn user_event(
        &'g self,
        kind: &str,
        target: NodeId,
        cancelable: bool,
        data: &[f64],
        text: &str,
    ) -> u32 {
        let init = self.object();
        let set = |n: &str, v: V<'g>| self.define(init, self.atom(n), v, 7);
        for (n, v) in [
            "clientX",
            "clientY",
            "button",
            "buttons",
            "krateMods",
            "detail",
            "deltaX",
            "deltaY",
        ]
        .iter()
        .zip(data)
        {
            set(n, V::Num(*v));
        }
        let mods = data.get(4).copied().unwrap_or(0.0) as u32;
        for (i, n) in ["altKey", "ctrlKey", "shiftKey", "metaKey"]
            .iter()
            .enumerate()
        {
            set(n, V::Bool(mods >> i & 1 != 0));
        }
        if !text.is_empty() {
            set(
                if kind.starts_with("key") {
                    "key"
                } else {
                    "data"
                },
                self.str(text),
            );
        }
        let still = matches!(
            kind,
            "focus"
                | "blur"
                | "mouseenter"
                | "mouseleave"
                | "pointerenter"
                | "pointerleave"
                | "load"
                | "scroll"
        );
        let ev = make_event(
            self,
            H::UiEvent,
            self.atom(kind),
            !still,
            cancelable,
            V::Obj(init),
        );
        let r = ev.and_then(|ev| dispatch(self, node(self, target), ev));
        self.run_jobs();
        match r {
            Ok(true) => 0,
            Ok(false) => krate_logic_abi::outcome::PREVENTED,
            Err(_) => {
                self.report();
                0
            }
        }
    }

    /// Calls a method of the object at `Symbol.for(object)`, if there is one.
    pub fn tell(&'g self, object: &str, method: &str, arguments: &str) -> R<'g, bool> {
        let of = self.get_atom(V::Obj(self.global()), self.symbol_for(object.to_string()))?;
        if of.nullish() {
            return Ok(false);
        }
        let list = crate::builtins::json_parse(self, arguments)?;
        let list = self.list(list)?;
        self.call_named(of, method, &list)?;
        Ok(true)
    }

    pub fn wants_frame(&'g self) -> bool {
        !dom(self).frames.borrow().is_empty()
    }
}

fn click<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g> {
    let id = id_of(cx, this)?;
    let off = host(cx).attribute(id, "disabled").is_some();
    let checked = host(cx).checked(id);
    if off {
        return Ok(V::Undef);
    }
    if let Some(on) = checked {
        host(cx).set_checked(id, !on);
    }
    let go = fire(cx, this, H::UiEvent, "click", true)?;
    if let Some(on) = checked {
        if go {
            fire(cx, this, H::UiEvent, "input", true)?;
            fire(cx, this, H::Event, "change", true)?;
        } else {
            host(cx).set_checked(id, on);
        }
    }
    Ok(V::Undef)
}

fn focus<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g> {
    let id = id_of(cx, this)?;
    flush(cx);
    let old = host(cx).active();
    if host(cx).focus(id) == 1 {
        if let Some(old) = old {
            let old = node(cx, old);
            fire(cx, old, H::UiEvent, "blur", false)?;
            fire(cx, old, H::UiEvent, "focusout", true)?;
        }
        fire(cx, this, H::UiEvent, "focus", false)?;
        fire(cx, this, H::UiEvent, "focusin", true)?;
    }
    Ok(V::Undef)
}

/// Members with a getter and maybe a setter.
type Props = &'static [(&'static str, FnInfo, Option<FnInfo>)];
macro_rules! props {
    ($($name:literal |$cx:ident, $this:ident| $get:expr $(, set |$scx:ident, $sthis:ident, $v:ident| $set:expr)?;)*) => {
        &[$((
            $name,
            FnInfo::new($name, |$cx, _env, $this, _args| $get, 0, FnKind::Arrow),
            props!(@set $name $(|$scx, $sthis, $v| $set)?),
        )),*]
    };
    (@set $name:literal) => { None };
    (@set $name:literal |$cx:ident, $this:ident, $v:ident| $set:expr) => {
        Some(FnInfo::new($name, |$cx, _env, $this, args| { let $v = arg(args, 0); $set }, 1, FnKind::Arrow))
    };
}

fn add_props<'g>(cx: Cx<'g>, o: &'g Obj<'g>, list: Props) {
    for (name, get, set) in list {
        let set = set.as_ref().map(|s| cx.func(s, &[]));
        cx.define_acc(o, cx.atom(name), Some(cx.func(get, &[])), set, C | E);
    }
}

/// The name of an attribute as an element of HTML keeps it.
fn attr_name<'g>(cx: Cx<'g>, id: NodeId, v: V<'g>) -> R<'g, String> {
    let s = cx.to_js(v)?;
    let upper = s
        .ascii()
        .is_none_or(|s| s.bytes().any(|b| b.is_ascii_uppercase()));
    let html = || host(cx).node_type(id) == 1 && host(cx).namespace(id) == HTML;
    Ok(if upper && html() {
        s.utf8().to_ascii_lowercase()
    } else {
        s.utf8().into_owned()
    })
}

fn attr<'g>(cx: Cx<'g>, this: V<'g>, name: &str) -> R<'g> {
    let id = id_of(cx, this)?;
    let v = host(cx).attribute(id, name);
    Ok(cx.str(&v.unwrap_or_default()))
}
fn set_attr<'g>(cx: Cx<'g>, this: V<'g>, name: &str, v: V<'g>) -> R<'g> {
    let (id, s) = (id_of(cx, this)?, cx.to_js(v)?);
    host(cx).set_attribute(id, name, &s.utf8());
    Ok(V::Undef)
}
fn flag<'g>(cx: Cx<'g>, this: V<'g>, name: &str) -> R<'g> {
    let id = id_of(cx, this)?;
    Ok(V::Bool(host(cx).attribute(id, name).is_some()))
}
fn set_flag<'g>(cx: Cx<'g>, this: V<'g>, name: &str, v: V<'g>) -> R<'g> {
    let id = id_of(cx, this)?;
    if v.truthy() {
        host(cx).set_attribute(id, name, "");
    } else {
        host(cx).remove_attribute(id, name);
    }
    Ok(V::Undef)
}
macro_rules! reflect {
    ($($name:literal = $attr:literal)* ; $($flag:literal = $fattr:literal)*) => {
        props! {
            $($name |cx, this| attr(cx, this, $attr), set |cx, this, v| set_attr(cx, this, $attr, v);)*
            $($flag |cx, this| flag(cx, this, $fattr), set |cx, this, v| set_flag(cx, this, $fattr, v);)*
        }
    };
}
static REFLECTED: Props = reflect! {
    "id" = "id" "className" = "class" "title" = "title" "name" = "name" "type" = "type"
    "rel" = "rel" "lang" = "lang" "defaultValue" = "value" "htmlFor" = "for" "placeholder" = "placeholder";
    "disabled" = "disabled" "hidden" = "hidden" "multiple" = "multiple" "open" = "open" "defaultChecked" = "checked"
    "defaultSelected" = "selected" "required" = "required" "readOnly" = "readonly"
};

macro_rules! tree {
    ($cx:ident, $this:ident, |$host:ident, $id:ident| $e:expr) => {{
        let ($host, $id) = (host($cx), id_of($cx, $this)?);
        Ok(maybe($cx, $e))
    }};
}

/// The address in an attribute, whole.
fn address<'g>(cx: Cx<'g>, this: V<'g>, name: &str) -> R<'g> {
    let id = id_of(cx, this)?;
    let Some(v) = host(cx).attribute(id, name) else {
        return Ok(cx.str(""));
    };
    let whole = host(cx).parse_url(&v, Some(&host(cx).url()));
    Ok(cx.str(whole.first().unwrap_or(&v)))
}
static LINK_PROPS: Props = props! {
    "href" |cx, this| address(cx, this, "href"), set |cx, this, v| set_attr(cx, this, "href", v);
    "src" |cx, this| address(cx, this, "src"), set |cx, this, v| set_attr(cx, this, "src", v);
};

static NODE_PROPS: Props = props! {
    "nodeType" |cx, this| { let id = id_of(cx, this)?; Ok(V::Num(host(cx).node_type(id) as f64)) };
    "parentNode" |cx, this| tree!(cx, this, |h, id| h.parent(id));
    "parentElement" |cx, this| tree!(cx, this, |h, id| h.parent(id).filter(|p| h.node_type(*p) == 1));
    "firstChild" |cx, this| tree!(cx, this, |h, id| h.first_child(id, false));
    "lastChild" |cx, this| tree!(cx, this, |h, id| h.last_child(id, false));
    "nextSibling" |cx, this| tree!(cx, this, |h, id| h.next_sibling(id, false));
    "previousSibling" |cx, this| tree!(cx, this, |h, id| h.previous_sibling(id, false));
    "nextElementSibling" |cx, this| tree!(cx, this, |h, id| h.next_sibling(id, true));
    "previousElementSibling" |cx, this| tree!(cx, this, |h, id| h.previous_sibling(id, true));
    "firstElementChild" |cx, this| tree!(cx, this, |h, id| h.first_child(id, true));
    "lastElementChild" |cx, this| tree!(cx, this, |h, id| h.last_child(id, true));
    "childNodes" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::List), Kind::Host(HostKind::Children(id_of(cx, this)?, false)))));
    "children" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::List), Kind::Host(HostKind::Children(id_of(cx, this)?, true)))));
    "ownerDocument" |cx, _this| Ok(node(cx, host(cx).document()));
    "isConnected" |cx, this| { let id = id_of(cx, this)?; Ok(V::Bool(host(cx).is_connected(id))) };
    "nodeName" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&match host(cx).node_type(id) {
            3 => "#text".into(),
            8 => "#comment".into(),
            9 => "#document".into(),
            11 => "#document-fragment".into(),
            _ => host(cx).local_name(id).to_uppercase(),
        }))
    };
    "nodeValue" |cx, this| { let id = id_of(cx, this)?; Ok(str_or_null(cx, host(cx).data(id))) },
        set |cx, this, v| set_data(cx, this, v);
    "data" |cx, this| { let id = id_of(cx, this)?; Ok(str_or_null(cx, host(cx).data(id))) },
        set |cx, this, v| set_data(cx, this, v);
    "textContent" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&host(cx).data(id).unwrap_or_else(|| host(cx).text(id))))
    }, set |cx, this, v| set_text(cx, id_of(cx, this)?, v);
};

fn set_data<'g>(cx: Cx<'g>, this: V<'g>, v: V<'g>) -> R<'g> {
    let id = id_of(cx, this)?;
    let s = if matches!(v, V::Null) { cx.str("") } else { v };
    let s = cx.to_js(s)?;
    if matches!(host(cx).node_type(id), 3 | 8) {
        host(cx).set_data(id, &s.utf8());
    }
    Ok(V::Undef)
}

fn before<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], after: bool) -> R<'g> {
    let id = id_of(cx, this)?;
    let Some(parent) = host(cx).parent(id) else {
        return Ok(V::Undef);
    };
    let anchor = if after {
        host(cx).next_sibling(id, false)
    } else {
        Some(id)
    };
    let anchor = maybe(cx, anchor);
    for a in args {
        let n = as_node(cx, *a)?;
        insert(cx, parent, n, anchor)?;
    }
    Ok(V::Undef)
}

static NODE: &[FnInfo] = methods! {
    "appendChild" 1 |cx, this, args| insert(cx, id_of(cx, this)?, arg(args, 0), V::Null);
    "insertBefore" 2 |cx, this, args| insert(cx, id_of(cx, this)?, arg(args, 0), arg(args, 1));
    "removeChild" 1 |cx, this, args| {
        let (p, c) = (id_of(cx, this)?, id_of(cx, arg(args, 0))?);
        if host(cx).parent(c) != Some(p) {
            return error(cx, "NotFoundError", "The node to be removed is not a child of this node.");
        }
        detach(cx, c);
        Ok(args[0])
    };
    "replaceChild" 2 |cx, this, args| {
        let (p, old) = (id_of(cx, this)?, id_of(cx, arg(args, 1))?);
        insert(cx, p, arg(args, 0), arg(args, 1))?;
        detach(cx, old);
        Ok(args[1])
    };
    "remove" 0 |cx, this, _| { detach(cx, id_of(cx, this)?); Ok(V::Undef) };
    "replaceWith" 0 |cx, this, args| { before(cx, this, args, false)?; detach(cx, id_of(cx, this)?); Ok(V::Undef) };
    "before" 0 |cx, this, args| before(cx, this, args, false);
    "after" 0 |cx, this, args| before(cx, this, args, true);
    "append" 0 |cx, this, args| {
        for a in args {
            let n = as_node(cx, *a)?;
            insert(cx, id_of(cx, this)?, n, V::Null)?;
        }
        Ok(V::Undef)
    };
    "prepend" 0 |cx, this, args| {
        let id = id_of(cx, this)?;
        let first = maybe(cx, host(cx).first_child(id, false));
        for a in args {
            let n = as_node(cx, *a)?;
            insert(cx, id, n, first)?;
        }
        Ok(V::Undef)
    };
    "replaceChildren" 0 |cx, this, args| {
        remove_kids(cx, id_of(cx, this)?);
        cx.call_named(this, "append", args)
    };
    "contains" 1 |cx, this, args| {
        if arg(args, 0).nullish() { return Ok(V::Bool(false)); }
        let (a, b) = (id_of(cx, this)?, id_of(cx, args[0])?);
        Ok(V::Bool(host(cx).contains(a, b)))
    };
    "hasChildNodes" 0 |cx, this, _| { let id = id_of(cx, this)?; Ok(V::Bool(host(cx).child_count(id, false) > 0)) };
    "cloneNode" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let deep = arg(args, 0).truthy();
        let new = host(cx).clone_node(id, deep);
        Ok(new_node(cx, new))
    };
    "isEqualNode" 1 |cx, this, args| {
        let (a, b) = (id_of(cx, this)?, id_of(cx, arg(args, 0))?);
        Ok(V::Bool(host(cx).outer_html(a) == host(cx).outer_html(b)))
    };
    "splitText" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let at = cx.to_num(arg(args, 0))? as usize;
        let text: Vec<u16> = host(cx).data(id).unwrap_or_default().encode_utf16().collect();
        let (a, b) = text.split_at(at.min(text.len()));
        host(cx).set_data(id, &String::from_utf16_lossy(a));
        let rest = new_text(cx, &String::from_utf16_lossy(b));
        before(cx, this, &[rest], true)?;
        Ok(rest)
    };
    "querySelector" 1 |cx, this, args| selected(cx, this, args, false);
    "querySelectorAll" 1 |cx, this, args| selected(cx, this, args, true);
};

static ELEMENT_PROPS: Props = props! {
    "localName" |cx, this| { let id = id_of(cx, this)?; Ok(cx.atom_value(cx.atom(&host(cx).local_name(id)))) };
    "tagName" |cx, this| {
        let id = id_of(cx, this)?;
        let tag = host(cx).local_name(id);
        Ok(cx.atom_value(cx.atom(&tag.to_uppercase())))
    };
    "namespaceURI" |cx, this| {
        let id = id_of(cx, this)?;
        let ns = Some(host(cx).namespace(id)).filter(|n| !n.is_empty());
        Ok(str_or_null(cx, ns))
    };
    "attributes" |cx, this| {
        let id = id_of(cx, this)?;
        let all = host(cx).attributes(id);
        Ok(cx.array(all.as_chunks::<2>().0.iter().map(|a| {
            let o = cx.object();
            cx.define(o, cx.names.name, cx.str(&a[0]), 7);
            cx.define(o, cx.names.value, cx.str(&a[1]), 7);
            V::Obj(o)
        }).collect()))
    };
    "innerHTML" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&host(cx).inner_html(host(cx).template_contents(id).unwrap_or(id))))
    }, set |cx, this, v| {
        let id = id_of(cx, this)?;
        let html = if v.nullish() { String::new() } else { cx.to_string(v)? };
        let to = host(cx).template_contents(id).unwrap_or(id);
        remove_kids(cx, to);
        if !html.is_empty() {
            let f = host(cx).parse_fragment(Some(id), &html);
            host(cx).insert(to, f, None);
            host(cx).drop_tree(f);
        }
        Ok(V::Undef)
    };
    "outerHTML" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&host(cx).outer_html(id)))
    };
    "content" |cx, this| {
        let id = id_of(cx, this)?;
        if let Some(c) = host(cx).template_contents(id) {
            return Ok(node(cx, c));
        }
        attr(cx, this, "content")
    }, set |cx, this, v| set_attr(cx, this, "content", v);
    "dataset" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::Dataset), Kind::Host(HostKind::Dataset(id_of(cx, this)?)))));
    "style" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::Style), Kind::Host(HostKind::Style(id_of(cx, this)?))))),
        set |cx, this, v| set_attr(cx, this, "style", v);
    "classList" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::ClassList), Kind::Host(HostKind::ClassList(id_of(cx, this)?)))));
    "value" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(host(cx).value(id).map_or(V::Undef, |v| cx.str(&v)))
    }, set |cx, this, v| {
        let (id, s) = (id_of(cx, this)?, if v.nullish() { cx.str("") } else { v });
        let s = cx.to_js(s)?;
        host(cx).set_value(id, &s.utf8());
        Ok(V::Undef)
    };
    "checked" |cx, this| {
        let id = id_of(cx, this)?;
        let on = host(cx).checked(id).unwrap_or_else(|| host(cx).attribute(id, "checked").is_some());
        Ok(V::Bool(on))
    }, set |cx, this, v| { let id = id_of(cx, this)?; host(cx).set_checked(id, v.truthy()); Ok(V::Undef) };
    "selected" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(V::Bool(host(cx).option_selected(id).unwrap_or(false)))
    }, set |cx, this, v| {
        let id = id_of(cx, this)?;
        host(cx).set_option_selected(id, v.truthy());
        Ok(V::Undef)
    };
    "elements" |cx, this| {
        let controls = cx.str("button, fieldset, input, object, output, select, textarea");
        selected(cx, this, &[controls], true)
    };
    "form" |cx, this| cx.call_named(this, "closest", &[cx.str("form")]);
    "tabIndex" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(V::Num(host(cx).tab_index(id).unwrap_or(-1) as f64))
    }, set |cx, this, v| set_attr(cx, this, "tabindex", v);
    "selectionStart" |cx, this| selection(cx, this, 0);
    "selectionEnd" |cx, this| selection(cx, this, 1);
    "selectionDirection" |cx, _this| Ok(cx.str("none"));
    "offsetHeight" |cx, this| rect(cx, this).map(|r| V::Num(r[3].round()));
    "offsetWidth" |cx, this| rect(cx, this).map(|r| V::Num(r[2].round()));
};

fn selection<'g>(cx: Cx<'g>, this: V<'g>, end: usize) -> R<'g> {
    let id = id_of(cx, this)?;
    Ok(host(cx)
        .selection(id)
        .get(end)
        .map_or(V::Null, |n| V::Num(*n)))
}

fn rect<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, [f64; 4]> {
    let id = id_of(cx, this)?;
    let r = host(cx).rect(id);
    Ok(<[f64; 4]>::try_from(r).unwrap_or_default())
}

static ELEMENT: &[FnInfo] = methods! {
    "getAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        Ok(str_or_null(cx, host(cx).attribute(id, &n)))
    };
    "hasAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        Ok(V::Bool(host(cx).attribute(id, &n).is_some()))
    };
    "setAttribute" 2 |cx, this, args| {
        let n = attr_name(cx, id_of(cx, this)?, arg(args, 0))?;
        set_attr(cx, this, &n, arg(args, 1))
    };
    "setAttributeNS" 3 |cx, this, args| {
        let n = cx.to_string(arg(args, 1))?;
        set_attr(cx, this, &n, arg(args, 2))
    };
    "removeAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        host(cx).remove_attribute(id, &n);
        Ok(V::Undef)
    };
    "toggleAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        let has = host(cx).attribute(id, &n).is_some();
        let on = args.get(1).map_or(!has, |v| v.truthy());
        set_flag(cx, this, &n, V::Bool(on))?;
        Ok(V::Bool(on))
    };
    "matches" 1 |cx, this, args| {
        let (id, s) = (id_of(cx, this)?, cx.to_string(arg(args, 0))?);
        Ok(V::Bool(matches(cx, id, &s)?))
    };
    "closest" 1 |cx, this, args| {
        let (id, s) = (id_of(cx, this)?, cx.to_string(arg(args, 0))?);
        match host(cx).closest(id, &s) {
            Some(found) => Ok(maybe(cx, found.first().copied())),
            None => error(cx, "SyntaxError", &format!("'{s}' is not a valid selector")),
        }
    };
    "click" 0 |cx, this, _| click(cx, this);
    "focus" 0 |cx, this, _| focus(cx, this);
    "blur" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        let had = host(cx).active() == Some(id);
        if had {
            host(cx).blur();
        }
        if had {
            fire(cx, this, H::UiEvent, "blur", false)?;
            fire(cx, this, H::UiEvent, "focusout", true)?;
        }
        Ok(V::Undef)
    };
    "setSelectionRange" 2 |_cx, _, _| Ok(V::Undef);
    "scrollIntoView" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        host(cx).scroll_into_view(id, "start", "nearest");
        Ok(V::Undef)
    };
    "getBoundingClientRect" 0 |cx, this, _| {
        let r = rect(cx, this)?;
        let o = cx.alloc(P::Host(H::Rect), Kind::Plain);
        for (n, v) in [("x", r[0]), ("y", r[1]), ("width", r[2]), ("height", r[3]), ("left", r[0]), ("top", r[1]),
            ("right", r[0] + r[2]), ("bottom", r[1] + r[3])] {
            cx.define(o, cx.atom(n), V::Num(v), 7);
        }
        Ok(V::Obj(o))
    };
    "getClientRects" 0 |cx, this, _| {
        let r = cx.call_named(this, "getBoundingClientRect", &[])?;
        Ok(cx.array(vec![r]))
    };
    "showModal" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        if host(cx).attribute(id, "open").is_some() {
            return error(cx, "InvalidStateError", "The element already has an 'open' attribute.");
        }
        let previous = host(cx).active();
        host(cx).set_attribute(id, "open", "");
        host(cx).set_modal(id, true);
        host(cx).set_previous_focus(id, previous);
        let target = host(cx).dialog_focus(id);
        focus(cx, node(cx, target))
    };
    "close" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        let previous = host(cx).attribute(id, "open").map(|_| {
            host(cx).remove_attribute(id, "open");
            host(cx).set_modal(id, false);
            host(cx).take_previous_focus(id)
        });
        if let Some(p) = previous {
            if let Some(p) = p {
                focus(cx, node(cx, p))?;
            }
            let f = cx.func(&CLOSED, &[this]);
            dom(cx).tasks.borrow_mut().push_back((f, V::Undef, Vec::new()));
        }
        Ok(V::Undef)
    };
};
static CLOSED: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| fire(cx, env[0], H::Event, "close", false).map(V::Bool),
    0,
    FnKind::Arrow,
);

fn matches<'g>(cx: Cx<'g>, id: NodeId, s: &str) -> R<'g, bool> {
    match host(cx).matches(id, s) {
        0 => Ok(false),
        1 => Ok(true),
        _ => error(cx, "SyntaxError", &format!("'{s}' is not a valid selector")),
    }
}

static TARGET: &[FnInfo] = methods! {
    "addEventListener" 2 |cx, this, args| listen(cx, this, args, true);
    "removeEventListener" 2 |cx, this, args| listen(cx, this, args, false);
    "dispatchEvent" 1 |cx, this, args| dispatch(cx, if this.nullish() { V::Obj(cx.global()) } else { this }, arg(args, 0)).map(V::Bool);
};

fn first_tag<'g>(cx: Cx<'g>, tag: &str) -> R<'g> {
    let host = host(cx);
    let id = host.root_element().and_then(|root| {
        if tag == "html" {
            return Some(root);
        }
        host.children(root)
            .into_iter()
            .find(|c| host.local_name(*c) == tag)
    });
    Ok(maybe(cx, id))
}

static DOCUMENT_PROPS: Props = props! {
    "body" |cx, _this| first_tag(cx, "body");
    "head" |cx, _this| first_tag(cx, "head");
    "documentElement" |cx, _this| first_tag(cx, "html");
    "readyState" |cx, _this| Ok(cx.str(dom(cx).ready.get()));
    "visibilityState" |cx, _this| Ok(cx.str("visible"));
    "activeElement" |cx, _this| {
        match host(cx).active() { Some(id) => Ok(node(cx, id)), None => first_tag(cx, "body") }
    };
    "title" |cx, this| {
        let t = cx.call_named(this, "querySelector", &[cx.str("title")])?;
        if t.nullish() { Ok(cx.str("")) } else { cx.get_named(t, "textContent") }
    }, set |cx, this, v| {
        let t = cx.call_named(this, "querySelector", &[cx.str("title")])?;
        if !t.nullish() { cx.set_named(t, "textContent", v)?; }
        Ok(V::Undef)
    };
};

fn create<'g>(cx: Cx<'g>, ns: &str, name: &str) -> V<'g> {
    new_node(cx, host(cx).create_element(ns, name))
}

static DOCUMENT: &[FnInfo] = methods! {
    "getElementById" 1 |cx, _, args| {
        let s = cx.to_string(arg(args, 0))?;
        let id = host(cx).element_by_id(&s);
        Ok(maybe(cx, id))
    };
    "createElement" 1 |cx, _, args| {
        let n = cx.to_string(arg(args, 0))?;
        Ok(create(cx, "http://www.w3.org/1999/xhtml", &n.to_ascii_lowercase()))
    };
    "createElementNS" 2 |cx, _, args| {
        let (ns, n) = (cx.to_string(arg(args, 0))?, cx.to_string(arg(args, 1))?);
        Ok(create(cx, &ns, &n))
    };
    "createTextNode" 1 |cx, _, args| Ok(new_text(cx, &cx.to_string(arg(args, 0))?));
    "createComment" 1 |cx, _, args| {
        let s = cx.to_string(arg(args, 0))?;
        let id = host(cx).create_comment(&s);
        Ok(new_node(cx, id))
    };
    "createDocumentFragment" 0 |cx, _, _| {
        let id = host(cx).create_fragment();
        Ok(new_node(cx, id))
    };
    "importNode" 2 |cx, _, args| cx.call_named(arg(args, 0), "cloneNode", args.get(1..).unwrap_or(&[]));
    "getElementsByName" 1 |cx, this, args| {
        let s = cx.to_string(arg(args, 0))?;
        selected(cx, this, &[cx.str(&format!("[name={s:?}]"))], true)
    };
};

static EVENT_PROPS: Props = props! {
    "type" |cx, this| Ok(cx.atom_value(event_of(cx, this)?.kind.get()));
    "target" |cx, this| Ok(event_of(cx, this)?.target.get());
    "srcElement" |cx, this| Ok(event_of(cx, this)?.target.get());
    "currentTarget" |cx, this| Ok(event_of(cx, this)?.current.get());
    "eventPhase" |cx, this| Ok(V::Num(event_of(cx, this)?.phase.get() as f64));
    "bubbles" |cx, this| Ok(V::Bool(event_of(cx, this)?.bubbles.get()));
    "cancelable" |cx, this| Ok(V::Bool(event_of(cx, this)?.cancelable.get()));
    "defaultPrevented" |cx, this| Ok(V::Bool(event_of(cx, this)?.prevented.get()));
    "timeStamp" |cx, this| Ok(V::Num(event_of(cx, this)?.time));
    "cancelBubble" |cx, this| Ok(V::Bool(event_of(cx, this)?.stop.get() > 0));
};
static EVENT: &[FnInfo] = methods! {
    "preventDefault" 0 |cx, this, _| {
        let e = event_of(cx, this)?;
        if e.cancelable.get() && !e.passive.get() { e.prevented.set(true); }
        Ok(V::Undef)
    };
    "stopPropagation" 0 |cx, this, _| {
        let e = event_of(cx, this)?;
        e.stop.set(e.stop.get().max(1));
        Ok(V::Undef)
    };
    "stopImmediatePropagation" 0 |cx, this, _| { event_of(cx, this)?.stop.set(2); Ok(V::Undef) };
    "composedPath" 0 |cx, this, _| {
        let mut out = Vec::new();
        let mut at = event_of(cx, this)?.target.get();
        while !at.nullish() && id_of(cx, at).is_ok() {
            out.push(at);
            at = cx.get_named(at, "parentNode")?;
        }
        cx.caught();
        out.push(V::Obj(cx.global()));
        Ok(cx.array(out))
    };
};

fn class_names<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, (NodeId, Vec<String>)> {
    let V::Obj(Obj {
        kind: Kind::Host(HostKind::ClassList(id)),
        ..
    }) = this
    else {
        return cx.type_error("not a DOMTokenList");
    };
    let c = host(cx).attribute(*id, "class").unwrap_or_default();
    Ok((
        *id,
        c.split_ascii_whitespace().map(str::to_string).collect(),
    ))
}
fn put_class<'g>(cx: Cx<'g>, id: NodeId, names: &[String]) -> R<'g> {
    // Removing from nothing leaves no empty attribute.
    if !names.is_empty() || host(cx).attribute(id, "class").is_some() {
        host(cx).set_attribute(id, "class", &names.join(" "));
    }
    Ok(V::Undef)
}
static CLASS_LIST: &[FnInfo] = methods! {
    "add" 1 |cx, this, args| {
        let (id, mut names) = class_names(cx, this)?;
        for a in args {
            let s = cx.to_string(*a)?;
            if !names.contains(&s) { names.push(s); }
        }
        put_class(cx, id, &names)
    };
    "remove" 1 |cx, this, args| {
        let (id, mut names) = class_names(cx, this)?;
        for a in args {
            let s = cx.to_string(*a)?;
            names.retain(|n| *n != s);
        }
        put_class(cx, id, &names)
    };
    "contains" 1 |cx, this, args| {
        let s = cx.to_string(arg(args, 0))?;
        Ok(V::Bool(class_names(cx, this)?.1.contains(&s)))
    };
    "toggle" 1 |cx, this, args| {
        let s = cx.to_string(arg(args, 0))?;
        let (id, mut names) = class_names(cx, this)?;
        let on = args.get(1).map_or(!names.contains(&s), |v| v.truthy());
        names.retain(|n| *n != s);
        if on { names.push(s); }
        put_class(cx, id, &names)?;
        Ok(V::Bool(on))
    };
};

fn style_id<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, NodeId> {
    match this {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Style(id)),
            ..
        }) => Ok(*id),
        _ => cx.type_error("not a CSSStyleDeclaration"),
    }
}
static STYLE: &[FnInfo] = methods! {
    "setProperty" 2 |cx, this, args| {
        let (id, n, v) = (style_id(cx, this)?, cx.to_string(arg(args, 0))?, cx.to_string(arg(args, 1))?);
        host(cx).set_style(id, &n, &v);
        Ok(V::Undef)
    };
    "removeProperty" 1 |cx, this, args| {
        let (id, n) = (style_id(cx, this)?, cx.to_string(arg(args, 0))?);
        host(cx).set_style(id, &n, "");
        Ok(cx.str(""))
    };
    "getPropertyValue" 1 |cx, this, args| {
        let (id, n) = (style_id(cx, this)?, cx.to_string(arg(args, 0))?);
        Ok(cx.str(&host(cx).style(id, &n)))
    };
};

static LIST: &[FnInfo] = methods! {
    "item" 1 |cx, this, args| { let v = cx.index(this, arg(args, 0))?; Ok(if v.nullish() { V::Null } else { v }) };
    "forEach" 1 |cx, this, args| {
        for (i, v) in cx.array_like(this)?.into_iter().enumerate() {
            cx.call(arg(args, 0), arg(args, 1), &[v, V::Num(i as f64), this])?;
        }
        Ok(V::Undef)
    };
    "@@iterator" 0 |cx, this, _| match this {
        V::Obj(o) => Ok(cx.iter_object(IterState::Array(o, 0, 1))),
        _ => cx.type_error("not a NodeList"),
    };
};

/// The parts of the address an object stands for.
fn url_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, Vec<String>> {
    let page = || host(cx).parse_url(&host(cx).url(), None);
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Url(u)),
            ..
        }) => Ok(u.borrow().clone()),
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Node(id)),
            ..
        }) => {
            let v = host(cx).attribute(*id, "href").unwrap_or_default();
            let u = host(cx).parse_url(&v, Some(&host(cx).url()));
            Ok(if u.is_empty() { page() } else { u })
        }
        // `location` is the address of the page.
        _ => Ok(page()),
    }
}
fn url_part<'g>(cx: Cx<'g>, this: V<'g>, part: usize) -> R<'g> {
    Ok(cx.str(url_of(cx, this)?.get(part).map_or("", String::as_str)))
}
static URL_PROPS: Props = props! {
    "href" |cx, this| url_part(cx, this, 0);
    "protocol" |cx, this| url_part(cx, this, 1);
    "host" |cx, this| url_part(cx, this, 2);
    "hostname" |cx, this| url_part(cx, this, 3);
    "port" |cx, this| url_part(cx, this, 4);
    "pathname" |cx, this| url_part(cx, this, 5);
    "search" |cx, this| url_part(cx, this, 6);
    "hash" |cx, this| url_part(cx, this, 7);
    "origin" |cx, this| url_part(cx, this, 8);
};
static URL_METHODS: &[FnInfo] = methods! {
    "toString" 0 |cx, this, _| url_part(cx, this, 0);
};

static HISTORY: &[FnInfo] = methods! {
    "pushState" 3 |cx, _, args| go(cx, args, false);
    "replaceState" 3 |cx, _, args| go(cx, args, true);
    "back" 0 |cx, _, _| { host(cx).history_go(-1); Ok(V::Undef) };
    "forward" 0 |cx, _, _| { host(cx).history_go(1); Ok(V::Undef) };
};
static HISTORY_PROPS: Props = props! {
    "state" |cx, _this| Ok(match dom(cx).state.get() { V::Undef => V::Null, v => v });
};
fn go<'g>(cx: Cx<'g>, args: &[V<'g>], replace: bool) -> R<'g> {
    dom(cx).state.set(arg(args, 0));
    let to = if arg(args, 2).nullish() {
        host(cx).url()
    } else {
        cx.to_string(args[2])?
    };
    let to = host(cx).parse_url(&to, Some(&host(cx).url()));
    // What `popstate` gives after a reload; not every state is JSON.
    let state = match crate::builtins::json_text(cx, &[arg(args, 0)])? {
        V::Str(s) => s.utf8().into_owned(),
        _ => "null".into(),
    };
    if let Some(to) = to.first() {
        host(cx).push_state(to, &state, replace);
    }
    Ok(V::Undef)
}

static SIGNAL_PROPS: Props = props! {
    "aborted" |_cx, this| Ok(V::Bool(matches!(this, V::Obj(Obj { kind: Kind::Host(HostKind::Signal(a, _)), .. }) if a.get())));
    "reason" |_cx, this| Ok(match this { V::Obj(Obj { kind: Kind::Host(HostKind::Signal(_, r)), .. }) => r.get(), _ => V::Undef });
};
static CONTROLLER: &[FnInfo] = methods! {
    "abort" 0 |cx, this, args| {
        let s = cx.get_named(this, "signal")?;
        if let V::Obj(Obj { kind: Kind::Host(HostKind::Signal(a, r)), .. }) = s
            && !a.replace(true) {
                r.set(if args.is_empty() { cx.error(P::Error, "signal is aborted without reason") } else { args[0] });
                fire(cx, s, H::Event, "abort", false)?;
            }
        Ok(V::Undef)
    };
};

fn timer<'g>(cx: Cx<'g>, args: &[V<'g>], every: bool) -> R<'g> {
    let ms = cx.to_num(arg(args, 1))?;
    let ms = if ms.is_nan() { 0.0 } else { ms.max(0.0) };
    let dm = dom(cx);
    let id = dm.id();
    dm.timers.borrow_mut().push(Timer {
        id,
        at: dm.time() + ms,
        every: every.then_some(ms.max(4.0)),
        f: arg(args, 0),
        args: args.get(2..).unwrap_or(&[]).to_vec(),
    });
    Ok(V::Num(id as f64))
}
fn clear<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g> {
    if let V::Num(n) = arg(args, 0) {
        dom(cx).timers.borrow_mut().retain(|t| t.id as f64 != n);
        dom(cx).frames.borrow_mut().retain(|t| t.0 as f64 != n);
    }
    Ok(V::Undef)
}

static WINDOW: &[FnInfo] = methods! {
    "setTimeout" 2 |cx, _, args| timer(cx, args, false);
    "setInterval" 2 |cx, _, args| timer(cx, args, true);
    "clearTimeout" 1 |cx, _, args| clear(cx, args);
    "clearInterval" 1 |cx, _, args| clear(cx, args);
    "cancelAnimationFrame" 1 |cx, _, args| clear(cx, args);
    "cancelIdleCallback" 1 |cx, _, args| clear(cx, args);
    "requestAnimationFrame" 1 |cx, _, args| {
        let id = dom(cx).id();
        dom(cx).frames.borrow_mut().push((id, arg(args, 0)));
        Ok(V::Num(id as f64))
    };
    "requestIdleCallback" 1 |cx, _, args| timer(cx, &[arg(args, 0), V::Num(1.0)], false);
    "getComputedStyle" 1 |cx, _, args| {
        flush(cx);
        Ok(V::Obj(cx.alloc(P::Host(H::Style), Kind::Host(HostKind::Style(id_of(cx, arg(args, 0))?)))))
    };
    "scrollTo" 2 |cx, _, args| {
        let (x, y) = match arg(args, 0) {
            o @ V::Obj(_) => (cx.get_named(o, "left")?, cx.get_named(o, "top")?),
            x => (x, arg(args, 1)),
        };
        let n = |v| cx.to_num(v).map(|n| if n.is_nan() { 0.0 } else { n });
        let (x, y) = (n(x)?, n(y)?);
        host(cx).scroll_to(x, y);
        Ok(V::Undef)
    };
    "matchMedia" 1 |cx, _, args| {
        // Only the media a page asks about at its start.
        let o = cx.object();
        cx.add_methods(o, TARGET);
        cx.define(o, cx.atom("matches"), V::Bool(false), 7);
        cx.define(o, cx.atom("media"), arg(args, 0), 7);
        Ok(V::Obj(o))
    };
    "fetch" 1 |cx, _, _| {
        let p = cx.promise();
        cx.settle(p, crate::promise::State::Failed(cx.error(P::TypeError, "Failed to fetch")));
        Ok(V::Obj(p))
    };
};
static WINDOW_PROPS: Props = props! {
    "event" |cx, _this| Ok(dom(cx).event.get());
    "innerWidth" |cx, _this| Ok(V::Num(host(cx).viewport().first().copied().unwrap_or(0.0)));
    "innerHeight" |cx, _this| Ok(V::Num(host(cx).viewport().get(1).copied().unwrap_or(0.0)));
    "scrollX" |cx, _this| Ok(V::Num(host(cx).viewport().get(2).copied().unwrap_or(0.0)));
    "scrollY" |cx, _this| Ok(V::Num(host(cx).viewport().get(3).copied().unwrap_or(0.0)));
};
/// Observers that never have anything to say in this trial.
static OBSERVER: &[FnInfo] = methods! {
    "observe" 1 |_cx, _, _| Ok(V::Undef);
    "unobserve" 1 |_cx, _, _| Ok(V::Undef);
    "disconnect" 0 |_cx, _, _| Ok(V::Undef);
    "takeRecords" 0 |cx, _, _| Ok(cx.array(Vec::new()));
};

/// A store of this page alone.
static STORAGE: &[FnInfo] = methods! {
    "getItem" 1 |cx, this, args| {
        let k = V::Str(cx.to_js(arg(args, 0))?);
        let v = cx.call_named(cx.get_named(this, "krateItems")?, "get", &[k])?;
        Ok(if v.nullish() { V::Null } else { v })
    };
    "setItem" 2 |cx, this, args| {
        let (k, v) = (V::Str(cx.to_js(arg(args, 0))?), V::Str(cx.to_js(arg(args, 1))?));
        cx.call_named(cx.get_named(this, "krateItems")?, "set", &[k, v])?;
        Ok(V::Undef)
    };
    "removeItem" 1 |cx, this, args| {
        let k = V::Str(cx.to_js(arg(args, 0))?);
        cx.call_named(cx.get_named(this, "krateItems")?, "delete", &[k])?;
        Ok(V::Undef)
    };
};
static CSS: &[FnInfo] = methods! {
    "escape" 1 |cx, _, args| {
        let mut out = String::new();
        for (i, c) in cx.to_string(arg(args, 0))?.chars().enumerate() {
            if c.is_ascii_digit() && i == 0 {
                out.push_str(&format!("\\{:x} ", c as u32));
            } else {
                if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '-' && c != '_' {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        Ok(cx.str(&out))
    };
    "supports" 1 |_cx, _, _| Ok(V::Bool(false));
};

static PERFORMANCE: &[FnInfo] = methods! {
    "now" 0 |cx, _, _| Ok(V::Num(dom(cx).time()));
};

macro_rules! class {
    ($cx:ident, $name:literal, $h:expr, |$c:ident, $args:ident| $make:expr) => {{
        static F: FnInfo = FnInfo::new($name, |$c, _env, _this, $args| $make, 1, FnKind::Ctor);
        $cx.add_class(&F, P::Host($h), &[])
    }};
}

pub(crate) fn install<'g>(cx: Cx<'g>) {
    let p = |h: H| cx.proto(P::Host(h));
    for (h, up) in [
        (H::Node, H::EventTarget),
        (H::Element, H::Node),
        (H::HtmlElement, H::Element),
        (H::SvgElement, H::Element),
        (H::Text, H::Node),
        (H::Comment, H::Node),
        (H::Document, H::Node),
        (H::Fragment, H::Node),
        (H::UiEvent, H::Event),
        (H::CustomEvent, H::Event),
        (H::Signal, H::EventTarget),
    ] {
        cx.set_proto(p(h), Some(p(up)));
    }
    fn no<'g>(cx: Cx<'g>) -> R<'g> {
        cx.type_error("Illegal constructor")
    }
    class!(cx, "Node", H::Node, |cx, _a| no(cx));
    class!(cx, "Element", H::Element, |cx, _a| no(cx));
    class!(cx, "HTMLElement", H::HtmlElement, |cx, _a| no(cx));
    class!(cx, "SVGElement", H::SvgElement, |cx, _a| no(cx));
    class!(cx, "Text", H::Text, |cx, a| Ok(new_text(
        cx,
        &cx.to_string(arg(a, 0))?
    )));
    class!(cx, "Comment", H::Comment, |cx, _a| no(cx));
    class!(cx, "Document", H::Document, |cx, _a| no(cx));
    class!(cx, "DocumentFragment", H::Fragment, |cx, _a| {
        let id = host(cx).create_fragment();
        Ok(new_node(cx, id))
    });
    class!(cx, "EventTarget", H::EventTarget, |cx, _a| Ok(V::Obj(
        cx.alloc_new(P::Host(H::EventTarget), Kind::Plain)?
    )));
    class!(cx, "Event", H::Event, |cx, a| new_event(
        cx,
        H::Event,
        cx.to_key(arg(a, 0))?,
        arg(a, 1)
    ));
    class!(cx, "CustomEvent", H::CustomEvent, |cx, a| new_event(
        cx,
        H::CustomEvent,
        cx.to_key(arg(a, 0))?,
        arg(a, 1)
    ));
    for name in [
        "UIEvent",
        "MouseEvent",
        "PointerEvent",
        "KeyboardEvent",
        "InputEvent",
        "FocusEvent",
    ] {
        static F: FnInfo = FnInfo::new(
            "UIEvent",
            |cx, _, _, a| new_event(cx, H::UiEvent, cx.to_key(arg(a, 0))?, arg(a, 1)),
            1,
            FnKind::Ctor,
        );
        let f = cx.func(&F, &[]);
        if let V::Obj(o) = f {
            cx.add(o, cx.names.prototype, V::Obj(p(H::UiEvent)), 0);
        }
        cx.set_global(name, f);
    }
    class!(cx, "URL", H::Url, |cx, a| {
        let s = cx.to_string(arg(a, 0))?;
        let base = if a.len() > 1 {
            Some(cx.to_string(a[1])?)
        } else {
            None
        };
        let u = host(cx).parse_url(&s, base.as_deref());
        if u.is_empty() {
            return cx.type_error("Failed to construct 'URL': Invalid URL");
        }
        let kind = Kind::Host(HostKind::Url(RefCell::new(u)));
        Ok(V::Obj(cx.alloc(P::Host(H::Url), kind)))
    });
    class!(cx, "AbortSignal", H::Signal, |cx, _a| no(cx));
    class!(cx, "AbortController", H::Controller, |cx, _a| {
        let o = cx.alloc(P::Host(H::Controller), Kind::Plain);
        let s = cx.alloc(
            P::Host(H::Signal),
            Kind::Host(HostKind::Signal(Cell::new(false), Cell::default())),
        );
        cx.define(o, cx.atom("signal"), V::Obj(s), 7);
        Ok(V::Obj(o))
    });

    cx.add_methods(p(H::EventTarget), TARGET);
    cx.add_methods(p(H::Node), NODE);
    add_props(cx, p(H::Node), NODE_PROPS);
    cx.add_methods(p(H::Element), ELEMENT);
    add_props(cx, p(H::Element), ELEMENT_PROPS);
    add_props(cx, p(H::Element), REFLECTED);
    // The parts of a link; `href` of an element is not the address of the page.
    add_props(cx, p(H::Element), &URL_PROPS[1..]);
    add_props(cx, p(H::Element), LINK_PROPS);
    cx.add_methods(p(H::Document), DOCUMENT);
    add_props(cx, p(H::Document), DOCUMENT_PROPS);
    cx.add_methods(p(H::Event), EVENT);
    add_props(cx, p(H::Event), EVENT_PROPS);
    cx.add_methods(p(H::ClassList), CLASS_LIST);
    cx.add_methods(p(H::Style), STYLE);
    cx.add_methods(p(H::List), LIST);
    cx.add_methods(p(H::Url), URL_METHODS);
    add_props(cx, p(H::Url), URL_PROPS);
    cx.add_methods(p(H::Controller), CONTROLLER);
    add_props(cx, p(H::Signal), SIGNAL_PROPS);
    let g = cx.global();
    cx.add_methods(g, TARGET);
    cx.add_methods(g, WINDOW);
    add_props(cx, g, WINDOW_PROPS);
    for n in ["window", "self", "top", "parent"] {
        cx.set_global(n, V::Obj(g));
    }
    let location = cx.object();
    cx.add_methods(location, URL_METHODS);
    add_props(cx, location, URL_PROPS);
    cx.set_global("location", V::Obj(location));
    let history = cx.object();
    cx.add_methods(history, HISTORY);
    add_props(cx, history, HISTORY_PROPS);
    cx.define(history, cx.atom("scrollRestoration"), cx.str("auto"), 7);
    cx.set_global("history", V::Obj(history));
    for name in ["MutationObserver", "ResizeObserver", "IntersectionObserver"] {
        static F: FnInfo = FnInfo::new(
            "Observer",
            |cx, _, _, _| {
                let o = cx.object();
                cx.add_methods(o, OBSERVER);
                Ok(V::Obj(o))
            },
            1,
            FnKind::Ctor,
        );
        cx.set_global(name, cx.func(&F, &[]));
    }
    for name in ["localStorage", "sessionStorage"] {
        let o = cx.object();
        cx.add_methods(o, STORAGE);
        let items = cx.alloc(P::Map, Kind::Map(RefCell::default()));
        cx.define(o, cx.atom("krateItems"), V::Obj(items), 0);
        cx.set_global(name, V::Obj(o));
    }
    let css = cx.object();
    cx.add_methods(css, CSS);
    cx.set_global("CSS", V::Obj(css));
    let performance = cx.object();
    cx.add_methods(performance, PERFORMANCE);
    cx.define(performance, cx.atom("timeOrigin"), V::Num(now()), 7);
    cx.set_global("performance", V::Obj(performance));
    let navigator = cx.object();
    for (n, v) in [
        ("userAgent", "KrateNative"),
        ("language", "en-US"),
        ("platform", "Linux x86_64"),
    ] {
        cx.define(navigator, cx.atom(n), cx.str(v), 7);
    }
    cx.set_global("navigator", V::Obj(navigator));
}

/// Members that are not in a shape.
impl<'g> Ctx<'g> {
    pub(crate) fn host_index(&'g self, h: &HostKind<'g>, n: f64) -> Option<V<'g>> {
        let i = n as usize;
        match h {
            HostKind::List(l) => l.get(i).copied(),
            HostKind::Children(id, elements) => {
                let c = host(self).child_at(*id, i as u32, *elements);
                c.map(|c| node(self, c))
            }
            _ => None,
        }
    }

    pub(crate) fn host_own(
        &'g self,
        _o: &'g Obj<'g>,
        h: &HostKind<'g>,
        a: Atom,
    ) -> R<'g, Option<V<'g>>> {
        if a.is_symbol() {
            return Ok(None);
        }
        Ok(match h {
            HostKind::List(_) | HostKind::Children(..) => {
                if a == self.names.length {
                    let n = match h {
                        HostKind::List(l) => l.len(),
                        HostKind::Children(id, elements) => {
                            host(self).child_count(*id, *elements) as usize
                        }
                        _ => 0,
                    };
                    return Ok(Some(V::Num(n as f64)));
                }
                self.atom_index(a)
                    .and_then(|i| self.host_index(h, i as f64))
            }
            HostKind::Dataset(id) => {
                let n = data_name(&self.atom_name(a));
                host(self).attribute(*id, &n).map(|s| self.str(&s))
            }
            HostKind::Style(id) => {
                let n = self.atom_name(a);
                if self.proto(P::Host(H::Style)).shape.get().find(a).is_some() || n == "constructor"
                {
                    return Ok(None);
                }
                if n == "cssText" {
                    return Ok(Some(
                        self.str(&host(self).attribute(*id, "style").unwrap_or_default()),
                    ));
                }
                Some(self.str(&host(self).style(*id, &css_name(&n))))
            }
            _ => None,
        })
    }

    pub(crate) fn host_set(
        &'g self,
        _o: &'g Obj<'g>,
        h: &HostKind<'g>,
        a: Atom,
        x: V<'g>,
    ) -> R<'g, bool> {
        if a.is_symbol() {
            return Ok(false);
        }
        match h {
            HostKind::Dataset(id) => {
                let (n, v) = (data_name(&self.atom_name(a)), self.to_js(x)?);
                host(self).set_attribute(*id, &n, &v.utf8());
                Ok(true)
            }
            HostKind::Style(id) => {
                let (n, v) = (
                    self.atom_name(a),
                    if x.nullish() {
                        String::new()
                    } else {
                        self.to_string(x)?
                    },
                );
                if n == "cssText" {
                    host(self).set_attribute(*id, "style", &v);
                } else {
                    host(self).set_style(*id, &css_name(&n), &v);
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn host_delete(
        &'g self,
        _o: &'g Obj<'g>,
        h: &HostKind<'g>,
        a: Atom,
    ) -> R<'g, Option<bool>> {
        if let HostKind::Dataset(id) = h {
            let n = data_name(&self.atom_name(a));
            host(self).remove_attribute(*id, &n);
            return Ok(Some(true));
        }
        Ok(None)
    }

    pub(crate) fn host_keys(&'g self, _o: &'g Obj<'g>, h: &HostKind<'g>) -> Vec<Atom> {
        match h {
            HostKind::List(l) => (0..l.len()).map(|i| self.index_atom(i)).collect(),
            _ => Vec::new(),
        }
    }

    /// Opens the document the realm's scripts work on.
    pub fn open(&'g self, over: Box<dyn Host>, modules: &[&'static ModInfo]) {
        let _ = self.dom.set(Box::new(Dom {
            host: over,
            wrappers: RefCell::default(),
            listeners: RefCell::default(),
            targets: RefCell::default(),
            detached: RefCell::default(),
            seen: RefCell::default(),
            timers: RefCell::default(),
            frames: RefCell::default(),
            tasks: RefCell::default(),
            next: Cell::new(0),
            event: Cell::default(),
            known: RefCell::new(modules.to_vec()),
            state: Cell::default(),
            ready: Cell::new("loading"),
            on: RefCell::default(),
        }));
        self.set_global("document", node(self, host(self).document()));
    }

    /// `import(...)` of a module that was compiled in.
    pub fn import(&'g self, v: V<'g>) -> R<'g> {
        let p = self.promise();
        let s = self.to_string(v)?;
        let path = host(self)
            .parse_url(&s, Some(&host(self).url()))
            .into_iter()
            .nth(5)
            .unwrap_or(s);
        let m = dom(self)
            .known
            .borrow()
            .iter()
            .copied()
            .find(|m| m.url == path);
        match m {
            None => {
                let e = self.error(
                    P::TypeError,
                    &format!("Failed to fetch dynamically imported module: {path}"),
                );
                self.settle(p, crate::promise::State::Failed(e));
            }
            Some(m) => match self.run_module(m) {
                Ok(()) => self.settle(p, crate::promise::State::Done(self.namespace(m))),
                Err(_) => {
                    let e = self.caught();
                    self.settle(p, crate::promise::State::Failed(e));
                }
            },
        }
        Ok(V::Obj(p))
    }

    pub fn import_meta(&'g self, url: &crate::rt::Lit) -> V<'g> {
        let o = self.object();
        let u = self.atom_name(url.a());
        let u = host(self)
            .parse_url(&u, Some(&host(self).url()))
            .into_iter()
            .next()
            .unwrap_or(u);
        self.define(o, self.atom("url"), self.str(&u), 7);
        V::Obj(o)
    }

    /// The document is parsed and its scripts ran.
    pub fn loaded(&'g self) {
        let doc = V::Obj(self.global());
        dom(self).ready.set("interactive");
        if let Ok(document) = self.get_named(doc, "document") {
            let _ = fire(self, document, H::Event, "DOMContentLoaded", true);
        }
        self.run_jobs();
        dom(self).ready.set("complete");
        let _ = fire(self, doc, H::Event, "load", false);
        self.run_jobs();
    }

    /// Runs one task that is due, or the animation callbacks when `frame` is
    /// set. Returns how long until the next task, in milliseconds, 0 after
    /// one, and nothing when none is left.
    pub fn turn(&'g self, frame: bool) -> Option<f64> {
        let dm = dom(self);
        self.run_jobs();
        let task = dm.tasks.borrow_mut().pop_front();
        if let Some((f, this, args)) = task {
            if self.call(f, this, &args).is_err() {
                self.report();
            }
            self.run_jobs();
            return Some(0.0);
        }
        let now = dm.time();
        let next = {
            let timers = dm.timers.borrow();
            timers
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.at.total_cmp(&b.1.at))
                .map(|(i, t)| (i, t.at))
        };
        if let Some((i, at)) = next
            && at <= now
        {
            let (f, args) = {
                let mut timers = dm.timers.borrow_mut();
                match timers[i].every {
                    Some(ms) => {
                        timers[i].at = now + ms;
                        (timers[i].f, timers[i].args.clone())
                    }
                    None => {
                        let t = timers.remove(i);
                        (t.f, t.args)
                    }
                }
            };
            if self.call(f, V::Obj(self.global()), &args).is_err() {
                self.report();
            }
            self.run_jobs();
            return Some(0.0);
        }
        if frame && !dm.frames.borrow().is_empty() {
            for (_, f) in dm.frames.take() {
                if self.call(f, V::Undef, &[V::Num(now)]).is_err() {
                    self.report();
                }
                self.run_jobs();
            }
            flush(self);
            return Some(0.0);
        }
        next.map(|(_, at)| at - now)
    }

    /// The whole document as HTML.
    pub fn html(&'g self) -> String {
        host(self)
            .root_element()
            .map_or(String::new(), |r| host(self).outer_html(r))
    }

    pub fn node_count(&'g self) -> (usize, usize, usize) {
        let dm = dom(self);
        (
            dm.wrappers.borrow().len(),
            dm.detached.borrow().len(),
            dm.listeners.borrow().len(),
        )
    }
}

/// `fooBar` to `data-foo-bar`.
fn data_name(n: &str) -> String {
    format!("data-{}", css_name(n))
}
fn css_name(n: &str) -> String {
    if n.starts_with("--") {
        return n.to_string();
    }
    let mut s = String::new();
    for c in n.chars() {
        if c.is_ascii_uppercase() {
            s.push('-');
        }
        s.push(c.to_ascii_lowercase());
    }
    s
}
