//! Properties that are read where they are used: `{...rest}`, `{...props}` on
//! an element, and a component's own. The client helpers make a `Proxy` for
//! them; here it is a value of its own, which answers as that one does.

use super::adopt::{self, At};
use super::signals::{Body, Cleanup, start_effect};
use super::{Core, Direct, Fun, Var, elements, nodes, own_slot, region};
use crate::dom::direct::{host_of, node_id, put_in};
use crate::dom::node;
use crate::heap::Tracer;
use crate::object::{ACC, C, E, Kind, Obj, Prop};
use crate::rt::{Cx, FnInfo, FnKind, Module, arg};
use crate::value::{Atom, HashKey, R, V};
use krate_logic_abi::Node;
use smallvec::SmallVec;

/// Where a view looks a name up, the last first.
#[derive(Clone, Copy)]
enum Part<'g> {
    Of(V<'g>),
    /// What a function gives now.
    Read(V<'g>),
}

pub struct View<'g> {
    parts: SmallVec<[Part<'g>; 2]>,
    omit: Vec<Atom>,
}

impl<'g> View<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        for p in &self.parts {
            match p {
                Part::Of(v) | Part::Read(v) => t.value(*v),
            }
        }
    }

    fn part(&self, cx: Cx<'g>, i: usize) -> R<'g, Option<&'g Obj<'g>>> {
        let v = match self.parts[i] {
            Part::Of(v) => v,
            Part::Read(f) => cx.call(f, V::Undef, &[])?,
        };
        match v {
            V::Obj(o) => Ok(Some(o)),
            V::Undef | V::Null => Ok(None),
            v => crate::object::object_of(cx, v).map(Some),
        }
    }

    /// The part that has a name.
    fn source(&self, cx: Cx<'g>, a: Atom) -> R<'g, Option<&'g Obj<'g>>> {
        if self.omit.contains(&a) {
            return Ok(None);
        }
        for i in (0..self.parts.len()).rev() {
            if let Some(o) = self.part(cx, i)?
                && listed(cx, o, a)?
            {
                return Ok(Some(o));
            }
        }
        Ok(None)
    }

    pub fn get(&self, cx: Cx<'g>, a: Atom) -> R<'g> {
        match self.source(cx, a)? {
            Some(o) => cx.get_atom(V::Obj(o), a),
            None => Ok(V::Undef),
        }
    }

    pub fn has(&self, cx: Cx<'g>, a: Atom) -> R<'g, bool> {
        Ok(self.source(cx, a)?.is_some())
    }

    pub fn keys(&self, cx: Cx<'g>) -> R<'g, Vec<Atom>> {
        let mut out: Vec<Atom> = Vec::new();
        for i in 0..self.parts.len() {
            let Some(o) = self.part(cx, i)? else { continue };
            for a in cx.enum_keys(o)? {
                if !out.contains(&a) && !self.omit.contains(&a) {
                    out.push(a);
                }
            }
        }
        Ok(out)
    }
}

/// `propertyIsEnumerable`.
fn listed<'g>(cx: Cx<'g>, o: &'g Obj<'g>, a: Atom) -> R<'g, bool> {
    if let Some(v) = view_of(o) {
        return v.has(cx, a);
    }
    if let Some((_, flags)) = o.shape.get().find(a) {
        return Ok(flags & E != 0);
    }
    if !o.is_exotic() {
        return Ok(false);
    }
    Ok(cx.own(o, a)?.is_some_and(|p| p.flags() & E != 0))
}

pub fn view_of<'g>(o: &'g Obj<'g>) -> Option<&'g View<'g>> {
    match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::View(v) => Some(v),
            _ => None,
        },
        _ => None,
    }
}

static GETTER: FnInfo = FnInfo::new(
    "get",
    |cx, env, _, _| match env[0].obj().and_then(view_of) {
        Some(v) => v.get(cx, cx.to_key(env[1])?),
        None => Ok(V::Undef),
    },
    0,
    FnKind::Arrow,
);

