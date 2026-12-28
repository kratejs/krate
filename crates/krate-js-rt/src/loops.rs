//! The array methods that call a function for each element, as functions over
//! what is called. The built-ins call a value. A callback that is written
//! where a method is called becomes a Rust closure around its code: no object
//! is made for it, and nothing is between the loop and it.
//!
//! All read the array anew in each step, as long as it was at the start.

use crate::array_api::made;
use crate::items::Items;
use crate::object::{Ic, Kind, Obj};
use crate::regs::In;
use crate::rt::Ctx;
use crate::value::{Atom, R, V};

impl<'g> Ctx<'g> {
    /// The elements of `v` when it is an array and `v.name` the method of all
    /// arrays with that name; what `v.name` is otherwise.
    pub fn list_method(
        &'g self,
        v: V<'g>,
        a: Atom,
        ic: &Ic,
        name: &str,
    ) -> R<'g, Result<&'g Items<'g>, V<'g>>> {
        let f = match self.known_method(In::of(v), a, ic) {
            Some(f) => V::Obj(f),
            None => self.get(v, a, ic)?,
        };
        Ok(match (v, f) {
            (V::Obj(Obj { kind: Kind::Array(l), .. }), V::Obj(m))
                if m.func().is_some_and(|m| crate::builtins::is_of_arrays(m, name)) =>
            {
                Ok(l)
            }
            _ => Err(f),
        })
    }

    // A hole in dense storage may be an indexed accessor or an
    // inherited property. An earlier callback can change either.
    #[inline]
    pub(crate) fn present(&'g self, this: V<'g>, l: &Items<'g>, i: usize) -> R<'g, Option<V<'g>>> {
        if let Some(value) = l.there(i) {
            return Ok(Some(value));
        }
        if let V::Obj(o) = this {
            let a = self.index_atom(i);
            if self.has(o, a)? {
                return self.get_atom(this, a).map(Some);
            }
        }
        Ok(None)
    }

    /// Calls `f` with each element that is there and its place, until it says
    /// to stop.
    #[inline(always)]
    pub(crate) fn walk(
        &'g self,
        this: V<'g>,
        l: &Items<'g>,
        mut f: impl FnMut(V<'g>, usize) -> R<'g, bool>,
    ) -> R<'g, ()> {
        for i in 0..l.len() {
            if let Some(x) = self.present(this, l, i)? && f(x, i)? {
                break;
            }
        }
        Ok(())
    }

    #[inline]
    pub fn each_of(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        mut f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        self.walk(this, l, |x, i| f(x, V::Num(i as f64)).map(|_| false))?;
        Ok(V::Undef)
    }

    #[inline]
    pub fn map_of(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        mut f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        // As long as the array was, whatever the calls did to it.
        let n = l.len();
        let out = Items::with_room(n);
        self.walk(this, l, |x, i| {
            let r = f(x, V::Num(i as f64))?;
            if out.len() < i {
                out.resize(i, V::Empty);
            }
            out.push(r);
            Ok(false)
        })?;
        out.resize(n, V::Empty);
        made(self, this, out)
    }

    #[inline]
    pub fn filter_of(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        mut f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        let out = Items::default();
        self.walk(this, l, |x, i| {
            if f(x, V::Num(i as f64))?.truthy() {
                out.push(x);
            }
            Ok(false)
        })?;
        made(self, this, out)
    }

    #[inline]
    pub fn some_of(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        mut f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        let mut any = false;
        self.walk(this, l, |x, i| {
            any = f(x, V::Num(i as f64))?.truthy();
            Ok(any)
        })?;
        Ok(V::Bool(any))
    }

    #[inline]
    pub fn every_of(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        mut f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        let mut all = true;
        self.walk(this, l, |x, i| {
            all = f(x, V::Num(i as f64))?.truthy();
            Ok(!all)
        })?;
        Ok(V::Bool(all))
    }

    /// The place and the element. Holes are looked at too, as `undefined`.
    #[inline(always)]
    pub(crate) fn first_of(
        &'g self,
        this: V<'g>,
        l: &Items<'g>,
        mut f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g, Option<(usize, V<'g>)>> {
        for i in 0..l.len() {
            let x = self.present(this, l, i)?.unwrap_or_default();
            if f(x, V::Num(i as f64))?.truthy() {
                return Ok(Some((i, x)));
            }
        }
        Ok(None)
    }

    #[inline]
    pub fn find_of(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        Ok(self.first_of(this, l, f)?.map_or(V::Undef, |r| r.1))
    }

    #[inline]
    pub fn find_index_of(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        f: impl FnMut(V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        let r = self.first_of(this, l, f)?;
        Ok(V::Num(r.map_or(-1.0, |r| r.0 as f64)))
    }

    /// `f` gets what there is so far, the element and its place.
    #[inline]
    pub fn reduce_of(
        &'g self,
        l: &'g Items<'g>,
        first: Option<V<'g>>,
        f: impl FnMut(V<'g>, V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        self.reduce_on(V::Undef, l, first, f)
    }

    #[inline]
    pub fn reduce_on(
        &'g self,
        this: V<'g>,
        l: &'g Items<'g>,
        first: Option<V<'g>>,
        mut f: impl FnMut(V<'g>, V<'g>, V<'g>) -> R<'g>,
    ) -> R<'g> {
        let mut now = first;
        self.walk(this, l, |x, i| {
            now = Some(match now {
                Some(v) => f(v, x, V::Num(i as f64))?,
                None => x,
            });
            Ok(false)
        })?;
        match now {
            Some(v) => Ok(v),
            None => self.type_error("Reduce of empty array with no initial value"),
        }
    }
}
