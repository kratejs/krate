//! `Date`: times in milliseconds since 1970, the calendar, the zone of the
//! machine and dates from text. What the text forms look like is what the
//! script engine of the native renderer gives.

use crate::builtins::methods;
use crate::object::{Kind, Obj};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, P, arg};
use crate::value::{R, V};
use std::cell::Cell;

const DAY: f64 = 86_400_000.0;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Minutes the zone of the machine is ahead of UTC at the time `t`.
fn offset(t: f64) -> f64 {
    if !t.is_finite() {
        return 0.0;
    }
    f64::from(crate::heap::local_offset_seconds((t / 1000.0).floor() as i64) / 60)
}

fn local(t: f64) -> f64 {
    t + offset(t) * 60_000.0
}

/// The time of a local time.
fn utc(t: f64) -> f64 {
    let guess = t - offset(t) * 60_000.0;
    t - offset(guess) * 60_000.0
}

fn clip(t: f64) -> f64 {
    if !t.is_finite() || t.abs() > 8.64e15 {
        return f64::NAN;
    }
    t.trunc() + 0.0
}

/// Days from 1970 to a date of the proleptic calendar; `m` from 0.
fn day_of(y: f64, m: f64, d: f64) -> f64 {
    let (y, m, d) = (y.trunc(), m.trunc(), d.trunc());
    let y = y + (m / 12.0).floor();
    let m = m.rem_euclid(12.0) as i64 + 1;
    if y.abs() > 400_000.0 {
        return f64::NAN;
    }
    // After Howard Hinnant.
    let y = y as i64 - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) as f64 + d - 1.0
}

fn make(parts: &[f64; 7]) -> f64 {
    if parts.iter().any(|p| !p.is_finite()) {
        return f64::NAN;
    }
    let [y, m, d, h, min, s, ms] = *parts;
    let time = h.trunc() * 3_600_000.0 + min.trunc() * 60_000.0 + s.trunc() * 1000.0 + ms.trunc();
    day_of(y, m, d) * DAY + time
}

/// Year, month from 0, day of the month, hour, minute, second, millisecond
/// and day of the week of a finite time.
fn split(t: f64) -> [f64; 8] {
    let days = (t / DAY).floor();
    let ms = (t - days * DAY) as u64;
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    [
        y as f64,
        (m - 1) as f64,
        d as f64,
        (ms / 3_600_000) as f64,
        (ms / 60_000 % 60) as f64,
        (ms / 1000 % 60) as f64,
        (ms % 1000) as f64,
        (days as i64 + 4).rem_euclid(7) as f64,
    ]
}

fn year(y: f64) -> String {
    let y = y as i64;
    if y < 0 {
        format!("-{:04}", -y)
    } else {
        format!("{y:04}")
    }
}

pub(crate) fn iso(t: f64) -> String {
    let p = split(t);
    let y = p[0] as i64;
    let y = match y {
        0..=9999 => format!("{y:04}"),
        y if y < 0 => format!("-{:06}", -y),
        y => format!("+{y:06}"),
    };
    format!(
        "{y}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        p[1] + 1.0,
        p[2],
        p[3],
        p[4],
        p[5],
        p[6]
    )
}

/// The forms of `toString` and its relatives.
#[derive(Clone, Copy)]
enum Form {
    All,
    Date,
    Time,
    Utc,
    Locale,
    LocaleDate,
    LocaleTime,
}