/// The property as `getOwnPropertyDescriptor` shows it.
pub fn own<'g>(cx: Cx<'g>, o: &'g Obj<'g>, v: &View<'g>, a: Atom) -> R<'g, Option<Prop<'g>>> {
    if !v.has(cx, a)? {
        return Ok(None);
    }
    let get = cx.func(&GETTER, &[V::Obj(o), cx.atom_value(a)]);
    Ok(Some(Prop::Acc(get, V::Undef, E | C | ACC)))
}

fn new_view<'g>(cx: Cx<'g>, parts: SmallVec<[Part<'g>; 2]>, omit: Vec<Atom>) -> V<'g> {
    V::Obj(cx.alloc_direct(Direct::View(View { parts, omit })))
}

/// `spread(...parts)`.
pub fn spread<'g>(cx: Cx<'g>, _: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let parts = args.iter().map(|v| Part::Of(*v)).collect();
    Ok(new_view(cx, parts, Vec::new()))
}

/// `liveProps(get)`.
pub fn live<'g>(cx: Cx<'g>, _: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let parts = SmallVec::from_iter([Part::Read(arg(args, 0))]);
    Ok(new_view(cx, parts, Vec::new()))
}

/// `rest(src, omit)`.
pub fn rest<'g>(cx: Cx<'g>, _: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let omit = match arg(args, 1) {
        V::Undef => Vec::new(),
        v => cx.list(v)?,
    };
    let omit: R<'g, Vec<Atom>> = omit.into_iter().map(|k| cx.to_key(k)).collect();
    let parts = SmallVec::from_iter([Part::Of(arg(args, 0))]);
    Ok(new_view(cx, parts, omit?))
}

/// `propsView(parts, omit)`.
pub fn view<'g>(cx: Cx<'g>, _: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let parts = cx.list(arg(args, 0))?.into_iter().map(Part::Read).collect();
    let omit = match arg(args, 1) {
        V::Undef => Vec::new(),
        v => cx.list(v)?,
    };
    let omit: R<'g, Vec<Atom>> = omit.into_iter().map(|k| cx.to_key(k)).collect();
    Ok(new_view(cx, parts, omit?))
}

// On an element.

/// Properties an element gets again when what they read changes.
pub struct Spread<'g> {
    element: Node,
    props: V<'g>,
    /// Of `applySpread`: functions are read, and an action is bound.
    client: bool,
}

impl<'g> Spread<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        t.value(self.props);
    }
}

fn is_handler(key: &str) -> bool {
    let b = key.as_bytes();
    b.len() > 2 && b[..2].eq_ignore_ascii_case(b"on") && b[2].is_ascii_alphabetic()
}

/// What `applySpread` gives to `krateSpread`.
fn read_all<'g>(c: Core<'g>, el: V<'g>, view: V<'g>) -> R<'g, Vec<(Atom, V<'g>)>> {
    let cx = c.cx;
    let V::Obj(o) = view else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for a in cx.enum_keys(o)? {
        let v = cx.get_atom(view, a)?;
        let name = cx.atom_name(a);
        let function = matches!(v, V::Obj(o) if o.func().is_some());
        if function && matches!(name.as_str(), "action" | "formAction") {
            c.call(Fun::BindSpreadAction, &[el, view, cx.atom_value(a)])?;
            continue;
        }
        let v = match function && !is_handler(&name) && name != "ref" {
            true => cx.call(v, V::Undef, &[])?,
            false => v,
        };
        out.push((a, v));
    }
    Ok(out)
}

