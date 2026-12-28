//! Memory for the library of an app's scripts.
//!
//! What the runtime asks memory for is small and short lived, texts and lists
//! above all, and a collection gives thousands of them back at once. An
//! allocator for everybody keeps only a few of those at hand and searches for
//! the rest. Here a block of a size goes to a list of its size in its thread,
//! and the next one of that size comes from there: a few instructions each.
//!
//! Large blocks are the system's. Blocks of a size never become blocks of
//! another. Their memory stays with the library until [`give_back`] finds
//! chunks nobody uses anything of, when a page came to rest or is left.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering::*};

/// Sizes go up in steps of this, which is also how blocks are aligned.
const STEP: usize = 16;
const CLASSES: usize = 32;
/// What is taken from the system at a time.
const CHUNK: usize = 64 * 1024;
/// The start of a chunk is the address of the one taken before it.
const HEAD: usize = STEP;
/// The newest chunk of all threads.
static CHUNKS: AtomicPtr<u8> = AtomicPtr::new(null_mut());

/// Puts chunks on the list of all, `last` being the end of those that hang on
/// `first`.
///
/// # Safety
/// They are chunks on no list, and nobody else has them.
unsafe fn keep(first: *mut u8, last: *mut u8) {
    let mut before = CHUNKS.load(Relaxed);
    loop {
        // SAFETY: as the caller says; the head of a chunk is no block.
        unsafe { last.cast::<*mut u8>().write(before) };
        match CHUNKS.compare_exchange_weak(before, first, Release, Relaxed) {
            Ok(_) => return,
            Err(now) => before = now,
        }
    }
}

/// A block nobody uses has the address of the next one in its first word.
struct Lists {
    free: [Cell<*mut u8>; CLASSES],
    /// The part of the newest chunk that was never used.
    next: Cell<*mut u8>,
    left: Cell<usize>,
}

thread_local! {
    // Without a destructor, so it can be used until the thread is gone; what
    // is in the lists then is lost.
    static LISTS: Lists = const {
        Lists {
            free: [const { Cell::new(null_mut()) }; CLASSES],
            next: Cell::new(null_mut()),
            left: Cell::new(0),
        }
    };
}

/// The allocator `logic_library!` gives a library.
pub struct Small;

#[inline(always)]
fn class(layout: Layout) -> Option<usize> {
    // An empty layout is not allowed, and would be class -1.
    let i = layout.size().wrapping_sub(1) / STEP;
    (i < CLASSES && layout.align() <= STEP).then_some(i)
}

impl Lists {
    #[cold]
    #[inline(never)]
    fn fresh(&self, i: usize) -> *mut u8 {
        let size = (i + 1) * STEP;
        if self.left.get() < size {
            // What is left of the old chunk is a block of a smaller size.
            let left = self.left.replace(0);
            if left >= STEP {
                let rest = &self.free[left / STEP - 1];
                // SAFETY: `left` bytes at `next` were never handed out; they
                // are aligned, as every size is a multiple of STEP.
                unsafe { self.next.get().cast::<*mut u8>().write(rest.get()) };
                rest.set(self.next.get());
            }
            // SAFETY: not empty, and the alignment is a power of two.
            let chunk = unsafe { System.alloc(Layout::from_size_align_unchecked(CHUNK, STEP)) };
            if chunk.is_null() {
                return chunk;
            }
            // SAFETY: just taken, and larger than its head.
            unsafe {
                keep(chunk, chunk);
                self.next.set(chunk.add(HEAD));
            }
            self.left.set(CHUNK - HEAD);
        }
        let p = self.next.get();
        self.left.set(self.left.get() - size);
        // SAFETY: `size` bytes are left at `next`, so this is in the chunk or
        // at its end.
        self.next.set(unsafe { p.add(size) });
        p
    }

    /// Calls `f` with each free block and its size; it stays on its list when
    /// `f` says so.
    fn sift(&self, mut f: impl FnMut(*mut u8, usize) -> bool) {
        for (i, list) in self.free.iter().enumerate() {
            let (mut kept, mut at) = (null_mut::<u8>(), list.get());
            let mut first = null_mut();
            while !at.is_null() {
                // SAFETY: a block on a list holds the address of the next.
                let next = unsafe { at.cast::<*mut u8>().read() };
                if f(at, (i + 1) * STEP) {
                    if kept.is_null() {
                        first = at;
                    } else {
                        // SAFETY: a free block of this thread.
                        unsafe { kept.cast::<*mut u8>().write(at) };
                    }
                    kept = at;
                }
                at = next;
            }
            if !kept.is_null() {
                // SAFETY: as above.
                unsafe { kept.cast::<*mut u8>().write(null_mut()) };
            }
            list.set(first);
        }
    }
}

/// A chunk while [`give_back`] looks at it, and how much of it is free.
struct Seen {
    chunk: *mut u8,
    free: usize,
}

