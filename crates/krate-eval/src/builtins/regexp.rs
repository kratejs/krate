//! RegExp objects and the regex-based String methods.

use std::sync::Arc;

use super::{ErrorKind, Intrinsic, Native, arg, key};
use crate::interp::{Evaluator, R};
use crate::regex::{CompiledRegex, RegexError};
use crate::strings::{from_utf16, to_utf16};
use crate::value::{IterState, JsStr, Obj, ObjectKind, Prop, Slot, Value};

/// A match in code unit offsets.
pub(crate) struct RegexMatch {
    pub start: usize,
    pub end: usize,
    /// Capture groups 1..n.
    pub caps: Vec<Option<(usize, usize)>>,
}

/// Creates a RegExp object.
pub(crate) fn create<'a>(
    ev: &mut Evaluator<'a, '_>,
    pattern: &str,
    flags: &str,
    literal: bool,
) -> R<'a> {
    let compiled = match ev.ctx.regex(pattern, flags) {
        Ok(c) => c,
        Err(RegexError::Syntax) => {
            if literal {
                return Err(ev.decline("invalid regex literal"));
            }
            return Err(ev.throw(ErrorKind::SyntaxError));
        }
        Err(RegexError::Unsupported) => return Err(ev.decline("unsupported regex")),
    };
    let _ = literal;
    let o = ev.alloc(
        ObjectKind::RegExp(compiled),
        Value::Intrinsic(Intrinsic::RegExpPrototype),
    );
    o.borrow_mut().props.insert(
        key("lastIndex"),
        Prop {
            slot: Slot::Data(Value::Number(0.0)),
            enumerable: false,
            writable: true,
            configurable: false,
        },
    );
    Ok(Value::Object(o))
}

pub(crate) fn construct<'a>(ev: &mut Evaluator<'a, '_>, args: &[Value<'a>]) -> R<'a> {
    let p = arg(args, 0);
    let f = arg(args, 1);
    let (pattern, flags) = match &p {
        Value::Object(o) if matches!(o.borrow().kind, ObjectKind::RegExp(_)) => {
            let ObjectKind::RegExp(r) = &o.borrow().kind else {
                unreachable!()
            };
            let flags = if matches!(f, Value::Undefined) {
                r.flags.as_string()
            } else {
                String::new()
            };
            (r.source.clone(), flags)
        }
        Value::Undefined => (String::new(), String::new()),
        _ => (ev.to_string(&p)?.to_string(), String::new()),
    };
    let flags = if matches!(f, Value::Undefined) {
        flags
    } else {
        ev.to_string(&f)?.to_string()
    };
    // A RegExp's own source is already escaped; re-escaping is idempotent.
    create(ev, &pattern, &flags, false)
}

fn this_regexp<'a>(
    ev: &mut Evaluator<'a, '_>,
    this: &Value<'a>,
) -> R<'a, (Obj<'a>, Arc<CompiledRegex>)> {
    if let Value::Object(o) = this
        && let ObjectKind::RegExp(r) = &o.borrow().kind
    {
        return Ok((o.clone(), r.clone()));
    }
    match this {
        Value::Unknown => Err(ev.decline("unknown receiver")),
        Value::Object(_) => Err(ev.decline("regexp method on non-regexp")),
        _ => Err(ev.type_error()),
    }
}

/// Runs the pattern on code units starting at `from`.
pub(crate) fn run<'a>(
    ev: &mut Evaluator<'a, '_>,
    re: &CompiledRegex,
    units: &[u16],
    from: usize,
) -> R<'a, Option<RegexMatch>> {
    if !re.affordable(units.len(), ev.ctx.limits().regex_budget) {
        return Err(ev.decline("regex backtracking budget"));
    }
    ev.tick(units.len() as u64 + 1)?;
    let m = if re.flags.full_unicode() {
        re.regex.find_from_utf16(units, from).next()
    } else {
        re.regex.find_from_ucs2(units, from).next()
    };
    Ok(m.map(|m| RegexMatch {
        start: m.start(),
        end: m.end(),
        caps: m
            .captures
            .iter()
            .map(|r| r.as_ref().map(|r| (r.start, r.end)))
            .collect(),
    }))
}

