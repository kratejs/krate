//! The elements of an array.
//!
//! One pointer in the object, to a buffer that begins with how many elements
//! there are and how many fit. An empty array has no buffer of its own, and
//! that of an array literal is behind the object, in its tail.
#![allow(unsafe_code)]

use crate::heap::note_write;
use crate::slot::Slot;
use crate::value::V;
use std::alloc::{Layout, alloc, dealloc, handle_alloc_error, realloc};
use std::cell::Cell;
use std::marker::PhantomData;
use std::ops::Range;
use std::ptr::NonNull;

#[repr(C)]
struct Head {
    len: Cell<u32>,
    room: Cell<u32>,
    /// How many look at the elements as a list.
    held: Cell<u32>,
    /// `INSIDE` and `KEPT`.
    state: Cell<u32>,
}
const HEAD: usize = 16;
/// It is a part of the object and goes with it.
const INSIDE: u32 = 1;
/// The array is old for the collector, and nothing was written into it since:
/// the next write is noted. Only arrays in objects of the heap have this.
const KEPT: u32 = 2;
/// How many slots of a tail the head takes.
pub(crate) const BEHIND: usize = HEAD / 8;

#[repr(C, align(8))]
struct Nothing(Head);
// SAFETY: nobody writes to it: its room is 0, and everything that writes looks
// at the room first.
unsafe impl Sync for Nothing {}
const fn nothing(state: u32) -> Nothing {
    Nothing(Head {
        len: Cell::new(0),
        room: Cell::new(0),
        held: Cell::new(0),
        state: Cell::new(state),
    })
}
static NOTHING: Nothing = nothing(0);
/// What an old empty array has.
static NOTHING_KEPT: Nothing = nothing(KEPT);

pub struct Items<'g>(Cell<NonNull<Head>>, PhantomData<Slot<'g>>);

impl Default for Items<'_> {
    #[inline(always)]
    fn default() -> Self {
        Items(Cell::new(NonNull::from(&NOTHING.0)), PhantomData)
    }
}

/// The elements as a list, to read. While there is one, the array keeps its
/// length; single elements may change, by `Items::set`, which the collector
/// has to hear of.
pub struct Held<'a, 'g>(&'a Items<'g>);

impl<'g> std::ops::Deref for Held<'_, 'g> {
    type Target = [Slot<'g>];
    #[inline(always)]
    fn deref(&self) -> &[Slot<'g>] {
        // SAFETY: `len` slots hold values, and stay where they are while this
        // is there: `free_to_move` looks at `held`.
        unsafe { std::slice::from_raw_parts(self.0.first().as_ptr(), self.0.len()) }
    }
}

impl Drop for Held<'_, '_> {
    #[inline(always)]
    fn drop(&mut self) {
        let h = self.0.head();
        if h.room.get() != 0 {
            h.held.set(h.held.get() - 1);
        }
    }
}

impl<'g> Items<'g> {
    #[inline(always)]
    fn head(&self) -> &Head {
        // SAFETY: a buffer of this array, or `NOTHING`. The reference does not
        // leave this file, and no function here keeps it over a move.
        unsafe { self.0.get().as_ref() }
    }

