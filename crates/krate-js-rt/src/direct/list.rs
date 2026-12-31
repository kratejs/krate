//! `packages/runtime/src/list.ts`: keyed rows.
//!
//! Rows stay the objects the compiled code makes when it adopts the rows of
//! the server; what a row remembers as `setItem` is the signal itself.

use super::signals::{Body, Cleanup, getter, new_effect, new_signal, run_cleanup, write};
use super::{Core, Fun, Var, effect_of, elements, nodes, render};
use crate::dom::direct::{host_of, node_id, put_in, take_out};
use crate::dom::node;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, Module, arg};
use crate::value::{FastMap, HashKey, R, V};
use krate_logic_abi::Node;

/// The members of a row, in their order.
const ROW: [&str; 8] = [
    "key", "item", "index", "start", "end", "setItem", "setIndex", "live",
];
const KEY: usize = 0;
const ITEM: usize = 1;
const INDEX: usize = 2;
const START: usize = 3;
const END: usize = 4;
const SET_ITEM: usize = 5;
const SET_INDEX: usize = 6;
const LIVE: usize = 7;

#[derive(Clone, Copy)]
struct Row<'g>(&'g Obj<'g>);

impl<'g> Row<'g> {
    fn new(c: Core<'g>, values: [V<'g>; 8]) -> Self {
        Row(c.record(0, &ROW, &values))
    }
    fn at(self, c: Core<'g>, i: usize) -> usize {
        // Rows of the compiled code have the same members in the same order.
        match self.0.shape.get().find(c.cx.atom(ROW[i])) {
            Some((slot, _)) => slot,
            None => i,
        }
    }
    fn get(self, c: Core<'g>, i: usize) -> V<'g> {
        if c.is_record(0, self.0) {
            return self.0.slots.get(i);
        }
        self.0.slots.get(self.at(c, i))
    }
    fn set(self, c: Core<'g>, i: usize, v: V<'g>) {
        self.0.slots.set(self.at(c, i), v);
    }
    fn node(self, c: Core<'g>, i: usize) -> R<'g, Node> {
        match node_id(self.get(c, i)) {
            Some(id) => Ok(id),
            None => c.cx.type_error("a row has two markers"),
        }
    }
}

struct List<'g> {
    c: Core<'g>,
    state: V<'g>,
    parent: Node,
    end: Node,
    key: V<'g>,
    render: V<'g>,
    accessor: bool,
    uses_index: bool,
    /// The id of the list, for the names of `useId` in its rows.
    id: String,
}

impl<'g> List<'g> {
    fn new(c: Core<'g>, state: V<'g>) -> R<'g, Self> {
        let cx = c.cx;
        let host = host_of(cx);
        let marker = |name: &str| -> R<'g, Node> {
            match node_id(cx.get_named(state, name)?) {
                Some(id) => Ok(id),
                None => cx.type_error("a list has two markers"),
            }
        };
        let end = marker("end")?;
        let Some(parent) = host.parent(end) else {
            return cx.type_error("Cannot read properties of null (reading 'insertBefore')");
        };
        let name = host.data(marker("start")?).unwrap_or_default();
        Ok(List {
            c,
            state,
            parent,
            end,
            key: cx.get_named(state, "keyFn")?,
            render: cx.get_named(state, "render")?,
            accessor: cx.get_named(state, "accessor")?.truthy(),
            uses_index: cx.get_named(state, "usesIndex")?.truthy(),
            id: name.get(2..).unwrap_or_default().to_string(),
        })
    }
}

/// `keyOf`.
fn key_of<'g>(c: Core<'g>, f: V<'g>, item: V<'g>, i: usize) -> R<'g, V<'g>> {
    let cx = c.cx;
    let place = || cx.str(&i.to_string());
    if !f.truthy() {
        return Ok(place());
    }
    Ok(match cx.call(f, V::Undef, &[item, V::Num(i as f64)])? {
        k if k.nullish() => place(),
        k @ V::Obj(_) => object_key(c, k)?,
        V::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => cx.str(&format!("${}", n as i64)),
        k => cx.str(&format!("${}", cx.to_string(k)?)),
    })
}

