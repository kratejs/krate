//! `RegExp` as a program sees it beyond `exec`: the methods a string method
//! hands its work to, which a class or an object may replace, and the
//! constructor. A regular expression nobody touched keeps the direct code of
//! the string methods.

use crate::builtins::{regex_exec, sub};
use crate::object::{C, HIDDEN, IterState, Kind, Obj, W};
use crate::rt::{Cx, FnInfo, FnKind, P, arg};
use crate::value::{Atom, Builder, JsStr, R, V, View};

/// In `IterState::Matches`: what the iteration of `matchAll` does next.
pub const GLOBAL: u8 = 1;
pub const UNICODE: u8 = 2;
pub const DONE: u8 = 4;

fn is(f: V<'_>, info: &'static FnInfo) -> bool {
    f.obj()
        .and_then(Obj::func)
        .is_some_and(|f| std::ptr::eq(f.info, info))
}

/// What `this` or `pattern[@@..]` of a string method does when it is not the
/// direct code: `None` for a string method to go on itself.
pub(crate) fn delegate<'g>(
    cx: Cx<'g>,
    this: V<'g>,
    pattern: V<'g>,
    name: Atom,
    second: Option<V<'g>>,
) -> R<'g, Option<V<'g>>> {
    if !matches!(pattern, V::Obj(_)) {
        return Ok(None);
    }
    let f = cx.get_atom(pattern, name)?;
    if f.nullish() {
        return Ok(None);
    }
    let direct = [&MATCH, &MATCH_ALL, &REPLACE, &SEARCH, &SPLIT]
        .into_iter()
        .any(|info| is(f, info));
    if direct
        && name != cx.names.search
        && matches!(&pattern, V::Obj(o) if matches!(o.kind, Kind::Regex(_)))
        && is(cx.get_named(pattern, "exec")?, &EXEC)
    {
        return Ok(None);
    }
    let mut args = vec![this];
    args.extend(second);
    cx.call(f, pattern, &args).map(Some)
}

/// `replaceAll` and `matchAll` take no expression without `g`.
pub(crate) fn needs_global<'g>(cx: Cx<'g>, pattern: V<'g>) -> R<'g, ()> {
    if !is_regexp(cx, pattern)? {
        return Ok(());
    }
    let flags = cx.get_named(pattern, "flags")?;
    if flags.nullish() || !cx.to_string(flags)?.contains('g') {
        return cx.type_error("the regular expression needs the g flag");
    }
    Ok(())
}

pub(crate) fn is_regexp<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, bool> {
    let V::Obj(o) = v else {
        return Ok(false);
    };
    let m = cx.get_atom(v, cx.names.match_)?;
    Ok(match m {
        V::Undef => matches!(o.kind, Kind::Regex(_)),
        m => m.truthy(),
    })
}

fn object<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, V<'g>> {
    match v {
        V::Obj(_) => Ok(v),
        _ => cx.type_error("this is not an object"),
    }
}

/// `RegExpExec`: what `exec` of the object says.
fn exec_any<'g>(cx: Cx<'g>, r: V<'g>, s: &'g JsStr) -> R<'g> {
    let f = cx.get_named(r, "exec")?;
    if f.obj().and_then(Obj::func).is_some() && !is(f, &EXEC) {
        let out = cx.call(f, r, &[V::Str(s)])?;
        return match out {
            V::Obj(_) | V::Null => Ok(out),
            _ => cx.type_error("exec gave neither an object nor null"),
        };
    }
    match r {
        V::Obj(o) if matches!(o.kind, Kind::Regex(_)) => regex_exec(cx, o, s),
        _ => cx.type_error("this is not a RegExp"),
    }
}

fn length<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, usize> {
    let n = cx.to_num(v)?;
    Ok(if n.is_nan() { 0 } else { n.max(0.0) as usize })
}

fn last_index<'g>(cx: Cx<'g>, r: V<'g>) -> R<'g, usize> {
    let v = cx.get_atom(r, cx.names.last_index)?;
    length(cx, v)
}

fn set_last_index<'g>(cx: Cx<'g>, r: V<'g>, at: usize) -> R<'g, ()> {
    cx.set_atom(r, cx.names.last_index, V::Num(at as f64))
}

/// `AdvanceStringIndex`.
fn advance(s: &JsStr, at: usize, unicode: bool) -> usize {
    let pair = unicode
        && s.unit(at).is_some_and(|u| (0xd800..0xdc00).contains(&u))
        && s.unit(at + 1).is_some_and(|u| (0xdc00..0xe000).contains(&u));
    at + if pair { 2 } else { 1 }
}