/// The body of the effect of `krateSpread`.
pub fn apply<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, ()> {
    let Kind::Direct(d) = &o.kind else {
        return Ok(());
    };
    let Direct::Spread(s) = &**d else {
        return Ok(());
    };
    let cx = c.cx;
    let el = node(cx, s.element);
    let all = if s.client {
        read_all(c, el, s.props)?
    } else {
        let props = cx.call(s.props, V::Undef, &[])?;
        match props {
            V::Obj(o) => {
                let keys = cx.enum_keys(o)?;
                let read = |a| Ok((a, cx.get_atom(props, a)?));
                keys.into_iter().map(read).collect::<R<'g, Vec<_>>>()?
            }
            _ => Vec::new(),
        }
    };
    let V::Obj(Obj {
        kind: Kind::Weak(kept),
        ..
    }) = c.v(Var::SpreadKeys)
    else {
        return cx.type_error("the names of a spread are in a WeakMap");
    };
    let before = kept.borrow().get(&HashKey(el)).copied();
    if let Some(l) = before.and_then(V::obj).and_then(|o| o.array()) {
        for key in l.borrow().clone() {
            let a = cx.to_key(key)?;
            if !all.iter().any(|p| p.0 == a) {
                elements::set(c, s.element, a, V::Undef)?;
            }
        }
    }
    let has = |name: &str| {
        let a = cx.atom(name);
        all.iter().any(|p| p.0 == a)
    };
    let mut now = Vec::with_capacity(all.len());
    for (a, v) in &all {
        let name = cx.atom_name(*a);
        if matches!(
            name.as_str(),
            "children" | "key" | "dangerouslySetInnerHTML"
        ) {
            continue;
        }
        now.push(cx.atom_value(*a));
        // Links get the base path, and their mark from the router.
        let link = name == "href"
            && !has("data-krate-no-base")
            && (has("data-krate-link")
                || has("data-krate-external")
                || host_of(cx)
                    .attribute(s.element, "data-krate-link")
                    .is_some());
        if link {
            let href = c.call(Fun::LinkHref, &[*v])?;
            c.call(Fun::SetLinkHref, &[el, href])?;
        } else {
            elements::set(c, s.element, *a, *v)?;
        }
    }
    kept.borrow_mut().insert(HashKey(el), cx.array(now));
    Ok(())
}

fn start<'g>(c: Core<'g>, element: Node, props: V<'g>, client: bool) -> R<'g, ()> {
    let s = Direct::Spread(Spread {
        element,
        props,
        client,
    });
    let e = start_effect(c, Body::Spread(c.cx.alloc_direct(s)))?;
    nodes::tie(c, element, Cleanup::Effect(e));
    Ok(())
}

/// `krateSpread(el, get)`.
pub fn krate_spread<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let Some(id) = node_id(arg(args, 0)) {
        start(Core::new(cx, m), id, arg(args, 1), false)?;
    }
    Ok(V::Undef)
}

/// Fields that were edited before a script could see it keep the edit.
fn editing<'g>(c: Core<'g>, id: Node, f: impl FnOnce() -> R<'g, ()>) -> R<'g, ()> {
    let field = matches!(
        host_of(c.cx).local_name(id).as_str(),
        "input" | "select" | "textarea"
    );
    let restore = match field {
        true => c.call(Fun::FieldEdit, &[node(c.cx, id)])?,
        false => V::Undef,
    };
    f()?;
    if restore.truthy() {
        c.cx.call(restore, V::Undef, &[])?;
    }
    Ok(())
}

/// `applySpread(el, view)`.
fn put<'g>(c: Core<'g>, id: Node, view: V<'g>) -> R<'g, ()> {
    editing(c, id, || start(c, id, view, true))
}

pub fn apply_spread<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let Some(id) = node_id(arg(args, 0)) {
        put(Core::new(cx, m), id, arg(args, 1))?;
    }
    Ok(V::Undef)
}

/// An element with a spread, not placed yet (`spreadEl`).
pub struct Spreading<'g> {
    pub m: &'g Module<'g>,
    view: V<'g>,
    owner: V<'g>,
    /// The element without the spread, as a description.
    element: V<'g>,
    tag: V<'g>,
    props: V<'g>,
    children: V<'g>,
}

impl<'g> Spreading<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        for v in [
            self.view,
            self.owner,
            self.element,
            self.tag,
            self.props,
            self.children,
        ] {
            t.value(v);
        }
    }
}

static CHILDREN: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| cx.get_named(env[0], "children"),
    0,
    FnKind::Arrow,
);

fn as_owner<'g, T>(c: Core<'g>, owner: V<'g>, f: impl FnOnce() -> R<'g, T>) -> R<'g, T> {
    let was = c.swap(Var::CurrentOwner, owner);
    let r = f();
    c.s(Var::CurrentOwner, was);
    r
}

/// `h(tag, props, ...children)` with the spread on what it makes.
fn build<'g>(c: Core<'g>, tag: V<'g>, props: V<'g>, children: V<'g>) -> R<'g> {
    let args = [tag, props, children];
    match elements::build(c.cx, c.m, &args) {
        Some(r) => r,
        None => c.call(Fun::BuildElement, &args),
    }
}

