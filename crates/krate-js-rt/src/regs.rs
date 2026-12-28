//! Values in registers.
//!
//! Rust passes a 16 byte enum by address and returns it through memory. What
//! all compiled code goes through (reads, writes, calls) takes and gives the
//! same 16 bytes as two words, which travel in registers; the functions that
//! are written by hand keep `V` and `R`, and convert at their border.
#![allow(unsafe_code)]

use crate::value::{R, V};
use std::marker::PhantomData;
use std::mem::{MaybeUninit, transmute};

/// A value as an argument.
#[derive(Clone, Copy)]
#[expect(dead_code, reason = "read as a whole")]
pub struct In<'g>(MaybeUninit<u64>, MaybeUninit<u64>, PhantomData<V<'g>>);

/// A value or an exception as a result.
#[derive(Clone, Copy)]
#[expect(dead_code, reason = "read as a whole")]
pub struct Out<'g>(MaybeUninit<u64>, MaybeUninit<u64>, PhantomData<V<'g>>);

impl<'g> In<'g> {
    #[inline(always)]
    pub fn of(v: V<'g>) -> Self {
        // SAFETY: the same size, and words that may be uninitialized take any
        // bytes, also the padding.
        unsafe { transmute::<V<'g>, In<'g>>(v) }
    }
    #[inline(always)]
    pub fn v(self) -> V<'g> {
        // SAFETY: the fields are private and only `of` makes one: the bytes
        // are those of a value with this lifetime.
        unsafe { transmute::<In<'g>, V<'g>>(self) }
    }
}

impl<'g> Out<'g> {
    #[inline(always)]
    pub fn of(r: R<'g>) -> Self {
        // SAFETY: as `In::of`.
        unsafe { transmute::<R<'g>, Out<'g>>(r) }
    }
    #[inline(always)]
    pub fn r(self) -> R<'g> {
        // SAFETY: as `In::v`; only `of` makes one.
        unsafe { transmute::<Out<'g>, R<'g>>(self) }
    }
}

/// The whole part of a number, or anything when that does not fit.
#[inline(always)]
pub fn cut(n: f64) -> i32 {
    // A cast looks at the range first, in several instructions.
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvttsd_si32, _mm_set_sd};
        // SAFETY: SSE2 is a part of x86-64.
        unsafe { _mm_cvttsd_si32(_mm_set_sd(n)) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        n as i32
    }
}

/// The low 32 bits of the whole part, unless that has more than 63.
#[inline(always)]
pub fn low(n: f64) -> Option<i32> {
    // What does not fit, and what is no number, becomes the smallest one.
    #[cfg(target_arch = "x86_64")]
    let i = {
        use std::arch::x86_64::{_mm_cvttsd_si64, _mm_set_sd};
        // SAFETY: SSE2 is a part of x86-64.
        unsafe { _mm_cvttsd_si64(_mm_set_sd(n)) }
    };
    #[cfg(not(target_arch = "x86_64"))]
    let i = {
        // Rust casts NaN to zero. Match the out-of-range path of cvttsd2si.
        if n.is_nan() {
            return None;
        }
        match n as i64 {
            i64::MAX => i64::MIN,
            i => i,
        }
    };
    (i != i64::MIN).then_some(i as i32)
}

/// Where the stack is, about.
#[inline(always)]
pub fn stack() -> usize {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        let at: usize;
        // SAFETY: copies a register.
        unsafe {
            std::arch::asm!("mov {}, rsp", out(reg) at, options(nomem, nostack, preserves_flags));
        }
        at
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    {
        let at: usize;
        // SAFETY: copies a register.
        unsafe {
            std::arch::asm!("mov {}, sp", out(reg) at, options(nomem, nostack, preserves_flags));
        }
        at
    }
    #[cfg(any(miri, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    {
        let here = 0u8;
        std::ptr::from_ref(std::hint::black_box(&here)).addr()
    }
}

/// Runs what `return` and `?` leave, and gives the result in registers.
#[inline(always)]
pub fn out<'g>(f: impl FnOnce() -> R<'g>) -> Out<'g> {
    Out::of(f())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Atom, Thrown};

    #[test]
    fn whole_parts_wrap_around() {
        for (n, low32) in [
            (0.0, Some(0)),
            (-1.9, Some(-1)),
            (2_147_483_648.0, Some(i32::MIN)),
            (4_294_967_301.5, Some(5)),
            (-4_294_967_301.0, Some(-5)),
            (9_007_199_254_740_993.0, Some(0)),
            (9.3e18, None),
            (-9.3e18, None),
            (f64::NAN, None),
            (f64::INFINITY, None),
        ] {
            assert_eq!(low(n), low32, "{n}");
        }
    }

    #[test]
    fn every_kind_of_value_comes_back() {
        let mut vm = crate::Vm::new();
        vm.enter(|cx| {
            let all = [
                V::Undef,
                V::Empty,
                V::Null,
                V::Bool(true),
                V::Bool(false),
                V::Num(-0.0),
                V::Num(1.5),
                V::Num(f64::NAN),
                cx.str("text"),
                V::Sym(Atom(7)),
                V::Obj(cx.object()),
                cx.var(V::Num(3.0)),
            ];
            for v in all {
                let same = |x| match (v, x) {
                    (V::Num(a), V::Num(b)) => a.to_bits() == b.to_bits(),
                    (V::Empty, V::Empty) => true,
                    (V::Cell(a), V::Cell(b)) => std::ptr::eq(a, b),
                    (a, b) => a.strict_eq(b),
                };
                assert!(same(In::of(v).v()));
                assert!(Out::of(Ok(v)).r().is_ok_and(same));
            }
            assert!(Out::of(Err(Thrown)).r().is_err());
        });
    }
}
