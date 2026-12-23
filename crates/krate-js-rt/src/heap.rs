//! The heap: marked and swept between tasks, never while compiled code runs.
//!
//! Compiled code only sees values with the lifetime `'g` of one `Vm::enter`,
//! which no value can leave. Collection needs the `Vm` exclusively, so it runs
//! when no Rust frame holds a value, and needs no list of the frames' values.
//! That makes values `Copy` references without counts, barriers or handles.
//! All `unsafe` of the crate is in this file.
#![allow(unsafe_code)]

use crate::object::{Obj, Shape};
use crate::rt::Ctx;
use crate::value::{JsStr, V, VarCell};
use std::cell::{Cell, RefCell, UnsafeCell};
use std::mem::MaybeUninit;
use std::ptr::NonNull;

/// Something the heap owns.
pub trait Trace<'g> {
    fn mark(&self) -> &Cell<bool>;
    fn trace(&self, t: &mut Tracer<'g>);
}

const CHUNK: usize = 256;
/// Free chunks a pool keeps for the next task.
const SPARE: usize = 48;

struct Slot<T> {
    live: Cell<bool>,
    value: UnsafeCell<MaybeUninit<T>>,
}

/// All objects of one type, in chunks that never move.
pub struct Pool<T> {
    chunks: RefCell<Vec<Box<[Slot<T>]>>>,
    free: RefCell<Vec<NonNull<Slot<T>>>>,
    live: Cell<usize>,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Pool {
            chunks: RefCell::default(),
            free: RefCell::default(),
            live: Cell::new(0),
        }
    }
}

impl<T> Pool<T> {
    /// Gives `value` to the heap. `'g` is the lifetime of the `enter` that
    /// runs, which `Ctx<'g>` is only reachable in.
    pub(crate) fn alloc<'g>(&self, value: T) -> &'g T
    where
        T: 'g,
    {
        let slot = self.free.borrow_mut().pop();
        let slot = slot.unwrap_or_else(|| self.grow());
        self.live.set(self.live.get() + 1);
        // SAFETY: slots in `free` are in a chunk of this pool, which lives as
        // long as it, and hold no value, so nothing refers to the inside of
        // this one. After the write it is only freed by `sweep` or `drop`,
        // both with the `Vm` borrowed exclusively, when nothing with the
        // lifetime `'g` of an `enter` exists outside the heap.
        unsafe {
            let slot = slot.as_ref();
            slot.live.set(true);
            (*slot.value.get()).write(value)
        }
    }

    #[cold]
    fn grow(&self) -> NonNull<Slot<T>> {
        let chunk: Box<[Slot<T>]> = (0..CHUNK)
            .map(|_| Slot {
                live: Cell::new(false),
                value: UnsafeCell::new(MaybeUninit::uninit()),
            })
            .collect();
        let mut free = self.free.borrow_mut();
        free.extend(chunk.iter().rev().map(NonNull::from));
        self.chunks.borrow_mut().push(chunk);
        match free.pop() {
            Some(s) => s,
            None => unreachable!("a chunk has slots"),
        }
    }

    pub fn len(&self) -> usize {
        self.live.get()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn each(&self, f: impl Fn(&T)) {
        for s in self
            .chunks
            .borrow()
            .iter()
            .flat_map(|c| c.iter())
            .filter(|s| s.live.get())
        {
            // SAFETY: a live slot holds a value.
            f(unsafe { (*s.value.get()).assume_init_ref() });
        }
    }

    /// Frees the values without a mark, and chunks that are all free when
    /// there are many.
    fn sweep<'g>(&self)
    where
        T: Trace<'g>,
    {
        let mut free = self.free.borrow_mut();
        free.clear();
        let mut live = 0;
        let mut spare = 0;
        self.chunks.borrow_mut().retain(|c| {
            let before = free.len();
            for s in c.iter().rev() {
                if s.live.get() {
                    // SAFETY: a live slot holds a value.
                    if unsafe { (*s.value.get()).assume_init_ref() }
                        .mark()
                        .replace(false)
                    {
                        live += 1;
                        continue;
                    }
                    s.live.set(false);
                    // SAFETY: not marked, so no root reaches it, and see
                    // `alloc`. Destructors of heap types never follow their
                    // references to other heap objects.
                    unsafe { (*s.value.get()).assume_init_drop() };
                }
                free.push(NonNull::from(s));
            }
            if free.len() - before < CHUNK {
                return true;
            }
            spare += 1;
            if spare > SPARE {
                free.truncate(before);
                return false;
            }
            true
        });
        self.live.set(live);
    }
}

impl<T> Drop for Pool<T> {
    fn drop(&mut self) {
        for s in self.chunks.get_mut().iter_mut().flat_map(|c| c.iter_mut()) {
            if s.live.get() {
                // SAFETY: as in `sweep`.
                unsafe { s.value.get_mut().assume_init_drop() };
            }
        }
    }
}

/// The marking in progress.
#[derive(Default)]
pub struct Tracer<'g> {
    gray: Vec<&'g Obj<'g>>,
    /// Weak maps met, whose entries wait until their keys are known alive.
    pub weak: Vec<&'g Obj<'g>>,
}

impl<'g> Tracer<'g> {
    pub fn value(&mut self, v: V<'g>) {
        match v {
            V::Obj(o) => self.obj(o),
            V::Str(s) => s.mark.set(true),
            V::Cell(c) => self.cell(c),
            _ => {}
        }
    }

    pub fn str(&mut self, s: &'g JsStr) {
        s.mark.set(true);
    }

    pub fn cell(&mut self, c: &'g VarCell<'g>) {
        if !c.mark.replace(true) {
            // Chains of cells go through objects, so this is not deep.
            self.value(c.v.get());
        }
    }

    pub fn obj(&mut self, o: &'g Obj<'g>) {
        if !o.mark.replace(true) {
            self.gray.push(o);
        }
    }

    pub fn shape(&mut self, s: &'g Shape<'g>) {
        let mut s = s;
        while !s.mark.replace(true) {
            if let Some(p) = s.proto {
                self.obj(p);
            }
            match s.parent {
                Some(p) => s = p,
                None => break,
            }
        }
    }

    pub fn drain(&mut self) {
        while let Some(o) = self.gray.pop() {
            if matches!(o.kind, crate::object::Kind::Weak(_)) {
                self.weak.push(o);
            }
            o.trace(self);
        }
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

    /// Frees what no root reaches.
    pub fn collect(&mut self) {
        // SAFETY: as in `enter`. `&mut self` shows that no `enter` runs, so
        // the only references are in the heap and in the roots traced here.
        let cx: &Ctx<'static> = unsafe { self.ctx.as_ref() };
        let mut t = Tracer::default();
        cx.trace_roots(&mut t);
        t.drain();
        loop {
            let mut more = cx.trace_host(&mut t);
            for m in t.weak.clone() {
                more |= m.trace_weak(&mut t);
            }
            t.drain();
            if !more {
                break;
            }
        }
        for m in &t.weak {
            m.sweep_weak();
        }
        cx.sweep_host();
        cx.sweep_shapes();
        cx.pools.objs.sweep();
        cx.pools.strs.sweep();
        cx.pools.cells.sweep();
        cx.pools.shapes.sweep();
        cx.collected();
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

#[derive(Default)]
pub struct Pools<'g> {
    pub objs: Pool<Obj<'g>>,
    pub strs: Pool<JsStr>,
    pub cells: Pool<VarCell<'g>>,
    pub shapes: Pool<Shape<'g>>,
    /// Never swept.
    pub modules: Pool<crate::rt::Module<'g>>,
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
