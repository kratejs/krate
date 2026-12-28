//! `BigInt`: the primitive, its operators and its built-ins.

use crate::regs::{In, Out};
use crate::builtins::methods;
use crate::heap::Trace;
use crate::heap::Tracer;
use crate::object::Kind;
use crate::rt::{Ctx, Cx, FnInfo, FnKind, P, arg};
use crate::value::{R, V};
use num_bigint::{BigInt, Sign};
use std::cell::Cell;

/// More bits than this and an operation is refused, as engines do.
const MAX_BITS: u64 = 1 << 24;

pub struct JsBig {
    pub mark: Cell<u8>,
    pub n: BigInt,
}

impl<'g> Trace<'g> for JsBig {
    fn mark(&self) -> &Cell<u8> {
        &self.mark
    }
    fn trace(&self, _: &mut Tracer<'g>) {}
}

/// Operators of `Ctx::arith`.
pub const SUB: u8 = 0;
pub const MUL: u8 = 1;
pub const DIV: u8 = 2;
pub const REM: u8 = 3;
pub const EXP: u8 = 4;
pub const OR: u8 = 5;
pub const XOR: u8 = 6;
pub const AND: u8 = 7;
pub const SHL: u8 = 8;
pub const SHR: u8 = 9;
pub const USHR: u8 = 10;
pub const ADD: u8 = 11;

/// Inlined where `op` is known, which leaves the one operation.
#[inline(always)]
fn numbers(op: u8, a: f64, b: f64) -> f64 {
    use crate::ops::{to_int32 as i, to_u32 as u};
    match op {
        SUB => a - b,
        MUL => a * b,
        DIV => a / b,
        REM => crate::ops::rem(a, b),
        EXP => pow(a, b),
        OR => f64::from(i(a) | i(b)),
        XOR => f64::from(i(a) ^ i(b)),
        AND => f64::from(i(a) & i(b)),
        SHL => f64::from(i(a).wrapping_shl(u(b) & 31)),
        SHR => f64::from(i(a).wrapping_shr(u(b) & 31)),
        USHR => f64::from(u(a).wrapping_shr(u(b) & 31)),
        _ => a + b,
    }
}

/// `**`, which differs from `powf` where the base is 1.
pub fn pow(a: f64, b: f64) -> f64 {
    if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
        f64::NAN
    } else {
        a.powf(b)
    }
}

/// The text of a `BigInt` literal or string: decimal, or with `0x`, `0o` or
/// `0b`. An empty string is zero.
pub fn parse(s: &str) -> Option<BigInt> {
    let s = s.trim_matches(crate::text::is_space);
    if s.is_empty() {
        return Some(BigInt::ZERO);
    }
    let (radix, digits) = match s.get(..2) {
        Some("0x" | "0X") => (16, &s[2..]),
        Some("0o" | "0O") => (8, &s[2..]),
        Some("0b" | "0B") => (2, &s[2..]),
        _ => (10, s),
    };
    let body = match digits.strip_prefix(['-', '+']) {
        Some(d) if radix == 10 => d,
        Some(_) => return None,
        None => digits,
    };
    if body.is_empty() || !body.bytes().all(|b| (b as char).is_digit(radix)) {
        return None;
    }
    BigInt::parse_bytes(digits.as_bytes(), radix)
}

/// The nearest number.
pub fn to_f64(n: &BigInt) -> f64 {
    // The decimal reader rounds to even, as `Number(big)` has to.
    n.to_string().parse().unwrap_or(f64::NAN)
}

/// Compares with a number; `None` when the number is NaN.
pub fn order(a: &BigInt, b: f64) -> Option<std::cmp::Ordering> {
    if b.is_nan() {
        return None;
    }
    if b.is_infinite() {
        return Some(if b > 0.0 {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        });
    }
    let whole = from_integral(b.floor())?;
    Some(match a.cmp(&whole) {
        std::cmp::Ordering::Equal if b.fract() != 0.0 => std::cmp::Ordering::Less,
        o => o,
    })
}

/// The exact value of a finite number without a fraction.
pub fn from_integral(n: f64) -> Option<BigInt> {
    if !n.is_finite() || n.fract() != 0.0 {
        return None;
    }
    let bits = n.to_bits();
    let exponent = (bits >> 52 & 0x7ff) as i64 - 1075;
    let mantissa = bits & ((1 << 52) - 1) | if n == 0.0 { 0 } else { 1 << 52 };
    let m = BigInt::from(mantissa);
    let m = if exponent >= 0 {
        m << exponent as u64
    } else {
        m >> (-exponent) as u64
    };
    Some(if n < 0.0 { -m } else { m })
}

