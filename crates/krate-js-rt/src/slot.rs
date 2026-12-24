//! A value where it is kept: in objects, arrays, variables and functions.
//!
//! `V` takes 16 bytes, two words that travel in registers. In memory a value
//! takes 8: a number as it is, and everything else as one of the bit patterns
//! that no number needs, those of the negative NaNs. The upper 16 bits say
//! what it is, the lower 48 have the address, name or truth.
#![allow(unsafe_code)]

use crate::bigint::JsBig;
use crate::object::Obj;
use crate::regs::In;
use crate::value::{Atom, JsStr, V, VarCell};
use std::cell::Cell;
use std::marker::PhantomData;
use std::mem::transmute;

/// The upper bits of minus infinity, the last number. `V` numbers the others
/// from 1 to 9, which is added.
const LAST: u64 = 0xfff0;
const NUM: u64 = 0;

const fn upper(tag: u64) -> u64 {
    LAST + tag
}
const fn plain(tag: u64) -> u64 {
    upper(tag) << 48
}
const UNDEF: u64 = 1;
const EMPTY: u64 = 2;
const NULL: u64 = 3;
const BOOL: u64 = 4;
const SYM: u64 = 5;
const STR: u64 = 6;
const BIG: u64 = 7;
const OBJ: u64 = 8;
const CELL: u64 = 9;
/// Kinds, one bit each, of which the truth is known without a look at more.
pub(crate) const PLAIN_TRUTH: u64 =
    1 << UNDEF | 1 << EMPTY | 1 << NULL | 1 << BOOL | 1 << OBJ;

/// The bytes of a `V`, which is `repr(C, u8)`: the tag, and the rest from the
/// second word on.
#[repr(C)]
struct Words(u64, *const ());

/// A place that holds a value. Addresses are kept as numbers: their provenance
/// is exposed when they go in, and taken up again when they come out.
#[repr(transparent)]
pub struct Slot<'g>(Cell<u64>, PhantomData<V<'g>>);

/// `Slot::of`, for compiled code to have it only once.
#[inline(always)]
pub fn to_slot(v: V<'_>) -> Slot<'_> {
    to_slot_in(In::of(v))
}

#[inline(never)]
fn to_slot_in(v: In<'_>) -> Slot<'_> {
    Slot::of(v.v())
}

impl Default for Slot<'_> {
    #[inline(always)]
    fn default() -> Self {
        Slot::UNDEF
    }
}

impl Clone for Slot<'_> {
    #[inline(always)]
    fn clone(&self) -> Self {
        Slot(Cell::new(self.0.get()), PhantomData)
    }
}

impl V<'_> {
    #[inline(always)]
    pub(crate) fn tag(self) -> u64 {
        match self {
            V::Num(_) => NUM,
            V::Undef => UNDEF,
            V::Empty => EMPTY,
            V::Null => NULL,
            V::Bool(_) => BOOL,
            V::Sym(_) => SYM,
            V::Str(_) => STR,
            V::Big(_) => BIG,
            V::Obj(_) => OBJ,
            V::Cell(_) => CELL,
        }
    }
}

/// The address in the lower 48 bits.
#[inline(always)]
fn low(bits: u64) -> *const () {
    std::ptr::with_exposed_provenance((bits << 16 >> 16) as usize)
}

impl<'g> Slot<'g> {
    #[allow(clippy::declare_interior_mutable_const)]
    pub const UNDEF: Self = Slot(Cell::new(plain(UNDEF)), PhantomData);

    #[inline(always)]
    fn pack(v: V<'g>) -> u64 {
        // The pools make sure that addresses have 48 bits.
        #[inline(always)]
        fn at<T>(p: &T) -> u64 {
            std::ptr::from_ref(p).expose_provenance() as u64
        }
        if let V::Num(n) = v {
            let bits = n.to_bits();
            // A negative NaN, which x86 makes: any other says the same.
            let odd = bits >> 48 > LAST;
            return if odd { f64::NAN.to_bits() } else { bits };
        }
        // Three questions rather than a jump by the tag, which processors
        // foresee badly. What is asked first makes the arms of each the same.
        let tag = v.tag();
        let rest = if tag >= STR {
            match v {
                V::Str(s) => at::<JsStr>(s),
                V::Big(b) => at::<JsBig>(b),
                V::Obj(o) => at::<Obj<'g>>(o),
                V::Cell(c) => at::<VarCell<'g>>(c),
                _ => 0,
            }
        } else {
            match v {
                V::Sym(a) => u64::from(a.0),
                V::Bool(b) => u64::from(b),
                _ => 0,
            }
        };
        plain(tag) | rest
    }