fn get_last_index<'a>(ev: &mut Evaluator<'a, '_>, o: &Obj<'a>) -> R<'a, f64> {
    let v = ev.get(&Value::Object(o.clone()), &key("lastIndex"))?;
    let n = ev.to_integer(&v)?;
    Ok(n.clamp(0.0, 9007199254740991.0))
}

fn set_last_index<'a>(ev: &mut Evaluator<'a, '_>, o: &Obj<'a>, n: usize) -> R<'a, ()> {
    ev.set(
        &Value::Object(o.clone()),
        &key("lastIndex"),
        Value::Number(n as f64),
    )
}

/// RegExpBuiltinExec.
pub(crate) fn exec_raw<'a>(
    ev: &mut Evaluator<'a, '_>,
    o: &Obj<'a>,
    re: &CompiledRegex,
    units: &[u16],
) -> R<'a, Option<RegexMatch>> {
    let global = re.flags.global || re.flags.sticky;
    let last = if global { get_last_index(ev, o)? } else { 0.0 };
    if last > units.len() as f64 {
        if global {
            set_last_index(ev, o, 0)?;
        }
        return Ok(None);
    }
    let from = last as usize;
    let m = run(ev, re, units, from)?;
    let m = match m {
        Some(m) if re.flags.sticky && m.start != from => None,
        m => m,
    };
    match &m {
        Some(m) if global => set_last_index(ev, o, m.end)?,
        None if global => set_last_index(ev, o, 0)?,
        _ => {}
    }
    Ok(m)
}

fn slice<'a>(ev: &mut Evaluator<'a, '_>, units: &[u16], a: usize, b: usize) -> R<'a, JsStr<'a>> {
    match from_utf16(&units[a..b]) {
        Some(s) => Ok(JsStr::from(s)),
        None => Err(ev.decline("lone surrogate")),
    }
}

/// The groups object of a match, or undefined without named groups.
fn groups_object<'a>(
    ev: &mut Evaluator<'a, '_>,
    re: &CompiledRegex,
    units: &[u16],
    m: &RegexMatch,
) -> R<'a> {
    if re.group_names.iter().all(Option::is_none) {
        return Ok(Value::Undefined);
    }
    let g = ev.alloc(ObjectKind::Ordinary, Value::Null);
    for (i, name) in re.group_names.iter().enumerate().skip(1) {
        if let Some(name) = name {
            let v = match m.caps.get(i - 1).copied().flatten() {
                Some((a, b)) => Value::String(slice(ev, units, a, b)?),
                None => Value::Undefined,
            };
            g.borrow_mut()
                .props
                .insert(JsStr::from(name.clone()), Prop::data(v));
        }
    }
    Ok(Value::Object(g))
}

/// The exec result array.
fn match_array<'a>(
    ev: &mut Evaluator<'a, '_>,
    re: &CompiledRegex,
    s: &JsStr<'a>,
    units: &[u16],
    m: &RegexMatch,
) -> R<'a> {
    if re.flags.has_indices {
        return Err(ev.decline("regex indices"));
    }
    let mut items = vec![Value::String(slice(ev, units, m.start, m.end)?)];
    for c in &m.caps {
        items.push(match c {
            Some((a, b)) => Value::String(slice(ev, units, *a, *b)?),
            None => Value::Undefined,
        });
    }
    let arr = ev.new_array_values(items)?;
    let groups = groups_object(ev, re, units, m)?;
    if let Value::Object(o) = &arr {
        let mut d = o.borrow_mut();
        d.props
            .insert(key("index"), Prop::data(Value::Number(m.start as f64)));
        d.props
            .insert(key("input"), Prop::data(Value::String(s.clone())));
        d.props.insert(key("groups"), Prop::data(groups));
    }
    Ok(arr)
}

fn advance(units: &[u16], i: usize, unicode: bool) -> usize {
    if unicode
        && i + 1 < units.len()
        && (0xd800..0xdc00).contains(&units[i])
        && (0xdc00..0xe000).contains(&units[i + 1])
    {
        i + 2
    } else {
        i + 1
    }
}