fn text(t: f64, form: Form) -> String {
    if t.is_nan() {
        return "Invalid Date".into();
    }
    let off = offset(t);
    let p = split(if matches!(form, Form::Utc) {
        t
    } else {
        t + off * 60_000.0
    });
    let [y, m, d, h, min, s, _, wd] = p;
    let (mon, wd) = (MONTHS[m as usize], DAYS[wd as usize]);
    let date = || format!("{wd} {mon} {d:02} {}", year(y));
    let zone = || {
        let sign = if off < 0.0 { '-' } else { '+' };
        let a = off.abs() as u32;
        // A zero winter offset alone does not identify a UTC zone.
        let suffix = if a == 0 && matches!(std::env::var("TZ").as_deref(), Ok("UTC" | "Etc/UTC" | "UTC0")) {
            " (Coordinated Universal Time)"
        } else {
            ""
        };
        format!("GMT{sign}{:02}{:02}{suffix}", a / 60, a % 60)
    };
    let us_date = || format!("{}/{d}/{}", m + 1.0, year(y));
    let us_time = || {
        let half = if h < 12.0 { "AM" } else { "PM" };
        let h = (h as u32 + 11) % 12 + 1;
        format!("{h}:{min:02}:{s:02} {half}")
    };
    match form {
        Form::All => format!("{} {h:02}:{min:02}:{s:02} {}", date(), zone()),
        Form::Date => date(),
        Form::Time => format!("{h:02}:{min:02}:{s:02} {}", zone()),
        Form::Utc => format!("{wd}, {d:02} {mon} {} {h:02}:{min:02}:{s:02} GMT", year(y)),
        Form::Locale => format!("{}, {}", us_date(), us_time()),
        Form::LocaleDate => us_date(),
        Form::LocaleTime => us_time(),
    }
}

/// A run of digits of `s` from `*i`, at most `most` of them.
fn digits(s: &[u8], i: &mut usize, most: usize) -> Option<(f64, usize)> {
    let start = *i;
    let mut n = 0.0;
    while *i - start < most && s.get(*i).is_some_and(u8::is_ascii_digit) {
        n = n * 10.0 + f64::from(s[*i] - b'0');
        *i += 1;
    }
    (*i > start).then_some((n, *i - start))
}