/// Objects are keys by identity: a number for each.
fn object_key<'g>(c: Core<'g>, k: V<'g>) -> R<'g> {
    let cx = c.cx;
    if c.v(Var::ObjectIds).nullish() {
        let ids = Kind::Weak(Box::default());
        c.s(Var::ObjectIds, V::Obj(cx.alloc(crate::rt::P::WeakMap, ids)));
    }
    let V::Obj(Obj {
        kind: Kind::Weak(ids),
        ..
    }) = c.v(Var::ObjectIds)
    else {
        return cx.type_error("the keys of objects are in a WeakMap");
    };
    let known = ids.borrow().get(&HashKey(k)).copied();
    let id = known.unwrap_or_else(|| {
        let id = V::Num(c.add(Var::NextObjectId, 1.0));
        ids.borrow_mut().insert(HashKey(k), id);
        id
    });
    if !c.on(Var::WarnedObjectKey) {
        c.s(Var::WarnedObjectKey, V::Bool(true));
        c.complain(cx.str("A list key is a DOM node or object. Use a string or number as the key; Krate keys the row by object identity instead."));
    }
    Ok(cx.str(&format!("@o{}", cx.to_string(id)?)))
}

pub fn key<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let V::Num(i) = arg(args, 2) else {
        return cx.type_error("a row has a place");
    };
    key_of(Core::new(cx, m), arg(args, 0), arg(args, 1), i as usize)
}

/// `idSafe`.
fn id_safe(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || "_.:$-".contains(ch) {
            out.push(ch);
        } else {
            let mut b = [0; 4];
            for b in ch.encode_utf8(&mut b).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// `renderInRoot`: what a row shows, in an ownership root of its own that
/// ends with the start of the row. `body` puts it where it belongs, and gives
/// a row its start that has none yet.
fn in_root<'g>(
    l: &List<'g>,
    row: Row<'g>,
    item: V<'g>,
    i: usize,
    body: impl FnOnce(V<'g>) -> R<'g, ()>,
) -> R<'g, ()> {
    let (c, cx) = (l.c, l.c.cx);
    let root = new_effect(c, Body::Nothing)?;
    let Some(e) = effect_of(root) else {
        return Ok(());
    };
    e.disposed.set(true);
    e.root.set(true);
    let early = node_id(row.get(c, START));
    let context = c.arr(Var::Context);
    context.push(V::Obj(root));
    let r = (|| {
        if let Some(start) = early {
            nodes::tie(c, start, Cleanup::Root(root));
        }
        // The row is an owner: the components it renders are its children.
        let owner = render::child_owner(c, None);
        let was = c.swap(Var::CurrentOwner, owner);
        let scope = (!l.id.is_empty() && c.fun(Fun::UseId).is_some()).then(|| {
            let key = match row.get(c, KEY) {
                V::Str(s) => s.utf8().into_owned(),
                _ => String::new(),
            };
            let o = cx.object();
            let prefix = cx.str(&id_safe(&format!("{}:{key}", l.id)));
            cx.define(o, cx.atom("prefix"), prefix, 7);
            cx.define(o, cx.atom("n"), V::Num(0.0), 7);
            c.swap(Var::IdScope, V::Obj(o))
        });
        let shown = if l.accessor {
            let (item, index) = (
                new_signal(c, item, false),
                new_signal(c, V::Num(i as f64), false),
            );
            row.set(c, SET_ITEM, item);
            row.set(c, SET_INDEX, index);
            let args = [getter(c, item), getter(c, index)];
            cx.call(l.render, l.state, &args)
        } else {
            cx.call(l.render, l.state, &[item, V::Num(i as f64)])
        };
        if let Some(s) = scope {
            c.s(Var::IdScope, s);
        }
        c.s(Var::CurrentOwner, was);
        let shown = shown?;
        e.cleanups.borrow_mut().push(Cleanup::Unmount(owner));
        body(shown)?;
        if early.is_none() {
            nodes::tie(c, row.node(c, START)?, Cleanup::Root(root));
        }
        Ok(())
    })();
    context.pop();
    if r.is_err() && early.is_none() {
        run_cleanup(c, Cleanup::Root(root))?;
    }
    r
}

/// A new row at the end of `into`.
fn create<'g>(
    l: &List<'g>,
    into: V<'g>,
    fragment: Node,
    key: V<'g>,
    item: V<'g>,
    i: usize,
) -> R<'g, Row<'g>> {
    let (c, cx) = (l.c, l.c.cx);
    let host = host_of(cx);
    let (start, end) = (host.create_comment(""), host.create_comment(""));
    let row = Row::new(
        c,
        [
            key,
            item,
            V::Num(i as f64),
            node(cx, start),
            node(cx, end),
            V::Null,
            V::Null,
            V::Bool(true),
        ],
    );
    put_in(cx, fragment, start, None)?;
    let depth = c.swap(Var::VnodeDepth, V::Num(0.0));
    let r = in_root(l, row, item, i, |v| elements::add(c, into, v));
    c.s(Var::VnodeDepth, depth);
    r?;
    put_in(cx, fragment, end, None)?;
    Ok(row)
}

