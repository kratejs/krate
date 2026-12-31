//! `packages/runtime/src/effects.ts` and the client helpers: components, what
//! they own, and where they are placed.

use super::adopt::{self, At};
use super::signals::{self, module_of};
use super::{Core, Direct, Fun, Var, elements, own_slot, region};
use crate::dom::direct::{fragment, host_of, node_id};
use crate::dom::node;
use crate::heap::Tracer;
use crate::items::Items;
use crate::object::{DEFAULT, Kind, Obj, Prop};
use crate::rt::{Cx, FnInfo, FnKind, Module, P, arg};
use crate::value::{Atom, FastMap, HashKey, R, Thrown, V};
use krate_logic_abi::Node;
use std::cell::RefCell;

// Owners.

/// The members of an owner, in their order. The last is there for components
/// that have a name.
const OWNER: [&str; 12] = [
    "id", "parent", "host", "children", "hooks", "disposed", "shown", "conds", "slot", "record",
    "scope", "__kname",
];
const RECORD: usize = 2;
const NAMED: usize = 3;
const PARENT: usize = 1;
const CHILDREN: usize = 3;
const HOOKS: usize = 4;
const DISPOSED: usize = 5;
const SHOWN: usize = 6;
const REC: usize = 9;
const SCOPE: usize = 10;

fn is_owner<'g>(c: Core<'g>, o: &'g Obj<'g>) -> bool {
    c.is_record(RECORD, o) || c.is_record(NAMED, o)
}

fn slot_of<'g>(c: Core<'g>, o: &'g Obj<'g>, i: usize) -> Option<usize> {
    if is_owner(c, o) {
        return Some(i);
    }
    // One with more members, or one of the compiled code.
    let at = o.shape.get().find(c.cx.atom(OWNER[i]))?;
    Some(at.0)
}

fn get<'g>(c: Core<'g>, o: &'g Obj<'g>, i: usize) -> V<'g> {
    slot_of(c, o, i).map_or(V::Undef, |s| o.slots.get(s))
}

fn set<'g>(c: Core<'g>, o: &'g Obj<'g>, i: usize, v: V<'g>) {
    if let Some(s) = slot_of(c, o, i) {
        o.slots.set(s, v);
    }
}

/// `ownerOf`: the owner itself, or the root for what is none.
pub fn owner_of<'g>(c: Core<'g>, v: V<'g>) -> Option<&'g Obj<'g>> {
    match v {
        V::Obj(o) if is_owner(c, o) || own_slot(o, c.known().hooks).is_some() => Some(o),
        _ => c.v(Var::OwnerRoot).obj(),
    }
}

/// `newOwner`, a component with its name when it has one.
pub fn new_owner<'g>(c: Core<'g>, id: V<'g>, parent: V<'g>, name: Option<V<'g>>) -> V<'g> {
    let cx = c.cx;
    let scope = match parent {
        // Components have the route of the one around them.
        V::Obj(p) if !get(c, p, PARENT).nullish() => get(c, p, SCOPE),
        V::Obj(_) => signals::current_scope(c),
        _ => V::Null,
    };
    let list = || cx.array(Vec::new());
    let all = [
        id,
        parent,
        c.v(Var::Host),
        list(),
        list(),
        V::Bool(false),
        V::Bool(true),
        list(),
        V::Null,
        V::Null,
        scope,
        name.unwrap_or_default(),
    ];
    let owner = match name {
        Some(_) => c.record(NAMED, &OWNER, &all),
        None => c.record(RECORD, &OWNER[..11], &all[..11]),
    };
    if !parent.nullish() {
        signals::tag_owner(c, V::Obj(owner), scope);
    }
    V::Obj(owner)
}

pub fn make_owner<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    Ok(new_owner(
        Core::new(cx, m),
        arg(args, 0),
        arg(args, 1),
        None,
    ))
}