/// The format of the language: `YYYY-MM-DDTHH:mm:ss.sssZ` and its shorter
/// forms. A date alone is in UTC, a date with a time is local.
fn parse_iso(s: &[u8]) -> Option<f64> {
    let mut i = 0;
    let eat = |i: &mut usize, c: u8| {
        let is = s.get(*i) == Some(&c);
        *i += usize::from(is);
        is
    };
    let exactly = |i: &mut usize, n: usize| digits(s, i, n).filter(|d| d.1 == n).map(|d| d.0);
    let y = if eat(&mut i, b'+') {
        exactly(&mut i, 6)?
    } else if eat(&mut i, b'-') {
        let y = exactly(&mut i, 6)?;
        if y == 0.0 {
            return None;
        }
        -y
    } else {
        exactly(&mut i, 4)?
    };
    let mut p = [y, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    if eat(&mut i, b'-') {
        p[1] = exactly(&mut i, 2)? - 1.0;
        if eat(&mut i, b'-') {
            p[2] = exactly(&mut i, 2)?;
        }
    }
    let mut zone = Some(0.0);
    if eat(&mut i, b'T') || eat(&mut i, b't') || eat(&mut i, b' ') {
        p[3] = exactly(&mut i, 2)?;
        if !eat(&mut i, b':') {
            return None;
        }
        p[4] = exactly(&mut i, 2)?;
        if eat(&mut i, b':') {
            p[5] = exactly(&mut i, 2)?;
            if eat(&mut i, b'.') || eat(&mut i, b',') {
                let (n, len) = digits(s, &mut i, 15)?;
                p[6] = (n * 10f64.powi(3 - len as i32)).floor();
            }
        }
        zone = None;
    }
    if eat(&mut i, b'Z') || eat(&mut i, b'z') {
        zone = Some(0.0);
    } else if let Some(sign @ (b'+' | b'-')) = s.get(i) {
        i += 1;
        let h = exactly(&mut i, 2)?;
        eat(&mut i, b':');
        let m = exactly(&mut i, 2)?;
        let minutes = h * 60.0 + m;
        zone = Some(if *sign == b'-' { -minutes } else { minutes });
    }
    let in_range = (0.0..12.0).contains(&p[1])
        && (1.0..=31.0).contains(&p[2])
        && p[3] <= 24.0
        && p[4] < 60.0
        && p[5] < 60.0;
    if i != s.len() || !in_range {
        return None;
    }
    let t = make(&p);
    Some(match zone {
        Some(z) => t - z * 60_000.0,
        None => utc(t),
    })
}

/// The forms people and servers write: what `toString` and `toUTCString`
/// give, "March 7, 2024", "7 Mar 2024 10:00 GMT+0200" and "3/7/2024".
fn parse_words(s: &[u8]) -> Option<f64> {
    let mut i = 0;
    let mut month = None;
    let mut numbers: Vec<(f64, usize)> = Vec::new();
    let mut time: Option<[f64; 4]> = None;
    let mut zone = None;
    let mut half = None;
    while i < s.len() {
        let c = s[i];
        if c.is_ascii_alphabetic() {
            let start = i;
            while s.get(i).is_some_and(u8::is_ascii_alphabetic) {
                i += 1;
            }
            let word = s[start..i].to_ascii_lowercase();
            let three = word.get(..3).unwrap_or(&word);
            if let Some(m) = MONTHS
                .iter()
                .position(|m| m.as_bytes().eq_ignore_ascii_case(three))
            {
                month = Some(m as f64);
            } else if matches!(word.as_slice(), b"gmt" | b"utc" | b"ut" | b"z") {
                zone = Some(0.0);
            } else if word == b"am" || word == b"pm" {
                half = Some(word == b"pm");
            } else if !DAYS
                .iter()
                .any(|d| d.as_bytes().eq_ignore_ascii_case(three))
                && word != b"t"
            {
                return None;
            }
        } else if c.is_ascii_digit() {
            let (n, len) = digits(s, &mut i, 15)?;
            if s.get(i) == Some(&b':') && time.is_none() {
                let mut t = [n, 0.0, 0.0, 0.0];
                for part in &mut t[1..3] {
                    if s.get(i) == Some(&b':') {
                        i += 1;
                        *part = digits(s, &mut i, 2)?.0;
                    }
                }
                if s.get(i) == Some(&b'.') {
                    i += 1;
                    let (n, len) = digits(s, &mut i, 15)?;
                    t[3] = (n * 10f64.powi(3 - len as i32)).floor();
                }
                time = Some(t);
            } else {
                numbers.push((n, len));
            }
        } else if (c == b'+' || c == b'-') && (time.is_some() || zone.is_some()) {
            i += 1;
            let (n, len) = digits(s, &mut i, 4)?;
            let (h, m) = if len > 2 {
                ((n / 100.0).floor(), n % 100.0)
            } else if s.get(i) == Some(&b':') {
                i += 1;
                (n, digits(s, &mut i, 2)?.0)
            } else {
                (n, 0.0)
            };
            let minutes = h * 60.0 + m;
            zone = Some(if c == b'-' { -minutes } else { minutes });
        } else if c == b'(' {
            // The name of a zone.
            while i < s.len() && s[i] != b')' {
                i += 1;
            }
            i += 1;
        } else if matches!(c, b' ' | b',' | b'/' | b'-' | b'.') {
            i += 1;
        } else {
            return None;
        }
    }
    let (y, m, d) = match (month, numbers.as_slice()) {
        (Some(m), [(d, _), y]) if y.1 > 2 || y.0 > 31.0 => (*y, m, *d),
        (Some(m), [y, (d, _)]) if y.1 > 2 => (*y, m, *d),
        (Some(m), [(d, _), y]) => (*y, m, *d),
        // Legacy single-number dates follow the browser convention.
        // 1..12 are months in 2001, 13..31 are invalid, and 0 or
        // numbers above 31 are years with the usual two-digit pivot.
        (None, [(n, _)]) if *n == 0.0 || *n > 31.0 => ((*n, 2 + usize::from(*n >= 100.0)), 0.0, 1.0),
        (None, [(n, _)]) if *n <= 12.0 => ((2001.0, 4), n - 1.0, 1.0),
        (None, [y, (m, _), (d, _)]) if y.1 > 2 => (*y, m - 1.0, *d),
        (None, [(m, _), (d, _), y]) => (*y, m - 1.0, *d),
        _ => return None,
    };
    let y = match y {
        (y, len) if len <= 2 && y < 50.0 => y + 2000.0,
        (y, len) if len <= 2 => y + 1900.0,
        (y, _) => y,
    };
    let mut t = time.unwrap_or_default();
    if let Some(pm) = half {
        t[0] = t[0] % 12.0 + if pm { 12.0 } else { 0.0 };
    }
    if !(0.0..12.0).contains(&m) || !(1.0..=31.0).contains(&d) || t[0] > 24.0 || t[1] >= 60.0 {
        return None;
    }
    let at = make(&[y, m, d, t[0], t[1], t[2], t[3]]);
    Some(match zone {
        Some(z) => at - z * 60_000.0,
        None => utc(at),
    })
}

/// `Date.parse`.
pub fn parse(s: &str) -> f64 {
    let s = s.trim().as_bytes();
    // Minus zero is no year.
    if s.starts_with(b"-000000") {
        return f64::NAN;
    }
    clip(parse_iso(s).or_else(|| parse_words(s)).unwrap_or(f64::NAN))
}

fn time<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g Cell<f64>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Date(t),
            ..
        }) => Ok(t),
        _ => cx.type_error("this is not a Date object."),
    }
}

