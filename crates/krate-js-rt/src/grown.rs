//! Texts that are built piece by piece.
//!
//! `html += piece` makes a new string each time. When every one is a copy, a
//! page of text costs the square of its length. A text that was added to
//! before gets a buffer with room behind it, and adding to the longest one
//! that uses the buffer writes into that room. The shorter ones share the
//! start, which nobody ever changes.
#![allow(unsafe_code)]

use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;

/// A short text of ASCII, where a pointer to it would be.
#[derive(Clone, Copy)]
pub struct Short {
    len: u8,
    bytes: [u8; Short::MOST],
}

impl Short {
    pub const MOST: usize = 22;

    pub const EMPTY: Short = Short {
        len: 0,
        bytes: [0; Short::MOST],
    };

    #[inline]
    pub fn new(s: &str) -> Option<Short> {
        let mut t = Short::EMPTY;
        t.push(s).then_some(t)
    }

    /// Adds `s`, when it has room.
    #[inline]
    pub fn push(&mut self, s: &str) -> bool {
        let (at, s) = (self.len as usize, s.as_bytes());
        let Some(to) = self.bytes.get_mut(at..at + s.len()) else {
            return false;
        };
        // Two pieces that may cover each other, instead of a call that looks
        // at the length again.
        if let (Some(a), Some(b)) = (s.first_chunk::<8>(), s.last_chunk::<8>()) {
            if let Some(m) = s.get(8..16) {
                to[8..16].copy_from_slice(m);
            }
            to[..8].copy_from_slice(a);
            let from = to.len() - 8;
            to[from..].copy_from_slice(b);
        } else {
            for (to, b) in to.iter_mut().zip(s) {
                *to = *b;
            }
        }
        self.len += s.len() as u8;
        true
    }

    #[inline(always)]
    pub fn all(&self) -> &str {
        // SAFETY: only `push` changes the fields. It keeps `len` within the
        // array and puts whole texts one behind the other, so the first `len`
        // bytes are UTF-8.
        unsafe { str::from_utf8_unchecked(self.bytes.get_unchecked(..self.len as usize)) }
    }
}

struct Head {
    /// How many texts use the buffer.
    users: Cell<usize>,
    /// How many units are written, which is where the longest text ends.
    used: Cell<usize>,
    room: usize,
}

/// The first `len` units of a shared buffer. `T` is `u8` or `u16`.
pub struct Grown<T: Copy> {
    head: NonNull<Head>,
    len: usize,
    _of: PhantomData<T>,
}

impl<T: Copy> Grown<T> {
    fn layout(room: usize) -> Layout {
        const { assert!(align_of::<T>() <= align_of::<Head>()) };
        let layout = Layout::array::<T>(room).and_then(|l| Layout::new::<Head>().extend(l));
        match layout {
            Ok((layout, at)) if at == size_of::<Head>() => layout,
            _ => panic!("text too long"),
        }
    }

    fn head(&self) -> &Head {
        // SAFETY: the buffer lives as long as it has users, and this is one.
        // Its fields only change through cells, on this thread: the pointer
        // makes the type neither `Send` nor `Sync`.
        unsafe { self.head.as_ref() }
    }

    fn units(&self) -> *mut T {
        // SAFETY: the units start behind the head, see `layout`.
        unsafe { self.head.as_ptr().add(1).cast() }
    }

    fn with_room(room: usize) -> Self {
        let layout = Self::layout(room);
        // SAFETY: the layout has the head, so it is not empty; the head is
        // written before anybody reads it.
        unsafe {
            let Some(head) = NonNull::new(alloc(layout).cast::<Head>()) else {
                handle_alloc_error(layout)
            };
            head.write(Head {
                users: Cell::new(1),
                used: Cell::new(0),
                room,
            });
            Grown {
                head,
                len: 0,
                _of: PhantomData,
            }
        }
    }

    /// Writes behind what is there. This is the longest text of the buffer and
    /// there is room.
    fn push(&mut self, more: &[T]) {
        let head = self.head();
        assert!(self.len == head.used.get() && more.len() <= head.room - self.len);
        // SAFETY: the units from `used` on are inside of the buffer and no
        // text reaches there, so nobody has a reference to them, `more`
        // included, also when it is a part of this buffer.
        unsafe {
            self.units()
                .add(self.len)
                .copy_from_nonoverlapping(more.as_ptr(), more.len());
        }
        head.used.set(self.len + more.len());
        self.len += more.len();
    }