/// `removeRow`. A row of the server that is one element is its own start and
/// end.
fn remove<'g>(c: Core<'g>, row: Row<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let host = host_of(cx);
    let (start, end) = (row.node(c, START)?, row.node(c, END)?);
    let Some(parent) = host.parent(start) else {
        return Ok(());
    };
    if start == end {
        if c.on(Var::ExitHook) {
            return c
                .call(Fun::RemoveNode, &[node(cx, parent), node(cx, start)])
                .map(drop);
        }
        nodes::end_node(c, start)?;
        take_out(cx, start);
        return Ok(());
    }
    let mut at = host.next_sibling(start, false);
    while let Some(id) = at.filter(|id| *id != end) {
        at = host.next_sibling(id, false);
        if c.on(Var::ExitHook) {
            // An animation may keep the element.
            c.call(Fun::RemoveNode, &[node(cx, parent), node(cx, id)])?;
        } else {
            nodes::end_node(c, id)?;
            take_out(cx, id);
        }
    }
    nodes::end_node(c, start)?;
    take_out(cx, start);
    if host.parent(end) == Some(parent) {
        take_out(cx, end);
    }
    Ok(())
}

/// Removes rows. The children are looked at once: finding the next one of a
/// node takes as long as the list.
fn remove_all<'g>(c: Core<'g>, rows: &[Row<'g>], parent: Node) -> R<'g, ()> {
    let host = host_of(c.cx);
    if rows.len() < 8 || c.on(Var::ExitHook) {
        return rows.iter().try_for_each(|r| remove(c, *r));
    }
    let all = host.children(parent);
    let places: FastMap<u64, usize> = all.iter().enumerate().map(|(i, n)| (n.0, i)).collect();
    for row in rows {
        let (start, end) = (row.node(c, START)?, row.node(c, END)?);
        let Some(at) = places.get(&start.0).filter(|_| start != end) else {
            remove(c, *row)?;
            continue;
        };
        let inner = all[at + 1..].iter().take_while(|id| **id != end);
        // A cleanup may have moved a node meanwhile.
        for id in inner.filter(|id| host.parent(**id) == Some(parent)) {
            nodes::end_node(c, *id)?;
            take_out(c.cx, *id);
        }
        nodes::end_node(c, start)?;
        take_out(c.cx, start);
        if host.parent(end) == Some(parent) {
            take_out(c.cx, end);
        }
    }
    Ok(())
}

/// Moves a row, its markers included, before `to`.
fn shift<'g>(c: Core<'g>, row: Row<'g>, to: Node, parent: Node) -> R<'g, ()> {
    let host = host_of(c.cx);
    let end = row.node(c, END)?;
    if host.next_sibling(end, false) == Some(to) {
        return Ok(());
    }
    let mut at = Some(row.node(c, START)?);
    while let Some(id) = at {
        at = (id != end).then(|| host.next_sibling(id, false)).flatten();
        put_in(c.cx, parent, id, Some(to))?;
    }
    Ok(())
}

/// Places of a longest rising run among those that are not negative.
fn rising(seq: &[i32]) -> Vec<usize> {
    let mut prev = vec![usize::MAX; seq.len()];
    let mut tails: Vec<usize> = Vec::new();
    for (i, v) in seq.iter().enumerate().filter(|x| *x.1 >= 0) {
        let at = tails.partition_point(|t| seq[*t] < *v);
        if at > 0 {
            prev[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut k = tails.last().copied();
    while let Some(i) = k {
        out.push(i);
        k = Some(prev[i]).filter(|p| *p != usize::MAX);
    }
    out
}

fn set_item<'g>(c: Core<'g>, row: Row<'g>, item: V<'g>) -> R<'g, ()> {
    if row.get(c, ITEM).strict_eq(item) {
        return Ok(());
    }
    row.set(c, ITEM, item);
    let to = row.get(c, SET_ITEM);
    if to.truthy() {
        // As the setter with `() => item`: a function is a value here.
        super::signals::put(c.cx, to, item);
    }
    Ok(())
}

fn same_text(a: V<'_>, b: V<'_>) -> bool {
    matches!((a, b), (V::Str(a), V::Str(b)) if a.same(b))
}

/// `update`: the rows become those of `items`.
fn run<'g>(l: &List<'g>, items: &[V<'g>]) -> R<'g, ()> {
    let (c, cx) = (l.c, l.c.cx);
    let old: Vec<Row<'g>> = match cx.get_named(l.state, "rows")? {
        V::Obj(Obj {
            kind: Kind::Array(a),
            ..
        }) => a.borrow().iter().filter_map(|r| r.obj()).map(Row).collect(),
        _ => Vec::new(),
    };
    // Each key is asked for once.
    let mut keys = Vec::with_capacity(items.len());
    let mut stable = items.len() == old.len();
    for (i, item) in items.iter().enumerate() {
        let k = key_of(c, l.key, *item, i)?;
        keys.push(k);
        if stable {
            let row = old[i];
            stable = row.get(c, LIVE).truthy()
                && same_text(row.get(c, KEY), k)
                && (l.accessor || row.get(c, ITEM).strict_eq(*item));
        }
    }
    if stable {
        if l.accessor {
            for (row, item) in old.iter().zip(items) {
                set_item(c, *row, *item)?;
            }
        }
        return Ok(());
    }
    let mut positions: FastMap<HashKey<'g>, usize> = FastMap::default();
    positions.reserve(keys.len());
    let mut twice: FastMap<HashKey<'g>, usize> = FastMap::default();
    let mut warnings = Vec::new();
    for (i, k) in keys.iter_mut().enumerate() {
        if positions.contains_key(&HashKey(*k)) {
            let key = cx.to_string(*k)?;
            let count = twice.entry(HashKey(*k)).or_insert(0);
            *count += 1;
            *k = cx.str(&format!("!{count}:{key}"));
            warnings.push(key);
        }
        positions.insert(HashKey(*k), i);
    }
    if !warnings.is_empty() {
        let shown: Vec<&str> = warnings
            .iter()
            .map(|k| k.strip_prefix('$').unwrap_or(k))
            .collect();
        c.complain(cx.str(&format!(
            "Encountered two children with the same key, `{}`. Keys should be unique so that components maintain their identity across updates. Krate keeps the first occurrence on its existing row and renders each duplicate as its own row.",
            shown.join("`, `")
        )));
    }
    // Rows of the server whose key no item wants are taken by their place.
    if old.first().is_some_and(|r| !r.get(c, LIVE).truthy()) {
        let known: FastMap<HashKey<'g>, ()> =
            old.iter().map(|r| (HashKey(r.get(c, KEY)), ())).collect();
        for (row, k) in old.iter().zip(&keys) {
            let mine = HashKey(row.get(c, KEY));
            if !positions.contains_key(&mine) && !known.contains_key(&HashKey(*k)) {
                row.set(c, KEY, *k);
            }
        }
    }
    let host = host_of(cx);
    let active = host
        .active()
        .filter(|a| *a != l.parent && host.contains(l.parent, *a));
    let refocus = match active {
        Some(_) => c.call(Fun::CaptureFocus, &[node(cx, l.parent)])?,
        None => V::Null,
    };
    let mut next: Vec<Option<Row<'g>>> = vec![None; items.len()];
    let mut from = vec![-1; items.len()];
    let mut gone = Vec::new();
    for (at, row) in old.iter().enumerate() {
        let to = positions.get(&HashKey(row.get(c, KEY))).copied();
        let kept = to.filter(|i| {
            // A row that is given its item as a value is rendered again.
            !row.get(c, LIVE).truthy()
                || l.accessor
                || (row.get(c, ITEM).strict_eq(items[*i])
                    && !(l.uses_index && !row.get(c, INDEX).strict_eq(V::Num(*i as f64))))
        });
        match kept {
            Some(i) => {
                from[i] = at as i32;
                next[i] = Some(*row);
            }
            None => gone.push(*row),
        }
    }
    let muted = |f: &mut dyn FnMut() -> R<'g, ()>| {
        c.add(Var::Muted, 1.0);
        let r = f();
        c.add(Var::Muted, -1.0);
        r
    };
    // Rows that go do so first, so that their cleanups run before new ones
    // mount.
    muted(&mut || remove_all(c, &gone, l.parent))?;
    for (i, row) in next.iter().enumerate() {
        let Some(row) = *row else { continue };
        if !row.get(c, LIVE).truthy() {
            let args = [l.state, V::Obj(row.0), items[i], V::Num(i as f64)];
            c.call(Fun::AdoptRow, &args)?;
            continue;
        }
        set_item(c, row, items[i])?;
        let at = V::Num(i as f64);
        if !row.get(c, INDEX).strict_eq(at) {
            row.set(c, INDEX, at);
            let to = row.get(c, SET_INDEX);
            if to.truthy() {
                write(cx, to, at)?;
            }
        }
    }
    // New rows are made in order; those next to each other are inserted as one.
    let mut runs: Vec<Option<Node>> = vec![None; items.len()];
    let mut into: Option<(Node, V<'g>)> = None;
    for i in 0..items.len() {
        if next[i].is_some() {
            into = None;
            continue;
        }
        let (id, v) = *into.get_or_insert_with(|| crate::dom::direct::fragment(cx));
        next[i] = Some(create(l, v, id, keys[i], items[i], i)?);
        if i > 0 && runs[i - 1] == Some(id) {
            runs[i - 1] = None;
        }
        runs[i] = Some(id);
    }
    let mut stay = vec![false; items.len()];
    for i in rising(&from) {
        stay[i] = true;
    }
    let rows: Vec<Row<'g>> = next.into_iter().flatten().collect();
    muted(&mut || {
        let mut to = l.end;
        for i in (0..rows.len()).rev() {
            if let Some(run) = runs[i] {
                put_in(cx, l.parent, run, Some(to))?;
            } else if from[i] >= 0 && !stay[i] {
                shift(c, rows[i], to, l.parent)?;
            }
            to = rows[i].node(c, START)?;
        }
        let all = rows.iter().map(|r| V::Obj(r.0)).collect();
        cx.set_named(l.state, "rows", cx.array(all))?;
        if refocus.truthy() {
            cx.call(refocus, V::Undef, &[])?;
        }
        Ok(())
    })
}

/// `update(state, items)`.
pub fn update<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let l = List::new(Core::new(cx, m), arg(args, 0))?;
    let V::Obj(Obj {
        kind: Kind::Array(a),
        ..
    }) = arg(args, 1)
    else {
        return cx.type_error("the items of a list are an array");
    };
    // The items as they are now: rendering a row may change the array.
    let items: Vec<V<'g>> = a.borrow().iter().map(|v| v.get().solid()).collect();
    run(&l, &items).map(|()| V::Undef)
}

/// `renderInRoot(state, row, item, i, body)`, for the rows of the server.
pub fn render_in_root<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let l = List::new(Core::new(cx, m), arg(args, 0))?;
    let (V::Obj(row), V::Num(i)) = (arg(args, 1), arg(args, 3)) else {
        return cx.type_error("a row has a place");
    };
    let body = |v| cx.call(arg(args, 4), V::Undef, &[v]).map(drop);
    in_root(&l, Row(row), arg(args, 2), i as usize, body).map(|()| V::Undef)
}

/// `createRow(state, key, item, i)`: a fragment with the row, which it
/// remembers as `__row`.
pub fn create_row<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let l = List::new(Core::new(cx, m), arg(args, 0))?;
    let V::Num(i) = arg(args, 3) else {
        return cx.type_error("a row has a place");
    };
    let (id, v) = crate::dom::direct::fragment(cx);
    let row = create(&l, v, id, arg(args, 1), arg(args, 2), i as usize)?;
    cx.set_named(v, "__row", V::Obj(row.0))?;
    Ok(v)
}

pub fn remove_row<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let V::Obj(row) = arg(args, 0) {
        remove(Core::new(cx, m), Row(row))?;
    }
    Ok(V::Undef)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_longest_rising_run() {
        let run = |s: &[i32]| {
            let mut r = super::rising(s);
            r.reverse();
            r
        };
        assert_eq!(run(&[2, 0, 1, -1, 3]), [1, 2, 4]);
        assert_eq!(run(&[-1, -1]), [0usize; 0]);
        assert_eq!(run(&[3, 2, 1]).len(), 1);
    }
    #[test]
    fn ids_of_rows() {
        assert_eq!(super::id_safe("a b:\u{e9}$1"), "a%20b:%C3%A9$1");
    }
}