/// A part of the date, in the local zone or in UTC.
fn get<'g>(cx: Cx<'g>, this: V<'g>, part: usize, in_utc: bool) -> R<'g> {
    let t = time(cx, this)?.get();
    Ok(V::Num(if t.is_nan() {
        t
    } else {
        split(if in_utc { t } else { local(t) })[part]
    }))
}

/// Replaces the parts from `first` on with the arguments, at most `most`.
fn set<'g>(
    cx: Cx<'g>,
    this: V<'g>,
    args: &[V<'g>],
    first: usize,
    most: usize,
    in_utc: bool,
) -> R<'g> {
    let cell = time(cx, this)?;
    let t = cell.get();
    let mut given = [0.0; 4];
    let n = args.len().clamp(1, most);
    for (i, g) in given.iter_mut().enumerate().take(n) {
        *g = cx.to_num(arg(args, i))?;
    }
    // Only a new year makes a date of an invalid one.
    if t.is_nan() && first != 0 {
        return Ok(V::Num(t));
    }
    let base = match (t.is_nan(), in_utc) {
        (true, _) => 0.0,
        (false, true) => t,
        (false, false) => local(t),
    };
    let s = split(base);
    let mut p = [s[0], s[1], s[2], s[3], s[4], s[5], s[6]];
    p[first..first + n].copy_from_slice(&given[..n]);
    let t = make(&p);
    let t = clip(if in_utc { t } else { utc(t) });
    cell.set(t);
    Ok(V::Num(t))
}

fn show<'g>(cx: Cx<'g>, this: V<'g>, form: Form) -> R<'g> {
    let t = time(cx, this)?.get();
    Ok(cx.str(&text(t, form)))
}

/// The parts given to `new Date(y, m, ...)` and `Date.UTC`.
fn parts<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g, f64> {
    let mut p = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (i, a) in args.iter().take(7).enumerate() {
        p[i] = cx.to_num(*a)?;
    }
    if p[0].is_finite() && (0.0..=99.0).contains(&p[0].trunc()) {
        p[0] = 1900.0 + p[0].trunc();
    }
    Ok(make(&p))
}

