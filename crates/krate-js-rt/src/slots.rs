//! The values of the properties of an object, and how an object is laid out.
//!
//! An object is a head of 40 bytes and a tail of slots, as many as the place
//! that makes it asks for, rounded up to what its pool has. First in the tail
//! are the values that belong to the kind of the object and never change: the
//! captured variables of a function, the two halves of an accessor. They are
//! kept as `V`, as functions read them often and in many places. The rest
//! has the properties. When they get more than fit, they move to a buffer of
//! their own; `at` says where they are, so that a read needs no question.
#![allow(unsafe_code)]

use crate::heap::{NEW, OLD, note_write};
use crate::object::Obj;
use crate::runs::{OBJECTS, RESULT, VALUE};
use crate::slot::Slot;
use crate::value::V;
use std::cell::Cell;
use std::ptr::NonNull;

const IS_PROTO: u8 = 1;
const FIXED: u8 = 2;
const SETTLED: u8 = 4;
/// The properties are in a buffer. Its first word is how many fit.
const MOVED: u8 = 8;
/// The upper bits say how many values belong to the kind. When there are too
/// many to say, the tail begins with their number.
const HIDDEN: u32 = 4;
pub(crate) const MANY: usize = 15;

/// The first two words of every object. What reads and writes of properties
/// need is here: the number of the shape, how many slots there are, and where.
#[repr(C)]
pub struct Slots<'g> {
    pub mark: Cell<u8>,
    flags: Cell<u8>,
    /// How many slots `at` has; when that is more than fits, the buffer knows.
    room: Cell<u16>,
    /// The number of the shape, next to what every access looks at.
    pub(crate) seen_as: Cell<u32>,
    /// All `room` of them hold a value at any time.
    at: Cell<NonNull<Slot<'g>>>,
}

impl<'g> Slots<'g> {
    /// The head of an object whose properties have `room` slots from `at` on,
    /// and whose kind has `hidden` values.
    ///
    /// # Safety
    /// The slots hold values, and live as long as the object. The tail begins
    /// with the hidden values, or for `MANY` and more with their number.
    #[inline(always)]
    pub(crate) unsafe fn new(
        seen_as: u32,
        at: NonNull<Slot<'g>>,
        room: usize,
        hidden: usize,
    ) -> Self {
        Slots {
            mark: Cell::new(NEW),
            flags: Cell::new((hidden.min(MANY) as u8) << HIDDEN),
            room: Cell::new(room.min(u16::MAX as usize) as u16),
            seen_as: Cell::new(seen_as),
            at: Cell::new(at),
        }
    }

    /// Before something is written into the object: when it is old, the next
    /// collection of what is new has to look at it.
    #[inline(always)]
    pub(crate) fn wrote(&self) {
        if self.mark.get() == OLD {
            // SAFETY: slots are only a part of objects, and those only in pools:
            // nobody else has the marks of the collector.
            unsafe { note_write(std::ptr::from_ref(self).addr()) }
        }
    }

    #[inline(always)]
    fn is(&self, flag: u8) -> bool {
        self.flags.get() & flag != 0
    }

    #[inline(always)]
    fn note(&self, flag: u8) -> bool {
        let old = self.flags.get();
        self.flags.set(old | flag);
        old & flag != 0
    }