/// After a match of nothing the next one starts further on.
fn advance_empty<'g>(cx: Cx<'g>, r: V<'g>, m: V<'g>, s: &'g JsStr, unicode: bool) -> R<'g, ()> {
    let matched = cx.index(m, V::Num(0.0))?;
    if cx.to_js(matched)?.is_empty() {
        let at = last_index(cx, r)?;
        set_last_index(cx, r, advance(s, at, unicode))?;
    }
    Ok(())
}

fn flags_of<'g>(cx: Cx<'g>, r: V<'g>) -> R<'g, String> {
    let flags = cx.get_named(r, "flags")?;
    cx.to_string(flags)
}

fn unicode(flags: &str) -> bool {
    flags.contains('u') || flags.contains('v')
}

fn match_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let s = cx.to_js(arg(args, 0))?;
    let flags = flags_of(cx, this)?;
    if !flags.contains('g') {
        return exec_any(cx, this, s);
    }
    set_last_index(cx, this, 0)?;
    let mut out = Vec::new();
    loop {
        let m = exec_any(cx, this, s)?;
        if m.nullish() {
            break;
        }
        let matched = cx.index(m, V::Num(0.0))?;
        out.push(V::Str(cx.to_js(matched)?));
        advance_empty(cx, this, m, s, unicode(&flags))?;
    }
    Ok(if out.is_empty() { V::Null } else { cx.array(out) })
}

/// `GetSubstitution`: `$1`, `$<name>`, `$&` and `$$` in a replacement.
#[allow(clippy::too_many_arguments)]
pub(crate) fn substitute<'g>(
    cx: Cx<'g>,
    out: &mut Builder,
    by: &[u16],
    s: &[u16],
    at: usize,
    matched: &[u16],
    captures: &[V<'g>],
    named: V<'g>,
) -> R<'g, ()> {
    let digit = |i: usize| {
        by.get(i)
            .and_then(|u| char::from_u32(u32::from(*u))?.to_digit(10))
            .map(|d| d as usize)
    };
    let mut i = 0;
    while i < by.len() {
        let next = by.get(i + 1).copied().unwrap_or(0);
        if by[i] != u16::from(b'$') {
            out.units(&by[i..=i]);
            i += 1;
            continue;
        }
        i += 2;
        match u8::try_from(next).unwrap_or(0) {
            b'$' => out.str("$"),
            b'&' => out.units(matched),
            b'`' => out.units(&s[..at.min(s.len())]),
            b'\'' => out.units(&s[(at + matched.len()).min(s.len())..]),
            b'0'..=b'9' => {
                let one = digit(i - 1).unwrap_or(0);
                let two = digit(i)
                    .map(|d| one * 10 + d)
                    .filter(|n| (1..=captures.len()).contains(n));
                let n = match two {
                    Some(n) => {
                        i += 1;
                        n
                    }
                    None => one,
                };
                if (1..=captures.len()).contains(&n) {
                    if !matches!(captures[n - 1], V::Undef) {
                        out.js(cx.to_js(captures[n - 1])?);
                    }
                } else {
                    out.str("$");
                    i -= 1;
                }
            }
            b'<' if !matches!(named, V::Undef) => {
                match by[i..].iter().position(|u| *u == u16::from(b'>')) {
                    Some(end) => {
                        let name = cx.to_key(cx.text(crate::value::Text::from_units(&by[i..i + end])))?;
                        let v = cx.get_atom(named, name)?;
                        if !matches!(v, V::Undef) {
                            out.js(cx.to_js(v)?);
                        }
                        i += end + 1;
                    }
                    None => out.str("$<"),
                }
            }
            _ => {
                out.str("$");
                i -= 1;
            }
        }
    }
    Ok(())
}

