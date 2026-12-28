//! Date, evaluated in UTC with the build clock.
//!
//! The build evaluates local time as UTC (the time zone builds run in), so
//! local getters equal their UTC forms and toString prints
//! "GMT+0000 (Coordinated Universal Time)". Date.parse accepts the ISO date
//! time string format only; engine-specific fallback formats decline.

use super::{Intrinsic, Native, arg, key};
use crate::interp::{Evaluator, Hint, R};
use crate::value::{ObjectKind, Value};

const MS_PER_DAY: f64 = 86_400_000.0;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn day(t: f64) -> f64 {
    (t / MS_PER_DAY).floor()
}

fn time_within_day(t: f64) -> f64 {
    // rem_euclid keeps the sign of a negative zero remainder.
    t.rem_euclid(MS_PER_DAY) + 0.0
}

fn days_in_year(y: f64) -> f64 {
    if y % 4.0 != 0.0 {
        365.0
    } else if y % 100.0 != 0.0 {
        366.0
    } else if y % 400.0 != 0.0 {
        365.0
    } else {
        366.0
    }
}

fn day_from_year(y: f64) -> f64 {
    365.0 * (y - 1970.0) + ((y - 1969.0) / 4.0).floor() - ((y - 1901.0) / 100.0).floor()
        + ((y - 1601.0) / 400.0).floor()
}

fn year_from_time(t: f64) -> f64 {
    let mut y = (t / (MS_PER_DAY * 365.2425)).floor() + 1970.0;
    while day_from_year(y) * MS_PER_DAY > t {
        y -= 1.0;
    }
    while day_from_year(y + 1.0) * MS_PER_DAY <= t {
        y += 1.0;
    }
    y
}

fn in_leap(t: f64) -> f64 {
    if days_in_year(year_from_time(t)) == 366.0 {
        1.0
    } else {
        0.0
    }
}

fn day_within_year(t: f64) -> f64 {
    day(t) - day_from_year(year_from_time(t))
}

const MONTH_STARTS: [f64; 13] = [
    0.0, 31.0, 59.0, 90.0, 120.0, 151.0, 181.0, 212.0, 243.0, 273.0, 304.0, 334.0, 365.0,
];

fn month_start(m: usize, leap: f64) -> f64 {
    MONTH_STARTS[m] + if m >= 2 { leap } else { 0.0 }
}

fn month_from_time(t: f64) -> f64 {
    let d = day_within_year(t);
    let leap = in_leap(t);
    (0..12)
        .find(|&m| d < month_start(m + 1, leap))
        .unwrap_or(11) as f64
}

fn date_from_time(t: f64) -> f64 {
    let d = day_within_year(t);
    let m = month_from_time(t) as usize;
    d - month_start(m, in_leap(t)) + 1.0
}

fn week_day(t: f64) -> f64 {
    (day(t) + 4.0).rem_euclid(7.0) + 0.0
}

fn hour(t: f64) -> f64 {
    (time_within_day(t) / 3_600_000.0).floor()
}

fn min(t: f64) -> f64 {
    (time_within_day(t) / 60_000.0).floor() % 60.0
}

fn sec(t: f64) -> f64 {
    (time_within_day(t) / 1000.0).floor() % 60.0
}

fn ms(t: f64) -> f64 {
    time_within_day(t) % 1000.0
}

fn to_int(x: f64) -> f64 {
    crate::number::to_integer_or_infinity(x)
}

fn make_time(h: f64, m: f64, s: f64, milli: f64) -> f64 {
    if !(h.is_finite() && m.is_finite() && s.is_finite() && milli.is_finite()) {
        return f64::NAN;
    }
    to_int(h) * 3_600_000.0 + to_int(m) * 60_000.0 + to_int(s) * 1000.0 + to_int(milli)
}

fn make_day(year: f64, month: f64, date: f64) -> f64 {
    if !(year.is_finite() && month.is_finite() && date.is_finite()) {
        return f64::NAN;
    }
    let (y, m, dt) = (to_int(year), to_int(month), to_int(date));
    let ym = y + (m / 12.0).floor();
    if ym.abs() > 400_000.0 {
        return f64::NAN;
    }
    let mn = m.rem_euclid(12.0) as usize;
    let leap = if days_in_year(ym) == 366.0 { 1.0 } else { 0.0 };
    day_from_year(ym) + month_start(mn, leap) + dt - 1.0
}

