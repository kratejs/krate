//! DOM objects in Rust over the document of a [`Host`].
//!
//! A node has one object at a time, made when a script first meets it. It
//! stays while the node is in the document or anything refers to a node of
//! its detached tree; then the tree is freed. Listeners belong to the node,
//! so an event only makes objects for the nodes that listen.
//!
//! What the trial's pages need is here; the rest of the platform is named in
//! the report.

use crate::items::Items;
use crate::slot::Slot;
use crate::builtins::{methods, now};
use crate::direct::signals::Cleanup;
use crate::heap::Tracer;
use crate::object::{C, E, IterState, Kind, Obj};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, ModInfo, P, arg};
use crate::value::*;
use krate_logic_abi::{Host, Node as NodeId, inserted};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;

/// Members with a getter and maybe a setter.
type Props = &'static [(&'static str, FnInfo, Option<FnInfo>)];
macro_rules! props {
    ($($name:literal |$cx:ident, $this:ident| $get:expr $(, set |$scx:ident, $sthis:ident, $v:ident| $set:expr)?;)*) => {
        &[$((
            $name,
            FnInfo::fast($name, |$cx, _me, this, _args| {
                let $this = this.v();
                crate::regs::out(|| $get)
            }, 0, FnKind::Arrow),
            props!(@set $name $(|$scx, $sthis, $v| $set)?),
        )),*]
    };
    (@set $name:literal) => { None };
    (@set $name:literal |$cx:ident, $this:ident, $v:ident| $set:expr) => {
        Some(FnInfo::fast($name, |$cx, _me, this, args| {
            let ($this, $v) = (this.v(), arg(args, 0));
            crate::regs::out(|| $set)
        }, 1, FnKind::Arrow))
    };
}

pub(crate) mod direct;
mod document;
mod editing;
mod element;
mod errors;
mod events;
mod exotic;
mod late;
mod loads;
mod nodes;
mod page;
mod shape;
mod web;
mod window;

pub(crate) use direct::current_event;
use document::*;
use element::*;
pub(crate) use errors::{uncaught, unhandled};
use events::*;
pub use events::{dispatch, fire, new_event};
pub use late::Late;
pub(crate) use loads::{platform, window_names};
use nodes::*;
pub(crate) use window::install;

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
    ErrorEvent,
    RejectionEvent,
    CharacterData,
    Collection,
}
impl H {
    pub const COUNT: usize = H::Collection as usize + 1;
}

/// The attributes whose tokens scripts see as a list. A kind has 8 bytes besides
/// its number, so not the name itself.
#[derive(Clone, Copy)]
pub enum Tokens {
    Class,
    Rel,
}

impl Tokens {
    pub fn name(self) -> &'static str {
        match self {
            Tokens::Class => "class",
            Tokens::Rel => "rel",
        }
    }
}