    #[inline(always)]
    fn first(&self) -> NonNull<Slot<'g>> {
        // SAFETY: the slots begin there, or it is the end of `NOTHING`.
        unsafe { self.0.get().byte_add(HEAD).cast() }
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.head().len.get() as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The element, which may be a hole.
    #[inline(always)]
    pub fn get(&self, i: usize) -> Option<V<'g>> {
        // SAFETY: there are `len` slots with values.
        (i < self.len()).then(|| unsafe { self.first().add(i).as_ref() }.get())
    }

    /// The element unless it is a hole.
    #[inline(always)]
    pub fn there(&self, i: usize) -> Option<V<'g>> {
        if i >= self.len() {
            return None;
        }
        // SAFETY: there are `len` slots with values.
        let s = unsafe { self.first().add(i).as_ref() };
        (!s.is_empty()).then(|| s.get())
    }

    #[inline]
    pub fn last(&self) -> Option<V<'g>> {
        self.get(self.len().checked_sub(1)?)
    }

    /// Changes an element there is.
    #[inline(always)]
    pub fn set(&self, i: usize, v: V<'g>) -> bool {
        let there = i < self.len();
        if there {
            self.wrote();
            // SAFETY: as in `get`.
            unsafe { self.first().add(i).as_ref() }.set(v);
        }
        there
    }

    #[inline(always)]
    pub fn borrow(&self) -> Held<'_, 'g> {
        let h = self.head();
        if h.room.get() != 0 {
            h.held.set(h.held.get() + 1);
        }
        Held(self)
    }

    /// The elements, copied.
    pub fn list(&self) -> Vec<V<'g>> {
        self.borrow().iter().map(Slot::get).collect()
    }

    /// Before something is written: an old array is noted for the collector.
    #[inline(always)]
    fn wrote(&self) {
        if self.head().state.get() & KEPT != 0 {
            self.note();
        }
    }

    #[cold]
    #[inline(never)]
    fn note(&self) {
        // SAFETY: only `grew_old` sets `KEPT`, which the collector calls for
        // the array of an object of the heap; `take` does not take it along.
        unsafe { note_write(std::ptr::from_ref(self).addr()) };
        let h = self.head();
        if h.room.get() != 0 {
            h.state.set(h.state.get() & !KEPT);
        }
    }

    /// The collector looked at all elements and marked them.
    pub(crate) fn grew_old(&self) {
        let h = self.head();
        if h.room.get() != 0 {
            h.state.set(h.state.get() | KEPT);
        } else {
            self.0.set(NonNull::from(&NOTHING_KEPT.0));
        }
    }

    #[inline(always)]
    fn free_to_move(&self) {
        assert!(self.head().held.get() == 0, "an array changes while it is read");
    }

    fn layout(room: usize) -> Layout {
        match Layout::from_size_align(HEAD + room * 8, 8) {
            Ok(l) => l,
            Err(_) => panic!("an array of {room} elements"),
        }
    }

    /// Room for `n` elements at least, and for more when it is not the first.
    #[cold]
    #[inline(never)]
    fn grow(&self, n: usize) {
        self.free_to_move();
        let old = self.head().room.get() as usize;
        let room = if old == 0 { n } else { n.max(old + old / 2 + 2) };
        let Ok(kept) = u32::try_from(room) else {
            panic!("an array of {room} elements");
        };
        let new = Self::layout(room);
        // SAFETY: the size is not 0. The old buffer was made here with the
        // layout of its room, or is a part of the object and stays, and nothing
        // refers into it, as `held` is 0. The new one has room for all of it.
        // The head is written before the buffer is used.
        unsafe {
            let inside = self.head().state.get() & INSIDE != 0;
            let p = match old {
                _ if inside => alloc(new),
                0 => alloc(new),
                _ => realloc(self.0.get().as_ptr().cast(), Self::layout(old), new.size()),
            };
            let Some(p) = NonNull::new(p.cast::<Head>()) else {
                handle_alloc_error(new);
            };
            if inside || old == 0 {
                p.write(Head {
                    len: Cell::new(self.len() as u32),
                    room: Cell::new(kept),
                    held: Cell::new(0),
                    state: Cell::new(0),
                });
                let to = p.byte_add(HEAD).cast::<Slot<'g>>();
                self.first().copy_to_nonoverlapping(to, self.len());
            }
            p.as_ref().room.set(kept);
            self.0.set(p);
        }
    }

    /// Room for `n` elements in all.
    #[inline]
    pub fn reserve(&self, n: usize) {
        if n > self.head().room.get() as usize {
            self.grow(n);
        }
    }

    pub fn with_room(n: usize) -> Self {
        let s = Self::default();
        s.reserve(n);
        s
    }

    #[inline(always)]
    pub fn push(&self, v: V<'g>) {
        self.wrote();
        let n = self.len();
        if n == self.head().room.get() as usize {
            self.grow((n + 1).max(4));
        }
        // An element behind those a `Held` shows is none of its business.
        // SAFETY: there is room for it.
        unsafe { self.first().add(n).write(Slot::of(v)) };
        self.head().len.set(n as u32 + 1);
    }

    pub fn extend(&self, v: &[V<'g>]) {
        self.wrote();
        let n = self.len();
        self.reserve(n + v.len());
        for (i, v) in v.iter().enumerate() {
            // SAFETY: there is room for all of them.
            unsafe { self.first().add(n + i).write(Slot::of(*v)) };
        }
        if !v.is_empty() {
            self.head().len.set((n + v.len()) as u32);
        }
    }

    /// Adds the elements of another one, or its own again.
    pub fn extend_from(&self, from: &Items<'g>) {
        let (n, more) = (self.len(), from.len());
        if more == 0 {
            return;
        }
        self.wrote();
        self.reserve(n + more);
        // SAFETY: there is room for them, behind all that is read.
        unsafe { from.first().copy_to_nonoverlapping(self.first().add(n), more) };
        self.head().len.set((n + more) as u32);
    }

    pub fn pop(&self) -> Option<V<'g>> {
        let n = self.len().checked_sub(1)?;
        self.free_to_move();
        let v = self.get(n);
        self.head().len.set(n as u32);
        v
    }

    /// Makes it longer with `v`, or shorter.
    pub fn resize(&self, n: usize, v: V<'g>) {
        let old = self.len();
        if n < old {
            self.free_to_move();
            self.head().len.set(n as u32);
            return;
        }
        if n > old {
            self.wrote();
            self.reserve(n);
            for i in old..n {
                // SAFETY: there is room for all of them.
                unsafe { self.first().add(i).write(Slot::of(v)) };
            }
            self.head().len.set(n as u32);
        }
    }

    /// Puts `new` in the place of the elements of `at`, which is in range.
    pub fn splice(&self, at: Range<usize>, new: &[V<'g>]) {
        let n = self.len();
        assert!(at.start <= at.end && at.end <= n, "a range of the array");
        self.wrote();
        let after = n - at.len() + new.len();
        if after > n {
            self.reserve(after);
        }
        if after != 0 || n != 0 {
            self.free_to_move();
            // SAFETY: both ranges are in the room, and what is between the old
            // and the new end is written below or no element any more.
            unsafe {
                let from = self.first().add(at.end);
                from.copy_to(self.first().add(at.start + new.len()), n - at.end);
            }
            self.head().len.set(after as u32);
        }
        for (i, v) in new.iter().enumerate() {
            // SAFETY: in the room, see above.
            unsafe { self.first().add(at.start + i).write(Slot::of(*v)) };
        }
    }

    /// All elements; the array is empty then.
    pub fn take(&self) -> Items<'g> {
        let all = Items::default();
        self.free_to_move();
        self.wrote();
        if self.head().room.get() == 0 {
            return all;
        }
        if self.head().state.get() & INSIDE != 0 {
            all.extend_from(self);
            self.head().len.set(0);
        } else {
            self.0.swap(&all.0);
        }
        all
    }

    /// Elements in the tail of an object, which has `slots` slots from `at`
    /// on: two of them for the head. There are fewer than `slots` elements.
    ///
    /// # Safety
    /// The slots are free and belong to the object that the result becomes a
    /// part of, so that both end together.
    #[inline(always)]
    pub(crate) unsafe fn inside(at: NonNull<Slot<'g>>, v: &[V<'g>], slots: usize) -> Self {
        debug_assert!(v.len() + BEHIND <= slots);
        // SAFETY: see above.
        unsafe {
            at.cast::<Head>().write(Head {
                len: Cell::new(v.len() as u32),
                room: Cell::new((slots - BEHIND) as u32),
                held: Cell::new(0),
                state: Cell::new(INSIDE),
            });
            for (i, v) in v.iter().enumerate() {
                at.add(BEHIND + i).write(Slot::of(*v));
            }
        }
        Items(Cell::new(at.cast()), PhantomData)
    }

    /// Takes over all elements of another one.
    pub fn take_from(&self, other: Items<'g>) {
        self.free_to_move();
        self.wrote();
        self.0.swap(&other.0);
    }
}