/// A new owner in the one that is current.
pub fn child_owner<'g>(c: Core<'g>, name: Option<V<'g>>) -> V<'g> {
    let parent = owner_of(c, c.v(Var::CurrentOwner));
    let owner = new_owner(c, V::Null, parent.map_or(V::Null, V::Obj), name);
    if let Some(p) = parent
        && let V::Obj(Obj {
            kind: Kind::Array(l),
            ..
        }) = get(c, p, CHILDREN)
    {
        l.push(owner);
    }
    owner
}

fn as_owner<'g>(c: Core<'g>, owner: V<'g>, f: impl FnOnce() -> R<'g>) -> R<'g> {
    let was = c.swap(Var::CurrentOwner, owner);
    let r = f();
    c.s(Var::CurrentOwner, was);
    r
}

/// `krateWithOwner`.
pub fn with_owner<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let owner = child_owner(c, None);
    let value = as_owner(c, owner, || cx.call(arg(args, 0), V::Undef, &[]))?;
    let o = cx.object();
    cx.define(o, cx.atom("value"), value, DEFAULT);
    cx.define(o, cx.atom("owner"), owner, DEFAULT);
    Ok(V::Obj(o))
}

/// The components in one.
pub fn children<'g>(c: Core<'g>, owner: &'g Obj<'g>) -> Option<&'g Items<'g>> {
    get(c, owner, CHILDREN).obj().and_then(|o| o.array())
}

pub fn scope<'g>(c: Core<'g>, owner: &'g Obj<'g>) -> V<'g> {
    get(c, owner, SCOPE)
}

pub fn is_disposed<'g>(c: Core<'g>, owner: &'g Obj<'g>) -> bool {
    get(c, owner, DISPOSED).truthy()
}

/// Gives an owner a hook; false when it has ended.
pub fn add_hook<'g>(c: Core<'g>, owner: &'g Obj<'g>, hook: V<'g>) -> bool {
    if let Some(l) = get(c, owner, HOOKS).obj().and_then(|o| o.array()) {
        l.push(hook);
    }
    !is_disposed(c, owner)
}

/// `isActive`.
pub fn is_active<'g>(c: Core<'g>, owner: &'g Obj<'g>) -> bool {
    let mut at = Some(owner);
    while let Some(o) = at {
        if get(c, o, DISPOSED).truthy() || !get(c, o, SHOWN).truthy() {
            return false;
        }
        at = get(c, o, PARENT).obj();
    }
    true
}

/// `krateUnmount`.
pub fn end_owner<'g>(c: Core<'g>, v: V<'g>) -> R<'g, ()> {
    let Some(owner) = owner_of(c, v) else {
        return Ok(());
    };
    let is_root = V::Obj(owner).strict_eq(c.v(Var::OwnerRoot));
    if is_root || get(c, owner, DISPOSED).truthy() {
        return Ok(());
    }
    let mut passive = Vec::new();
    let active = is_active(c, owner);
    end_tree(c, owner, active, &mut passive)?;
    if let V::Obj(parent) = get(c, owner, PARENT)
        && let V::Obj(Obj {
            kind: Kind::Array(l),
            ..
        }) = get(c, parent, CHILDREN)
    {
        // The newest go first when a page is left, so look from both ends.
        let same = |x: V<'g>| matches!(x, V::Obj(o) if std::ptr::eq(o, owner));
        if l.last().is_some_and(same) {
            l.pop();
        } else {
            let at = l.borrow().iter().position(|x| same(x.get()));
            if let Some(i) = at {
                l.splice(i..i + 1, &[]);
            }
        }
    }
    if !passive.is_empty() {
        c.arr(Var::PassiveCleanups).extend(&passive);
        c.call(Fun::SchedulePassive, &[])?;
    }
    Ok(())
}

pub fn unmount<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    end_owner(Core::new(cx, m), arg(args, 0)).map(|()| V::Undef)
}