fn replace_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let s = cx.to_js(arg(args, 0))?;
    let su = s.units();
    let by = arg(args, 1);
    let call = cx.type_of(by) == "function";
    let template = if call {
        None
    } else {
        Some(cx.to_js(by)?.units().into_owned())
    };
    let flags = flags_of(cx, this)?;
    let global = flags.contains('g');
    if global {
        set_last_index(cx, this, 0)?;
    }
    let mut results = Vec::new();
    loop {
        let m = exec_any(cx, this, s)?;
        if m.nullish() {
            break;
        }
        results.push(m);
        if !global {
            break;
        }
        advance_empty(cx, this, m, s, unicode(&flags))?;
    }
    let mut out = Builder::default();
    let mut done = 0;
    for m in results {
        let n = cx.get_atom(m, cx.names.length)?;
        let n = length(cx, n)?.saturating_sub(1);
        let matched = cx.index(m, V::Num(0.0))?;
        let matched = cx.to_js(matched)?;
        let at = cx.get_named(m, "index")?;
        let at = length(cx, at)?.min(su.len());
        let mut captures = Vec::new();
        for i in 1..=n {
            let c = cx.index(m, V::Num(i as f64))?;
            captures.push(match c {
                V::Undef => c,
                c => V::Str(cx.to_js(c)?),
            });
        }
        let named = cx.get_named(m, "groups")?;
        let mut piece = Builder::default();
        if let Some(template) = &template {
            if matches!(named, V::Null) {
                return cx.type_error("groups is null");
            }
            let units = matched.units();
            substitute(cx, &mut piece, template, &su, at, &units, &captures, named)?;
        } else {
            let mut a = vec![V::Str(matched)];
            a.extend(&captures);
            a.push(V::Num(at as f64));
            a.push(V::Str(s));
            if !matches!(named, V::Undef) {
                a.push(named);
            }
            let r = cx.call(by, V::Undef, &a)?;
            piece.js(cx.to_js(r)?);
        }
        if at >= done {
            out.units(&su[done..at]);
            out.js(cx.to_js(cx.text(piece.finish()))?);
            done = (at + matched.len()).min(su.len());
        }
    }
    out.units(&su[done..]);
    Ok(cx.text(out.finish()))
}

fn search_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let s = cx.to_js(arg(args, 0))?;
    let before = cx.get_atom(this, cx.names.last_index)?;
    if !matches!(before, V::Num(n) if n == 0.0 && n.is_sign_positive()) {
        set_last_index(cx, this, 0)?;
    }
    let m = exec_any(cx, this, s)?;
    let after = cx.get_atom(this, cx.names.last_index)?;
    if !after.strict_eq(before) {
        cx.set_atom(this, cx.names.last_index, before)?;
    }
    if m.nullish() {
        return Ok(V::Num(-1.0));
    }
    cx.get_named(m, "index")
}

/// The constructor a copy of `r` is made with.
fn species<'g>(cx: Cx<'g>, r: V<'g>) -> R<'g, V<'g>> {
    let own = cx.get_atom(V::Obj(cx.proto(P::RegExp)), cx.names.constructor)?;
    let c = cx.get_atom(r, cx.names.constructor)?;
    if matches!(c, V::Undef) {
        return Ok(own);
    }
    if !matches!(c, V::Obj(_)) {
        return cx.type_error("constructor is not an object");
    }
    let s = cx.get_atom(c, cx.names.species)?;
    Ok(if s.nullish() { own } else { s })
}

fn split_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let s = cx.to_js(arg(args, 0))?;
    let c = species(cx, this)?;
    let flags = flags_of(cx, this)?;
    let sticky = if flags.contains('y') {
        flags.clone()
    } else {
        format!("{flags}y")
    };
    let splitter = cx.construct(c, &[this, cx.str(&sticky)])?;
    let limit = match arg(args, 1) {
        V::Undef => u32::MAX,
        l => crate::ops::to_int32(cx.to_num(l)?) as u32,
    } as usize;
    let mut out = Vec::new();
    if limit == 0 {
        return Ok(cx.array(out));
    }
    let size = s.len();
    if size == 0 {
        if exec_any(cx, splitter, s)?.nullish() {
            out.push(V::Str(s));
        }
        return Ok(cx.array(out));
    }
    let (mut p, mut q) = (0, 0);
    while q < size {
        set_last_index(cx, splitter, q)?;
        let m = exec_any(cx, splitter, s)?;
        if m.nullish() {
            q = advance(s, q, unicode(&flags));
            continue;
        }
        let e = last_index(cx, splitter)?.min(size);
        if e == p {
            q = advance(s, q, unicode(&flags));
            continue;
        }
        out.push(sub(cx, s, p, q));
        if out.len() == limit {
            return Ok(cx.array(out));
        }
        p = e;
        let n = cx.get_atom(m, cx.names.length)?;
        for i in 1..length(cx, n)? {
            out.push(cx.index(m, V::Num(i as f64))?);
            if out.len() == limit {
                return Ok(cx.array(out));
            }
        }
        q = p;
    }
    out.push(sub(cx, s, p, size));
    Ok(cx.array(out))
}

