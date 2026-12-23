//! Memory for the library of an app's scripts.
//!
//! What the runtime asks memory for is small and short lived, texts and lists
//! above all, and a collection gives thousands of them back at once. An
//! allocator for everybody keeps only a few of those at hand and searches for
//! the rest. Here a block of a size goes to a list of its size in its thread,
//! and the next one of that size comes from there: a few instructions each.
//!
//! Large blocks are the system's. Blocks of a size never become blocks of
//! another and their memory is not given back, so a page keeps what it used
//! at its height, as it does with the pools of `heap`.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::null_mut;

/// Sizes go up in steps of this, which is also how blocks are aligned.
const STEP: usize = 16;
const CLASSES: usize = 32;
const LARGEST: usize = STEP * CLASSES;
/// What is taken from the system at a time.
const CHUNK: usize = 64 * 1024;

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
            self.next.set(chunk);
            self.left.set(CHUNK);
        }
        let p = self.next.get();
        self.left.set(self.left.get() - size);
        // SAFETY: `size` bytes are left at `next`, so this is in the chunk or
        // at its end.
        self.next.set(unsafe { p.add(size) });
        p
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