static DATE: &[FnInfo] = methods! {
    "getFullYear" 0 |cx, this, _| get(cx, this, 0, false);
    "getMonth" 0 |cx, this, _| get(cx, this, 1, false);
    "getDate" 0 |cx, this, _| get(cx, this, 2, false);
    "getHours" 0 |cx, this, _| get(cx, this, 3, false);
    "getMinutes" 0 |cx, this, _| get(cx, this, 4, false);
    "getSeconds" 0 |cx, this, _| get(cx, this, 5, false);
    "getMilliseconds" 0 |cx, this, _| get(cx, this, 6, false);
    "getDay" 0 |cx, this, _| get(cx, this, 7, false);
    "getUTCFullYear" 0 |cx, this, _| get(cx, this, 0, true);
    "getUTCMonth" 0 |cx, this, _| get(cx, this, 1, true);
    "getUTCDate" 0 |cx, this, _| get(cx, this, 2, true);
    "getUTCHours" 0 |cx, this, _| get(cx, this, 3, true);
    "getUTCMinutes" 0 |cx, this, _| get(cx, this, 4, true);
    "getUTCSeconds" 0 |cx, this, _| get(cx, this, 5, true);
    "getUTCMilliseconds" 0 |cx, this, _| get(cx, this, 6, true);
    "getUTCDay" 0 |cx, this, _| get(cx, this, 7, true);
    "getTimezoneOffset" 0 |cx, this, _| {
        let t = time(cx, this)?.get();
        Ok(V::Num(if t.is_nan() { t } else { 0.0 - offset(t) }))
    };
    "getYear" 0 |cx, this, _| {
        let y = get(cx, this, 0, false)?;
        Ok(V::Num(cx.to_num(y)? - 1900.0))
    };
    "getTime" 0 |cx, this, _| Ok(V::Num(time(cx, this)?.get()));
    "valueOf" 0 |cx, this, _| Ok(V::Num(time(cx, this)?.get()));
    "setTime" 1 |cx, this, args| {
        let cell = time(cx, this)?;
        cell.set(clip(cx.to_num(arg(args, 0))?));
        Ok(V::Num(cell.get()))
    };
    "setFullYear" 3 |cx, this, args| set(cx, this, args, 0, 3, false);
    "setMonth" 2 |cx, this, args| set(cx, this, args, 1, 2, false);
    "setDate" 1 |cx, this, args| set(cx, this, args, 2, 1, false);
    "setHours" 4 |cx, this, args| set(cx, this, args, 3, 4, false);
    "setMinutes" 3 |cx, this, args| set(cx, this, args, 4, 3, false);
    "setSeconds" 2 |cx, this, args| set(cx, this, args, 5, 2, false);
    "setMilliseconds" 1 |cx, this, args| set(cx, this, args, 6, 1, false);
    "setUTCFullYear" 3 |cx, this, args| set(cx, this, args, 0, 3, true);
    "setUTCMonth" 2 |cx, this, args| set(cx, this, args, 1, 2, true);
    "setUTCDate" 1 |cx, this, args| set(cx, this, args, 2, 1, true);
    "setUTCHours" 4 |cx, this, args| set(cx, this, args, 3, 4, true);
    "setUTCMinutes" 3 |cx, this, args| set(cx, this, args, 4, 3, true);
    "setUTCSeconds" 2 |cx, this, args| set(cx, this, args, 5, 2, true);
    "setUTCMilliseconds" 1 |cx, this, args| set(cx, this, args, 6, 1, true);
    "toString" 0 |cx, this, _| show(cx, this, Form::All);
    "toDateString" 0 |cx, this, _| show(cx, this, Form::Date);
    "toTimeString" 0 |cx, this, _| show(cx, this, Form::Time);
    "toUTCString" 0 |cx, this, _| show(cx, this, Form::Utc);
    "toGMTString" 0 |cx, this, _| show(cx, this, Form::Utc);
    "toLocaleString" 0 |cx, this, _| show(cx, this, Form::Locale);
    "toLocaleDateString" 0 |cx, this, _| show(cx, this, Form::LocaleDate);
    "toLocaleTimeString" 0 |cx, this, _| show(cx, this, Form::LocaleTime);
    "toISOString" 0 |cx, this, _| {
        let t = time(cx, this)?.get();
        if t.is_nan() {
            return cx.range_error("Date value is NaN");
        }
        Ok(cx.str(&iso(t)))
    };
    "toJSON" 1 |cx, this, _| {
        if let V::Num(n) = cx.to_prim(this, "number")? && !n.is_finite() {
            return Ok(V::Null);
        }
        cx.call_named(this, "toISOString", &[])
    };
};

static STATICS: &[FnInfo] = methods! {
    "now" 0 |cx, _, _| Ok(V::Num(cx.wall()));
    "parse" 1 |cx, _, args| Ok(V::Num(parse(&cx.to_string(arg(args, 0))?)));
    "UTC" 7 |cx, _, args| Ok(V::Num(clip(parts(cx, args)?)));
};

fn construct<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if cx.new_target.get().nullish() {
        return Ok(cx.str(&text(clip(cx.wall()), Form::All)));
    }
    let new_target = cx.new_target.replace(V::Undef);
    let t = match args {
        [] => cx.wall(),
        [V::Obj(Obj {
            kind: Kind::Date(t),
            ..
        })] => t.get(),
        [v] => match cx.to_prim(*v, "default")? {
            V::Str(s) => parse(&s.utf8()),
            v => cx.to_num(v)?,
        },
        _ => utc(parts(cx, args)?),
    };
    cx.new_target.set(new_target);
    Ok(V::Obj(cx.alloc_new(P::Date, Kind::Date(Cell::new(clip(t))))?))
}

static CONSTRUCTOR: FnInfo = FnInfo::new("Date", construct, 7, FnKind::Ctor);

