//! Values and strings.

use crate::grown::{Grown, GrownStr, Short};
use crate::heap::{Trace, Tracer};
use crate::object::Obj;
use crate::regs::In;
use std::borrow::Cow;
use std::cell::Cell;

/// A name of a property: a string or a symbol, as a number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[repr(transparent)]
pub struct Atom(pub u32);

impl Atom {
    pub const SYMBOL: u32 = 1 << 31;
    /// Names of private members, which no reflection shows.
    pub const PRIVATE: u32 = 1 << 30;
    /// A name first seen as the key of a property while running: it belongs
    /// to its realm and is freed when no object has it.
    pub const DYNAMIC: u32 = 1 << 29;
    pub fn is_symbol(self) -> bool {
        self.0 & Self::SYMBOL != 0
    }
    pub fn is_private(self) -> bool {
        self.0 & Self::PRIVATE != 0
    }
}

/// The layout and the numbers are those `slot.rs` keeps values with.
#[derive(Clone, Copy, Default)]
#[repr(C, u8)]
pub enum V<'g> {
    Num(f64) = 0,
    #[default]
    Undef = 1,
    /// A binding before its declaration ran, and a hole of an array.
    Empty = 2,
    Null = 3,
    Bool(bool) = 4,
    Sym(Atom) = 5,
    Str(&'g JsStr) = 6,
    Big(&'g crate::bigint::JsBig) = 7,
    Obj(&'g Obj<'g>) = 8,
    /// A captured variable, only in the environment of a function.
    Cell(&'g VarCell<'g>) = 9,
}

/// An exception is on its way; `Ctx::exc` has it.
#[derive(Clone, Copy, Debug)]
pub struct Thrown;

pub type R<'g, T = V<'g>> = Result<T, Thrown>;

pub struct VarCell<'g> {
    pub mark: Cell<u8>,
    pub v: Cell<V<'g>>,
}

impl<'g> Trace<'g> for VarCell<'g> {
    fn mark(&self) -> &Cell<u8> {
        &self.mark
    }
    fn trace(&self, t: &mut Tracer<'g>) {
        t.value(self.v.get());
    }
}

pub enum Text {
    /// ASCII of a few characters, as most texts are.
    Short(Short),
    /// Only ASCII, so that a byte is a code unit.
    Ascii(Box<str>),
    Wide(Box<[u16]>),
    /// The same with room for more, of texts that are added to.
    GrownAscii(GrownStr),
    GrownWide(Grown<u16>),
}

/// A text to read.
#[derive(Clone, Copy)]
pub enum View<'t> {
    Ascii(&'t str),
    Wide(&'t [u16]),
}

impl Text {
    #[inline(always)]
    pub fn view(&self) -> View<'_> {
        match self {
            Text::Short(s) => View::Ascii(s.all()),
            Text::Ascii(s) => View::Ascii(s),
            Text::Wide(s) => View::Wide(s),
            Text::GrownAscii(s) => View::Ascii(s.all()),
            Text::GrownWide(s) => View::Wide(s.all()),
        }
    }

    /// A text that is known to be ASCII.
    #[inline]
    pub fn ascii(s: &str) -> Text {
        debug_assert!(s.is_ascii());
        match Short::new(s) {
            Some(s) => Text::Short(s),
            None => Text::Ascii(s.into()),
        }
    }

    /// The same of one that has its memory already.
    pub fn ascii_owned(s: String) -> Text {
        debug_assert!(s.is_ascii());
        match Short::new(&s) {
            Some(s) => Text::Short(s),
            None => Text::Ascii(s.into_boxed_str()),
        }
    }

    /// This text and `more`, with room for the next time.
    pub fn grow(&self, more: &Text) -> Text {
        match (self, more.view()) {
            (Text::GrownAscii(s), View::Ascii(m)) => Text::GrownAscii(s.and(m)),
            (Text::GrownWide(s), View::Wide(m)) => Text::GrownWide(s.and(m)),
            (Text::GrownWide(s), View::Ascii(m)) => {
                let m: Vec<u16> = m.bytes().map(u16::from).collect();
                Text::GrownWide(s.and(&m))
            }
            (s, m) => match (s.view(), m) {
                (View::Ascii(s), View::Ascii(m)) => Text::GrownAscii(GrownStr::new(s, m)),
                (s, m) => Text::GrownWide(Grown::new(&s.units(), &m.units())),
            },
        }
    }
}

impl View<'_> {
    pub fn units(&self) -> Cow<'_, [u16]> {
        match self {
            View::Ascii(s) => Cow::Owned(s.bytes().map(u16::from).collect()),
            View::Wide(s) => Cow::Borrowed(s),
        }
    }
}

pub struct JsStr {
    pub mark: Cell<u8>,
    /// Was made by adding: when something is added to it too, it gets room.
    pub added: Cell<bool>,
    /// The atom of the string, 0 when it is not known to have one.
    pub atom: Cell<u32>,
    pub text: Text,
}