/// The chunk that has an address.
fn chunk_of(all: &[Seen], p: *mut u8) -> Option<usize> {
    let i = all.partition_point(|s| s.chunk.addr() <= p.addr());
    let i = i.checked_sub(1)?;
    (p.addr() - all[i].chunk.addr() < CHUNK).then_some(i)
}

/// Gives the chunks back to the system of which all is free and on the lists of
/// this thread, whichever took them. The bytes given back. It looks at every
/// free block, so it is for a moment when nobody waits.
pub fn give_back() -> usize {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Acquire) {
        return 0;
    }
    // Other threads may put new chunks on the list meanwhile. Those are in use.
    let first = CHUNKS.swap(null_mut(), Acquire);
    let some = |chunk: *mut u8| (!chunk.is_null()).then_some(chunk);
    let after = |chunk: &*mut u8| {
        // SAFETY: a chunk taken off the list just now, and its head.
        some(unsafe { chunk.cast::<*mut u8>().read() })
    };
    let chain = || std::iter::successors(some(first), after);
    let count = chain().count();
    let mut given = 0;
    if let Ok(layout) = Layout::array::<Seen>(count)
        && count > 0
    {
        // SAFETY: not empty.
        let table = unsafe { System.alloc(layout) }.cast::<Seen>();
        if table.is_null() {
            let last = chain().last().unwrap_or(first);
            // SAFETY: the whole list as it was.
            unsafe { keep(first, last) };
        } else {
            for (i, chunk) in chain().enumerate() {
                // SAFETY: the table has room for `count`.
                unsafe { table.add(i).write(Seen { chunk, free: 0 }) };
            }
            // SAFETY: all of them were written.
            let all = unsafe { std::slice::from_raw_parts_mut(table, count) };
            given = LISTS.with(|l| l.give_back(all));
            // SAFETY: from the system, with this layout.
            unsafe { System.dealloc(table.cast(), layout) };
        }
    }
    BUSY.store(false, Release);
    given
}

impl Lists {
    /// `all` are chunks on no list. They go back to it or to the system.
    fn give_back(&self, all: &mut [Seen]) -> usize {
        all.sort_unstable_by_key(|s| s.chunk.addr());
        self.sift(|p, size| {
            if let Some(i) = chunk_of(all, p) {
                all[i].free += size;
            }
            true
        });
        // The newest one of this thread, which was not cut up to its end.
        let (next, left) = (self.next.get(), self.left.get());
        let newest = (left > 0).then(|| chunk_of(all, next)).flatten();
        if let Some(i) = newest {
            all[i].free += left;
        }
        let empty = |s: &Seen| s.free == CHUNK - HEAD;
        if all.iter().any(empty) {
            self.sift(|p, _| !chunk_of(all, p).is_some_and(|i| empty(&all[i])));
        }
        if newest.is_some_and(|i| empty(&all[i])) {
            self.next.set(null_mut());
            self.left.set(0);
        }
        let mut given = 0;
        for s in all.iter() {
            // SAFETY: no list has a block of an empty chunk any more, and all
            // its blocks were on them, so nobody uses it. The others go back to
            // the list one by one.
            unsafe {
                if empty(s) {
                    System.dealloc(s.chunk, Layout::from_size_align_unchecked(CHUNK, STEP));
                    given += CHUNK;
                } else {
                    keep(s.chunk, s.chunk);
                }
            }
        }
        given
    }
}