fn make_date(day: f64, time: f64) -> f64 {
    if !(day.is_finite() && time.is_finite()) {
        return f64::NAN;
    }
    let tv = day * MS_PER_DAY + time;
    if !tv.is_finite() { f64::NAN } else { tv }
}

fn time_clip(t: f64) -> f64 {
    if !t.is_finite() || t.abs() > 8.64e15 {
        f64::NAN
    } else {
        to_int(t) + 0.0
    }
}

fn year_str(y: f64) -> String {
    if y >= 0.0 {
        format!("{:04}", y as i64)
    } else {
        format!("-{:04}", (-y) as i64)
    }
}

fn date_string(t: f64) -> String {
    format!(
        "{} {} {:02} {}",
        DAYS[week_day(t) as usize],
        MONTHS[month_from_time(t) as usize],
        date_from_time(t) as i64,
        year_str(year_from_time(t))
    )
}

fn time_string(t: f64) -> String {
    format!(
        "{:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)",
        hour(t) as i64,
        min(t) as i64,
        sec(t) as i64
    )
}

fn iso_string(t: f64) -> String {
    let y = year_from_time(t);
    let ys = if (0.0..=9999.0).contains(&y) {
        format!("{:04}", y as i64)
    } else if y < 0.0 {
        format!("-{:06}", (-y) as i64)
    } else {
        format!("+{:06}", y as i64)
    };
    format!(
        "{ys}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        month_from_time(t) as i64 + 1,
        date_from_time(t) as i64,
        hour(t) as i64,
        min(t) as i64,
        sec(t) as i64,
        ms(t) as i64
    )
}

fn utc_string(t: f64) -> String {
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        DAYS[week_day(t) as usize],
        date_from_time(t) as i64,
        MONTHS[month_from_time(t) as usize],
        year_str(year_from_time(t)),
        hour(t) as i64,
        min(t) as i64,
        sec(t) as i64
    )
}

/// Parses the ECMAScript Date Time String Format. None means "not this
/// format" (the caller declines rather than guess an engine's fallback).
pub(crate) fn parse_iso(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = 0;
    let num = |i: &mut usize, n: usize| -> Option<f64> {
        let d = b.get(*i..*i + n)?;
        if !d.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *i += n;
        std::str::from_utf8(d).ok()?.parse::<f64>().ok()
    };
    let year = match b.first()? {
        b'+' | b'-' => {
            let neg = b[0] == b'-';
            i = 1;
            let y = num(&mut i, 6)?;
            if neg && y == 0.0 {
                return None;
            }
            if neg { -y } else { y }
        }
        _ => num(&mut i, 4)?,
    };
    let (mut month, mut dayv) = (1.0, 1.0);
    if b.get(i) == Some(&b'-') {
        i += 1;
        month = num(&mut i, 2)?;
        if b.get(i) == Some(&b'-') {
            i += 1;
            dayv = num(&mut i, 2)?;
        }
    }
    let (mut h, mut m, mut sec, mut milli) = (0.0, 0.0, 0.0, 0.0);
    let mut offset = 0.0;
    if b.get(i) == Some(&b'T') {
        i += 1;
        h = num(&mut i, 2)?;
        if b.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        m = num(&mut i, 2)?;
        if b.get(i) == Some(&b':') {
            i += 1;
            sec = num(&mut i, 2)?;
            if b.get(i) == Some(&b'.') {
                i += 1;
                let start = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                if i == start {
                    return None;
                }
                let frac = &s[start..i];
                let digits: String = frac.chars().chain("000".chars()).take(3).collect();
                milli = digits.parse().ok()?;
            }
        }
        match b.get(i) {
            Some(b'Z') => i += 1,
            Some(&c @ (b'+' | b'-')) => {
                i += 1;
                let oh = num(&mut i, 2)?;
                if b.get(i) != Some(&b':') {
                    return None;
                }
                i += 1;
                let om = num(&mut i, 2)?;
                if oh > 23.0 || om > 59.0 {
                    return None;
                }
                let o = (oh * 60.0 + om) * 60_000.0;
                offset = if c == b'+' { -o } else { o };
            }
            // Without an offset, a date-time is local time, which the build
            // evaluates as UTC.
            _ => {}
        }
    }
    if i != b.len() {
        return None;
    }
    if !(1.0..=12.0).contains(&month) || dayv < 1.0 || h > 24.0 || m > 59.0 || sec > 59.0 {
        return None;
    }
    let leap = if days_in_year(year) == 366.0 {
        1.0
    } else {
        0.0
    };
    let mdays = month_start(month as usize, leap) - month_start(month as usize - 1, leap);
    if dayv > mdays {
        return None;
    }
    if h == 24.0 && (m != 0.0 || sec != 0.0 || milli != 0.0) {
        return None;
    }
    let t = make_date(
        make_day(year, month - 1.0, dayv),
        make_time(h, m, sec, milli),
    ) + offset;
    Some(time_clip(t))
}