impl<'g> Trace<'g> for JsStr {
    fn mark(&self) -> &Cell<u8> {
        &self.mark
    }
    fn trace(&self, _: &mut Tracer<'g>) {}
}

impl JsStr {
    pub fn new(text: Text) -> Self {
        JsStr {
            mark: Cell::default(),
            added: Cell::new(false),
            atom: Cell::new(0),
            text,
        }
    }

    #[inline(always)]
    pub fn view(&self) -> View<'_> {
        self.text.view()
    }

    /// Whether what is made by adding to it gets room for more.
    #[inline]
    pub fn grows(&self) -> bool {
        self.added.get() && self.len() >= 64
    }

    #[inline]
    pub fn len(&self) -> usize {
        match self.view() {
            View::Ascii(s) => s.len(),
            View::Wide(s) => s.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn unit(&self, i: usize) -> Option<u16> {
        match self.view() {
            View::Ascii(s) => s.as_bytes().get(i).map(|b| *b as u16),
            View::Wide(s) => s.get(i).copied(),
        }
    }

    /// As UTF-8; lone surrogates are replaced.
    pub fn utf8(&self) -> Cow<'_, str> {
        match self.view() {
            View::Ascii(s) => Cow::Borrowed(s),
            View::Wide(s) => Cow::Owned(String::from_utf16_lossy(s)),
        }
    }

    pub fn units(&self) -> Cow<'_, [u16]> {
        match self.view() {
            View::Ascii(s) => Cow::Owned(s.bytes().map(u16::from).collect()),
            View::Wide(s) => Cow::Borrowed(s),
        }
    }

    #[inline]
    pub fn ascii(&self) -> Option<&str> {
        match self.view() {
            View::Ascii(s) => Some(s),
            View::Wide(_) => None,
        }
    }

    pub fn same(&self, other: &JsStr) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        // Texts that have different names are different.
        let (a, b) = (self.atom.get(), other.atom.get());
        if a != 0 && b != 0 && (a | b) & Atom::DYNAMIC == 0 {
            return a == b;
        }
        match (self.view(), other.view()) {
            (View::Ascii(a), View::Ascii(b)) => a == b,
            (View::Wide(a), View::Wide(b)) => a == b,
            // Wide text always has a unit outside ASCII.
            _ => false,
        }
    }

    pub fn order(&self, other: &JsStr) -> std::cmp::Ordering {
        match (self.view(), other.view()) {
            (View::Ascii(a), View::Ascii(b)) => a.cmp(b),
            _ => self.units().cmp(&other.units()),
        }
    }
}

/// Collects a string from pieces.
#[derive(Default)]
pub struct Builder {
    ascii: String,
    wide: Vec<u16>,
}

impl Text {
    pub fn from_units(units: &[u16]) -> Text {
        let mut b = Builder::default();
        b.units(units);
        b.finish()
    }
}

impl Builder {
    pub fn str(&mut self, s: &str) {
        if self.wide.is_empty() && s.is_ascii() {
            self.ascii.push_str(s);
        } else {
            self.widen();
            self.wide.extend(s.encode_utf16());
        }
    }

    /// `str` of a text that is known to be ASCII.
    pub fn ascii(&mut self, s: &str) {
        debug_assert!(s.is_ascii());
        if self.wide.is_empty() {
            self.ascii.push_str(s);
        } else {
            self.wide.extend(s.bytes().map(u16::from));
        }
    }

    pub fn js(&mut self, s: &JsStr) {
        match s.view() {
            // Known to be ASCII, so it is not looked at again.
            View::Ascii(t) => self.ascii(t),
            View::Wide(t) => self.units(t),
        }
    }

    pub fn units(&mut self, u: &[u16]) {
        if self.wide.is_empty() && u.iter().all(|u| *u < 128) {
            self.ascii.extend(u.iter().map(|u| *u as u8 as char));
        } else {
            self.widen();
            self.wide.extend_from_slice(u);
        }
    }

    fn widen(&mut self) {
        if self.wide.is_empty() {
            self.wide = self.ascii.bytes().map(u16::from).collect();
            self.ascii.clear();
        }
    }

    pub fn finish(self) -> Text {
        if self.wide.is_empty() {
            Text::ascii_owned(self.ascii)
        } else if self.wide.iter().all(|u| *u < 128) {
            Text::ascii_owned(self.wide.iter().map(|u| *u as u8 as char).collect())
        } else {
            Text::Wide(self.wide.into_boxed_slice())
        }
    }
}

impl<'g> V<'g> {
    /// Compiled code asks this in every condition. One question about the kind
    /// and not a jump by it, which processors foresee badly and which takes
    /// more room than all the rest.
    #[inline(always)]
    pub fn truthy(self) -> bool {
        if crate::slot::PLAIN_TRUTH >> self.tag() & 1 != 0 {
            matches!(self, V::Obj(_) | V::Bool(true))
        } else {
            truthy_other(In::of(self))
        }
    }