/// `disposeTree`.
fn end_tree<'g>(
    c: Core<'g>,
    owner: &'g Obj<'g>,
    active: bool,
    passive: &mut Vec<V<'g>>,
) -> R<'g, ()> {
    let cx = c.cx;
    set(c, owner, DISPOSED, V::Bool(true));
    each(get(c, owner, HOOKS), |hook| {
        cx.call_named(hook, "stop", &[])?;
        c.table(Var::Dirty).borrow_mut().delete(hook);
        if !active {
            // Its cleanup ran when it was hidden, or never will.
            if cx.get_named(hook, "mounted")?.truthy() {
                cx.set_named(hook, "mounted", V::Bool(false))?;
                cx.set_named(hook, "cleanup", V::Null)?;
                c.call(Fun::ReleaseEpoch, &[cx.get_named(hook, "epoch")?])?;
            }
        } else if matches!(cx.get_named(hook, "phase")?, V::Str(s) if &*s.utf8() == "passive") {
            let f = c.call(Fun::TakePassiveCleanup, &[hook])?;
            if f.truthy() {
                passive.push(f);
            }
        } else {
            c.call(Fun::RunCleanup, &[hook])?;
        }
        Ok(())
    })?;
    each(c.v(Var::UnmountHooks), |f| {
        cx.call(f, V::Undef, &[V::Obj(owner), get(c, owner, 0)])
            .map(drop)
    })?;
    signals::end_owned(c, V::Obj(owner))?;
    if let V::Obj(record) = get(c, owner, REC) {
        let of = cx.get_named(V::Obj(record), "owner")?;
        if of.strict_eq(V::Obj(owner)) {
            cx.set_named(V::Obj(record), "owner", V::Null)?;
        }
    }
    let children = match get(c, owner, CHILDREN) {
        V::Obj(o) => o.array().map(|a| a.list()).unwrap_or_default(),
        _ => Vec::new(),
    };
    for child in children.into_iter().filter_map(V::obj) {
        let active = active && get(c, child, SHOWN).truthy();
        end_tree(c, child, active, passive)?;
    }
    Ok(())
}

pub fn dispose_tree<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let mut passive = Vec::new();
    if let V::Obj(o) = arg(args, 0) {
        end_tree(c, o, arg(args, 1).truthy(), &mut passive)?;
    }
    if let V::Obj(o) = arg(args, 2)
        && let Some(l) = o.array()
    {
        l.extend(&passive);
    }
    Ok(V::Undef)
}

/// Goes through an array of the runtime, which may grow meanwhile.
fn each<'g>(list: V<'g>, mut f: impl FnMut(V<'g>) -> R<'g, ()>) -> R<'g, ()> {
    let Some(a) = list.obj().and_then(|o| o.array()) else {
        return Ok(());
    };
    let mut i = 0;
    while let Some(x) = super::at(a, i) {
        f(x)?;
        i += 1;
    }
    Ok(())
}

/// `krateLookup`: what is provided nearest to an owner.
pub fn find<'g>(c: Core<'g>, key: V<'g>, owner: V<'g>) -> R<'g, V<'g>> {
    let provided = c.known().provided;
    let mut at = owner_of(c, owner);
    while let Some(o) = at {
        if let Some(V::Obj(Obj {
            kind: Kind::Map(t), ..
        })) = own_slot(o, provided)
            && t.borrow().has(key)
        {
            return Ok(t.borrow().get(key).unwrap_or_default());
        }
        at = get(c, o, PARENT).obj();
    }
    Ok(V::Undef)
}

pub fn lookup<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let owner = match arg(args, 1) {
        V::Undef => c.v(Var::CurrentOwner),
        v => v,
    };
    find(c, arg(args, 0), owner)
}

// Components.

/// What `h` does with a component: its value, tied to what it renders.
fn component<'g>(
    c: Core<'g>,
    kind: V<'g>,
    props: V<'g>,
    name: Option<V<'g>>,
    made: impl FnOnce(V<'g>),
) -> R<'g> {
    let owner = child_owner(c, name);
    made(owner);
    let value = as_owner(c, owner, || c.cx.call(kind, V::Undef, &[props]))?;
    adopt::track_owner(c, value, owner)?;
    Ok(value)
}

