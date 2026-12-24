//! The heap: marked and swept between tasks, never while compiled code runs.
//!
//! Compiled code only sees values with the lifetime `'g` of one `Vm::enter`,
//! which no value can leave. Collection needs the `Vm` exclusively, so it runs
//! when no Rust frame holds a value, and needs no list of the frames' values.
//! That makes values `Copy` references without counts, barriers or handles.
//! The `unsafe` of the crate is in this file, in those for how values are kept
//! (`slot`, `slots`, `items`, `grown`, `alloc`) and, for what travels in
//! registers, in `regs`.
//!
//! So nothing is freed during one task, which is one call into the `Vm`: an
//! event or a timer with all the microtasks it starts. A temporary object costs
//! about 64 bytes until the task ends, so a loop that makes a million of them
//! holds about 100 MB for that long; a click of the bench page makes a few
//! thousand. Collecting inside a task would need the values in Rust frames:
//! either compiled code registers each one it holds, which undoes the plain
//! references, or the stack is searched for pointers, which `unsafe` code
//! would have to do per architecture and without the guarantee the lifetime
//! gives. Neither is done. What would fit the rule, if a page needs it, is to
//! return from `Vm::enter` between microtasks and collect there.
#![allow(unsafe_code)]

use crate::items::{BEHIND, Items};
use crate::object::{Kind, Obj, Shape, Slots};
use crate::slot::Slot;
use crate::slots::MANY;
use crate::rt::Ctx;
use crate::value::{JsStr, V, VarCell};
use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ptr::NonNull;

/// Something the heap owns.
pub trait Trace<'g> {
    fn mark(&self) -> &Cell<u8>;
    fn trace(&self, t: &mut Tracer<'g>);
}

/// Made since the last collection.
pub(crate) const NEW: u8 = 0;
/// Some collection reached it. The marks stay: what is old is not looked at
/// again until a collection of everything takes them away.
pub(crate) const OLD: u8 = 1;
/// Old, and something was written into it since the last collection.
pub(crate) const WRITTEN: u8 = 3;

/// The memory pools take at once, and where it begins: at a multiple of this,
/// so that the head of a chunk is found from the address of what is in it.
/// What was not used yet is not touched.
const CHUNK: usize = 16 * 1024;
/// The first object begins at a cache line, for those of 64 bytes to be one.
const FIRST: usize = 64;
/// Free chunks that all pools together keep for the next task: 1.5 MB.
const SPARE: usize = 96;

/// At the start of each chunk.
struct Head {
    /// From one value to the next, in bytes.
    step: usize,
    /// Something in it is `WRITTEN`.
    written: Cell<bool>,
}

/// The memory of some values.
struct Chunk {
    head: NonNull<Head>,
    bytes: usize,
}

impl Chunk {
    fn new(bytes: usize, step: usize) -> Self {
        let layout = Self::layout(bytes);
        // SAFETY: the size is not 0; the head is written before it is read.
        unsafe {
            let Some(head) = NonNull::new(alloc(layout).cast::<Head>()) else {
                handle_alloc_error(layout);
            };
            head.write(Head { step, written: Cell::new(false) });
            // Exposed: `Obj::env` and `note_write` go by addresses. A value is
            // kept in 8 bytes with an address of 48 bits, see `slot`.
            let end = head.as_ptr().expose_provenance() + bytes;
            assert!(end as u64 >> 48 == 0, "memory above 48 bits");
            Chunk { head, bytes }
        }
    }

    fn layout(bytes: usize) -> Layout {
        match Layout::from_size_align(bytes, CHUNK) {
            Ok(l) => l,
            Err(_) => panic!("an object of {bytes} bytes"),
        }
    }

    fn head(&self) -> &Head {
        // SAFETY: written by `new`; only its cell changes.
        unsafe { self.head.as_ref() }
    }

    fn first<T>(&self) -> NonNull<T> {
        // SAFETY: a chunk is larger than what is before the first value.
        unsafe { self.head.byte_add(FIRST).cast() }
    }
}

impl Drop for Chunk {
    fn drop(&mut self) {
        // SAFETY: made by `new` with this layout; whoever drops it has ended
        // the values in it.
        unsafe { dealloc(self.head.as_ptr().cast(), Self::layout(self.bytes)) }
    }
}

/// Notes that something was written into the old object that `at` is a place
/// in, for the next collection of what is new to look at it.
///
/// # Safety
/// `at` is in an object of a pool.
#[cold]
#[inline(never)]
pub(crate) unsafe fn note_write(at: usize) {
    let chunk = at & !(CHUNK - 1);
    // SAFETY: the memory of an object has its chunk's head at the multiple of
    // `CHUNK` before it, also when it is larger than that and alone: `at` is
    // in the fixed part of the object, which is at the start.
    unsafe {
        let head = &*std::ptr::with_exposed_provenance::<Head>(chunk);
        let first = chunk + FIRST;
        let start = first + (at - first) / head.step * head.step;
        let object = &*std::ptr::with_exposed_provenance::<Obj<'_>>(start);
        object.slots.mark.set(WRITTEN);
        head.written.set(true);
    }
}

/// Room next to each other without a value: the first, and the end.
type Run<T> = (NonNull<T>, NonNull<T>);

/// A chunk of a pool.
struct Part<T> {
    chunk: Chunk,
    /// Where it has room, in order.
    runs: Vec<Run<T>>,
    /// Values were made in it since the last collection.
    touched: bool,
}