fn this_time<'a>(
    ev: &mut Evaluator<'a, '_>,
    this: &Value<'a>,
) -> R<'a, (crate::value::Obj<'a>, f64)> {
    if let Value::Object(o) = this
        && let ObjectKind::Date(t) = o.borrow().kind
    {
        return Ok((o.clone(), t));
    }
    if this.is_unknown() {
        return Err(ev.decline("unknown receiver"));
    }
    Err(ev.type_error())
}

fn new_date<'a>(ev: &mut Evaluator<'a, '_>, t: f64) -> Value<'a> {
    Value::Object(ev.alloc(
        ObjectKind::Date(t),
        Value::Intrinsic(Intrinsic::DatePrototype),
    ))
}

fn date_args<'a>(ev: &mut Evaluator<'a, '_>, args: &[Value<'a>]) -> R<'a, f64> {
    let mut n = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (i, a) in args.iter().take(7).enumerate() {
        n[i] = ev.to_number(a)?;
    }
    let mut y = n[0];
    if y.is_finite() {
        let yi = to_int(y);
        if (0.0..=99.0).contains(&yi) {
            y = 1900.0 + yi;
        }
    }
    Ok(make_date(
        make_day(y, n[1], n[2]),
        make_time(n[3], n[4], n[5], n[6]),
    ))
}

pub(crate) fn construct<'a>(ev: &mut Evaluator<'a, '_>, args: &[Value<'a>]) -> R<'a> {
    let t = match args.len() {
        0 => ev.ctx.clock().now_ms(),
        1 => {
            let v = &args[0];
            if let Value::Object(o) = v
                && let ObjectKind::Date(t) = o.borrow().kind
            {
                t
            } else {
                let p = ev.to_primitive(v, Hint::Default)?;
                match p {
                    Value::String(s) => match parse_iso(&s) {
                        Some(t) => t,
                        None => return Err(ev.decline("non-ISO date string")),
                    },
                    other => time_clip(ev.to_number(&other)?),
                }
            }
        }
        _ => time_clip(date_args(ev, args)?),
    };
    Ok(new_date(ev, t))
}