    /// The slot a cache says, when it is about this shape. `key` has the number
    /// of the shape in its upper half and that of the slot in the lower. One
    /// question answers all: with another shape, or with something else than a
    /// slot, what is left is larger than any `room`.
    #[inline(always)]
    pub(crate) fn hit(&self, key: u64) -> Option<&Slot<'g>> {
        self.near((key ^ u64::from(self.seen_as.get()) << 32) as usize)
    }

    /// The slot, unless there are too many of them for the head to say.
    #[inline(always)]
    fn near(&self, i: usize) -> Option<&Slot<'g>> {
        // SAFETY: there are `room` slots from `at` on, which hold values.
        // The reference ends before anything can move them: outside of this
        // file it is only given by `hit`, whose users read or write at once.
        (i < self.room.get() as usize).then(|| unsafe { self.at.get().add(i).as_ref() })
    }

    #[inline(always)]
    fn slot(&self, i: usize) -> Option<&Slot<'g>> {
        match self.near(i) {
            None => self.far(i),
            s => s,
        }
    }

    /// Slots of an object that is used as a large table.
    #[cold]
    #[inline(never)]
    fn far(&self, i: usize) -> Option<&Slot<'g>> {
        // SAFETY: as in `slot`.
        (i < self.fits()).then(|| unsafe { self.at.get().add(i).as_ref() })
    }

    fn fits(&self) -> usize {
        match self.is(MOVED) {
            false => self.room.get() as usize,
            true => self.buffer().len() - 1,
        }
    }

    /// The buffer, which there is when the slots have moved.
    fn buffer(&self) -> NonNull<[Slot<'g>]> {
        debug_assert!(self.is(MOVED));
        // SAFETY: `at` is one behind the first word of the buffer, which has
        // its length.
        unsafe {
            let first = self.at.get().sub(1);
            let n = match first.as_ref().get() {
                V::Num(n) => n as usize,
                _ => 1,
            };
            NonNull::slice_from_raw_parts(first, n)
        }
    }

    #[inline(always)]
    pub fn get(&self, i: usize) -> V<'g> {
        match self.slot(i) {
            Some(s) => s.get(),
            None => V::Undef,
        }
    }

    /// The object in a slot, when there is one.
    #[inline(always)]
    pub fn obj(&self, i: usize) -> Option<&'g Obj<'g>> {
        self.slot(i)?.obj()
    }

    #[inline(always)]
    pub fn set(&self, i: usize, v: V<'g>) {
        self.wrote();
        if let Some(s) = self.slot(i) {
            s.set(v);
        }
    }

    /// Makes room for `n` properties of an object that has `have`. Says whether
    /// it was the first time that they did not fit into the object.
    #[inline(always)]
    pub(crate) fn make_room(&self, have: usize, n: usize) -> bool {
        let first = n > self.room.get() as usize && n > self.fits() && !self.is(MOVED);
        if n > self.fits() {
            self.move_to(have, (n + n / 2).max(6));
        }
        first
    }

    /// The value of a new property, the one with number `n`. Says whether it
    /// was the first that did not fit into the object.
    #[inline(always)]
    pub fn push(&self, n: usize, v: V<'g>) -> bool {
        self.wrote();
        if let Some(s) = self.slot(n) {
            s.set(v);
            return false;
        }
        let first = !self.is(MOVED);
        self.move_to(n, (n * 2).max(6));
        self.set(n, v);
        first
    }

    /// Makes room for `n` properties of an object that has none.
    pub fn reserve(&self, n: usize) {
        if n > self.fits() {
            self.move_to(0, n);
        }
    }

    /// Moves the first `n` values to a buffer with room for `room`.
    #[cold]
    #[inline(never)]
    fn move_to(&self, n: usize, room: usize) {
        let n = n.min(self.fits());
        let mut list = Vec::with_capacity(room + 1);
        list.push(Slot::of(V::Num((room + 1) as f64)));
        list.extend((0..n).map(|i| Slot::of(self.get(i))));
        list.resize(room + 1, Slot::UNDEF);
        self.free();
        let list = NonNull::from(Box::leak(list.into_boxed_slice()));
        // SAFETY: it has at least the first word.
        self.at.set(unsafe { list.cast::<Slot<'g>>().add(1) });
        self.room.set(room.min(u16::MAX as usize) as u16);
        self.note(MOVED);
    }

    /// Frees the buffer. The caller sets `at` anew, or is the end of the object.
    fn free(&self) {
        if self.is(MOVED) {
            // SAFETY: made by `Box::leak` in `move_to`, and no longer used:
            // references to slots do not leave this file.
            drop(unsafe { Box::from_raw(self.buffer().as_ptr()) });
        }
    }

    /// Takes out number `i` of `n`; those after it move up.
    pub fn remove(&self, i: usize, n: usize) {
        for k in i + 1..n {
            self.set(k - 1, self.get(k));
        }
        self.set(n - 1, V::Undef);
    }

    /// Every slot, also those without a property, which are undefined.
    #[inline]
    pub fn each(&self, mut f: impl FnMut(&Slot<'g>)) {
        for i in 0..self.fits() {
            // SAFETY: as in `slot`; `f` is the collector, which changes no
            // object.
            f(unsafe { self.at.get().add(i).as_ref() });
        }
    }
}

/// One value from an object or from what is handed over (`VALUE`), to an object
/// or to the results (`RESULT`): objects by number, slots, and places in the
/// other two lists.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Move {
    pub from: u8,
    pub to: u8,
    pub read: u16,
    pub slot: u16,
}

/// The moves of a run (`runs.rs`), and what they need: looked at once for all
/// of them, before the first.
pub(crate) struct Moves {
    copies: Box<[Move]>,
    fills: Box<[Move]>,
    takes: Box<[Move]>,
    /// How many slots of each object, values and results they name.
    slots: [u16; OBJECTS],
    values: usize,
    results: usize,
}

impl Moves {
    /// `None` for more than the numbers can say. What is written by one must
    /// not be read or written by another: they are not done in this order.
    pub(crate) fn new(all: &[Move]) -> Option<Self> {
        let mut out = Moves {
            copies: Box::default(),
            fills: Box::default(),
            takes: Box::default(),
            slots: [0; OBJECTS],
            values: 0,
            results: 0,
        };
        let (mut copies, mut fills, mut takes) = (Vec::new(), Vec::new(), Vec::new());
        for m in all {
            match m.from {
                // `undefined` is what a result is, and never handed over.
                VALUE if m.to == RESULT => {
                    out.results = out.results.max(m.slot as usize + 1);
                    continue;
                }
                // The `undefined` of a property that is not there.
                VALUE if m.read == u16::MAX => return None,
                VALUE => out.values = out.values.max(m.read as usize + 1),
                i => {
                    let n = out.slots.get_mut(i as usize)?;
                    *n = (*n).max(m.read.checked_add(1)?);
                }
            }
            match m.to {
                RESULT => out.results = out.results.max(m.slot as usize + 1),
                i => {
                    let n = out.slots.get_mut(i as usize)?;
                    *n = (*n).max(m.slot.checked_add(1)?);
                }
            }
            match (m.from, m.to) {
                (VALUE, _) => fills.push(*m),
                (_, RESULT) => takes.push(*m),
                _ => copies.push(*m),
            }
        }
        (out.copies, out.fills, out.takes) = (copies.into(), fills.into(), takes.into());
        Some(out)
    }

    /// Does all of them, or nothing and says so when something is missing.
    /// `wrote` was called for the objects that are written.
    #[inline(always)]
    pub(crate) fn follow<'g>(
        &self,
        objs: [&Slots<'g>; OBJECTS],
        values: &[Slot<'g>],
        out: &[Cell<V<'g>>],
    ) -> bool {
        let room = objs.iter().zip(&self.slots).all(|(o, n)| o.room.get() >= *n);
        if !room || values.len() < self.values || out.len() < self.results {
            return false;
        }
        let at = objs.map(|o| o.at.get());
        // SAFETY: there are `room` slots from each `at` on, which hold values
        // and stay: they are cells, and nothing here moves them. `new` counted
        // every place the moves name, and made sure of the objects. All of it
        // was compared just now.
        unsafe {
            let slot = |o: u8, i: u16| at.get_unchecked(o as usize).add(i as usize).as_ref();
            for m in &self.copies {
                slot(m.to, m.slot).copy(slot(m.from, m.read));
            }
            for m in &self.fills {
                slot(m.to, m.slot).copy(values.get_unchecked(m.read as usize));
            }
            for m in &self.takes {
                out.get_unchecked(m.slot as usize).set(slot(m.from, m.read).get());
            }
        }
        true
    }
}

impl Drop for Slots<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        if self.is(MOVED) {
            self.free();
        }
    }
}

impl<'g> Obj<'g> {
    /// Is the prototype of something: changes to it end the caches.
    #[inline(always)]
    pub fn is_proto(&self) -> bool {
        self.slots.is(IS_PROTO)
    }
    /// Says whether it was one before.
    pub fn set_proto_of_some(&self) -> bool {
        self.slots.note(IS_PROTO)
    }
    #[inline(always)]
    pub fn fixed(&self) -> bool {
        self.slots.is(FIXED)
    }
    /// Neither closed to more properties, nor one whose changes end caches.
    #[inline(always)]
    pub(crate) fn is_open_to_more(&self) -> bool {
        !self.slots.is(FIXED | IS_PROTO)
    }
    pub fn fix(&self) {
        self.slots.note(FIXED);
    }
    /// `name` and `length` of a function are properties of the shape by now.
    pub fn settled(&self) -> bool {
        self.slots.is(SETTLED)
    }
    pub(crate) fn settle(&self) -> bool {
        self.slots.note(SETTLED)
    }
    #[inline(always)]
    pub fn marked(&self) -> bool {
        self.slots.mark.get() != NEW
    }

    /// The values that belong to the kind: the captured variables of a
    /// function, and behind them what a class sets the fields with; the getter
    /// and the setter of an accessor.
    #[inline(always)]
    pub fn env(&self) -> &[V<'g>] {
        let n = (self.slots.flags.get() >> HIDDEN) as usize;
        let tail = std::ptr::from_ref(self).addr() + size_of::<Obj<'g>>();
        let tail = std::ptr::with_exposed_provenance::<V<'g>>(tail);
        // SAFETY: an object is only made by `Objs::make`, with a tail behind
        // it in the same chunk, whose provenance is exposed, and with so many
        // values at the start of it. Those slots are not moved or freed before
        // the object is, which `self` keeps.
        unsafe {
            if n == MANY {
                return many(tail);
            }
            std::slice::from_raw_parts(tail, n)
        }
    }
}

/// The hidden values when their number is in front of them.
///
/// # Safety
/// `tail` begins with the number and that many values.
#[cold]
#[inline(never)]
unsafe fn many<'a, 'g>(tail: *const V<'g>) -> &'a [V<'g>] {
    // SAFETY: said above.
    unsafe {
        let n = tail.cast::<usize>();
        std::slice::from_raw_parts(n.add(1).cast(), *n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::{DEFAULT, Kind};
    use crate::rt::{FnInfo, FnKind};

    static NONE: FnInfo = FnInfo::new("", |_, _, _, _| Ok(V::Undef), 0, FnKind::Arrow);

    fn all(s: &Slots<'_>, n: usize) -> Vec<f64> {
        let number = |i| match s.get(i) {
            V::Num(n) => n,
            _ => -1.0,
        };
        (0..n).map(number).collect()
    }

    #[test]
    fn values_stay_in_order_when_they_move() {
        let mut vm = crate::Vm::new();
        vm.enter(|cx| {
            let s = &cx.object().slots;
            let moved: Vec<bool> = (0..20).map(|i| s.push(i, V::Num(i as f64))).collect();
            assert_eq!(moved.iter().filter(|m| **m).count(), 1);
            s.set(1, V::Num(11.0));
            s.set(17, V::Num(17.5));
            let mut now: Vec<f64> = (0..20).map(f64::from).collect();
            (now[1], now[17]) = (11.0, 17.5);
            assert_eq!(all(s, 20), now);
            s.remove(1, 20);
            s.remove(5, 19);
            now.remove(1);
            now.remove(5);
            assert_eq!(all(s, 18), now);
            assert!(matches!(s.get(18), V::Undef));
            // Out of range is nothing, not a fault.
            s.set(500, V::Num(1.0));
            assert!(matches!(s.get(500), V::Undef));
        });
    }

    #[test]
    fn a_large_table_knows_its_room() {
        let mut vm = crate::Vm::new();
        vm.enter(|cx| {
            let s = &cx.object().slots;
            let n = if cfg!(miri) { 500 } else { 70_000 };
            for i in 0..n {
                s.push(i, V::Num(i as f64));
            }
            let right = |i: usize| matches!(s.get(i), V::Num(n) if n == i as f64);
            assert!((0..n).all(right));
            let mut seen = 0;
            s.each(|s| seen += usize::from(matches!(s.get(), V::Num(_))));
            assert_eq!(seen, n);
        });
        vm.collect();
    }

    #[test]
    fn objects_of_every_size() {
        let mut vm = crate::Vm::new();
        for round in 0..3 {
            vm.enter(|cx| {
                let shape = cx.object().shape();
                for hidden in [0, 1, 2, 14, 15, 40] {
                    // Miri takes seconds for each hundred.
                    for n in (0..45).step_by(if cfg!(miri) { 11 } else { 1 }) {
                        let number = |i| V::Num(i as f64);
                        let own: Vec<_> = (100..100 + hidden).map(number).collect();
                        let values: Vec<_> = (0..n).map(number).collect();
                        let o = cx.pools.objs.make(shape, Kind::Func(&NONE), &own, &values, n + 1);
                        for i in n..n + 9 {
                            o.slots.push(i, number(i));
                        }
                        let first = all(&o.slots, n + 9);
                        assert!(first.iter().enumerate().all(|(i, x)| *x == i as f64));
                        let behind = o.env();
                        assert_eq!(behind.len(), hidden);
                        let right = |(i, v): (usize, &V<'_>)| {
                            matches!(v, V::Num(x) if *x == (100 + i) as f64)
                        };
                        assert!(behind.iter().enumerate().all(right), "{hidden} {n}");
                    }
                }
                let kept = cx.object();
                cx.add(kept, cx.atom("round"), V::Num(round as f64), DEFAULT);
                cx.set_global("kept", V::Obj(kept));
            });
            vm.collect();
        }
        vm.enter(|cx| {
            let kept = cx.get_named(V::Obj(cx.global()), "kept");
            assert!(matches!(cx.get_named(kept.unwrap_or_default(), "round"), Ok(V::Num(2.0))));
        });
    }
}