/// All values of one type and size, in chunks that never move. A place holds
/// a value exactly when it is in no run: nothing is noted in the places.
pub struct Pool<T> {
    parts: RefCell<Vec<Part<T>>>,
    /// From one value to the next, in bytes. Objects have a tail behind them.
    step: usize,
    /// The run that is being filled, and the number of its chunk.
    next: Cell<NonNull<T>>,
    end: Cell<NonNull<T>>,
    filling: Cell<usize>,
    /// Chunks that have room, besides that one.
    open: RefCell<Vec<usize>>,
    /// How many places the runs have.
    rest: Cell<usize>,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self::of(size_of::<T>())
    }
}

impl<T> Pool<T> {
    /// For values with `step` bytes from one to the next.
    fn of(step: usize) -> Self {
        assert!(step >= size_of::<T>() && step.is_multiple_of(align_of::<T>()));
        assert!(step <= CHUNK / 8 && align_of::<T>() <= FIRST);
        Pool {
            parts: RefCell::default(),
            step,
            next: Cell::new(NonNull::dangling()),
            end: Cell::new(NonNull::dangling()),
            filling: Cell::new(usize::MAX),
            open: RefCell::default(),
            rest: Cell::new(0),
        }
    }

    /// Gives `value` to the heap. `'g` is the lifetime of the `enter` that
    /// runs, which `Ctx<'g>` is only reachable in.
    #[inline(always)]
    pub(crate) fn alloc<'g>(&self, value: T) -> &'g T
    where
        T: 'g,
    {
        let p = self.place(size_of::<T>());
        // SAFETY: the place is in a chunk of this pool, which lives as long as
        // it, and held no value, so nothing refers to the inside of it. From
        // now on it is only freed by `sweep` or `drop`, both with the `Vm`
        // borrowed exclusively, when nothing with the lifetime `'g` of an
        // `enter` exists outside the heap.
        unsafe {
            p.write(value);
            &*p.as_ptr()
        }
    }

    /// A place of a run, which is out of it now: the caller writes a value
    /// before anything else runs. `step` is that of the pool, given again for
    /// it to be a constant.
    #[inline(always)]
    fn place(&self, step: usize) -> NonNull<T> {
        debug_assert_eq!(step, self.step);
        let mut at = self.next.get();
        if at == self.end.get() {
            at = self.refill();
        }
        // SAFETY: a run that is not empty begins with a place, and its end is
        // at most one past the last place of the chunk.
        self.next.set(unsafe { at.byte_add(step) });
        at
    }

    /// Takes the next run, or a new chunk; gives its first place.
    #[cold]
    #[inline(never)]
    fn refill(&self) -> NonNull<T> {
        let mut parts = self.parts.borrow_mut();
        loop {
            if let Some(part) = parts.get_mut(self.filling.get())
                && let Some(run) = part.runs.pop()
            {
                part.touched = true;
                self.rest.set(self.rest.get() - self.length(run));
                self.end.set(run.1);
                return run.0;
            }
            let next = self.open.borrow_mut().pop().unwrap_or_else(|| {
                let chunk = Chunk::new(CHUNK, self.step);
                let runs = vec![self.all(&chunk)];
                parts.push(Part { chunk, runs, touched: true });
                self.rest.set(self.rest.get() + self.count());
                parts.len() - 1
            });
            self.filling.set(next);
        }
    }

    /// How many values a chunk has.
    fn count(&self) -> usize {
        (CHUNK - FIRST) / self.step
    }

    fn all(&self, chunk: &Chunk) -> Run<T> {
        let start = chunk.first::<T>();
        // SAFETY: one past the last place, in the chunk or at its end.
        (start, unsafe { start.byte_add(self.count() * self.step) })
    }

    fn length(&self, run: Run<T>) -> usize {
        (run.1.addr().get() - run.0.addr().get()) / self.step
    }