pub(crate) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    if n == Native::RegExpCtor {
        let p = arg(args, 0);
        if let Value::Object(o) = &p
            && matches!(o.borrow().kind, ObjectKind::RegExp(_))
            && matches!(arg(args, 1), Value::Undefined)
        {
            return Ok(p);
        }
        return construct(ev, args);
    }
    if let Value::Intrinsic(Intrinsic::RegExpPrototype) = this {
        return match n {
            Native::RegExpSource => Ok(Value::str("(?:)")),
            Native::RegExpFlags => Ok(Value::str("")),
            Native::RegExpToString => Ok(Value::str("/(?:)/")),
            Native::RegExpGlobal
            | Native::RegExpIgnoreCase
            | Native::RegExpMultiline
            | Native::RegExpDotAll
            | Native::RegExpUnicode
            | Native::RegExpUnicodeSets
            | Native::RegExpSticky
            | Native::RegExpHasIndices => Ok(Value::Undefined),
            _ => Err(ev.type_error()),
        };
    }
    let (o, re) = this_regexp(ev, this)?;
    let f = re.flags;
    match n {
        Native::RegExpSource => Ok(Value::String(JsStr::from(re.source.clone()))),
        Native::RegExpFlags => Ok(Value::String(JsStr::from(f.as_string()))),
        Native::RegExpGlobal => Ok(Value::Bool(f.global)),
        Native::RegExpIgnoreCase => Ok(Value::Bool(f.ignore_case)),
        Native::RegExpMultiline => Ok(Value::Bool(f.multiline)),
        Native::RegExpDotAll => Ok(Value::Bool(f.dot_all)),
        Native::RegExpUnicode => Ok(Value::Bool(f.unicode)),
        Native::RegExpUnicodeSets => Ok(Value::Bool(f.unicode_sets)),
        Native::RegExpSticky => Ok(Value::Bool(f.sticky)),
        Native::RegExpHasIndices => Ok(Value::Bool(f.has_indices)),
        Native::RegExpToString => ev.new_string(format!("/{}/{}", re.source, f.as_string())),
        Native::RegExpExec | Native::RegExpTest => {
            let s = ev.to_string(&arg(args, 0))?;
            let units = to_utf16(&s);
            let m = exec_raw(ev, &o, &re, &units)?;
            if n == Native::RegExpTest {
                return Ok(Value::Bool(m.is_some()));
            }
            match m {
                Some(m) => match_array(ev, &re, &s, &units, &m),
                None => Ok(Value::Null),
            }
        }
        _ => Err(ev.decline("unimplemented builtin")),
    }
}

/// The RegExp for String.prototype.match/matchAll/search: the argument if
/// it is a RegExp, otherwise a new one from its string value.
fn coerce_regexp<'a>(
    ev: &mut Evaluator<'a, '_>,
    v: &Value<'a>,
    flags: &str,
) -> R<'a, (Obj<'a>, Arc<CompiledRegex>)> {
    if let Value::Object(o) = v
        && let ObjectKind::RegExp(r) = &o.borrow().kind
    {
        return Ok((o.clone(), r.clone()));
    }
    if v.is_unknown() {
        return Err(ev.decline("unknown pattern"));
    }
    let pattern = if matches!(v, Value::Undefined) {
        String::new()
    } else {
        ev.to_string(v)?.to_string()
    };
    let re = create(ev, &pattern, flags, false)?;
    this_regexp(ev, &re)
}

pub(crate) fn is_regexp(v: &Value<'_>) -> bool {
    matches!(v, Value::Object(o) if matches!(o.borrow().kind, ObjectKind::RegExp(_)))
}

/// String.prototype.match.
pub(crate) fn string_match<'a>(ev: &mut Evaluator<'a, '_>, s: JsStr<'a>, pat: &Value<'a>) -> R<'a> {
    let (o, re) = coerce_regexp(ev, pat, "")?;
    let units = to_utf16(&s);
    if !re.flags.global {
        return match exec_raw(ev, &o, &re, &units)? {
            Some(m) => match_array(ev, &re, &s, &units, &m),
            None => Ok(Value::Null),
        };
    }
    set_last_index(ev, &o, 0)?;
    let mut out = Vec::new();
    while let Some(m) = exec_raw(ev, &o, &re, &units)? {
        out.push(Value::String(slice(ev, &units, m.start, m.end)?));
        if m.start == m.end {
            let li = get_last_index(ev, &o)? as usize;
            set_last_index(ev, &o, advance(&units, li, re.flags.full_unicode()))?;
        }
    }
    if out.is_empty() {
        Ok(Value::Null)
    } else {
        ev.new_array_values(out)
    }
}