fn match_all_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let s = cx.to_js(arg(args, 0))?;
    let c = species(cx, this)?;
    let flags = flags_of(cx, this)?;
    let matcher = cx.construct(c, &[this, cx.str(&flags)])?;
    let at = last_index(cx, this)?;
    set_last_index(cx, matcher, at)?;
    let V::Obj(matcher) = matcher else {
        return cx.type_error("the species is no RegExp");
    };
    let mut how = 0;
    if flags.contains('g') {
        how |= GLOBAL;
    }
    if unicode(&flags) {
        how |= UNICODE;
    }
    Ok(cx.match_iterator(IterState::Matches(matcher, s, how)))
}

/// One step of the iterator of `matchAll`.
pub(crate) fn next_match<'g>(
    cx: Cx<'g>,
    r: &'g Obj<'g>,
    s: &'g JsStr,
    how: &mut u8,
) -> R<'g, Option<V<'g>>> {
    if *how & DONE != 0 {
        return Ok(None);
    }
    let m = exec_any(cx, V::Obj(r), s)?;
    if m.nullish() {
        *how |= DONE;
        return Ok(None);
    }
    if *how & GLOBAL == 0 {
        *how |= DONE;
    } else {
        advance_empty(cx, V::Obj(r), m, s, *how & UNICODE != 0)?;
    }
    Ok(Some(m))
}

fn exec_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    match this {
        V::Obj(o) if matches!(o.kind, Kind::Regex(_)) => {
            regex_exec(cx, o, cx.to_js(arg(args, 0))?)
        }
        _ => cx.type_error("not a regular expression"),
    }
}

fn test_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let s = cx.to_js(arg(args, 0))?;
    // With nothing to remember and `exec` as it was, no match is built.
    if let V::Obj(o) = this
        && let Kind::Regex(r) = &o.kind
        && !r.flags.contains(['g', 'y'])
        && is(cx.get_named(this, "exec")?, &EXEC)
    {
        let found = match s.view() {
            View::Ascii(t) => r.re.find_from_ascii(t, 0).next(),
            View::Wide(t) => r.re.find_from_utf16(t, 0).next(),
        };
        return Ok(V::Bool(found.is_some()));
    }
    Ok(V::Bool(!exec_any(cx, this, s)?.nullish()))
}

fn to_string_method<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let source = cx.get_named(this, "source")?;
    let source = cx.to_string(source)?;
    let flags = flags_of(cx, this)?;
    Ok(cx.str(&format!("/{source}/{flags}")))
}

fn flags_getter<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    object(cx, this)?;
    let mut out = String::new();
    for (name, flag) in [
        ("hasIndices", 'd'),
        ("global", 'g'),
        ("ignoreCase", 'i'),
        ("multiline", 'm'),
        ("dotAll", 's'),
        ("unicode", 'u'),
        ("unicodeSets", 'v'),
        ("sticky", 'y'),
    ] {
        if cx.get_named(this, name)?.truthy() {
            out.push(flag);
        }
    }
    Ok(cx.str(&out))
}

fn escape<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let V::Str(s) = arg(args, 0) else {
        return cx.type_error("RegExp.escape takes a string");
    };
    let mut out = String::new();
    for (i, c) in char::decode_utf16(s.units().iter().copied()).enumerate() {
        let c = match c {
            Ok(c) => c,
            Err(lone) => {
                out.push_str(&format!("\\u{:04x}", lone.unpaired_surrogate()));
                continue;
            }
        };
        match c {
            _ if i == 0 && c.is_ascii_alphanumeric() => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            '^' | '$' | '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
            | '/' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            ',' | '-' | '=' | '<' | '>' | '#' | '&' | '!' | '%' | ':' | ';' | '@' | '~' | '\''
            | '`' | '"' | ' ' | '\u{a0}' => out.push_str(&format!("\\x{:02x}", c as u32)),
            '\u{feff}' | '\u{2028}' | '\u{2029}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{202f}' | '\u{205f}' | '\u{3000}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    Ok(cx.str(&out))
}

fn species_itself<'g>(_: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    Ok(this)
}