impl<'g> Ctx<'g> {
    pub fn big(&'g self, n: BigInt) -> V<'g> {
        V::Big(self.pools.bigs.alloc(JsBig {
            mark: Cell::default(),
            n,
        }))
    }

    /// A literal of generated code, without its `n`.
    pub fn bigint(&'g self, digits: &str) -> V<'g> {
        self.big(parse(digits).unwrap_or_default())
    }

    /// `ToNumeric`: a number or a `BigInt`.
    #[inline(always)]
    pub fn numeric(&'g self, v: V<'g>) -> R<'g> {
        match v {
            V::Num(_) => Ok(v),
            v => self.numeric_in(In::of(v)).r(),
        }
    }

    #[inline(never)]
    fn numeric_in(&'g self, v: In<'g>) -> Out<'g> {
        Out::of(self.numeric_slow(v.v()))
    }

    fn numeric_slow(&'g self, v: V<'g>) -> R<'g> {
        Ok(match v {
            V::Num(_) | V::Big(_) => v,
            V::Obj(_) => {
                let p = self.to_prim(v, "number")?;
                return self.numeric(p);
            }
            v => V::Num(self.to_num(v)?),
        })
    }

    /// A binary operator whose operands may be `BigInt`s.
    #[inline(always)]
    pub fn arith(&'g self, a: V<'g>, b: V<'g>, op: u8) -> R<'g> {
        if let (V::Num(a), V::Num(b)) = (a, b) {
            return Ok(V::Num(numbers(op, a, b)));
        }
        self.arith_in(In::of(a), In::of(b), op).r()
    }

    #[inline(never)]
    fn arith_in(&'g self, a: In<'g>, b: In<'g>, op: u8) -> Out<'g> {
        Out::of(self.arith_slow(a.v(), b.v(), op))
    }

    fn arith_slow(&'g self, a: V<'g>, b: V<'g>, op: u8) -> R<'g> {
        let (a, b) = (self.numeric(a)?, self.numeric(b)?);
        let (a, b) = match (a, b) {
            (V::Big(a), V::Big(b)) => (&a.n, &b.n),
            (V::Num(a), V::Num(b)) => return Ok(V::Num(numbers(op, a, b))),
            _ => {
                return self.type_error("Cannot mix BigInt and other types, use explicit conversions");
            }
        };
        let too_large = || self.range_error("Maximum BigInt size exceeded");
        Ok(self.big(match op {
            ADD => a + b,
            SUB => a - b,
            MUL if a.bits() + b.bits() > MAX_BITS => return too_large(),
            MUL => a * b,
            DIV | REM if b.sign() == Sign::NoSign => {
                return self.range_error("Division by zero");
            }
            DIV => a / b,
            REM => a % b,
            EXP => {
                if b.sign() == Sign::Minus {
                    return self.range_error("Exponent must be non-negative");
                }
                match u32::try_from(b) {
                    Ok(e) if a.bits() <= 1 => a.pow(e),
                    Ok(e) if a.bits().saturating_mul(u64::from(e)) <= MAX_BITS => a.pow(e),
                    _ if a.bits() == 0 => BigInt::ZERO,
                    _ => return too_large(),
                }
            }
            OR => a | b,
            XOR => a ^ b,
            AND => a & b,
            SHL | SHR => {
                // A negative count shifts the other way.
                let left = (op == SHL) == (b.sign() != Sign::Minus);
                let by = u64::try_from(b.magnitude()).unwrap_or(u64::MAX);
                if left {
                    if a.sign() == Sign::NoSign {
                        BigInt::ZERO
                    } else if by > MAX_BITS {
                        return too_large();
                    } else {
                        a << by
                    }
                } else {
                    a >> by.min(MAX_BITS + 1)
                }
            }
            _ => return self.type_error("BigInts have no unsigned right shift, use >> instead"),
        }))
    }

    /// `-v`.
    pub fn negate(&'g self, v: V<'g>) -> R<'g> {
        Ok(match self.numeric(v)? {
            V::Big(b) => self.big(-&b.n),
            v => V::Num(-self.to_num(v)?),
        })
    }

    /// `~v`.
    pub fn bit_not(&'g self, v: V<'g>) -> R<'g> {
        Ok(match self.numeric(v)? {
            V::Big(b) => self.big(!&b.n),
            v => V::Num(f64::from(!crate::ops::to_int32(self.to_num(v)?))),
        })
    }

    /// The value after `++` or `--` of a numeric value.
    #[inline(always)]
    pub fn bump(&'g self, v: V<'g>, by: i8) -> R<'g> {
        match v {
            V::Num(n) => Ok(V::Num(n + f64::from(by))),
            v => self.bump_slow(v, by),
        }
    }

    #[inline(never)]
    fn bump_slow(&'g self, v: V<'g>, by: i8) -> R<'g> {
        Ok(match v {
            V::Num(n) => V::Num(n + f64::from(by)),
            V::Big(b) => self.big(&b.n + by),
            v => return self.bump(self.numeric(v)?, by),
        })
    }

    /// `BigInt(v)`.
    fn to_big(&'g self, v: V<'g>) -> R<'g> {
        let v = self.to_prim(v, "number")?;
        Ok(match v {
            V::Big(_) => v,
            V::Bool(b) => self.big(BigInt::from(u8::from(b))),
            V::Num(n) => match from_integral(n) {
                Some(n) => self.big(n),
                None => {
                    return self.range_error(&format!(
                        "The number {} cannot be converted to a BigInt because it is not an integer",
                        crate::text::number(n)
                    ));
                }
            },
            V::Str(s) => match parse(&s.utf8()) {
                Some(n) => self.big(n),
                None => {
                    return self.throw(self.error(
                        P::SyntaxError,
                        &format!("Cannot convert {} to a BigInt", s.utf8()),
                    ));
                }
            },
            _ => {
                let what = self.show(v);
                return self.type_error(&format!("Cannot convert {what} to a BigInt"));
            }
        })
    }

    /// The `BigInt` a method is called on, or `v` converted.
    pub(crate) fn as_big(&'g self, v: V<'g>) -> R<'g, &'g BigInt> {
        let v = self.to_prim(v, "number")?;
        if matches!(v, V::Num(_)) {
            return self.type_error("Cannot convert a Number to a BigInt");
        }
        match self.to_big(v)? {
            V::Big(b) => Ok(&b.n),
            _ => self.type_error("not a BigInt"),
        }
    }

    fn this_big(&'g self, this: V<'g>) -> R<'g, &'g BigInt> {
        match this {
            V::Big(b) => Ok(&b.n),
            V::Obj(o) => match &o.kind {
                Kind::Boxed(v) if let V::Big(b) = v.get() => Ok(&b.n),
                _ => self.type_error("not a BigInt"),
            },
            _ => self.type_error("not a BigInt"),
        }
    }

    pub(crate) fn install_bigint(&'g self) {
        let proto = self.proto(P::BigInt);
        self.add_methods(proto, PROTOTYPE);
        self.define(
            proto,
            self.names.to_string_tag,
            self.str("BigInt"),
            crate::object::C,
        );
        self.add_class(&CONSTRUCTOR, P::BigInt, STATICS);
    }
}