pub enum HostKind<'g> {
    Node(NodeId),
    /// The children of a node as they are now; only elements when set.
    Children(NodeId, bool),
    List(Items<'g>),
    /// The elements under a node that a selector finds, as they are now.
    Select(Box<(NodeId, Box<str>)>),
    Dataset(NodeId),
    /// The declarations of the `style` attribute.
    Style(NodeId),
    /// What `getComputedStyle` gives.
    Computed(NodeId),
    /// The tokens of an attribute.
    ClassList(NodeId, Tokens),
    Event(Box<EventData<'g>>),
    /// The parts of an address, as `Host::parse_url` gives them.
    Url(Box<RefCell<Vec<String>>>),
    Params(Box<RefCell<Vec<(String, String)>>>),
    /// Aborted, and why.
    Signal(Cell<bool>, Slot<'g>),
}

pub struct EventData<'g> {
    pub kind: Cell<Atom>,
    pub bubbles: Cell<bool>,
    pub cancelable: Cell<bool>,
    pub prevented: Cell<bool>,
    /// Raised by the page itself or the user, not made by a script.
    trusted: Cell<bool>,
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
            HostKind::Children(..)
                | HostKind::List(_)
                | HostKind::Select(..)
                | HostKind::Dataset(_)
                | HostKind::Style(_)
                | HostKind::Computed(_)
                | HostKind::ClassList(..)
        )
    }

    /// For how many properties an object is made: an event gets some on its way.
    pub(crate) fn room(&self) -> usize {
        if matches!(self, HostKind::Event(_)) { 7 } else { 1 }
    }

    /// Refers to nothing in the heap.
    pub(crate) fn is_quiet(&self) -> bool {
        !matches!(self, HostKind::List(_) | HostKind::Event(_) | HostKind::Signal(..))
    }

    pub fn trace(&self, t: &mut Tracer<'g>) {
        match self {
            HostKind::List(l) => l.borrow().iter().for_each(|v| t.slot(v)),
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

/// Asked with every node that is put in or taken out.
pub(crate) type Nodes = HashSet<NodeId, FastBuild>;

pub struct Dom<'g> {
    pub host: Box<dyn Host>,
    wrappers: RefCell<FastMap<NodeId, &'g Obj<'g>>>,
    listeners: RefCell<FastMap<Who, Vec<Listener<'g>>>>,
    /// What direct code ends with a node, and the markers it made.
    ties: RefCell<FastMap<NodeId, Vec<Cleanup<'g>>>>,
    marks: RefCell<Nodes>,
    /// Objects other than nodes that listen, with their marks.
    targets: RefCell<FastMap<usize, &'g Obj<'g>>>,
    /// Roots of trees outside the document.
    detached: RefCell<Nodes>,
    seen: RefCell<Nodes>,
    /// A script has been given what a template holds.
    templates: Cell<bool>,
    timers: RefCell<Vec<Timer<'g>>>,
    frames: RefCell<Vec<(u32, V<'g>)>>,
    /// Tasks that are ready, in order.
    tasks: RefCell<std::collections::VecDeque<(V<'g>, V<'g>, Vec<V<'g>>)>>,
    next: Cell<u32>,
    event: Cell<V<'g>>,
    pub known: RefCell<Vec<&'static ModInfo>>,
    site: Cell<Option<&'static crate::page::Site>>,
    /// Links and scripts a script made that have not loaded yet.
    loads: RefCell<Vec<NodeId>>,
    /// Links that loaded, and what.
    loaded: RefCell<FastMap<NodeId, String>>,
    /// Scripts an engine beside the logic runs.
    beside: RefCell<Vec<(NodeId, String)>>,
    /// Names on the window that the platform put there.
    platform: RefCell<HashSet<u32>>,
    /// The classic script that runs.
    script: Cell<V<'g>>,
    /// The page scrolls itself on the way back.
    manual: Cell<bool>,
    /// The address the page was last told.
    at: RefCell<String>,
    state: Cell<V<'g>>,
    /// The text control with the focus and what it held when it got it.
    held: RefCell<Option<(NodeId, String)>>,
    /// The fingers that are down: identifier, what it went down on, place, force.
    fingers: RefCell<Vec<(u64, NodeId, f64, f64, f64)>>,
    ready: Cell<&'static str>,
    /// Last visibility reported to the document.
    hidden: Cell<bool>,
    /// The names of the handler properties of events.
    on: RefCell<FastMap<Atom, Atom>>,
    hooks: web::Hooks<'g>,
    /// Declarations of SVG lengths that were given as numbers, and how they read.
    exact: RefCell<FastMap<NodeId, Vec<(String, String)>>>,
    /// Parts of the platform that run at the first use of a name.
    late: Cell<&'static [Late]>,
}

impl<'g> Dom<'g> {
    #[cfg(feature = "doc")]
    pub(crate) fn name_roots(&self, f: &mut dyn FnMut(String, &mut dyn FnMut(&mut Tracer<'g>))) {
        for x in self.timers.borrow().iter() {
            f("a timer".into(), &mut |t| {
                t.value(x.f);
                x.args.iter().for_each(|v| t.value(*v));
            });
        }
        f("frames".into(), &mut |t| {
            self.frames.borrow().iter().for_each(|x| t.value(x.1));
        });
        f("the hooks of the parts".into(), &mut |t| {
            self.hooks.trace(t)
        });
        f("the last event or the state".into(), &mut |t| {
            t.value(self.event.get());
            t.value(self.state.get());
        });
        for (who, list) in self.listeners.borrow().iter() {
            let Who::Node(id) = who else { continue };
            if self.host.is_connected(*id) {
                let label = format!("a listener on <{}>", self.host.local_name(*id));
                f(label, &mut |t| list.iter().for_each(|l| t.value(l.f)));
            }
        }
        for (id, list) in self.ties.borrow().iter() {
            if self.host.is_connected(*id) {
                let what = format!("what ends with a node {}", self.host.node_type(*id));
                f(what, &mut |t| list.iter().for_each(|c| c.trace(t)));
            }
        }
        for (id, o) in self.wrappers.borrow().iter() {
            if self.host.is_connected(*id) {
                f(format!("<{}>", self.host.local_name(*id)), &mut |t| {
                    t.obj(o)
                });
            }
        }
    }
    pub(crate) fn trace_roots(&self, t: &mut Tracer<'g>) {
        self.seen.borrow_mut().clear();
        for (id, o) in self.wrappers.borrow().iter() {
            if self.host.is_connected(*id) {
                t.obj(o);
            }
        }
        for (who, list) in self.listeners.borrow().iter() {
            if matches!(who, Who::Node(id) if self.stays(*id)) {
                list.iter().for_each(|l| t.value(l.f));
            }
        }
        for (id, list) in self.ties.borrow().iter() {
            if self.stays(*id) {
                list.iter().for_each(|c| c.trace(t));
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
        self.hooks.trace(t);
        t.value(self.event.get());
        t.value(self.state.get());
    }

    /// Whether a node is there without an object of it: in the document, or in
    /// what a template holds, which is a tree of its own that nobody took out.
    fn stays(&self, id: NodeId) -> bool {
        self.host.is_connected(id) || self.templates.get() && {
            let root = self.host.ancestors(id).last().copied().unwrap_or(id);
            self.host.node_type(root) == 11 && !self.detached.borrow().contains(&root)
        }
    }

    /// Marks what a reachable object of a detached tree or a listening
    /// object keeps; whether that was anything.
    pub(crate) fn trace_nodes(&self, t: &mut Tracer<'g>) -> bool {
        let mut any = false;
        let wrappers = self.wrappers.borrow();
        let listeners = self.listeners.borrow();
        let ties = self.ties.borrow();
        let mut seen = self.seen.borrow_mut();
        for (id, o) in wrappers.iter() {
            if !o.marked() || self.host.is_connected(*id) {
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
                if let Some(l) = ties.get(&id) {
                    l.iter().for_each(|c| c.trace(t));
                }
                stack.extend(self.host.children(id));
                stack.extend(self.host.template_contents(id));
            }
        }
        for (at, o) in self.targets.borrow().iter() {
            if o.marked() {
                for l in listeners.get(&Who::Object(*at)).into_iter().flatten() {
                    if let V::Obj(f) = l.f {
                        any |= !f.marked();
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
        self.wrappers.borrow_mut().retain(|_, o| o.marked());
        self.targets.borrow_mut().retain(|_, o| o.marked());
        let targets = self.targets.borrow();
        self.listeners.borrow_mut().retain(|w, _| match w {
            Who::Node(id) => self.host.node_type(*id) != 0,
            Who::Object(at) => targets.contains_key(at),
        });
        let there = |id: &NodeId| self.host.node_type(*id) != 0;
        self.ties.borrow_mut().retain(|id, _| there(id));
        self.marks.borrow_mut().retain(there);
        self.loads.borrow_mut().retain(there);
        self.loaded.borrow_mut().retain(|id, _| there(id));
    }

    /// A name that the realm made got the number that compiled code has for it:
    /// events and listeners with it follow.
    pub(crate) fn rename(&self, pools: &crate::heap::Pools<'g>, old: Atom, new: Atom) {
        for l in self.listeners.borrow_mut().values_mut().flatten() {
            if l.kind == old {
                l.kind = new;
            }
        }
        let mut on = self.on.borrow_mut();
        let renamed = |a: Atom| if a == old { new } else { a };
        *on = on.drain().map(|(k, v)| (renamed(k), renamed(v))).collect();
        let mut own = self.platform.borrow_mut();
        if own.remove(&old.0) {
            own.insert(new.0);
        }
        pools.objs.each(|o| {
            if let Kind::Host(HostKind::Event(e)) = &o.kind
                && e.kind.get() == old
            {
                e.kind.set(new);
            }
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
/// Gives the lines of the console to the host, with the levels of the engine.
pub(crate) fn forward_console(cx: Cx<'_>) {
    let lines = cx.console.take();
    if lines.is_empty() {
        return;
    }
    let host = host(cx);
    for line in lines {
        let (level, text) = match line.split_once(": ") {
            Some(("debug", text)) => (0, text),
            Some(("log" | "info", text)) => (1, text),
            Some(("warn", text)) => (2, text),
            Some(("error", text)) => (3, text),
            _ => (3, &*line),
        };
        host.log(level, text);
    }
}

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
    let tags = dm.hooks.tags.borrow();
    let proto = (!tags.is_empty() && matches!(h, H::HtmlElement | H::SvgElement))
        .then(|| {
            let name = host(cx).local_name(id);
            if h == H::SvgElement {
                return tags.get(&format!("svg:{name}")).copied();
            }
            // Under `*` is what a name has that the parts do not know.
            let unknown = || (!name.contains('-')).then(|| tags.get("*")).flatten();
            tags.get(&name).or_else(unknown).copied()
        })
        .flatten();
    let kind = Kind::Host(HostKind::Node(id));
    let o = match proto {
        Some(proto) => cx.alloc_with(proto, kind),
        None => cx.alloc(P::Host(h), kind),
    };
    drop(tags);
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
    let l: Vec<_> = ids.into_iter().map(|id| node(cx, id)).collect();
    V::Obj(cx.alloc(P::Host(H::List), Kind::Host(HostKind::List(l.into()))))
}

fn error<'g, T>(cx: Cx<'g>, name: &str, message: &str) -> R<'g, T> {
    let e = cx.error(P::Error, message);
    if let V::Obj(o) = e {
        cx.define(o, cx.names.name, cx.str(name), C);
    }
    cx.throw(e)
}

// Commit a dirty control before its removal so change can still bubble.
fn before_remove(cx: Cx<'_>, id: NodeId) {
    let held = dom(cx).held.borrow().as_ref().map(|(n, _)| *n);
    if let Some(field) = held
        && host(cx).active() == Some(field)
        && std::iter::successors(Some(field), |n| host(cx).parent(*n)).any(|n| n == id)
    {
        let _ = element::changed(cx, node(cx, field), field);
    }
}

/// Takes a node out of its tree. The tree it was may be garbage then.
fn detach(cx: Cx<'_>, id: NodeId) {
    before_remove(cx, id);
    let was = observed(cx).then(|| Neighbours::of(cx, id));
    if host(cx).remove(id) {
        dom(cx).detached.borrow_mut().insert(id);
        if let Some(w) = was
            && let Some(parent) = w.parent
        {
            record(cx, Change::Children(parent, &[], &[id], w.previous, w.next));
        }
    }
}

/// Whether a `MutationObserver` listens anywhere.
fn observed(cx: Cx<'_>) -> bool {
    !dom(cx).hooks.mutation.get().nullish()
}

struct Neighbours {
    parent: Option<NodeId>,
    previous: Option<NodeId>,
    next: Option<NodeId>,
}
impl Neighbours {
    fn of(cx: Cx<'_>, id: NodeId) -> Self {
        Neighbours {
            parent: host(cx).parent(id),
            previous: host(cx).previous_sibling(id, false),
            next: host(cx).next_sibling(id, false),
        }
    }
}

enum Change<'a> {
    /// Parent, added, removed, and the siblings around them.
    Children(
        NodeId,
        &'a [NodeId],
        &'a [NodeId],
        Option<NodeId>,
        Option<NodeId>,
    ),
    Attribute(NodeId, &'a str, Option<String>),
    Text(NodeId, Option<String>),
}

fn record(cx: Cx<'_>, change: Change<'_>) {
    let to = dom(cx).hooks.mutation.get();
    let nodes = |l: &[NodeId]| cx.array(l.iter().map(|id| node(cx, *id)).collect());
    let none = || nodes(&[]);
    let (kind, target, added, removed, previous, next, attribute, old) = match change {
        Change::Children(p, a, r, previous, next) => (
            "childList",
            p,
            nodes(a),
            nodes(r),
            maybe(cx, previous),
            maybe(cx, next),
            V::Null,
            V::Null,
        ),
        Change::Attribute(id, name, old) => (
            "attributes",
            id,
            none(),
            none(),
            V::Null,
            V::Null,
            cx.str(name),
            str_or_null(cx, old),
        ),
        Change::Text(id, old) => (
            "characterData",
            id,
            none(),
            none(),
            V::Null,
            V::Null,
            V::Null,
            str_or_null(cx, old),
        ),
    };
    let args = [
        cx.str(kind),
        node(cx, target),
        added,
        removed,
        previous,
        next,
        attribute,
        old,
    ];
    if cx.call(to, V::Undef, &args).is_err() {
        cx.report();
    }
}

/// Every write of an attribute goes through here, so that observers hear it.
fn put_attribute(cx: Cx<'_>, id: NodeId, name: &str, value: Option<&str>) {
    let old = observed(cx).then(|| host(cx).attribute(id, name));
    match value {
        Some(v) => host(cx).set_attribute(id, name, v),
        None => host(cx).remove_attribute(id, name),
    }
    if let Some(old) = old {
        record(cx, Change::Attribute(id, name, old));
    }
    if matches!(name, "href" | "rel" | "src") {
        loads::changed(cx, id, name);
    }
}

/// `CharacterData.replaceData`, in UTF-16 units; the document moves the ranges
/// that are in the text.
fn replace_data(cx: Cx<'_>, id: NodeId, at: usize, count: usize, text: &str) {
    let old = observed(cx).then(|| host(cx).data(id));
    let numbers = [id.0 as f64, at as f64, count as f64];
    let strings = krate_logic_abi::pack(&[], &[text.as_bytes()]);
    host(cx).editing("replaceText", &numbers, &strings);
    if let Some(old) = old {
        record(cx, Change::Text(id, old));
    }
}

fn insert<'g>(cx: Cx<'g>, parent: NodeId, v: V<'g>, before: V<'g>) -> R<'g> {
    let id = id_of(cx, v)?;
    let anchor = if before.nullish() {
        None
    } else {
        Some(id_of(cx, before)?)
    };
    before_insert(cx, parent, id, anchor)?;
    insert_validated(cx, parent, id, v, anchor)
}

// Dispatch before detaching, while the old ancestors can still observe
// focusout. Reject an invalid insertion without changing focus. The host
// validates again because a listener can mutate the tree.
fn before_insert<'g>(
    cx: Cx<'g>,
    parent: NodeId,
    id: NodeId,
    anchor: Option<NodeId>,
) -> R<'g, ()> {
    let h = host(cx);
    if let Some(active) = h.active()
        && h.contains(id, active)
        && matches!(h.node_type(parent), 1 | 9 | 11)
        && !matches!(h.node_type(id), 0 | 9 | 11)
        && !h.contains(id, parent)
        && anchor.is_none_or(|a| h.parent(a) == Some(parent))
    {
        let target = node(cx, active);
        h.blur();
        element::changed(cx, target, active)?;
        events::fire_focus(cx, target, "blur", None)?;
        events::fire_focus(cx, target, "focusout", None)?;
    }
    Ok(())
}

fn insert_validated<'g>(
    cx: Cx<'g>,
    parent: NodeId,
    id: NodeId,
    v: V<'g>,
    anchor: Option<NodeId>,
) -> R<'g> {
    // What an observer is told: what moves, and where it was.
    let moved = observed(cx).then(|| {
        if host(cx).node_type(id) == 11 {
            (host(cx).children(id), None)
        } else {
            (vec![id], Some(Neighbours::of(cx, id)))
        }
    });
    let why = match host(cx).insert(parent, id, anchor) {
        inserted::DONE => {
            // It stays on the list of what may be freed until the next
            // collection looks: a fragment has no parent after this either.
            loads::look(cx);
            if let Some((added, was)) = moved
                && !added.is_empty()
            {
                if let Some(w) = was
                    && let Some(from) = w.parent
                {
                    record(cx, Change::Children(from, &[], &added, w.previous, w.next));
                }
                let (first, last) = (added[0], added[added.len() - 1]);
                let previous = host(cx).previous_sibling(first, false);
                let next = host(cx).next_sibling(last, false);
                record(cx, Change::Children(parent, &added, &[], previous, next));
            }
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

/// Whether an object is that of a node outside of the document.
#[cfg(feature = "doc")]
pub(crate) fn is_detached<'g>(cx: Cx<'g>, o: &Obj<'g>) -> bool {
    matches!(&o.kind, Kind::Host(HostKind::Node(id)) if !host(cx).is_connected(*id))
}

/// The property of `o` that has `child`, or what `o` is.
#[cfg(feature = "doc")]
pub(crate) fn name_of_child<'g>(cx: Cx<'g>, o: &Obj<'g>, child: &Obj<'g>) -> String {
    let mut name = None;
    let mut slot = 0;
    o.shape().each_name(|a| {
        if matches!(o.slots.get(slot), V::Obj(x) if std::ptr::eq(x, child)) {
            name = Some(format!(".{}", cx.atom_name(a)));
        }
        slot += 1;
    });
    name.unwrap_or_else(|| match &o.kind {
        Kind::Array(a) => format!("[item of {}]", a.len()),
        Kind::Map(m) | Kind::Set(m) => format!("[entry of {}]", m.borrow().len()),
        Kind::Weak(_) | Kind::WeakSet(_) => "[weak entry]".into(),
        Kind::Func(f) => format!("({} captures)", f.name),
        Kind::Direct(_) => "(direct code)".into(),
        Kind::Promise(_) => "(promise)".into(),
        Kind::Host(HostKind::Node(id)) => format!("<{}>", host(cx).local_name(*id)),
        _ => "(inside)".into(),
    })
}

fn new_node<'g>(cx: Cx<'g>, id: NodeId) -> V<'g> {
    dom(cx).detached.borrow_mut().insert(id);
    node(cx, id)
}

fn new_text<'g>(cx: Cx<'g>, s: &str) -> V<'g> {
    new_node(cx, host(cx).create_text(s))
}

fn remove_kids(cx: Cx<'_>, id: NodeId) {
    let all = host(cx).children(id);
    for c in &all {
        before_remove(cx, *c);
        if host(cx).remove(*c) {
            dom(cx).detached.borrow_mut().insert(*c);
        }
    }
    if observed(cx) && !all.is_empty() {
        record(cx, Change::Children(id, &[], &all, None, None));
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
        put_data(cx, id, &s);
    } else if observed(cx) {
        // As a browser does it: all children go, and one text comes.
        let old = host.children(id);
        remove_kids_silently(cx, id);
        host.set_text(id, &s);
        let new = host.children(id);
        if !old.is_empty() || !new.is_empty() {
            record(cx, Change::Children(id, &new, &old, None, None));
        }
    } else {
        // Host.set_text can update one child in place. DOM textContent
        // instead detaches even a lone text node, moving live ranges.
        if host.first_child(id, false).is_some() {
            remove_kids(cx, id);
        }
        host.set_text(id, &s);
    }
    Ok(V::Undef)
}

fn remove_kids_silently(cx: Cx<'_>, id: NodeId) {
    for c in host(cx).children(id) {
        before_remove(cx, c);
        if host(cx).remove(c) {
            dom(cx).detached.borrow_mut().insert(c);
        }
    }
}

fn put_data(cx: Cx<'_>, id: NodeId, text: &str) {
    let old = observed(cx).then(|| host(cx).data(id));
    host(cx).set_data(id, text);
    if let Some(old) = old {
        record(cx, Change::Text(id, old));
    }
}

const SVG_NUMBER_LENGTHS: [&str; 10] = [
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-width",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x",
    "y",
];

/// A number as Blink prints it: six significant digits of the value given.
fn blink_number<'g>(cx: Cx<'g>, text: &str) -> Option<String> {
    let n: f64 = text.parse().ok()?;
    // `toPrecision(6)`, which rounds a half up, from the exact digits.
    let exact = format!("{:.40e}", n.abs());
    let (digits, exp) = exact.split_once('e')?;
    let digits = digits.replace('.', "");
    let mut six: u64 = digits.get(..6)?.parse().ok()?;
    six += u64::from(digits.as_bytes().get(6).is_some_and(|d| *d >= b'5'));
    let exp: i32 = exp.parse().ok()?;
    let short: f64 = format!("{six}e{}", exp - 5).parse().ok()?;
    let short = short.copysign(n);
    cx.to_string(V::Num(short)).ok()
}

/// Every write of one declaration of a `style` attribute.
fn put_style<'g>(cx: Cx<'g>, id: NodeId, name: &str, value: &str) {
    host(cx).set_style(id, name, value);
    let mut all = dom(cx).exact.borrow_mut();
    if all.is_empty() && !SVG_NUMBER_LENGTHS.contains(&name) {
        return;
    }
    let kept = all.entry(id).or_default();
    kept.retain(|k| k.0 != name);
    let numbers = !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || b"-+.eE, ".contains(&b));
    if SVG_NUMBER_LENGTHS.contains(&name) && numbers {
        // Blink keeps a unitless number of an SVG length as a number; the
        // style engine here writes it as pixels.
        let parts = value.split([' ', ',']).filter(|p| !p.is_empty());
        let parts: Option<Vec<String>> = parts.map(|p| blink_number(cx, p)).collect();
        if let Some(parts) = parts {
            kept.push((name.to_string(), parts.join(", ")));
        }
    }
    if kept.is_empty() {
        return;
    }
    let Some(text) = host(cx).attribute(id, "style") else {
        return;
    };
    let mut changed = false;
    let written: Vec<String> = exotic::declarations(&text)
        .into_iter()
        .map(|(name, value, important)| {
            let want = kept.iter().find(|k| k.0 == name).map(|k| k.1.as_str());
            changed |= want.is_some_and(|w| w != value);
            let mark = if important { " !important" } else { "" };
            format!("{name}: {}{mark};", want.unwrap_or(value))
        })
        .collect();
    if changed {
        host(cx).set_attribute(id, "style", &written.join(" "));
    }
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

fn add_props<'g>(cx: Cx<'g>, o: &'g Obj<'g>, list: Props) {
    for (name, get, set) in list {
        let set = set.as_ref().map(|s| cx.func(s, &[]));
        cx.define_acc(o, cx.atom(name), Some(cx.func(get, &[])), set, C | E);
    }
}