    /// How many values there are.
    pub fn len(&self) -> usize {
        let filling = self.length((self.next.get(), self.end.get()));
        self.capacity() - self.rest.get() - filling
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many values its chunks have room for.
    pub fn capacity(&self) -> usize {
        self.parts.borrow().len() * self.count()
    }

    fn bytes(&self) -> usize {
        self.len() * self.step
    }

    /// Gives what is left of the run being filled back to its chunk.
    fn stop_filling(&self) {
        let run = (self.next.get(), self.end.get());
        if run.0 != run.1
            && let Some(part) = self.parts.borrow_mut().get_mut(self.filling.get())
        {
            // Runs are taken from the end, so it comes after the others.
            part.runs.push(run);
            self.rest.set(self.rest.get() + self.length(run));
        }
        self.next.set(NonNull::dangling());
        self.end.set(NonNull::dangling());
        self.filling.set(usize::MAX);
    }

    /// Calls `f` with each place of a chunk, and whether it holds a value.
    fn walk(&self, chunk: &Chunk, runs: Vec<Run<T>>, mut f: impl FnMut(NonNull<T>, bool)) {
        let (mut at, end) = self.all(chunk);
        for run in runs.into_iter().chain([(end, end)]) {
            while at != run.0 {
                f(at, true);
                // SAFETY: places of the chunk up to its end. From the pointer
                // to the whole chunk: a run that begins here goes on into the
                // next places.
                at = unsafe { at.byte_add(self.step) };
            }
            while at != run.1 {
                f(at, false);
                // SAFETY: as above.
                at = unsafe { at.byte_add(self.step) };
            }
        }
    }

    /// The values of the chunks `which` chooses.
    ///
    /// The lifetime of the references is that of the heap, which the collector
    /// says: it keeps none of them past its end.
    fn each_of<'a>(&self, which: impl Fn(&Part<T>) -> bool, mut f: impl FnMut(&'a T))
    where
        T: 'a,
    {
        self.stop_filling();
        // What `f` does makes no values: this is for the collector.
        for part in self.parts.borrow().iter().filter(|p| which(p)) {
            self.walk(&part.chunk, part.runs.clone(), |p, full| {
                if full {
                    // SAFETY: a place in no run holds a value.
                    f(unsafe { p.as_ref() });
                }
            });
        }
        self.reopen();
    }

    pub(crate) fn each(&self, f: impl FnMut(&T)) {
        self.each_of(|_| true, f);
    }

    /// Finds the chunks with room again.
    fn reopen(&self) {
        let parts = self.parts.borrow();
        let room = |i: &usize| !parts[*i].runs.is_empty();
        self.open.replace((0..parts.len()).filter(room).collect());
    }

    /// Frees the values without a mark: all, or those made since the last
    /// time. Gives back chunks that are all free, unless they are among the
    /// `keep` that the pools may have together.
    fn sweep<'g>(&self, all: bool, keep: &Cell<usize>)
    where
        T: Trace<'g>,
    {
        self.stop_filling();
        let mut rest = 0;
        self.parts.borrow_mut().retain_mut(|part| {
            if all || part.touched {
                let old = std::mem::take(&mut part.runs);
                let mut runs = Vec::new();
                let mut open: Option<NonNull<T>> = None;
                self.walk(&part.chunk, old, |at, full| {
                    // SAFETY: a place in no run holds a value.
                    if full && unsafe { at.as_ref() }.mark().get() != NEW {
                        if let Some(start) = open.take() {
                            runs.push((start, at));
                        }
                        return;
                    }
                    if full {
                        // SAFETY: not marked, so no root reaches it, and see
                        // `alloc`. Destructors of heap types never follow their
                        // references to other heap objects, nor reach the pool.
                        unsafe { at.drop_in_place() };
                    }
                    open.get_or_insert(at);
                });
                if let Some(start) = open {
                    runs.push((start, self.all(&part.chunk).1));
                }
                part.runs = runs;
                part.touched = false;
            }
            let free: usize = part.runs.iter().map(|r| self.length(*r)).sum();
            if free == self.count() {
                let Some(left) = keep.get().checked_sub(1) else {
                    return false;
                };
                keep.set(left);
            }
            rest += free;
            true
        });
        self.rest.set(rest);
        self.reopen();
    }
}

impl<T> Drop for Pool<T> {
    fn drop(&mut self) {
        self.stop_filling();
        for part in std::mem::take(self.parts.get_mut()) {
            self.walk(&part.chunk, part.runs, |p, full| {
                if full {
                    // SAFETY: as in `sweep`.
                    unsafe { p.drop_in_place() };
                }
            });
        }
    }
}

/// How many slots the tails have that there is a pool for. The first are
/// objects of 48 and 64 bytes.
const ROOMS: [usize; 7] = [1, 3, 5, 7, 11, 19, 35];
/// By how many slots are needed, the pool.
const POOL_OF: [u8; ROOMS[ROOMS.len() - 1] + 1] = {
    let mut of = [0; ROOMS[ROOMS.len() - 1] + 1];
    let (mut n, mut at) = (0, 0);
    while n < of.len() {
        if n > ROOMS[at] {
            at += 1;
        }
        of[n] = at as u8;
        n += 1;
    }
    of
};

const fn step(room: usize) -> usize {
    size_of::<Obj<'_>>() + room * size_of::<Slot<'_>>()
}

/// The objects: a pool for each size, and those that are larger alone.
pub struct Objs<'g> {
    /// Those whose references only change through `Slots` and `Items`, which
    /// note it when they are old.
    quiet: [Pool<Obj<'g>>; ROOMS.len()],
    /// The others, such as maps, promises and signals. Every collection looks
    /// at all of them, so that nothing has to note what they change.
    busy: [Pool<Obj<'g>>; ROOMS.len()],
    large: RefCell<Vec<Chunk>>,
}

impl Default for Objs<'_> {
    fn default() -> Self {
        Objs {
            quiet: ROOMS.map(|n| Pool::of(step(n))),
            busy: ROOMS.map(|n| Pool::of(step(n))),
            large: RefCell::default(),
        }
    }
}