static TO_PRIMITIVE: FnInfo = FnInfo::new(
    "[Symbol.toPrimitive]",
    |cx, _, this, args| {
        let hint = cx.show(arg(args, 0));
        let order = match hint.as_str() {
            "number" => ["valueOf", "toString"],
            "string" | "default" => ["toString", "valueOf"],
            _ => return cx.type_error("Invalid hint"),
        };
        cx.ordinary_to_primitive(this, order)
    },
    1,
    FnKind::Arrow,
);

// Default Gregorian numeric date format for the runtime's US locale.
// Keep unsupported calendars, locales and formatting options on the engine.
static RESOLVED: FnInfo = FnInfo::new("resolvedOptions", |cx, env, _, _| {
    let result = cx.object();
    for (key, value) in [
        ("locale", "en-US"), ("calendar", "gregory"), ("numberingSystem", "latn"),
        ("year", "numeric"), ("month", "numeric"), ("day", "numeric"),
    ] {
        cx.define(result, cx.atom(key), cx.str(value), crate::object::DEFAULT);
    }
    cx.define(result, cx.atom("timeZone"), env[0], crate::object::DEFAULT);
    Ok(V::Obj(result))
}, 0, FnKind::Arrow);

static FORMAT: FnInfo = FnInfo::new("", |cx, env, _, args| {
    let t = match arg(args, 0) {
        V::Undef => cx.wall(),
        v => clip(cx.to_num(v)?),
    };
    if !t.is_finite() {
        return cx.range_error("Invalid time value");
    }
    let [y, m, d, ..] = split(if env[0].truthy() { t } else { local(t) });
    let year = if y > 0.0 { y } else { 1.0 - y };
    Ok(cx.str(&format!("{}/{d}/{year}", m + 1.0)))
}, 1, FnKind::Arrow);

static DATE_TIME_FORMAT: FnInfo = FnInfo::new("DateTimeFormat", |cx, _, _, args| {
    match arg(args, 0) {
        V::Undef => {}
        V::Str(s) if matches!(s.utf8().to_ascii_lowercase().as_str(), "en" | "en-us") => {}
        _ => return cx.range_error("Only the default US numeric date format is supported"),
    }
    let zone = match arg(args, 1) {
        V::Undef => V::Undef,
        options => {
            for key in ["localeMatcher", "calendar", "numberingSystem", "hour12", "hourCycle",
                "weekday", "era", "year", "month", "day", "dayPeriod", "hour", "minute",
                "second", "fractionalSecondDigits", "timeZoneName", "formatMatcher", "dateStyle", "timeStyle"]
            {
                if !matches!(cx.get_named(options, key)?, V::Undef) {
                    return cx.range_error("Unsupported DateTimeFormat option");
                }
            }
            cx.get_named(options, "timeZone")?
        }
    };
    let explicit = !matches!(zone, V::Undef);
    let name = if explicit {
        cx.to_string(zone)?
    } else {
        std::env::var("TZ").unwrap_or_default()
    };
    let utc = matches!(name.to_ascii_uppercase().as_str(), "UTC" | "GMT" | "ETC/UTC" | "ETC/GMT" | "UTC0");
    if explicit && !utc {
        return cx.range_error("This time zone requires the script engine");
    }
    let name = if utc { cx.str("UTC") } else if name.is_empty() { V::Undef } else { cx.str(&name) };
    let o = cx.object();
    cx.define(o, cx.atom("resolvedOptions"), cx.func(&RESOLVED, &[name]), crate::object::HIDDEN);
    cx.define(o, cx.atom("format"), cx.func(&FORMAT, &[V::Bool(utc)]), crate::object::HIDDEN);
    Ok(V::Obj(o))
}, 0, FnKind::Ctor);

impl<'g> Ctx<'g> {
    pub(crate) fn install_date(&'g self) {
        let intl = self.object();
        self.define(intl, self.atom("DateTimeFormat"), self.func(&DATE_TIME_FORMAT, &[]), crate::object::HIDDEN);
        self.set_global("Intl", V::Obj(intl));
        let proto = self.proto(P::Date);
        self.add_methods(proto, DATE);
        self.add_class(&CONSTRUCTOR, P::Date, STATICS);
        self.define(
            proto,
            self.names.to_primitive,
            self.func(&TO_PRIMITIVE, &[]),
            crate::object::C,
        );
    }
}
