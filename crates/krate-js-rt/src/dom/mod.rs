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

mod document;
mod element;
mod events;
mod exotic;
mod nodes;
mod page;
mod web;
mod window;

use document::*;
use element::*;
pub use events::{dispatch, fire, new_event};
use events::*;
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
    hooks: web::Hooks<'g>,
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
        self.hooks.trace(t);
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
    let tags = dm.hooks.tags.borrow();
    let proto = (!tags.is_empty() && h == H::HtmlElement)
        .then(|| tags.get(&host(cx).local_name(id)).copied())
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


fn add_props<'g>(cx: Cx<'g>, o: &'g Obj<'g>, list: Props) {
    for (name, get, set) in list {
        let set = set.as_ref().map(|s| cx.func(s, &[]));
        cx.define_acc(o, cx.atom(name), Some(cx.func(get, &[])), set, C | E);
    }
}



