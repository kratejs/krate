//! The values of the properties of an object.
//!
//! Few objects have more than three, which are in the object itself. The rest
//! is a list of its own behind one pointer, without a borrow flag: values are
//! copied in and out here and nothing ever holds a reference into it.
#![allow(unsafe_code)]

use crate::value::V;
use std::cell::{Cell, UnsafeCell};
use thin_vec::ThinVec;

pub const INLINE: usize = 3;

/// How many there are is known to the shape of the object.
#[derive(Default)]
pub struct Slots<'g> {
    first: [Cell<V<'g>>; INLINE],
    more: UnsafeCell<ThinVec<V<'g>>>,
}

impl<'g> Slots<'g> {
    #[inline(always)]
    pub fn from_slice(values: &[V<'g>]) -> Self {
        let s = Slots::default();
        for (c, v) in s.first.iter().zip(values) {
            c.set(*v);
        }
        if values.len() > INLINE {
            s.fill(&values[INLINE..]);
        }
        s
    }

    /// The first values of an empty list.
    #[inline(never)]
    fn fill(&self, rest: &[V<'g>]) {
        let mut list: ThinVec<V<'g>> = ThinVec::with_capacity(rest.len());
        // SAFETY: there is room for all of them, they are `Copy`, and the list
        // is new, so it does not overlap with them.
        unsafe {
            list.as_mut_ptr()
                .copy_from_nonoverlapping(rest.as_ptr(), rest.len());
            list.set_len(rest.len());
        }
        *self.list_mut() = list;
    }

    /// All `n` values of another object, into one that has none.
    pub fn copy_from(&self, from: &Slots<'g>, n: usize) {
        for (to, c) in self.first.iter().zip(&from.first) {
            to.set(c.get());
        }
        if n > INLINE {
            // Not the same object, which would have none.
            debug_assert!(!std::ptr::eq(self, from));
            self.fill(from.list());
        }
    }

    /// The list behind the first three.
    #[inline(always)]
    fn list(&self) -> &ThinVec<V<'g>> {
        // SAFETY: the cell is not `Sync`, so only this thread is here. The
        // functions of this type are the only users; none of them calls out
        // while it holds this reference or the one of `list_mut`, and none
        // gives a reference to its caller. Values are `Copy`: overwriting or
        // removing one runs no code.
        unsafe { &*self.more.get() }
    }

    #[inline(always)]
    #[allow(clippy::mut_from_ref)]
    fn list_mut(&self) -> &mut ThinVec<V<'g>> {
        // SAFETY: as in `list`; each function below takes at most one of the
        // two at a time.
        unsafe { &mut *self.more.get() }
    }

    #[inline(always)]
    pub fn get(&self, i: usize) -> V<'g> {
        if let Some(c) = self.first.get(i) {
            return c.get();
        }
        match self.list().get(i - INLINE) {
            Some(v) => *v,
            None => V::Undef,
        }
    }

    #[inline(always)]
    pub fn set(&self, i: usize, v: V<'g>) {
        if let Some(c) = self.first.get(i) {
            c.set(v);
        } else if let Some(x) = self.list_mut().get_mut(i - INLINE) {
            *x = v;
        }
    }

    /// The value of a new property, the one with number `n`.
    #[inline]
    pub fn push(&self, n: usize, v: V<'g>) {
        match self.first.get(n) {
            Some(c) => c.set(v),
            None => {
                let list = self.list_mut();
                debug_assert_eq!(list.len(), n - INLINE);
                list.push(v);
            }
        }
    }

    /// Takes out number `i` of `n`; those after it move up.
    pub fn remove(&self, i: usize, n: usize) {
        for k in i + 1..n {
            self.set(k - 1, self.get(k));
        }
        self.set(n - 1, V::Undef);
        if n > INLINE {
            self.list_mut().pop();
        }
    }

    pub fn each(&self, mut f: impl FnMut(V<'g>)) {
        self.first.iter().for_each(|c| f(c.get()));
        for i in 0..self.list().len() {
            f(self.get(INLINE + i));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &Slots<'_>, n: usize) -> Vec<f64> {
        let number = |i| match s.get(i) {
            V::Num(n) => n,
            _ => -1.0,
        };
        (0..n).map(number).collect()
    }

    #[test]
    fn values_stay_in_order_over_the_border() {
        let s = Slots::default();
        for i in 0..9 {
            s.push(i, V::Num(i as f64));
        }
        s.set(1, V::Num(11.0));
        s.set(7, V::Num(17.0));
        assert_eq!(all(&s, 9), [0.0, 11.0, 2.0, 3.0, 4.0, 5.0, 6.0, 17.0, 8.0]);
        s.remove(1, 9);
        s.remove(5, 8);
        assert_eq!(all(&s, 8), [0.0, 2.0, 3.0, 4.0, 5.0, 17.0, 8.0, -1.0]);
        for n in (1..=7).rev() {
            s.remove(0, n);
        }
        assert_eq!(all(&s, 9), [-1.0; 9]);
        // Out of range is nothing, not a fault.
        s.set(5, V::Num(1.0));
        assert!(matches!(s.get(5), V::Undef));
    }

    #[test]
    fn a_copy_is_its_own() {
        for n in 0..6 {
            let v: Vec<V<'_>> = (0..n).map(|i| V::Num(i as f64)).collect();
            let (a, b) = (Slots::from_slice(&v), Slots::default());
            b.copy_from(&a, n);
            a.set(0, V::Num(9.0));
            a.set(4, V::Num(9.0));
            assert_eq!(all(&b, n), (0..n).map(|i| i as f64).collect::<Vec<_>>());
            b.push(n, V::Num(7.0));
            assert_eq!(all(&b, n + 1)[n], 7.0);
        }
    }

    #[test]
    fn a_literal_has_its_values() {
        for n in 0..6 {
            let v: Vec<V<'_>> = (0..n).map(|i| V::Num(i as f64)).collect();
            let s = Slots::from_slice(&v);
            assert_eq!(all(&s, n), (0..n).map(|i| i as f64).collect::<Vec<_>>());
            let mut seen = 0;
            s.each(|v| seen += usize::from(matches!(v, V::Num(_))));
            assert_eq!(seen, n);
        }
    }
}