pub(crate) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    match n {
        Native::DateCtor => {
            let t = ev.ctx.clock().now_ms();
            return ev.new_string(format!("{} {}", date_string(t), time_string(t)));
        }
        Native::DateNow => return Ok(Value::Number(ev.ctx.clock().now_ms())),
        Native::DateUtc => {
            let mut n = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
            for (i, a) in args.iter().take(7).enumerate() {
                n[i] = ev.to_number(a)?;
            }
            let mut y = n[0];
            if y.is_finite() {
                let yi = to_int(y);
                if (0.0..=99.0).contains(&yi) {
                    y = 1900.0 + yi;
                }
            }
            return Ok(Value::Number(time_clip(make_date(
                make_day(y, n[1], n[2]),
                make_time(n[3], n[4], n[5], n[6]),
            ))));
        }
        Native::DateParse => {
            let s = ev.to_string(&arg(args, 0))?;
            return match parse_iso(&s) {
                Some(t) => Ok(Value::Number(t)),
                None => Err(ev.decline("non-ISO date string")),
            };
        }
        Native::DateToJson => {
            let tv = ev.to_primitive(this, Hint::Number)?;
            if let Value::Number(x) = tv
                && !x.is_finite()
            {
                return Ok(Value::Null);
            }
            let f = ev.get(this, &key("toISOString"))?;
            ev.known(&f)?;
            if !ev.is_callable(&f) {
                return Err(ev.type_error());
            }
            return ev.call(&f, this.clone(), &[]);
        }
        _ => {}
    }
    let (o, t) = this_time(ev, this)?;
    let getter = |f: fn(f64) -> f64| {
        Ok(Value::Number(if t.is_nan() {
            f64::NAN
        } else {
            f(t) + 0.0
        }))
    };
    match n {
        Native::DateGetTime | Native::DateValueOf => Ok(Value::Number(t)),
        Native::DateGetFullYear | Native::DateGetUtcFullYear => getter(year_from_time),
        Native::DateGetMonth | Native::DateGetUtcMonth => getter(month_from_time),
        Native::DateGetDate | Native::DateGetUtcDate => getter(date_from_time),
        Native::DateGetDay | Native::DateGetUtcDay => getter(week_day),
        Native::DateGetHours | Native::DateGetUtcHours => getter(hour),
        Native::DateGetMinutes | Native::DateGetUtcMinutes => getter(min),
        Native::DateGetSeconds | Native::DateGetUtcSeconds => getter(sec),
        Native::DateGetMilliseconds | Native::DateGetUtcMilliseconds => getter(ms),
        Native::DateGetTimezoneOffset => getter(|_| 0.0),
        Native::DateToIsoString => {
            if t.is_nan() {
                return Err(ev.range_error());
            }
            ev.new_string(iso_string(t))
        }
        Native::DateToString
        | Native::DateToDateString
        | Native::DateToTimeString
        | Native::DateToUtcString => {
            if t.is_nan() {
                return Ok(Value::str("Invalid Date"));
            }
            let s = match n {
                Native::DateToString => format!("{} {}", date_string(t), time_string(t)),
                Native::DateToDateString => date_string(t),
                Native::DateToTimeString => time_string(t),
                _ => utc_string(t),
            };
            ev.new_string(s)
        }
        _ => setter(ev, n, &o, t, args),
    }
}

fn setter<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    o: &crate::value::Obj<'a>,
    t: f64,
    args: &[Value<'a>],
) -> R<'a> {
    ev.writable(o)?;
    let mut nums = Vec::with_capacity(args.len());
    for a in args.iter().take(4) {
        nums.push(ev.to_number(a)?);
    }
    let a = |i: usize| nums.get(i).copied();
    let first = a(0).unwrap_or(f64::NAN);
    let new_t = match n {
        Native::DateSetTime => time_clip(first),
        Native::DateSetFullYear | Native::DateSetUtcFullYear => {
            let base = if t.is_nan() { 0.0 } else { t };
            let m = a(1).unwrap_or_else(|| month_from_time(base));
            let d = a(2).unwrap_or_else(|| date_from_time(base));
            time_clip(make_date(make_day(first, m, d), time_within_day(base)))
        }
        _ if t.is_nan() => f64::NAN,
        Native::DateSetMonth | Native::DateSetUtcMonth => {
            let d = a(1).unwrap_or_else(|| date_from_time(t));
            time_clip(make_date(
                make_day(year_from_time(t), first, d),
                time_within_day(t),
            ))
        }
        Native::DateSetDate | Native::DateSetUtcDate => time_clip(make_date(
            make_day(year_from_time(t), month_from_time(t), first),
            time_within_day(t),
        )),
        Native::DateSetHours | Native::DateSetUtcHours => {
            let m = a(1).unwrap_or_else(|| min(t));
            let s = a(2).unwrap_or_else(|| sec(t));
            let milli = a(3).unwrap_or_else(|| ms(t));
            time_clip(make_date(day(t), make_time(first, m, s, milli)))
        }
        Native::DateSetMinutes | Native::DateSetUtcMinutes => {
            let s = a(1).unwrap_or_else(|| sec(t));
            let milli = a(2).unwrap_or_else(|| ms(t));
            time_clip(make_date(day(t), make_time(hour(t), first, s, milli)))
        }
        Native::DateSetSeconds | Native::DateSetUtcSeconds => {
            let milli = a(1).unwrap_or_else(|| ms(t));
            time_clip(make_date(day(t), make_time(hour(t), min(t), first, milli)))
        }
        Native::DateSetMilliseconds | Native::DateSetUtcMilliseconds => {
            time_clip(make_date(day(t), make_time(hour(t), min(t), sec(t), first)))
        }
        _ => return Err(ev.decline("unimplemented builtin")),
    };
    if let ObjectKind::Date(slot) = &mut o.borrow_mut().kind {
        *slot = new_t;
    }
    Ok(Value::Number(new_t))
}
