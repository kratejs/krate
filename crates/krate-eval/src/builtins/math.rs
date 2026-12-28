//! Math and Number.
//!
//! Transcendental functions (sin, exp, log, ...) are not implemented: their
//! last-bit results differ between libm implementations, so they decline.

use super::{Native, arg};
use crate::interp::{Evaluator, R};
use crate::number::{
    to_exponential, to_fixed, to_int32, to_js_string, to_precision, to_radix_string, to_uint32,
};
use crate::value::Value;

/// x as sign * odd * 2^exp, for finite non-zero x.
fn decompose(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let neg = bits >> 63 == 1;
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mut m, mut e) = if biased == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), biased - 1075)
    };
    let tz = m.trailing_zeros();
    m >>= tz;
    e += tz as i32;
    (neg, m, e)
}

/// Number::exponentiate. None when the result is not certain to match
/// every engine (inexact results of non-trivial powers).
pub(crate) fn pow(x: f64, y: f64) -> Option<f64> {
    if y.is_nan() {
        return Some(f64::NAN);
    }
    if y == 0.0 {
        return Some(1.0);
    }
    if x.is_nan() {
        return Some(f64::NAN);
    }
    let y_int = y.is_finite() && y.trunc() == y;
    let y_odd = y_int && y.abs() < 9007199254740992.0 && (y % 2.0).abs() == 1.0;
    if x == f64::INFINITY {
        return Some(if y > 0.0 { f64::INFINITY } else { 0.0 });
    }
    if x == f64::NEG_INFINITY {
        return Some(if y > 0.0 {
            if y_odd {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }
        } else if y_odd {
            -0.0
        } else {
            0.0
        });
    }
    if x == 0.0 {
        let neg_zero = x.is_sign_negative();
        return Some(if y > 0.0 {
            if neg_zero && y_odd { -0.0 } else { 0.0 }
        } else if neg_zero && y_odd {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if y.is_infinite() {
        let ax = x.abs();
        return Some(if ax == 1.0 {
            f64::NAN
        } else if (ax > 1.0) == (y > 0.0) {
            f64::INFINITY
        } else {
            0.0
        });
    }
    if x < 0.0 && !y_int {
        return Some(f64::NAN);
    }
    if !y_int || y.abs() > 1100.0 {
        return None;
    }
    // Exact results only: x = m * 2^e with m odd.
    let (neg, m, e) = decompose(x);
    let n = y.abs() as u32;
    let sign = if neg && n % 2 == 1 { -1.0 } else { 1.0 };
    let mut mp: u64 = 1;
    for _ in 0..n {
        mp = mp.checked_mul(m).filter(|v| *v <= 1u64 << 53)?;
    }
    if y < 0.0 && mp != 1 {
        return None;
    }
    let exp = i64::from(e) * i64::from(n) * if y < 0.0 { -1 } else { 1 };
    // Keep the result a normal number, so the scaling below is exact.
    let bits = 64 - mp.leading_zeros() as i64;
    if exp + bits > 1023 || exp < -1022 {
        return None;
    }
    let scaled = (mp as f64) * 2f64.powi(exp as i32);
    Some(sign * scaled)
}

fn round(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 || x.abs() >= 4503599627370496.0 {
        return x;
    }
    if (-0.5..0.0).contains(&x) {
        return -0.0;
    }
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

pub(crate) fn call<'a>(ev: &mut Evaluator<'a, '_>, n: Native, args: &[Value<'a>]) -> R<'a> {
    let mut nums = Vec::with_capacity(args.len());
    for a in args {
        nums.push(ev.to_number(a)?);
    }
    let x = nums.first().copied().unwrap_or(f64::NAN);
    let y = nums.get(1).copied().unwrap_or(f64::NAN);
    let r = match n {
        Native::MathAbs => x.abs(),
        Native::MathCeil => x.ceil(),
        Native::MathFloor => x.floor(),
        Native::MathRound => round(x),
        Native::MathTrunc => x.trunc(),
        Native::MathSign => {
            if x.is_nan() || x == 0.0 {
                x
            } else {
                x.signum()
            }
        }
        Native::MathSqrt => x.sqrt(),
        Native::MathMax | Native::MathMin => {
            let max = n == Native::MathMax;
            let mut acc = if max {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
            for v in nums {
                if v.is_nan() {
                    acc = f64::NAN;
                    break;
                }
                let better = if max {
                    v > acc || (v == 0.0 && acc == 0.0 && acc.is_sign_negative())
                } else {
                    v < acc || (v == 0.0 && acc == 0.0 && v.is_sign_negative())
                };
                if better {
                    acc = v;
                }
            }
            acc
        }
        Native::MathPow => match pow(x, y) {
            Some(v) => v,
            None => return Err(ev.decline("inexact power")),
        },
        Native::MathHypot => {
            if nums.iter().any(|v| v.is_infinite()) {
                f64::INFINITY
            } else if nums.iter().any(|v| v.is_nan()) {
                f64::NAN
            } else {
                let max = nums.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                if max == 0.0 {
                    0.0
                } else {
                    let mut sum = 0.0f64;
                    let mut comp = 0.0f64;
                    for v in &nums {
                        let r = v.abs() / max;
                        let summand = r * r - comp;
                        let prelim = sum + summand;
                        comp = (prelim - sum) - summand;
                        sum = prelim;
                    }
                    sum.sqrt() * max
                }
            }
        }
        Native::MathFround => f64::from(x as f32),
        Native::MathClz32 => f64::from(to_uint32(x).leading_zeros()),
        Native::MathImul => f64::from(to_int32(x).wrapping_mul(to_int32(y))),
        _ => return Err(ev.decline("unimplemented builtin")),
    };
    Ok(Value::Number(r))
}

/// Number statics and Number.prototype.
pub(crate) fn call_number<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    let a0 = arg(args, 0);
    let as_num = |v: &Value<'a>| {
        if let Value::Number(x) = v {
            Some(*x)
        } else {
            None
        }
    };
    match n {
        Native::NumberIsNaN
        | Native::NumberIsFinite
        | Native::NumberIsInteger
        | Native::NumberIsSafeInteger => {
            ev.known(&a0)?;
            let Some(x) = as_num(&a0) else {
                return Ok(Value::Bool(false));
            };
            Ok(Value::Bool(match n {
                Native::NumberIsNaN => x.is_nan(),
                Native::NumberIsFinite => x.is_finite(),
                Native::NumberIsInteger => x.is_finite() && x.trunc() == x,
                _ => x.is_finite() && x.trunc() == x && x.abs() <= 9007199254740991.0,
            }))
        }
        _ => {
            let x = match this {
                Value::Number(x) => *x,
                Value::Unknown => return Err(ev.decline("unknown receiver")),
                _ => return Err(ev.type_error()),
            };
            match n {
                Native::NumValueOf => Ok(Value::Number(x)),
                Native::NumToString => {
                    let radix = match a0 {
                        Value::Undefined => 10.0,
                        r => ev.to_integer(&r)?,
                    };
                    if !(2.0..=36.0).contains(&radix) {
                        return Err(ev.range_error());
                    }
                    let s = if radix == 10.0 {
                        to_js_string(x)
                    } else {
                        to_radix_string(x, radix as u32)
                    };
                    ev.new_string(s)
                }
                Native::NumToFixed => {
                    let f = ev.to_integer(&a0)?;
                    if !(0.0..=100.0).contains(&f) {
                        return Err(ev.range_error());
                    }
                    ev.new_string(to_fixed(x, f as usize))
                }
                Native::NumToExponential => {
                    let f = ev.to_integer(&a0)?;
                    if !x.is_finite() {
                        return ev.new_string(to_js_string(x));
                    }
                    if !(0.0..=100.0).contains(&f) {
                        return Err(ev.range_error());
                    }
                    let digits = if matches!(a0, Value::Undefined) {
                        None
                    } else {
                        Some(f as usize)
                    };
                    ev.new_string(to_exponential(x, digits))
                }
                Native::NumToPrecision => {
                    if matches!(a0, Value::Undefined) {
                        return ev.new_string(to_js_string(x));
                    }
                    let p = ev.to_integer(&a0)?;
                    if !x.is_finite() {
                        return ev.new_string(to_js_string(x));
                    }
                    if !(1.0..=100.0).contains(&p) {
                        return Err(ev.range_error());
                    }
                    ev.new_string(to_precision(x, p as usize))
                }
                _ => Err(ev.decline("unimplemented builtin")),
            }
        }
    }
}