/// `spreadEl(parts, tag, props, ...children)`.
pub fn spread_el<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let parts = cx.list(arg(args, 0))?;
    let view = new_view(cx, parts.into_iter().map(Part::Of).collect(), Vec::new());
    let owner = c.v(Var::CurrentOwner);
    let mut children = args.get(3..).unwrap_or(&[]).to_vec();
    if children.is_empty()
        && let Some(v) = view.obj().and_then(view_of)
        && v.has(cx, c.known().children)?
    {
        let read = cx.func(&CHILDREN, &[view]);
        children.push(region::dynamic(cx, m, V::Undef, &[read])?);
    }
    let (tag, props) = (arg(args, 1), arg(args, 2));
    if c.num(Var::VnodeDepth) == 0.0 {
        let el = build(c, tag, props, cx.array(children))?;
        if let Some(id) = node_id(el) {
            put(c, id, view)?;
        }
        return Ok(el);
    }
    let element = adopt::describe(c, tag, props, children);
    let children = match element {
        V::Obj(o) => own_slot(o, c.known().children).unwrap_or_default(),
        _ => V::Undef,
    };
    let s = Spreading {
        m,
        view,
        owner,
        element,
        tag,
        props,
        children,
    };
    Ok(V::Obj(cx.alloc_direct(Direct::Spreading(s))))
}

fn spreading_of<'g>(v: V<'g>) -> Option<&'g Spreading<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Direct(d),
            ..
        }) => match &**d {
            Direct::Spreading(s) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

fn make<'g>(c: Core<'g>, s: &Spreading<'g>) -> R<'g> {
    let depth = c.swap(Var::VnodeDepth, V::Num(0.0));
    let el = as_owner(c, s.owner, || build(c, s.tag, s.props, s.children));
    c.s(Var::VnodeDepth, depth);
    let el = el?;
    if let Some(id) = node_id(el) {
        as_owner(c, s.owner, || put(c, id, s.view))?;
    }
    Ok(el)
}

static MOUNT: FnInfo = FnInfo::new(
    "mount",
    |cx, env, _, _| match spreading_of(env[0]) {
        Some(s) => make(Core::new(cx, s.m), s),
        None => Ok(V::Undef),
    },
    0,
    FnKind::Arrow,
);

static ADOPT: FnInfo = FnInfo::new(
    "adopt",
    |cx, env, _, args| {
        if let Some(s) = spreading_of(env[0]) {
            adopt(Core::new(cx, s.m), s, At(arg(args, 0)))?;
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

/// What compiled code reads of it.
pub(super) fn member<'g>(cx: Cx<'g>, o: &'g Obj<'g>, s: &Spreading<'g>, a: Atom) -> Option<V<'g>> {
    let known = Core::new(cx, s.m).known();
    match a {
        _ if a == known.adoptable => Some(V::Num(1.0)),
        _ if a == known.mount => Some(cx.func(&MOUNT, &[V::Obj(o)])),
        _ if a == known.adopt => Some(cx.func(&ADOPT, &[V::Obj(o)])),
        _ => None,
    }
}

pub fn mount<'g>(c: Core<'g>, s: &Spreading<'g>, into: Node) -> R<'g, ()> {
    match node_id(make(c, s)?) {
        Some(id) => put_in(c.cx, into, id, None),
        None => Ok(()),
    }
}

pub fn adopt<'g>(c: Core<'g>, s: &Spreading<'g>, at: At<'g>) -> R<'g, ()> {
    let (cx, host) = (c.cx, host_of(c.cx));
    let tag = cx.to_string(s.tag)?;
    let same =
        |id: &Node| host.node_type(*id) == 1 && host.local_name(*id).eq_ignore_ascii_case(&tag);
    let Some(id) = adopt::next_element(c, at)?.filter(same) else {
        return match node_id(make(c, s)?) {
            Some(id) => adopt::insert(c, at, id),
            None => Ok(()),
        };
    };
    editing(c, id, || {
        adopt::value(c, s.element, at)?;
        as_owner(c, s.owner, || put(c, id, s.view))
    })
}