/// `h(tag, props, ...children)`.
pub fn h<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let (tag, props) = (arg(args, 0), arg(args, 1));
    let children = args.get(2..).unwrap_or(&[]);
    if matches!(tag, V::Obj(o) if o.func().is_some()) {
        let props = match props {
            p if p.truthy() => p,
            _ => V::Obj(cx.object()),
        };
        if !children.is_empty() {
            cx.set_named(props, "children", cx.array(children.to_vec()))?;
        }
        return component(c, tag, props, None, |_| {});
    }
    if c.num(Var::VnodeDepth) > 0.0 {
        return Ok(adopt::describe(c, tag, props, children.to_vec()));
    }
    if let Some(r) = elements::h(cx, m, args) {
        return r;
    }
    c.call(
        Fun::BuildElement,
        &[tag, props, cx.array(children.to_vec())],
    )
}

/// Runs `f` with `h` making descriptions, or elements.
fn depth<'g>(c: Core<'g>, nodes: bool, f: impl FnOnce() -> R<'g>) -> R<'g> {
    let was = c.v(Var::VnodeDepth);
    let now = match was {
        V::Num(n) if nodes => n + 1.0,
        _ => f64::from(u8::from(nodes)),
    };
    c.s(Var::VnodeDepth, V::Num(now));
    let r = f();
    c.s(Var::VnodeDepth, was);
    r
}

pub fn with_vnodes<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    depth(Core::new(cx, m), true, || {
        cx.call(arg(args, 0), V::Undef, &[])
    })
}

pub fn with_dom<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    depth(Core::new(cx, m), false, || {
        cx.call(arg(args, 0), V::Undef, &[])
    })
}

/// A component where it is placed (`el`).
pub struct Element<'g> {
    pub m: &'g Module<'g>,
    kind: V<'g>,
    props: V<'g>,
}

impl<'g> Element<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        t.value(self.kind);
        t.value(self.props);
    }
}

fn element_of<'g>(v: V<'g>) -> Option<(&'g Obj<'g>, &'g Element<'g>)> {
    match v {
        V::Obj(o) => match &o.kind {
            Kind::Direct(d) => match &**d {
                Direct::Element(e) => Some((o, e)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// `el(type, props)`.
pub fn el<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let props = match arg(args, 1) {
        p if p.truthy() => p,
        _ => V::Obj(cx.object()),
    };
    if in_scene(c)? {
        return c.call(Fun::SceneElement, &[arg(args, 0), props]);
    }
    Ok(new_element(c, arg(args, 0), props))
}

fn new_element<'g>(c: Core<'g>, kind: V<'g>, props: V<'g>) -> V<'g> {
    let e = Element {
        m: c.m,
        kind,
        props,
    };
    V::Obj(c.cx.alloc_direct(Direct::Element(e)))
}

/// `inScene`: whether a renderer put an `h` of its own in place.
pub fn in_scene<'g>(c: Core<'g>) -> R<'g, bool> {
    let cx = c.cx;
    let global = cx.global();
    let Some(h) = own_slot(global, c.known().h) else {
        return Ok(false);
    };
    if !matches!(h, V::Obj(o) if o.func().is_some()) {
        return Ok(false);
    }
    // That of the page is marked.
    if matches!(cx.get_atom(h, c.known().page_h)?, V::Num(1.0)) {
        return Ok(false);
    }
    Ok(c.call(Fun::InScene, &[])?.truthy())
}

static MOUNT: FnInfo = FnInfo::new(
    "mount",
    |cx, env, _, args| {
        let (id, into) = fragment(cx);
        if let Some((o, e)) = element_of(env[0]) {
            // The parent is where the fragment goes, when it is known.
            let around = match arg(args, 0) {
                V::Undef => into,
                v => v,
            };
            mount(Core::new(cx, e.m), o, e, id, around)?;
        }
        Ok(into)
    },
    1,
    FnKind::Arrow,
);