impl<'g> From<&[V<'g>]> for Items<'g> {
    #[inline]
    fn from(v: &[V<'g>]) -> Self {
        let s = Items::with_room(v.len());
        s.extend(v);
        s
    }
}

impl<'g> From<Vec<V<'g>>> for Items<'g> {
    fn from(v: Vec<V<'g>>) -> Self {
        Items::from(v.as_slice())
    }
}

impl<'g> FromIterator<V<'g>> for Items<'g> {
    fn from_iter<I: IntoIterator<Item = V<'g>>>(from: I) -> Self {
        let from = from.into_iter();
        let s = Items::with_room(from.size_hint().0);
        from.for_each(|v| s.push(v));
        s
    }
}

impl Drop for Items<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        let room = self.head().room.get() as usize;
        if room != 0 && self.head().state.get() & INSIDE == 0 {
            // SAFETY: made by `grow` with this layout; slots need no drop.
            unsafe { dealloc(self.0.get().as_ptr().cast(), Self::layout(room)) };
        }
    }
}

const _: () = assert!(size_of::<Head>() <= HEAD && size_of::<Items<'_>>() == 8);

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(a: &Items<'_>) -> Vec<f64> {
        let number = |v| match v {
            V::Num(n) => n,
            _ => -1.0,
        };
        a.list().into_iter().map(number).collect()
    }
    fn of(n: std::ops::Range<i32>) -> Vec<V<'static>> {
        n.map(|i| V::Num(f64::from(i))).collect()
    }

    #[test]
    fn as_a_vector_does() {
        let a = Items::default();
        assert!(a.is_empty() && a.pop().is_none() && a.get(0).is_none() && !a.set(0, V::Null));
        a.splice(0..0, &[]);
        let mut v = Vec::new();
        for i in 0..40 {
            a.push(V::Num(f64::from(i)));
            v.push(f64::from(i));
        }
        for (at, new) in [(0..0, 0..3), (5..9, 0..2), (2..2, 0..30), (60..69, 0..0), (0..60, 0..1)] {
            a.splice(at.clone(), &of(new.clone()));
            v.splice(at, new.map(f64::from));
            assert_eq!(numbers(&a), v);
        }
        a.resize(20, V::Num(5.0));
        v.resize(20, 5.0);
        a.resize(12, V::Empty);
        v.truncate(12);
        assert_eq!(numbers(&a), v);
        a.extend_from(&a);
        v.extend_from_within(..);
        assert!(a.set(3, V::Num(0.5)));
        v[3] = 0.5;
        assert_eq!(a.pop().and_then(|v| if let V::Num(n) = v { Some(n) } else { None }), v.pop());
        assert_eq!(numbers(&a), v);
        let b = Items::from(of(0..5));
        a.take_from(b);
        assert_eq!(numbers(&a), [0.0, 1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn elements_change_while_it_is_read() {
        let a = Items::from(of(0..3));
        let held = a.borrow();
        a.set(1, V::Num(7.0));
        assert!(matches!(held[1].get(), V::Num(7.0)));
        assert_eq!(held.len(), 3);
    }

    #[test]
    #[should_panic(expected = "while it is read")]
    fn it_does_not_move_while_it_is_read() {
        let a = Items::from(of(0..3));
        let _held = a.borrow();
        a.push(V::Null);
    }
}