impl<'g> Objs<'g> {
    /// A new object. `hidden` are the values that belong to its kind, `values`
    /// those of its first properties, and `room` is for how many properties it
    /// is made.
    #[inline(always)]
    pub(crate) fn make(
        &self,
        shape: &'g Shape<'g>,
        kind: Kind<'g>,
        hidden: &[V<'g>],
        values: &[V<'g>],
        room: usize,
    ) -> &'g Obj<'g> {
        // Many hidden values have their number in front of them.
        let front = usize::from(hidden.len() >= MANY);
        // A `V` takes two slots.
        let before = front + hidden.len() * 2;
        let need = before + room.max(values.len());
        let (p, slots) = match POOL_OF.get(need) {
            Some(&at) => {
                let at = at as usize;
                let pools = if kind.is_quiet() { &self.quiet } else { &self.busy };
                (pools[at].place(step(ROOMS[at])), ROOMS[at])
            }
            None => (self.larger(need), need),
        };
        // A new field stops this pattern from compiling, until it is written
        // below.
        let _ = |o: Obj<'g>| {
            let Obj { slots: _, shape: _, kind: _ } = o;
        };
        // SAFETY: the place has room for the object and `slots` slots, held no
        // value and is out of the free ones, as in `Pool::alloc`. All of it is
        // written before there is a reference to it, field by field, as it
        // would be put together on the stack otherwise; nothing here panics.
        unsafe {
            let tail = p.byte_add(size_of::<Obj<'g>>()).cast::<Slot<'g>>();
            if front == 1 {
                tail.cast::<usize>().write(hidden.len());
            }
            let own = tail.add(front).cast::<V<'g>>();
            for (i, v) in hidden.iter().enumerate() {
                own.add(i).write(*v);
            }
            let first = tail.add(before);
            let room = slots - before;
            for (i, v) in values.iter().enumerate() {
                first.add(i).write(Slot::of(*v));
            }
            for i in values.len()..room {
                first.add(i).write(Slot::UNDEF);
            }
            let p = p.as_ptr();
            (&raw mut (*p).slots).write(Slots::new(shape.id.get(), first, room, hidden.len()));
            (&raw mut (*p).shape).write(Cell::new(shape));
            (&raw mut (*p).kind).write(kind);
            &*p
        }
    }

    /// An array with these elements, which are behind it when they are few.
    #[inline(always)]
    pub(crate) fn array(&self, shape: &'g Shape<'g>, v: &[V<'g>]) -> &'g Obj<'g> {
        let Some(&at) = POOL_OF.get(v.len() + BEHIND) else {
            return self.make(shape, Kind::Array(v.into()), &[], &[], 1);
        };
        let at = at as usize;
        let p = self.quiet[at].place(step(ROOMS[at]));
        // SAFETY: as in `make`. All slots belong to the elements; there is no
        // room for a property, so the address of the first is not used.
        unsafe {
            let tail = p.byte_add(size_of::<Obj<'g>>()).cast::<Slot<'g>>();
            let items = Items::inside(tail, v, ROOMS[at]);
            let p = p.as_ptr();
            (&raw mut (*p).slots).write(Slots::new(shape.id.get(), tail, 0, 0));
            (&raw mut (*p).shape).write(Cell::new(shape));
            (&raw mut (*p).kind).write(Kind::Array(items));
            &*p
        }
    }

    #[cold]
    #[inline(never)]
    fn larger(&self, room: usize) -> NonNull<Obj<'g>> {
        let chunk = Chunk::new(FIRST + step(room), step(room));
        let first = chunk.first();
        self.large.borrow_mut().push(chunk);
        first
    }

    fn pools(&self) -> impl Iterator<Item = &Pool<Obj<'g>>> {
        self.quiet.iter().chain(&self.busy)
    }

    pub fn len(&self) -> usize {
        self.pools().map(Pool::len).sum::<usize>() + self.large.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many objects there is room for.
    pub fn capacity(&self) -> usize {
        self.pools().map(Pool::capacity).sum::<usize>() + self.large.borrow().len()
    }

    fn bytes(&self) -> usize {
        let large = self.large.borrow().iter().map(|c| c.bytes).sum::<usize>();
        self.pools().map(Pool::bytes).sum::<usize>() + large
    }

    pub(crate) fn each(&self, mut f: impl FnMut(&Obj<'g>)) {
        self.pools().for_each(|p| p.each(&mut f));
        self.each_large(f);
    }

    fn each_large(&self, mut f: impl FnMut(&'g Obj<'g>)) {
        for c in self.large.borrow().iter() {
            // SAFETY: each has one object, at the first place.
            f(unsafe { c.first::<Obj<'g>>().as_ref() });
        }
    }

    /// Looks at the old objects that may refer to new ones.
    fn trace_old(&self, t: &mut Tracer<'g>) {
        for p in &self.quiet {
            p.each_of(
                |part| part.chunk.head().written.replace(false),
                |o| {
                    if o.slots.mark.get() == WRITTEN {
                        o.slots.mark.set(OLD);
                        t.again(o);
                    }
                },
            );
        }
        let mut look = |o: &'g Obj<'g>| {
            if o.slots.mark.get() != NEW {
                o.slots.mark.set(OLD);
                t.again(o);
            }
        };
        self.busy.iter().for_each(|p| p.each_of(|_| true, &mut look));
        self.each_large(look);
        self.large.borrow().iter().for_each(|c| c.head().written.set(false));
    }

    fn sweep(&self, all: bool, keep: &Cell<usize>) {
        self.pools().for_each(|p| p.sweep(all, keep));
        self.large.borrow_mut().retain(|c| {
            let p = c.first::<Obj<'g>>();
            // SAFETY: as in `Pool::sweep`; the chunk goes with the object.
            unsafe {
                let stays = p.as_ref().mark().get() != NEW;
                if !stays {
                    p.drop_in_place();
                }
                stays
            }
        });
    }
}

impl Drop for Objs<'_> {
    fn drop(&mut self) {
        for c in self.large.get_mut() {
            // SAFETY: as in `sweep`.
            unsafe { c.first::<Obj<'_>>().drop_in_place() };
        }
    }
}

/// The marking in progress.
#[derive(Default)]
pub struct Tracer<'g> {
    gray: Vec<&'g Obj<'g>>,
    /// Weak maps met, whose entries wait until their keys are known alive.
    pub weak: Vec<&'g Obj<'g>>,
    /// Looks whether the marks are right instead of making them: goes on from
    /// everything it meets for the first time, whatever its mark is.
    check: Option<HashSet<usize>>,
    /// Objects and texts whose memory was asked for. Most are not in a cache,
    /// so looking at each as soon as it is found would be one long wait after
    /// the other: here several are on their way at once.
    ahead: [Option<&'g Obj<'g>>; AHEAD],
    texts: [Option<&'g JsStr>; AHEAD],
    turn: usize,
    turn_text: usize,
}

const AHEAD: usize = 16;

/// Asks for the memory at `p`, to have it soon.
#[inline(always)]
fn fetch<T>(p: &T) {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    // SAFETY: SSE is a part of x86-64; a hint, which reads nothing.
    unsafe {
        use std::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        _mm_prefetch::<_MM_HINT_T0>(std::ptr::from_ref(p).cast());
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    // SAFETY: a hint, which reads nothing.
    unsafe {
        std::arch::asm!("prfm pldl1keep, [{}]", in(reg) std::ptr::from_ref(p), options(nostack, preserves_flags));
    }
    #[cfg(any(miri, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    let _ = p;
}

impl<'g> Tracer<'g> {
    /// Marks something; whether what it refers to is to be looked at now.
    #[inline]
    fn meet<T>(&mut self, at: &T, mark: &Cell<u8>, what: &str) -> bool {
        if let Some(seen) = &mut self.check {
            assert!(mark.get() != NEW, "{what} in use would be freed");
            return seen.insert(std::ptr::from_ref(at).addr());
        }
        let new = mark.get() == NEW;
        if new {
            mark.set(OLD);
        }
        new
    }

    #[inline]
    pub fn slot(&mut self, s: &Slot<'g>) {
        if s.on_heap() {
            self.value(s.get());
        }
    }

    pub fn value(&mut self, v: V<'g>) {
        match v {
            V::Obj(o) => self.obj(o),
            V::Str(s) => self.str(s),
            V::Big(b) => _ = self.meet(b, &b.mark, "a large integer"),
            V::Cell(c) => self.cell(c),
            _ => {}
        }
    }

    pub fn str(&mut self, s: &'g JsStr) {
        fetch(s);
        self.turn_text = (self.turn_text + 1) % AHEAD;
        if let Some(s) = self.texts[self.turn_text].replace(s) {
            self.meet(s, &s.mark, "a text");
        }
    }

    pub fn cell(&mut self, c: &'g VarCell<'g>) {
        if self.meet(c, &c.mark, "a variable") {
            // Chains of cells go through objects, so this is not deep.
            self.value(c.v.get());
        }
    }

    /// Notes an object to be looked at by `drain`, also one that was already.
    #[inline]
    pub fn obj(&mut self, o: &'g Obj<'g>) {
        self.gray.push(o);
    }

    pub fn shape(&mut self, s: &'g Shape<'g>) {
        let mut s = s;
        while self.meet(s, &s.mark, "a shape") {
            if let Some(p) = s.proto {
                self.obj(p);
            }
            match s.parent {
                Some(p) => s = p,
                None => break,
            }
        }
    }

    /// Looks at what an object refers to, also when it is marked.
    fn again(&mut self, o: &'g Obj<'g>) {
        if matches!(o.kind, Kind::Weak(_) | Kind::WeakSet(_) | Kind::WeakRef(_) | Kind::Registry(_)) {
            self.weak.push(o);
        }
        o.trace(self);
    }

    /// Marks all that was noted and what follows from it.
    pub fn drain(&mut self) {
        let mut empty = 0;
        while empty < AHEAD {
            let next = self.gray.pop();
            next.inspect(|o| fetch(*o));
            empty = if next.is_some() { 0 } else { empty + 1 };
            self.turn = (self.turn + 1) % AHEAD;
            if let Some(o) = std::mem::replace(&mut self.ahead[self.turn], next)
                && self.meet(o, &o.slots.mark, "an object")
            {
                empty = 0;
                self.again(o);
            }
        }
        for s in std::mem::take(&mut self.texts).into_iter().flatten() {
            self.meet(s, &s.mark, "a text");
        }
    }
}

/// The realm a [`Vm`] runs in, for a call that comes back from inside one.
#[derive(Default)]
pub struct Running(std::cell::Cell<Option<NonNull<Ctx<'static>>>>);

impl Running {
    /// [`Vm::enter`], with the realm noted while `f` runs.
    pub fn enter<R>(&self, vm: &mut Vm, f: impl for<'g> FnOnce(&'g Ctx<'g>) -> R) -> R {
        let outer = self.0.replace(Some(vm.ctx));
        let r = vm.enter(f);
        self.0.set(outer);
        r
    }

    /// `f` in the realm that runs now; `None` when none does.
    pub fn again<R>(&self, f: impl for<'g> FnOnce(&'g Ctx<'g>) -> R) -> Option<R> {
        // SAFETY: set while `enter` runs, so the context lives and nothing can
        // collect; all of it is reached by shared references only.
        self.0.get().map(|ctx| f(unsafe { ctx.as_ref() }))
    }
}

/// Something lent to the calls that come back while it is used, for the test
/// host, whose document an edit holds while it tells its events.
pub struct Lent<T>(std::cell::Cell<Option<NonNull<T>>>);

impl<T> Default for Lent<T> {
    fn default() -> Self {
        Lent(std::cell::Cell::new(None))
    }
}

impl<T> Lent<T> {
    /// Runs `f` with `it`, which [`Self::again`] gives to the calls inside.
    pub fn lend<R>(&self, it: &mut T, f: impl FnOnce(&mut T) -> R) -> R {
        let outer = self.0.replace(Some(NonNull::from(&mut *it)));
        let r = f(it);
        self.0.set(outer);
        r
    }

    /// `f` on what is lent now; `None` when nothing is.
    pub fn again<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        // SAFETY: set while `lend` runs, so it lives. A call comes back here
        // from a hook of the edit, which does not use it while the hook runs.
        self.0.get().map(|mut it| f(unsafe { it.as_mut() }))
    }
}

/// One JavaScript realm with its heap.
pub struct Vm {
    ctx: NonNull<Ctx<'static>>,
}

impl Vm {
    pub fn new() -> Self {
        let vm = Vm {
            ctx: NonNull::from(Box::leak(Box::new(Ctx::empty()))),
        };
        // SAFETY: the context was just made and nobody else has it.
        unsafe { vm.ctx.as_ref() }.init();
        vm
    }

    /// Runs `f` with the realm. No value can be kept past it: `'g` is any
    /// lifetime to the caller.
    pub fn enter<R>(&mut self, f: impl for<'g> FnOnce(&'g Ctx<'g>) -> R) -> R {
        // SAFETY: the context lives as long as `self`, and `f` accepts every
        // lifetime, so nothing it returns or stores outside can have this one.
        let cx = unsafe { self.ctx.as_ref() };
        cx.start_stack();
        f(cx)
    }

    /// Why a node outside of the document is kept: the way to one from a root,
    /// each step with the property that has the next. For tests and tools.
    #[cfg(feature = "doc")]
    pub fn path_to_detached(&mut self) -> Option<String> {
        use std::collections::HashMap;
        self.collect();
        // SAFETY: as in `collect`.
        let cx: &Ctx<'static> = unsafe { self.ctx.as_ref() };
        cx.pools.forget_marks();
        let at = |o: &Obj<'static>| std::ptr::from_ref(o) as usize;
        let is_new = |o: &Obj<'static>| o.slots.mark.replace(OLD) == NEW;
        let mut from: HashMap<usize, (Option<&Obj<'static>>, String)> = HashMap::new();
        let mut found = None;
        let mut queue: std::collections::VecDeque<&Obj<'static>> = Default::default();
        cx.name_roots(&mut |label, trace| {
            let mut t = Tracer::default();
            trace(&mut t);
            for o in t.gray.into_iter().filter(|o| is_new(o)) {
                from.entry(at(o)).or_insert((None, label.clone()));
                queue.push_back(o);
            }
        });
        while let Some(o) = queue.pop_front() {
            if found.is_none() && crate::dom::is_detached(cx, o) {
                found = Some(o);
            }
            let mut t = Tracer::default();
            o.trace(&mut t);
            for child in t.gray.into_iter().filter(|o| is_new(o)) {
                let name = crate::dom::name_of_child(cx, o, child);
                from.entry(at(child)).or_insert((Some(o), name));
                queue.push_back(child);
            }
        }
        // Everything reachable is marked now; what the nodes keep follows, as
        // in a collection.
        self.trace(true, &mut Tracer::default());
        self.sweep(true, SPARE);
        let mut path = Vec::new();
        let mut now = found;
        while let Some(o) = now {
            let (before, name) = from.get(&at(o))?;
            path.push(name.clone());
            now = *before;
        }
        path.reverse();
        found.map(|_| path.join(" > "))
    }

    /// Frees what no root reaches.
    pub fn collect(&mut self) {
        self.collect_all(SPARE);
    }

    /// The same, and gives back the memory kept for the next task: for a page
    /// that came to rest.
    pub fn rest(&mut self) {
        self.collect_all(0);
    }

    fn collect_all(&mut self, keep: usize) {
        // SAFETY: as in `enter`. `&mut self` shows that no `enter` runs, so
        // the only references are in the heap and in the roots traced here.
        unsafe { self.ctx.as_ref() }.pools.forget_marks();
        self.trace(true, &mut Tracer::default());
        self.sweep(true, keep);
    }

    /// Frees what was made since the last collection and is not in use any
    /// more. What was there before stays, also when nobody uses it now. What
    /// this costs depends on what is new, not on how much there is.
    pub fn collect_new(&mut self) {
        self.trace(false, &mut Tracer::default());
        self.sweep(false, SPARE);
    }

    /// `collect_new`, which panics when it would free something in use: a
    /// write into something old that was not noted. For tests.
    pub fn collect_new_checked(&mut self) {
        self.trace(false, &mut Tracer::default());
        let mut t = Tracer { check: Some(HashSet::new()), ..Tracer::default() };
        // SAFETY: as in `collect_all`.
        let cx: &Ctx<'static> = unsafe { self.ctx.as_ref() };
        cx.trace_roots(&mut t, true);
        t.drain();
        // The document noted which trees outside of it are in use, and began
        // anew just now.
        let mut t = Tracer::default();
        while cx.trace_host(&mut t) {
            t.drain();
        }
        self.sweep(false, SPARE);
    }

    /// Collects when enough was made since the last time for it to be worth
    /// it. Called between tasks, so it is mostly a short one.
    pub fn tidy(&mut self) {
        // SAFETY: as in `collect_all`.
        self.do_due(unsafe { self.ctx.as_ref() }.due());
    }

    /// `tidy` in a moment when nobody waits, so for less: the next interaction
    /// then starts with room and does not have to collect in its middle.
    pub fn still(&mut self) {
        // SAFETY: as in `collect_all`.
        self.do_due(unsafe { self.ctx.as_ref() }.due_when_still());
    }

    fn do_due(&mut self, due: Due) {
        match due {
            Due::Nothing => {}
            Due::New => self.collect_new(),
            Due::All => self.collect(),
        }
    }

    /// Marks what is in use: everything, or what is new.
    fn trace(&mut self, all: bool, t: &mut Tracer<'static>) {
        // SAFETY: as in `collect_all`.
        let cx: &Ctx<'static> = unsafe { self.ctx.as_ref() };
        if !all {
            cx.pools.trace_old(t);
        }
        cx.trace_roots(t, all);
        t.drain();
        loop {
            let mut more = cx.trace_host(t);
            for m in t.weak.clone() {
                more |= m.trace_weak(t);
            }
            t.drain();
            if !more {
                break;
            }
        }
        for m in &t.weak {
            m.sweep_weak(cx);
        }
    }

    /// Frees what has no mark: of everything, or of what is new.
    fn sweep(&mut self, all: bool, keep: usize) {
        // SAFETY: as in `collect_all`.
        let cx: &Ctx<'static> = unsafe { self.ctx.as_ref() };
        let keep = &Cell::new(keep);
        cx.sweep_host();
        if all {
            cx.sweep_shapes();
            cx.pools.shapes.sweep(true, keep);
        }
        cx.pools.objs.sweep(all, keep);
        cx.pools.strs.sweep(all, keep);
        cx.pools.bigs.sweep(all, keep);
        cx.pools.cells.sweep(all, keep);
        cx.collected(all);
    }
}

/// What `Ctx::due` finds worth doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Due {
    Nothing,
    New,
    All,
}

/// A realm no document has opened yet, on its way to another thread.
pub struct Unopened(Vm);

// SAFETY: a realm owns all that it refers to, and what it counts references to
// (`Rc`) is only held by its own values. It is tied to no thread: the limit of
// the stack is taken anew by each `enter`, and `new` takes the realm whole, so
// nothing of it is in use on the thread that made it. The renderer's side,
// which is tied to one, comes with the document.
unsafe impl Send for Unopened {}

impl Unopened {
    pub fn new(vm: Vm) -> Self {
        #[cfg(feature = "dom")]
        // SAFETY: as in `enter`.
        assert!(unsafe { vm.ctx.as_ref() }.dom.get().is_none());
        Unopened(vm)
    }

    pub fn take(self) -> Vm {
        self.0
    }
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        // SAFETY: made by `Box::leak` in `new`, dropped once.
        drop(unsafe { Box::from_raw(self.ctx.as_ptr()) });
    }
}

/// The lowest address calls may take the stack of this thread to, so that
/// endless recursion throws instead of ending the process.
pub(crate) fn stack_floor() -> usize {
    thread_local!(static FLOOR: usize = {
        // Miri has no such function of the system.
        let bounds = if cfg!(miri) { None } else { stack_bounds() };
        match bounds {
            // Kept for what runs below the last check: the error that is
            // thrown, built-ins and the host.
            Some((low, size)) => low + (size / 4).min(256 * 1024),
            None => 0,
        }
    });
    FLOOR.with(|f| *f)
}

/// The few things asked of the system, declared here: the runtime is built
/// with the app, and every crate it needs has to travel with the compiler.
#[cfg(unix)]
mod sys {
    /// Larger than `pthread_attr_t` of any system.
    #[repr(C, align(16))]
    pub struct Attr(pub [u8; 256]);

    /// `struct tm` of 64-bit glibc, musl and Darwin.
    #[repr(C)]
    pub struct Tm {
        pub fields: [i32; 9],
        pub gmtoff: std::ffi::c_long,
        pub zone: *const u8,
    }

    unsafe extern "C" {
        /// `pthread_t` is a long or a pointer; both fit.
        pub fn pthread_self() -> usize;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        pub fn pthread_getattr_np(thread: usize, attr: *mut Attr) -> i32;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        pub fn pthread_attr_getstack(
            attr: *const Attr,
            low: *mut *mut u8,
            size: *mut usize,
        ) -> i32;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        pub fn pthread_attr_destroy(attr: *mut Attr) -> i32;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        pub fn pthread_get_stackaddr_np(thread: usize) -> *mut u8;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        pub fn pthread_get_stacksize_np(thread: usize) -> usize;
        pub fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
}

/// The lowest address of the stack of this thread and its size.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn stack_bounds() -> Option<(usize, usize)> {
    // SAFETY: the attributes have room to spare and are filled by the first
    // call before they are read, the out parameters are live locals and the
    // attributes are destroyed once.
    unsafe {
        let mut attr = sys::Attr([0; 256]);
        if sys::pthread_getattr_np(sys::pthread_self(), &mut attr) != 0 {
            return None;
        }
        let (mut low, mut size) = (std::ptr::null_mut(), 0);
        let ok = sys::pthread_attr_getstack(&attr, &mut low, &mut size) == 0;
        sys::pthread_attr_destroy(&mut attr);
        ok.then_some((low.addr(), size))
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn stack_bounds() -> Option<(usize, usize)> {
    // SAFETY: both only read what the running thread has.
    let (top, size) = unsafe {
        let me = sys::pthread_self();
        (
            sys::pthread_get_stackaddr_np(me),
            sys::pthread_get_stacksize_np(me),
        )
    };
    Some((top.addr().checked_sub(size)?, size))
}

#[cfg(windows)]
fn stack_bounds() -> Option<(usize, usize)> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
    }
    let (mut low, mut high) = (0, 0);
    // SAFETY: two live locals to write to.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    Some((low, high.checked_sub(low)?))
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios"
)))]
fn stack_bounds() -> Option<(usize, usize)> {
    None
}

/// Seconds the zone of the machine is ahead of UTC, `t` seconds after 1970.
#[cfg(all(unix, target_pointer_width = "64"))]
pub(crate) fn local_offset_seconds(t: i64) -> i32 {
    let mut tm = sys::Tm {
        fields: [0; 9],
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: a time and a result of the layouts the function reads and writes
    // on 64-bit systems, the only ones apps are built for.
    if unsafe { sys::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    tm.gmtoff as i32
}

#[cfg(windows)]
pub(crate) fn local_offset_seconds(t: i64) -> i32 {
    /// `SYSTEMTIME`: year, month, day of week, day, hour, minute, second, ms.
    type Time = [u16; 8];
    /// Seconds from 1601, which a `FILETIME` counts from, to 1970.
    const EPOCH: i64 = 11_644_473_600;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(file: *const u64, system: *mut Time) -> i32;
        fn SystemTimeToFileTime(system: *const Time, file: *mut u64) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            zone: *const u8,
            utc: *const Time,
            local: *mut Time,
        ) -> i32;
    }
    // Times before 1601 get the zone as it was then.
    let t = t.clamp(-EPOCH, 253_000_000_000);
    let file = ((t + EPOCH) as u64) * 10_000_000;
    let (mut utc, mut local, mut back) = (Time::default(), Time::default(), 0u64);
    // SAFETY: live locals of the layouts the functions read and write; no
    // zone means the one of the machine.
    let ok = unsafe {
        FileTimeToSystemTime(&file, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
            && SystemTimeToFileTime(&local, &mut back) != 0
    };
    if !ok {
        return 0;
    }
    (back as i64 / 10_000_000 - EPOCH - t) as i32
}

#[cfg(not(any(all(unix, target_pointer_width = "64"), windows)))]
pub(crate) fn local_offset_seconds(_: i64) -> i32 {
    0
}

#[derive(Default)]
pub struct Pools<'g> {
    pub objs: Objs<'g>,
    pub strs: Pool<JsStr>,
    pub bigs: Pool<crate::bigint::JsBig>,
    pub cells: Pool<VarCell<'g>>,
    pub shapes: Pool<Shape<'g>>,
    /// Never swept.
    pub modules: Pool<crate::rt::Module<'g>>,
}

impl<'g> Pools<'g> {
    /// What the values take, without texts and lists that have memory of their
    /// own.
    pub(crate) fn bytes(&self) -> usize {
        self.objs.bytes() + self.strs.bytes() + self.bigs.bytes() + self.cells.bytes()
    }

    /// Makes everything new again, before all of it is looked at.
    fn forget_marks(&self) {
        self.objs.each(|o| o.slots.mark.set(NEW));
        self.objs.quiet.iter().for_each(|p| {
            p.parts.borrow().iter().for_each(|part| part.chunk.head().written.set(false));
        });
        self.strs.each(|s| s.mark.set(NEW));
        self.bigs.each(|b| b.mark.set(NEW));
        self.cells.each(|c| c.mark.set(NEW));
        self.shapes.each(|s| s.mark.set(NEW));
    }

    /// Looks at everything old that may refer to something new. Variables are
    /// small and next to each other: all of them, as writes to them are in
    /// compiled code. No shape is freed before everything is collected, so the
    /// prototypes of all new ones stay.
    fn trace_old(&self, t: &mut Tracer<'g>) {
        self.objs.trace_old(t);
        self.cells.each_of(
            |_| true,
            |c| {
                if c.mark.get() != NEW {
                    t.value(c.v.get());
                }
            },
        );
        self.shapes.each_of(|part| part.touched, |s| t.shape(s));
    }
}

/// A value cannot leave the `enter` it was made in:
///
/// ```compile_fail
/// let mut vm = krate_js_rt::Vm::new();
/// let kept = vm.enter(|cx| cx.str("out"));
/// ```
///
/// nor be stored outside:
///
/// ```compile_fail
/// let mut vm = krate_js_rt::Vm::new();
/// let mut kept = None;
/// vm.enter(|cx| kept = Some(cx.str("out")));
/// ```
#[allow(dead_code)]
struct Escapes;