static ADOPT: FnInfo = FnInfo::new(
    "adopt",
    |cx, env, _, args| {
        if let Some((o, e)) = element_of(env[0]) {
            adopt(Core::new(cx, e.m), o, e, At(arg(args, 0)))?;
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

/// What compiled code and pages read of an element.
pub(super) fn member<'g>(cx: Cx<'g>, o: &'g Obj<'g>, e: &Element<'g>, a: Atom) -> Option<V<'g>> {
    let known = Core::new(cx, e.m).known();
    match a {
        _ if a == known.adoptable => Some(V::Num(1.0)),
        _ if a == known.props => Some(e.props),
        _ if a == known.kind => Some(e.kind),
        _ if a == known.mount => Some(cx.func(&MOUNT, &[V::Obj(o)])),
        _ if a == known.adopt => Some(cx.func(&ADOPT, &[V::Obj(o)])),
        _ if a.is_symbol() && a == is_element(cx) => Some(V::Num(1.0)),
        _ => None,
    }
}

fn is_element(cx: Cx<'_>) -> Atom {
    cx.symbol_for("krate.client.element".to_string())
}

/// The names of an element, for code that copies one.
pub(super) fn keys<'g>(cx: Cx<'g>, e: &Element<'g>) -> Vec<Atom> {
    let known = Core::new(cx, e.m).known();
    vec![
        known.adoptable,
        known.kind,
        known.props,
        known.mount,
        known.adopt,
    ]
}

/// Renders an element at the end of `into`.
pub fn mount<'g>(
    c: Core<'g>,
    o: &'g Obj<'g>,
    e: &Element<'g>,
    into: Node,
    around: V<'g>,
) -> R<'g, ()> {
    region::batch(c, || {
        let v = instantiate(c, o, e, false)?;
        elements::add_in(c, into, v, around)
    })
}

/// Renders an element onto the nodes at a cursor.
pub fn adopt<'g>(c: Core<'g>, o: &'g Obj<'g>, e: &Element<'g>, at: At<'g>) -> R<'g, ()> {
    let cx = c.cx;
    region::batch(c, || {
        let was = c.swap(Var::AdoptingCursor, at.0);
        let v = instantiate(c, o, e, true);
        c.s(Var::AdoptingCursor, was);
        let v = v?;
        let V::Obj(cursor) = at.0 else { return Ok(()) };
        // A boundary that failed put the end of its content here.
        let retry = match own_slot(cursor, c.known().retry) {
            Some(r) if r.truthy() => r,
            _ => return adopt::value(c, v, at),
        };
        cx.delete(cursor, c.known().retry)?;
        let end = cx.get_named(retry, "end")?;
        let inner = At::new(c, at.parent(c)?, at.next(c)?, node_id(end));
        cx.set_named(inner.0, "retryOwner", cx.get_named(retry, "owner")?)?;
        adopt::value(c, v, inner)?;
        adopt::rest(c, inner, node_id(end))?;
        let after = node_id(end).and_then(|id| host_of(cx).next_sibling(id, false));
        at.go(c, after)
    })
}

/// `nameOf`.
fn name_of<'g>(c: Core<'g>, kind: V<'g>) -> R<'g> {
    let cx = c.cx;
    for name in ["displayName", "name"] {
        let v = cx.get_named(kind, name)?;
        if v.truthy() {
            return Ok(v);
        }
    }
    Ok(cx.str("Component"))
}

/// Properties whose children were made as nodes before are read again: the
/// same nodes would leave where they were placed first.
fn fresh<'g>(c: Core<'g>, props: V<'g>) -> R<'g> {
    let cx = c.cx;
    let Some(children) = remembered(c, props, c.cx.str("children")) else {
        return Ok(props);
    };
    let nodes = node_id(children).is_some()
        || matches!(children, V::Obj(Obj { kind: Kind::Array(a), .. })
            if a.borrow().iter().any(|v| node_id(v.get()).is_some()));
    let V::Obj(old) = props else {
        return Ok(props);
    };
    if !nodes {
        return Ok(props);
    }
    let new = cx.alloc(None, Kind::Plain);
    cx.set_proto(new, cx.prototype_of(old)?);
    for a in cx.own_keys(old)? {
        match cx.own(old, a)? {
            Some(Prop::Data(v, flags)) => cx.define(new, a, v, flags),
            Some(Prop::Acc(get, set, flags)) => {
                let some = |v: V<'g>| (!v.nullish()).then_some(v);
                cx.define_acc(new, a, some(get), some(set), flags);
            }
            None => {}
        }
    }
    Ok(V::Obj(new))
}