    /// `start` and `more` in a new buffer.
    pub fn new(start: &[T], more: &[T]) -> Self {
        let mut all = Self::with_room((start.len() + more.len()) * 2);
        all.push(start);
        all.push(more);
        all
    }

    /// This text and `more`.
    pub fn and(&self, more: &[T]) -> Self {
        let head = self.head();
        if self.len != head.used.get() || more.len() > head.room - self.len {
            return Self::new(self.all(), more);
        }
        head.users.set(head.users.get() + 1);
        let mut longer = Grown {
            head: self.head,
            len: self.len,
            _of: PhantomData,
        };
        longer.push(more);
        longer
    }

    pub fn all(&self) -> &[T] {
        // SAFETY: these were written by `push` and nothing writes them again.
        unsafe { std::slice::from_raw_parts(self.units(), self.len) }
    }
}

impl<T: Copy> Drop for Grown<T> {
    fn drop(&mut self) {
        let head = self.head();
        let left = head.users.get() - 1;
        head.users.set(left);
        if left == 0 {
            let layout = Self::layout(head.room);
            // SAFETY: made with this layout, and this was the last user.
            unsafe { dealloc(self.head.as_ptr().cast(), layout) };
        }
    }
}

/// A `Grown<u8>` that is only ASCII.
pub struct GrownStr(Grown<u8>);

impl GrownStr {
    pub fn new(start: &str, more: &str) -> Self {
        assert!(start.is_ascii() && more.is_ascii());
        GrownStr(Grown::new(start.as_bytes(), more.as_bytes()))
    }
    pub fn and(&self, more: &str) -> Self {
        assert!(more.is_ascii());
        GrownStr(self.0.and(more.as_bytes()))
    }
    #[inline]
    pub fn all(&self) -> &str {
        // SAFETY: both ways to make one check that it is ASCII.
        unsafe { std::str::from_utf8_unchecked(self.0.all()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_texts_hold_what_was_pushed() {
        let all = "abcdefghijklmnopqrstuvwxyz";
        for n in 0..=all.len() {
            for m in 0..=all.len() - n {
                let mut t = Short::EMPTY;
                let fits = t.push(&all[..n]) && t.push(&all[n..n + m]);
                assert_eq!(fits, n + m <= Short::MOST, "{n} {m}");
                if fits {
                    assert_eq!(t.all(), &all[..n + m]);
                }
            }
        }
        assert!(Short::new(all).is_none());
        assert_eq!(size_of::<crate::value::Text>(), 24);
    }

    #[test]
    fn texts_share_a_start_and_stay_what_they_were() {
        let a = GrownStr::new("abc", "def");
        let b = a.and("1");
        let start = a.all().as_ptr();
        // `b` is the longest: it goes on in place, `a` cannot.
        let c = b.and("23");
        let d = a.and("xyz");
        assert_eq!(c.all().as_ptr(), start);
        assert_ne!(d.all().as_ptr(), start);
        assert_eq!([a.all(), b.all(), c.all(), d.all()], ["abcdef", "abcdef1", "abcdef123", "abcdefxyz"]);
        drop(b);
        drop(a);
        assert_eq!(c.all(), "abcdef123");
        // Added to itself, with and without room.
        let e = c.and(&c.all()[..3]);
        assert_eq!(e.all(), "abcdef123abc");
        let f = e.and(e.all());
        assert_eq!(f.all(), "abcdef123abcabcdef123abc");
    }

    #[test]
    fn a_long_text_moves_a_few_times_only() {
        let mut s: Grown<u16> = Grown::new(&[1], &[2]);
        let mut moves = 0;
        for i in 0..2000u16 {
            let next = s.and(&[i, i]);
            moves += usize::from(next.all().as_ptr() != s.all().as_ptr());
            s = next;
        }
        assert_eq!(s.all().len(), 4002);
        assert!(s.all()[2..].chunks(2).enumerate().all(|(i, c)| c == [i as u16; 2]));
        assert!(moves < 16, "{moves}");
    }
}