/// String.prototype.matchAll.
pub(crate) fn string_match_all<'a>(
    ev: &mut Evaluator<'a, '_>,
    s: JsStr<'a>,
    pat: &Value<'a>,
) -> R<'a> {
    if is_regexp(pat) {
        let (_, re) = this_regexp(ev, pat)?;
        if !re.flags.global {
            return Err(ev.type_error());
        }
    }
    let (src_obj, src) = coerce_regexp(ev, pat, "g")?;
    // matchAll works on a clone that starts at the source's lastIndex.
    let start = if is_regexp(pat) {
        get_last_index(ev, &src_obj)? as usize
    } else {
        0
    };
    let units = to_utf16(&s);
    let mut items = Vec::new();
    let mut last = start;
    let sticky = src.flags.sticky;
    loop {
        if last > units.len() {
            break;
        }
        let Some(m) = run(ev, &src, &units, last)? else {
            break;
        };
        if sticky && m.start != last {
            break;
        }
        items.push(match_array(ev, &src, &s, &units, &m)?);
        last = if m.start == m.end {
            advance(&units, m.end, src.flags.full_unicode())
        } else {
            m.end
        };
        if !src.flags.global {
            break;
        }
    }
    Ok(ev.new_iterator(IterState::List { items, index: 0 }))
}

/// String.prototype.search.
pub(crate) fn string_search<'a>(
    ev: &mut Evaluator<'a, '_>,
    s: JsStr<'a>,
    pat: &Value<'a>,
) -> R<'a> {
    let (_, re) = coerce_regexp(ev, pat, "")?;
    let units = to_utf16(&s);
    let m = run(ev, &re, &units, 0)?;
    let m = match m {
        Some(m) if re.flags.sticky && m.start != 0 => None,
        m => m,
    };
    Ok(Value::Number(m.map_or(-1.0, |m| m.start as f64)))
}

/// GetSubstitution for a replacement template.
pub(crate) fn substitute<'a>(
    ev: &mut Evaluator<'a, '_>,
    template: &str,
    units: &[u16],
    m: &RegexMatch,
    named: &Value<'a>,
) -> R<'a, String> {
    let mut out = String::new();
    let t: Vec<char> = template.chars().collect();
    let mut i = 0;
    let ncap = m.caps.len();
    let cap = |ev: &mut Evaluator<'a, '_>, idx: usize| -> R<'a, String> {
        match m.caps.get(idx - 1).copied().flatten() {
            Some((a, b)) => Ok(slice(ev, units, a, b)?.to_string()),
            None => Ok(String::new()),
        }
    };
    while i < t.len() {
        let c = t[i];
        if c != '$' || i + 1 >= t.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let d = t[i + 1];
        match d {
            '$' => {
                out.push('$');
                i += 2;
            }
            '&' => {
                out.push_str(&slice(ev, units, m.start, m.end)?);
                i += 2;
            }
            '`' => {
                out.push_str(&slice(ev, units, 0, m.start)?);
                i += 2;
            }
            '\'' => {
                out.push_str(&slice(ev, units, m.end.min(units.len()), units.len())?);
                i += 2;
            }
            '0'..='9' => {
                let d1 = d.to_digit(10).unwrap_or(0) as usize;
                let two = t
                    .get(i + 2)
                    .and_then(|c| c.to_digit(10))
                    .map(|d2| d1 * 10 + d2 as usize);
                if let Some(nn) = two.filter(|&nn| nn >= 1 && nn <= ncap) {
                    out.push_str(&cap(ev, nn)?);
                    i += 3;
                } else if d1 >= 1 && d1 <= ncap {
                    out.push_str(&cap(ev, d1)?);
                    i += 2;
                } else {
                    out.push('$');
                    i += 1;
                }
            }
            '<' => {
                if matches!(named, Value::Undefined) {
                    out.push('$');
                    i += 1;
                    continue;
                }
                let rest: String = t[i + 2..].iter().collect();
                match rest.find('>') {
                    None => {
                        out.push('$');
                        i += 1;
                    }
                    Some(end) => {
                        let name = &rest[..end];
                        let v = ev.get(named, &JsStr::from(name.to_owned()))?;
                        if !matches!(v, Value::Undefined) {
                            out.push_str(&ev.to_string(&v)?);
                        }
                        i += 2 + name.chars().count() + 1;
                    }
                }
            }
            _ => {
                out.push('$');
                i += 1;
            }
        }
    }
    Ok(out)
}