fn constructor<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let target = cx.new_target.replace(V::Undef);
    let (pattern, flags) = (arg(args, 0), arg(args, 1));
    let like = is_regexp(cx, pattern)?;
    if matches!(target, V::Undef) && like && matches!(flags, V::Undef) {
        let c = cx.get_atom(pattern, cx.names.constructor)?;
        if c.strict_eq(cx.get_atom(V::Obj(cx.proto(P::RegExp)), cx.names.constructor)?) {
            return Ok(pattern);
        }
    }
    let (source, flags) = match pattern {
        V::Obj(Obj {
            kind: Kind::Regex(r),
            ..
        }) => (
            r.source.clone(),
            match flags {
                V::Undef => r.flags.clone(),
                f => cx.to_string(f)?,
            },
        ),
        p => {
            let (source, mut flags) = if like {
                let source = cx.get_named(p, "source")?;
                let given = match flags {
                    V::Undef => cx.get_named(p, "flags")?,
                    f => f,
                };
                (source, given)
            } else {
                (p, flags)
            };
            let source = match source {
                V::Undef => String::new(),
                s => cx.to_string(s)?,
            };
            if matches!(flags, V::Undef) {
                flags = cx.str("");
            }
            (source, cx.to_string(flags)?)
        }
    };
    let made = cx.regex(&source, &flags)?;
    // A class that extends it.
    if let (V::Obj(o), V::Obj(_)) = (made, target)
        && let V::Obj(proto) = cx.get_atom(target, cx.names.prototype)?
    {
        cx.set_proto(o, Some(proto));
    }
    Ok(made)
}

static CONSTRUCTOR: FnInfo = FnInfo::new("RegExp", constructor, 2, FnKind::Ctor);
static EXEC: FnInfo = FnInfo::new("exec", exec_method, 1, FnKind::Arrow);
static TEST: FnInfo = FnInfo::new("test", test_method, 1, FnKind::Arrow);
static TO_STRING: FnInfo = FnInfo::new("toString", to_string_method, 0, FnKind::Arrow);
static MATCH: FnInfo = FnInfo::new("[Symbol.match]", match_method, 1, FnKind::Arrow);
static MATCH_ALL: FnInfo = FnInfo::new("[Symbol.matchAll]", match_all_method, 1, FnKind::Arrow);
static REPLACE: FnInfo = FnInfo::new("[Symbol.replace]", replace_method, 2, FnKind::Arrow);
static SEARCH: FnInfo = FnInfo::new("[Symbol.search]", search_method, 1, FnKind::Arrow);
static SPLIT: FnInfo = FnInfo::new("[Symbol.split]", split_method, 2, FnKind::Arrow);
static FLAGS: FnInfo = FnInfo::new("get flags", flags_getter, 0, FnKind::Arrow);
static SPECIES: FnInfo = FnInfo::new("get [Symbol.species]", species_itself, 0, FnKind::Arrow);
static ESCAPE: FnInfo = FnInfo::new("escape", escape, 1, FnKind::Arrow);

/// `RegExp` and its prototype, after the getters of the flags.
pub(crate) fn install<'g>(cx: Cx<'g>) {
    let f = cx.add_class(&CONSTRUCTOR, P::RegExp, &[]);
    let get = Some(cx.func(&SPECIES, &[]));
    cx.define_acc(f, cx.names.species, get, None, C);
    cx.define(f, cx.atom("escape"), cx.func(&ESCAPE, &[]), HIDDEN);
    let proto = cx.proto(P::RegExp);
    for (name, info) in [
        (cx.atom("exec"), &EXEC),
        (cx.atom("test"), &TEST),
        (cx.atom("toString"), &TO_STRING),
        (cx.names.match_, &MATCH),
        (cx.names.match_all, &MATCH_ALL),
        (cx.names.replace, &REPLACE),
        (cx.names.search, &SEARCH),
        (cx.names.split, &SPLIT),
    ] {
        cx.define(proto, name, cx.func(info, &[]), W | C);
    }
}

/// Replaces the getter of `flags`, which the other getters are made with.
pub(crate) fn install_flags<'g>(cx: Cx<'g>) {
    let get = Some(cx.func(&FLAGS, &[]));
    cx.define_acc(cx.proto(P::RegExp), cx.atom("flags"), get, None, C);
    let proto = cx.proto(P::MatchIterator);
    cx.set_proto(proto, Some(cx.proto(P::Iterator)));
    cx.define(
        proto,
        cx.names.to_string_tag,
        cx.str("RegExp String Iterator"),
        C,
    );
}
