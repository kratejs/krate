//! `packages/runtime/src/class-helpers.ts`: names of classes put together
//! while a page runs. A component gives the same ones again and again, so
//! what `twMerge` made of a text is kept; how it merges stays compiled.

use super::{Core, Fun, Var};
use crate::rt::{Cx, Module};
use crate::value::{R, V};

/// More texts than this are not worth keeping.
const KEPT: usize = 4096;

/// `flattenClass`, with the parts put together at once.
fn flatten<'g>(cx: Cx<'g>, v: V<'g>, out: &mut String) -> R<'g, ()> {
    let mut push = |s: &str| {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(s);
    };
    match v {
        V::Str(s) if !s.is_empty() => push(&s.utf8()),
        // Zero and NaN are no names.
        V::Num(_) if v.truthy() => push(&cx.to_string(v)?),
        V::Obj(o) if o.func().is_some() => {}
        V::Obj(o) => {
            if let Some(a) = o.array() {
                let mut i = 0;
                while let Some(x) = super::at(a, i) {
                    flatten(cx, x, out)?;
                    i += 1;
                }
                return Ok(());
            }
            for a in cx.enum_keys(o)? {
                if cx.get_atom(V::Obj(o), a)?.truthy() {
                    flatten(cx, cx.atom_value(a), out)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn joined<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g, V<'g>> {
    let mut out = String::new();
    for v in args {
        flatten(cx, *v, &mut out)?;
    }
    Ok(cx.str(&out))
}

/// `clsx`.
pub fn clsx<'g>(cx: Cx<'g>, _: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    joined(cx, args)
}

/// `twMerge` of a text that it has met; the function itself does the others.
pub fn merge<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let c = Core::new(cx, m);
    if c.on(Var::Merging) {
        return None;
    }
    Some(merged(c, args))
}

fn merged<'g>(c: Core<'g>, args: &[V<'g>]) -> R<'g> {
    let text = match args {
        // What `cn` gives is one text already.
        [v @ V::Str(s)] if !s.is_empty() => *v,
        _ => joined(c.cx, args)?,
    };
    let kept = c.table(Var::Merged);
    if let Some(v) = kept.borrow().get(text) {
        return Ok(v);
    }
    c.s(Var::Merging, V::Bool(true));
    let v = c.call(Fun::TwMerge, &[text]);
    c.s(Var::Merging, V::Bool(false));
    let v = v?;
    let mut kept = kept.borrow_mut();
    if kept.len() >= KEPT {
        kept.clear();
    }
    kept.set(text, v);
    Ok(v)
}