// SAFETY: a block is on one list or in use, never both. Those of one class are
// all as large and as aligned as any layout of the class asks for. A block may
// be freed by another thread than took it: it then belongs to that thread's
// list, which only that thread reads. Nothing here panics or allocates by
// another way.
unsafe impl GlobalAlloc for Small {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(i) = class(layout) else {
            // SAFETY: the caller's layout.
            return unsafe { System.alloc(layout) };
        };
        LISTS.with(|l| {
            let p = l.free[i].get();
            if p.is_null() {
                return l.fresh(i);
            }
            // SAFETY: a block on a list holds the address of the next.
            l.free[i].set(unsafe { p.cast::<*mut u8>().read() });
            p
        })
    }

    #[inline]
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        let Some(i) = class(layout) else {
            // SAFETY: a block of this layout came from the system.
            return unsafe { System.dealloc(p, layout) };
        };
        LISTS.with(|l| {
            // SAFETY: the caller gives the block up, and it has room for an
            // address.
            unsafe { p.cast::<*mut u8>().write(l.free[i].get()) };
            l.free[i].set(p);
        });
    }

    #[inline]
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller keeps `size` and the alignment within the rules.
        let new = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        match (class(layout), class(new)) {
            // SAFETY: both are the system's.
            (None, None) => unsafe { System.realloc(p, layout, size) },
            (Some(a), Some(b)) if a == b => p,
            _ => {
                // SAFETY: two different blocks, copied as far as both go, and
                // the old one is given up as the caller says.
                unsafe {
                    let to = self.alloc(new);
                    if !to.is_null() {
                        p.copy_to_nonoverlapping(to, layout.size().min(size));
                        self.dealloc(p, layout);
                    }
                    to
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    /// A block with its number in every byte.
    struct Block(*mut u8, Layout, u8);
    // SAFETY: the block belongs to whoever has this.
    unsafe impl Send for Block {}

    impl Block {
        fn new(l: Layout, n: u8) -> Self {
            // SAFETY: not empty; the bytes written are those asked for.
            unsafe {
                let p = Small.alloc(l);
                assert!(!p.is_null() && p.addr() % l.align() == 0);
                p.write_bytes(n, l.size());
                Block(p, l, n)
            }
        }
        fn whole(&self, upto: usize) -> bool {
            // SAFETY: written above and still ours.
            let all = unsafe { std::slice::from_raw_parts(self.0, upto) };
            all.iter().all(|b| *b == self.2)
        }
        fn grow(&mut self, size: usize) {
            let keep = self.1.size().min(size);
            // SAFETY: the block and its layout belong together.
            unsafe {
                self.0 = Small.realloc(self.0, self.1, size);
                self.1 = layout(size, self.1.align());
                assert!(self.whole(keep));
                self.0.write_bytes(self.2, size);
            }
        }
        fn free(self) {
            assert!(self.whole(self.1.size()));
            // SAFETY: as in `grow`, and given up here.
            unsafe { Small.dealloc(self.0, self.1) };
        }
    }

    #[test]
    fn blocks_do_not_overlap() {
        let mut seed = 7u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 8) as usize % n
        };
        let mut live: Vec<Block> = Vec::new();
        let rounds = if cfg!(miri) { 600 } else { 60_000 };
        for i in 0..rounds {
            match next(5) {
                0 | 1 => {
                    let l = layout(1 + next(700), 1 << next(7));
                    live.push(Block::new(l, i as u8));
                }
                2 if !live.is_empty() => {
                    let at = next(live.len());
                    live[at].grow(1 + next(700));
                }
                _ if !live.is_empty() => {
                    let at = next(live.len());
                    live.swap_remove(at).free();
                }
                _ => {}
            }
        }
        live.into_iter().for_each(Block::free);
    }

    #[test]
    fn a_block_comes_back_for_its_size() {
        let a = Block::new(layout(40, 8), 1);
        let at = a.0;
        a.free();
        let b = Block::new(layout(33, 1), 2);
        assert_eq!(b.0, at);
        // Growing inside of its size does not move it.
        let mut b = b;
        b.grow(48);
        assert_eq!(b.0, at);
        b.free();
    }

    /// Whatever other tests do meanwhile: only blocks of this thread count.
    #[test]
    fn chunks_nobody_uses_go_back() {
        let n = if cfg!(miri) { 3000 } else { 40_000 };
        let sizes = [16, 40, 128, 500];
        let make = move |from: usize| -> Vec<Block> {
            (from..from + n)
                .map(|i| Block::new(layout(sizes[i % 4], 8), i as u8))
                .collect()
        };
        // Some are made by another thread, as the first realm of an app is.
        let theirs = std::thread::spawn(move || make(0)).join().unwrap();
        let mut all = theirs;
        all.extend(make(1));
        let used: usize = all.iter().map(|b| b.1.size()).sum();
        let kept: Vec<Block> = {
            // One block here and there holds its chunk.
            let (keep, free): (Vec<_>, Vec<_>) =
                all.into_iter().enumerate().partition(|(i, _)| i % n == 7);
            free.into_iter().for_each(|b| b.1.free());
            keep.into_iter().map(|b| b.1).collect()
        };
        let given = give_back();
        assert!(given > used / 2, "{given} of {used}");
        assert!(kept.iter().all(|b| b.whole(b.1.size())));
        // What is left is whole: new blocks do not touch the kept ones.
        let again = make(2);
        assert!(kept.iter().all(|b| b.whole(b.1.size())));
        again.into_iter().chain(kept).for_each(Block::free);
        assert!(give_back() > used / 4);
        Block::new(layout(24, 8), 9).free();
    }

    #[test]
    fn blocks_go_between_threads() {
        let made: Vec<Block> = (0..50).map(|n| Block::new(layout(64, 8), n)).collect();
        let more = std::thread::spawn(move || {
            made.into_iter().for_each(Block::free);
            (0..100).map(|n| Block::new(layout(64, 8), n)).collect::<Vec<_>>()
        });
        more.join().unwrap().into_iter().for_each(Block::free);
        let last: Vec<Block> = (0..150).map(|n| Block::new(layout(64, 8), n)).collect();
        last.into_iter().for_each(Block::free);
    }
}