static RETRY: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let Some((o, e)) = element_of(env[0]) else {
            return Ok(V::Undef);
        };
        let c = Core::new(cx, e.m);
        as_owner(c, env[1], || instantiate(c, o, e, false))
    },
    0,
    FnKind::Arrow,
);

/// `instantiate`: the value of a component, in an owner of its own.
fn instantiate<'g>(c: Core<'g>, o: &'g Obj<'g>, e: &Element<'g>, virtual_: bool) -> R<'g> {
    let cx = c.cx;
    let owner = c.v(Var::CurrentOwner);
    let props = fresh(c, e.props)?;
    let mut attempt = None;
    let made = depth(c, virtual_, || {
        if matches!(e.kind, V::Str(_)) {
            let children = cx.get_named(props, "children")?;
            return h(cx, c.m, V::Undef, &[e.kind, props, children]);
        }
        // The instance has the name of its component, for messages.
        let name = match e.kind {
            V::Obj(k) if k.func().is_some() => Some(name_of(c, e.kind)?),
            _ => None,
        };
        // One that is not compiled has a region that runs it.
        let plain = match e.kind {
            V::Obj(_) => cx.get_named(e.kind, "__kplain")?,
            _ => V::Undef,
        };
        let kind = if plain.truthy() { plain } else { e.kind };
        component(c, kind, props, name, |owner| attempt = Some(owner))
    });
    let Err(Thrown) = made else { return made };
    let error = cx.caught();
    if let Some(owner) = attempt {
        end_owner(c, owner)?;
    }
    if c.call(Fun::IsSuspend, &[error])?.truthy() {
        let retry = cx.func(&RETRY, &[V::Obj(o), owner]);
        let thenable = cx.get_named(error, "thenable")?;
        return c.call(Fun::Placeholder, &[thenable, retry, owner]);
    }
    let route = c.v(Var::RouteError);
    if route.truthy() && cx.call(route, V::Undef, &[error, owner, e.kind])?.truthy() {
        return Ok(node(cx, host_of(cx).create_comment("")));
    }
    cx.throw(error)
}

// What is kept.

type Weak<'g> = RefCell<FastMap<HashKey<'g>, V<'g>>>;

fn cache<'g>(c: Core<'g>) -> Option<&'g Weak<'g>> {
    match c.v(Var::OnceCache) {
        V::Obj(Obj {
            kind: Kind::Weak(t),
            ..
        }) => Some(t),
        _ => None,
    }
}

fn remembered<'g>(c: Core<'g>, of: V<'g>, key: V<'g>) -> Option<V<'g>> {
    let all = cache(c)?.borrow();
    let V::Obj(Obj {
        kind: Kind::Map(t), ..
    }) = all.get(&HashKey(of))?
    else {
        return None;
    };
    t.borrow().get(key)
}

/// `once(obj, key, fn)`: a property that is computed when it is first read.
pub fn once<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let (of, key) = (arg(args, 0), arg(args, 1));
    if let Some(v) = remembered(c, of, key) {
        return Ok(v);
    }
    let Some(all) = cache(c) else {
        return cx.type_error("the kept properties are in a WeakMap");
    };
    let known = all.borrow().get(&HashKey(of)).copied();
    let map = match known {
        Some(m) => m,
        None => {
            let V::Obj(_) = of else {
                return cx.type_error("Invalid value used as weak map key");
            };
            let m = V::Obj(cx.alloc(P::Map, Kind::Map(Box::default())));
            all.borrow_mut().insert(HashKey(of), m);
            m
        }
    };
    let v = cx.call(arg(args, 2), V::Undef, &[])?;
    if let V::Obj(Obj {
        kind: Kind::Map(t), ..
    }) = map
    {
        t.borrow_mut().set(key, v);
    }
    Ok(v)
}

