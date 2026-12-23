//! `Intl.NumberFormat` and `Number.prototype.toLocaleString` for the locale
//! `en-US` written in the call, whose result is the same on every machine.
//! Other locales, the default one, and options that change more than the
//! digits decline.

use std::rc::Rc;

use super::{Intrinsic, Native, arg};
use crate::interp::{Evaluator, R};
use crate::number::{NumberFormat, to_en_us};
use crate::value::{BoundFunction, ObjectKind, Value};

pub(super) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    match n {
        Native::NumToLocaleString => {
            let x = match this {
                Value::Number(x) => *x,
                Value::Unknown => return Err(ev.decline("unknown receiver")),
                _ => return Err(ev.type_error()),
            };
            let format = number_format(ev, args)?;
            ev.new_string(to_en_us(x, &format))
        }
        Native::NumberFormatCtor => {
            let format = number_format(ev, args)?;
            Ok(Value::Object(ev.alloc(
                ObjectKind::NumberFormat(format),
                Value::Intrinsic(Intrinsic::NumberFormatPrototype),
            )))
        }
        // `format` is a getter: what it gives works without its receiver.
        Native::NumberFormatGet => {
            receiver(ev, this)?;
            let bound = BoundFunction {
                target: Value::Native(Native::NumberFormatFormat),
                this: this.clone(),
                args: Vec::new(),
            };
            Ok(Value::Object(ev.alloc(
                ObjectKind::Bound(Rc::new(bound)),
                Value::Intrinsic(Intrinsic::FunctionPrototype),
            )))
        }
        _ => {
            let format = receiver(ev, this)?;
            match arg(args, 0) {
                Value::Number(x) => ev.new_string(to_en_us(x, &format)),
                _ => Err(ev.decline("Intl.NumberFormat of another type")),
            }
        }
    }
}

fn receiver<'a>(ev: &mut Evaluator<'a, '_>, this: &Value<'a>) -> R<'a, NumberFormat> {
    if let Value::Object(o) = this
        && let ObjectKind::NumberFormat(format) = o.borrow().kind
    {
        return Ok(format);
    }
    Err(ev.decline("receiver is not an Intl.NumberFormat"))
}

/// The format of the arguments `(locales, options)`.
fn number_format<'a>(ev: &mut Evaluator<'a, '_>, args: &[Value<'a>]) -> R<'a, NumberFormat> {
    if !matches!(arg(args, 0), Value::String(s) if s.as_str() == "en-US") {
        return Err(ev.decline("number format of a locale other than en-US"));
    }
    let options = arg(args, 1);
    let (mut min, mut max, mut grouping) = (None, None, true);
    if !matches!(options, Value::Undefined) {
        let plain =
            matches!(&options, Value::Object(o) if matches!(o.borrow().kind, ObjectKind::Ordinary));
        if !plain {
            return Err(ev.decline("number format options"));
        }
        for key in super::object::enumerable_keys(ev, &options)? {
            let value = ev.get(&options, &key)?;
            match (key.as_str(), value) {
                (_, Value::Undefined) => {}
                ("minimumFractionDigits", Value::Number(n)) => min = Some(digits(ev, n)?),
                ("maximumFractionDigits", Value::Number(n)) => max = Some(digits(ev, n)?),
                ("useGrouping", Value::Bool(b)) => grouping = b,
                _ => return Err(ev.decline("number format option")),
            }
        }
    }
    let (min_fraction, max_fraction) = match (min, max) {
        (None, None) => (0, 3),
        (Some(min), None) => (min, min.max(3)),
        (None, Some(max)) => (0, max),
        (Some(min), Some(max)) if min <= max => (min, max),
        _ => return Err(ev.range_error()),
    };
    Ok(NumberFormat {
        min_fraction,
        max_fraction,
        grouping,
    })
}

/// A digit count every engine accepts (some take up to 100, some 20).
fn digits<'a>(ev: &mut Evaluator<'a, '_>, n: f64) -> R<'a, usize> {
    if !(0.0..=20.0).contains(&n) {
        return Err(ev.decline("number of fraction digits"));
    }
    Ok(n as usize)
}