    #[inline(always)]
    pub fn nullish(self) -> bool {
        matches!(self, V::Undef | V::Null | V::Empty)
    }

    pub fn obj(self) -> Option<&'g Obj<'g>> {
        match self {
            V::Obj(o) => Some(o),
            _ => None,
        }
    }

    /// A hole reads as undefined.
    pub fn solid(self) -> V<'g> {
        match self {
            V::Empty => V::Undef,
            v => v,
        }
    }

    #[inline(always)]
    pub fn strict_eq(self, other: V<'g>) -> bool {
        same(In::of(self), In::of(other))
    }

    #[inline]
    fn strict(self, other: V<'g>) -> bool {
        match (self, other) {
            (V::Obj(a), V::Obj(b)) => std::ptr::eq(a, b),
            (V::Num(a), V::Num(b)) => a == b,
            (V::Str(a), V::Str(b)) => a.same(b),
            (V::Big(a), V::Big(b)) => a.n == b.n,
            (V::Bool(a), V::Bool(b)) => a == b,
            (V::Sym(a), V::Sym(b)) => a == b,
            (V::Undef, V::Undef) | (V::Null, V::Null) => true,
            _ => false,
        }
    }

    /// `Object.is`.
    pub fn same_value(self, other: V<'g>) -> bool {
        match (self, other) {
            (V::Num(a), V::Num(b)) => {
                if a.is_nan() {
                    b.is_nan()
                } else {
                    a == b && a.is_sign_negative() == b.is_sign_negative()
                }
            }
            (a, b) => a.strict_eq(b),
        }
    }

    /// The equality of `includes`, `Map` and `Set`.
    pub fn same_value_zero(self, other: V<'g>) -> bool {
        match (self, other) {
            (V::Num(a), V::Num(b)) => a == b || (a.is_nan() && b.is_nan()),
            (a, b) => a.strict_eq(b),
        }
    }
}

/// `===`. What is not asked most is asked elsewhere: with more than three
/// kinds here it would be a jump by the kind.
#[inline(never)]
fn same<'g>(a: In<'g>, b: In<'g>) -> bool {
    let (x, y) = (a.v(), b.v());
    if x.tag() != y.tag() {
        return false;
    }
    match (x, y) {
        (V::Obj(x), V::Obj(y)) => std::ptr::eq(x, y),
        (V::Num(x), V::Num(y)) => x == y,
        (V::Str(x), V::Str(y)) => x.same(y),
        _ => same_other(a, b),
    }
}

#[inline(never)]
fn same_other<'g>(a: In<'g>, b: In<'g>) -> bool {
    a.v().strict(b.v())
}

#[inline(never)]
fn truthy_other(v: In<'_>) -> bool {
    match v.v() {
        V::Num(n) => n != 0.0 && !n.is_nan(),
        V::Str(s) => !s.is_empty(),
        V::Undef | V::Null | V::Empty | V::Cell(_) => false,
        V::Bool(b) => b,
        V::Big(b) => b.n != num_bigint::BigInt::ZERO,
        V::Sym(_) | V::Obj(_) => true,
    }
}

/// A value as the key of a hash table.
#[derive(Clone, Copy)]
pub struct HashKey<'g>(pub V<'g>);

impl PartialEq for HashKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_value_zero(other.0)
    }
}
impl Eq for HashKey<'_> {}
impl std::hash::Hash for HashKey<'_> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        match self.0 {
            V::Num(n) => h.write_u64(if n == 0.0 {
                0
            } else if n.is_nan() {
                1
            } else {
                n.to_bits()
            }),
            V::Str(s) => match s.view() {
                View::Ascii(t) => h.write(t.as_bytes()),
                View::Wide(t) => t.iter().for_each(|u| h.write_u16(*u)),
            },
            V::Obj(o) => h.write_usize(std::ptr::from_ref(o) as usize),
            V::Big(b) => std::hash::Hash::hash(&b.n, h),
            V::Sym(a) => h.write_u32(a.0),
            V::Bool(b) => h.write_u8(b as u8),
            V::Null => h.write_u8(2),
            _ => h.write_u8(3),
        }
    }
}

/// A multiplicative hasher: the keys are pointers, numbers and short names.
#[derive(Default, Clone, Copy)]
pub struct Fast(u64);
impl std::hash::Hasher for Fast {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.write_u64(u64::from_le_bytes(*w));
        }
        // The length, and up to seven bytes behind it.
        let last = rest.iter().fold(bytes.len() as u64, |n, b| n << 8 | u64::from(*b));
        self.write_u64(last);
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n as u64);
    }
    fn write_u16(&mut self, n: u16) {
        self.write_u64(n as u64);
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}
pub type FastBuild = std::hash::BuildHasherDefault<Fast>;
pub type FastMap<K, T> = std::collections::HashMap<K, T, FastBuild>;