/// The low `bits` of `n`, signed or not.
pub(crate) fn low_bits(n: &BigInt, bits: u64, signed: bool) -> BigInt {
    if bits == 0 {
        return BigInt::ZERO;
    }
    let size = BigInt::from(1) << bits;
    // Two's complement: the remainder that is not negative.
    let mut low = n % &size;
    if low.sign() == Sign::Minus {
        low += &size;
    }
    if signed && low.bit(bits - 1) {
        low -= size;
    }
    low
}

fn wrap<'g>(cx: Cx<'g>, args: &[V<'g>], signed: bool) -> R<'g> {
    let bits = cx.to_num(arg(args, 0))?;
    let bits = if bits.is_nan() { 0.0 } else { bits.trunc() };
    if !(0.0..=9_007_199_254_740_991.0).contains(&bits) {
        return cx.range_error("Invalid value for the number of bits");
    }
    let n = cx.as_big(arg(args, 1))?;
    let bits = bits as u64;
    if bits > MAX_BITS {
        if signed || n.sign() != Sign::Minus {
            return Ok(cx.big(n.clone()));
        }
        return cx.range_error("Maximum BigInt size exceeded");
    }
    Ok(cx.big(low_bits(n, bits, signed)))
}

static PROTOTYPE: &[FnInfo] = methods! {
    "toString" 0 |cx, this, args| {
        let n = cx.this_big(this)?;
        let radix = match arg(args, 0) {
            V::Undef => 10.0,
            r => cx.to_num(r)?.trunc(),
        };
        if !(2.0..=36.0).contains(&radix) {
            return cx.range_error("toString() radix must be between 2 and 36");
        }
        Ok(cx.str(&n.to_str_radix(radix as u32)))
    };
    "toLocaleString" 0 |cx, this, _| {
        let s = cx.this_big(this)?.to_string();
        let (sign, digits) = s.split_at(usize::from(s.starts_with('-')));
        let mut out = sign.to_string();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        Ok(cx.str(&out))
    };
    "valueOf" 0 |cx, this, _| {
        let n = cx.this_big(this)?;
        Ok(match this {
            V::Big(_) => this,
            _ => cx.big(n.clone()),
        })
    };
};

static STATICS: &[FnInfo] = methods! {
    "asIntN" 2 |cx, _, args| wrap(cx, args, true);
    "asUintN" 2 |cx, _, args| wrap(cx, args, false);
};

static CONSTRUCTOR: FnInfo = FnInfo::new(
    "BigInt",
    |cx, _, _, args| {
        if !cx.new_target.get().nullish() {
            return cx.type_error("BigInt is not a constructor");
        }
        cx.to_big(arg(args, 0))
    },
    1,
    FnKind::Ctor,
);