/// RegExp.prototype[Symbol.replace].
pub(crate) fn regexp_replace<'a>(
    ev: &mut Evaluator<'a, '_>,
    s: JsStr<'a>,
    rx: &Value<'a>,
    replacement: &Value<'a>,
    all: bool,
) -> R<'a> {
    let (o, re) = this_regexp(ev, rx)?;
    if all && !re.flags.global {
        return Err(ev.type_error());
    }
    let functional = ev.is_callable(replacement);
    let template = if functional {
        None
    } else {
        if replacement.is_unknown() {
            return Err(ev.decline("unknown replacement"));
        }
        Some(ev.to_string(replacement)?)
    };
    let units = to_utf16(&s);
    let mut matches = Vec::new();
    if re.flags.global {
        set_last_index(ev, &o, 0)?;
        while let Some(m) = exec_raw(ev, &o, &re, &units)? {
            if m.start == m.end {
                let li = get_last_index(ev, &o)? as usize;
                set_last_index(ev, &o, advance(&units, li, re.flags.full_unicode()))?;
            }
            matches.push(m);
        }
    } else if let Some(m) = exec_raw(ev, &o, &re, &units)? {
        matches.push(m);
    }
    let mut out = String::new();
    let mut next = 0usize;
    for m in &matches {
        let groups = groups_object(ev, &re, &units, m)?;
        let rep = match &template {
            Some(t) => substitute(ev, t, &units, m, &groups)?,
            None => {
                let mut call_args = vec![Value::String(slice(ev, &units, m.start, m.end)?)];
                for c in &m.caps {
                    call_args.push(match c {
                        Some((a, b)) => Value::String(slice(ev, &units, *a, *b)?),
                        None => Value::Undefined,
                    });
                }
                call_args.push(Value::Number(m.start as f64));
                call_args.push(Value::String(s.clone()));
                if !matches!(groups, Value::Undefined) {
                    call_args.push(groups);
                }
                let r = ev.call(replacement, Value::Undefined, &call_args)?;
                ev.to_string(&r)?.to_string()
            }
        };
        if m.start >= next {
            out.push_str(&slice(ev, &units, next, m.start)?);
            out.push_str(&rep);
            next = m.end;
        }
        ev.check_string_len(out.len())?;
    }
    if next < units.len() {
        out.push_str(&slice(ev, &units, next, units.len())?);
    }
    ev.new_string(out)
}

/// RegExp.prototype[Symbol.split].
pub(crate) fn regexp_split<'a>(
    ev: &mut Evaluator<'a, '_>,
    s: JsStr<'a>,
    rx: &Value<'a>,
    limit: u32,
) -> R<'a> {
    let (_, re) = this_regexp(ev, rx)?;
    let units = to_utf16(&s);
    let mut out: Vec<Value<'a>> = Vec::new();
    if limit == 0 {
        return ev.new_array_values(out);
    }
    let size = units.len();
    if size == 0 {
        let m = run(ev, &re, &units, 0)?;
        if m.is_some_and(|m| m.start == 0) {
            return ev.new_array_values(out);
        }
        return ev.new_array_values(vec![Value::String(s)]);
    }
    let unicode = re.flags.full_unicode();
    let mut p = 0usize;
    let mut q = 0usize;
    while q < size {
        let Some(m) = run(ev, &re, &units, q)? else {
            break;
        };
        if m.start >= size {
            break;
        }
        q = m.start;
        let e = m.end.min(size);
        if e == p {
            q = advance(&units, q, unicode);
            continue;
        }
        out.push(Value::String(slice(ev, &units, p, q)?));
        if out.len() as u32 == limit {
            return ev.new_array_values(out);
        }
        p = e;
        for c in &m.caps {
            out.push(match c {
                Some((a, b)) => Value::String(slice(ev, &units, *a, *b)?),
                None => Value::Undefined,
            });
            if out.len() as u32 == limit {
                return ev.new_array_values(out);
            }
        }
        q = p;
    }
    out.push(Value::String(slice(ev, &units, p, size)?));
    ev.new_array_values(out)
}