static CAPTURED: FnInfo = FnInfo::new(
    "",
    |cx, env, this, args| {
        let Some(m) = module_of(env[2]) else {
            return Ok(V::Undef);
        };
        as_owner(Core::new(cx, m), env[1], || cx.call(env[0], this, args))
    },
    0,
    FnKind::Function,
);

/// `capture(fn)`: runs it as code of the component that is current now.
pub fn capture<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let owner = Core::new(cx, m).v(Var::CurrentOwner);
    Ok(cx.func(&CAPTURED, &[arg(args, 0), owner, cx.namespace(m.info)]))
}

/// `krateRefsBatch(fn)`.
pub fn refs_batch<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let c = Core::new(cx, m);
    // The end of an outermost batch attaches what was collected.
    if c.num(Var::RefsDepth) == 0.0 {
        return None;
    }
    c.add(Var::RefsDepth, 1.0);
    let r = cx.call(arg(args, 0), V::Undef, &[]);
    c.add(Var::RefsDepth, -1.0);
    Some(r)
}

/// `owned(value)`: what is no element and no region gets markers.
pub fn owned<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (c, v) = (Core::new(cx, m), arg(args, 0));
    if let V::Obj(o) = v {
        let itself = match node_id(v) {
            Some(id) => host_of(cx).node_type(id) == 1,
            None => adopt::renders(c, o)?,
        };
        if itself {
            return Ok(v);
        }
    }
    Ok(region::holding(c, v))
}

/// `root(value)`.
pub fn root<'g>(cx: Cx<'g>, m: &'g Module<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g> {
    if in_scene(Core::new(cx, m))? {
        return Ok(arg(args, 0));
    }
    owned(cx, m, this, args)
}

// Lists.

/// What the items of a list are read with: `[items, owner, last, retry, module]`.
static ITEMS: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let Some(state) = env[0].obj().and_then(|o| o.array()) else {
            return Ok(V::Undef);
        };
        let at = |i: usize| state.get(i).unwrap_or_default();
        let Some(m) = module_of(at(4)) else {
            return Ok(V::Undef);
        };
        if !at(3).nullish() {
            signals::read(cx, at(3));
        }
        match region::value(cx, at(0)) {
            Ok(v) => {
                state.set(2, v);
                Ok(v)
            }
            Err(Thrown) => {
                let (c, e) = (Core::new(cx, m), cx.caught());
                if !c.call(Fun::IsSuspend, &[e])?.truthy() {
                    return cx.throw(e);
                }
                // The rows stay until the read succeeds.
                let thenable = cx.get_named(e, "thenable")?;
                let retry = region::wait(c, thenable, at(1), at(3))?;
                state.set(3, retry);
                Ok(at(2))
            }
        }
    },
    0,
    FnKind::Arrow,
);

static ROW: FnInfo = FnInfo::new(
    "",
    |cx, env, _, args| {
        let Some(m) = module_of(env[2]) else {
            return Ok(V::Undef);
        };
        let c = Core::new(cx, m);
        let mut row = V::Undef;
        region::batch(c, || {
            row = as_owner(c, env[1], || cx.call(env[0], V::Undef, args))?;
            Ok(())
        })?;
        Ok(row)
    },
    0,
    FnKind::Arrow,
);

/// `list(items, key, render, mode)` of the client helpers.
pub fn list<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    if in_scene(c)? {
        return c.call(Fun::KrateList, args);
    }
    let (owner, module) = (c.v(Var::CurrentOwner), cx.namespace(m.info));
    let last = cx.array(Vec::new());
    let state = cx.array(vec![arg(args, 0), owner, last, V::Undef, module]);
    let read = cx.func(&ITEMS, &[state]);
    let row = cx.func(&ROW, &[arg(args, 2), owner, module]);
    c.call(Fun::KrateList, &[read, arg(args, 1), row, arg(args, 3)])
}