    #[inline(always)]
    pub fn of(v: V<'g>) -> Self {
        Slot(Cell::new(Self::pack(v)), PhantomData)
    }

    #[inline(always)]
    pub fn set(&self, v: V<'g>) {
        self.0.set(Self::pack(v));
    }

    /// Takes over what the other one has.
    #[inline(always)]
    pub(crate) fn copy(&self, from: &Slot<'g>) {
        self.0.set(from.0.get());
    }

    #[inline(always)]
    pub fn replace(&self, v: V<'g>) -> V<'g> {
        let old = self.get();
        self.set(v);
        old
    }

    /// The value. Without a jump: what it is used for looks at the tag.
    #[inline(always)]
    pub fn get(&self) -> V<'g> {
        let bits = self.0.get();
        let up = bits >> 48;
        let words = if up <= LAST {
            Words(NUM, std::ptr::without_provenance(bits as usize))
        } else {
            Words(up - LAST, low(bits))
        };
        // SAFETY: the field is private and only `pack` makes one, from a value
        // with this lifetime. So the tag is one of `V`, and the second word is
        // what `V` has behind this tag: all bits of the number, the address as
        // the pointer it was, or a truth or name in its lowest bytes.
        unsafe { transmute::<Words, V<'g>>(words) }
    }

    #[inline(always)]
    fn is(&self, tag: u64) -> bool {
        self.0.get() >> 48 == upper(tag)
    }

    /// The object, when it is one.
    #[inline(always)]
    pub fn obj(&self) -> Option<&'g Obj<'g>> {
        // SAFETY: with this tag `pack` was given a reference to an object.
        self.is(OBJ).then(|| unsafe { &*low(self.0.get()).cast::<Obj<'g>>() })
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.is(EMPTY)
    }

    /// `===` with something that is only equal to itself: neither a number nor
    /// a text or large integer.
    #[inline(always)]
    pub fn same(&self, other: &Slot<'g>) -> bool {
        self.0.get() == other.0.get()
    }

    /// Whether the collector has something to follow or mark.
    #[inline(always)]
    pub fn on_heap(&self) -> bool {
        self.0.get() >> 48 >= upper(STR)
    }
}

/// `Atom` is the lowest four bytes, and a truth the lowest.
const _: () = {
    assert!(cfg!(target_endian = "little") && size_of::<usize>() == 8);
    assert!(size_of::<V<'_>>() == 16 && size_of::<Slot<'_>>() == 8);
    assert!(size_of::<Atom>() == 4);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back() {
        let mut vm = crate::Vm::new();
        vm.enter(|cx| {
            fn same<'g>(a: V<'g>, b: V<'g>) -> bool {
                match (a, b) {
                    (V::Num(a), V::Num(b)) => a.to_bits() == b.to_bits(),
                    (V::Cell(a), V::Cell(b)) => std::ptr::eq(a, b),
                    (V::Empty, V::Empty) | (V::Undef, V::Undef) | (V::Null, V::Null) => true,
                    (V::Undef | V::Null, _) | (_, V::Undef | V::Null) => false,
                    (a, b) => a.strict_eq(b),
                }
            }
            let all = [
                V::Undef,
                V::Empty,
                V::Null,
                V::Bool(true),
                V::Bool(false),
                V::Num(0.0),
                V::Num(-0.0),
                V::Num(-1.5),
                V::Num(f64::MAX),
                V::Num(f64::MIN),
                V::Num(f64::MIN_POSITIVE),
                V::Num(f64::INFINITY),
                V::Num(f64::NEG_INFINITY),
                V::Num(f64::NAN),
                cx.str("text"),
                V::Sym(Atom(u32::MAX)),
                V::Obj(cx.object()),
                cx.var(V::Num(3.0)),
            ];
            let s = Slot::default();
            for (i, v) in all.iter().enumerate() {
                s.set(*v);
                let copy = s.clone();
                for (j, w) in all.iter().enumerate() {
                    assert_eq!(same(s.get(), *w), i == j, "{i} {j}");
                }
                assert!(same(Slot::of(*v).get(), copy.get()));
                assert_eq!(s.obj().is_some(), matches!(v, V::Obj(_)));
                assert_eq!(s.is_empty(), matches!(v, V::Empty));
                assert_eq!(
                    s.on_heap(),
                    matches!(v, V::Obj(_) | V::Str(_) | V::Big(_) | V::Cell(_))
                );
            }
            // Every NaN is one, whatever its bits are.
            for bits in [0xfff8 << 48, u64::MAX, 0xfff6 << 48 | 5, 0x7ff0 << 48 | 1] {
                s.set(V::Num(f64::from_bits(bits)));
                assert!(matches!(s.get(), V::Num(n) if n.is_nan()), "{bits:x}");
            }
        });
    }
}
