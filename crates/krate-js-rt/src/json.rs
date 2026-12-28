//! `JSON`.
//!
//! Lists of records are what most of it is: objects with the same names in the
//! same order. The parser remembers how such an object went and compares the
//! text with that before it looks for names; the writer goes through the slots
//! of a shape. Both do what a script can notice (`toJSON`, a replacer, a
//! getter, a reviver) in the order the language has.

use crate::array_api::is_array;
use crate::object::{DEFAULT, Kind, Obj, SHARED, Shape};
use crate::rt::{Cx, P, arg};
use crate::text::{self, Digits};
use crate::value::{Atom, JsStr, R, Text, V, View};
use std::fmt::Write;
use std::rc::Rc;

/// An object as the last one that began with the same name.
struct Template<'g> {
    names: Vec<(String, Atom)>,
    shape: &'g Shape<'g>,
}
const TEMPLATES: usize = 16;

struct Parser<'a, 'g> {
    cx: Cx<'g>,
    text: &'a str,
    i: usize,
    /// The items and values of what is open.
    values: Vec<V<'g>>,
    templates: [Option<Template<'g>>; TEMPLATES],
}

impl<'a, 'g> Parser<'a, 'g> {
    #[cold]
    fn fail<T>(&self) -> R<'g, T> {
        let what = match self.text.get(self.i..).and_then(|s| s.chars().next()) {
            Some(c) => format!("Unexpected token '{c}' in JSON at position {}", self.i),
            None => "Unexpected end of JSON input".to_string(),
        };
        self.cx.throw(self.cx.error(P::SyntaxError, &what))
    }

    #[inline(always)]
    fn at(&self) -> Option<u8> {
        self.text.as_bytes().get(self.i).copied()
    }

    /// What comes after white space.
    #[inline(always)]
    fn next(&mut self) -> Option<u8> {
        loop {
            match self.at() {
                Some(b' ' | b'\n' | b'\r' | b'\t') => self.i += 1,
                b => return b,
            }
        }
    }

    #[inline(always)]
    fn eat(&mut self, b: u8) -> bool {
        let is = self.next() == Some(b);
        self.i += usize::from(is);
        is
    }

    /// The text up to the closing quote, when nothing in it is escaped.
    fn plain_string(&mut self) -> Option<&'a str> {
        let rest = &self.text.as_bytes()[self.i..];
        let n = rest
            .iter()
            .position(|b| matches!(b, b'"' | b'\\' | 0..=31))?;
        if rest[n] != b'"' {
            return None;
        }
        let s = &self.text[self.i..self.i + n];
        self.i += n + 1;
        Some(s)
    }

    /// The same with escapes.
    fn units(&mut self) -> R<'g, Vec<u16>> {
        let mut out = Vec::new();
        loop {
            let start = self.i;
            while !matches!(self.at(), None | Some(b'"' | b'\\' | 0..=31)) {
                self.i += 1;
            }
            out.extend(self.text[start..self.i].encode_utf16());
            match self.at() {
                Some(b'"') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b'\\') => {}
                _ => return self.fail(),
            }
            self.i += 1;
            let unit = match self.at() {
                Some(c @ (b'"' | b'\\' | b'/')) => c,
                Some(b'b') => 8,
                Some(b'f') => 12,
                Some(b'n') => b'\n',
                Some(b'r') => b'\r',
                Some(b't') => b'\t',
                Some(b'u') => {
                    let hex = self.text.get(self.i + 1..self.i + 5);
                    let hex = hex.filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
                    let Some(u) = hex.and_then(|h| u16::from_str_radix(h, 16).ok()) else {
                        return self.fail();
                    };
                    self.i += 5;
                    out.push(u);
                    continue;
                }
                _ => return self.fail(),
            };
            self.i += 1;
            out.push(u16::from(unit));
        }
    }

    fn string(&mut self) -> R<'g> {
        let text = match self.plain_string() {
            Some(s) => text::text(s),
            None => Text::from_units(&self.units()?),
        };
        Ok(self.cx.text(text))
    }

    fn number(&mut self) -> R<'g> {
        let start = self.i;
        self.i += usize::from(self.at() == Some(b'-'));
        let first = self.i;
        let mut n = 0u64;
        while let Some(d @ b'0'..=b'9') = self.at() {
            n = n.wrapping_mul(10).wrapping_add(u64::from(d - b'0'));
            self.i += 1;
        }
        let digits = self.i - first;
        if digits == 0 || (digits > 1 && self.text.as_bytes()[first] == b'0') {
            self.i = first + usize::from(digits > 0);
            return self.fail();
        }
        if !matches!(self.at(), Some(b'.' | b'e' | b'E')) && digits <= 15 {
            let n = n as f64;
            return Ok(V::Num(if first > start { -n } else { n }));
        }
        let digits = |p: &mut Self| {
            let from = p.i;
            while matches!(p.at(), Some(b'0'..=b'9')) {
                p.i += 1;
            }
            p.i > from
        };
        if self.at() == Some(b'.') {
            self.i += 1;
            if !digits(self) {
                return self.fail();
            }
        }
        if matches!(self.at(), Some(b'e' | b'E')) {
            self.i += 1;
            self.i += usize::from(matches!(self.at(), Some(b'+' | b'-')));
            if !digits(self) {
                return self.fail();
            }
        }
        match self.text[start..self.i].parse() {
            Ok(n) => Ok(V::Num(n)),
            Err(_) => self.fail(),
        }
    }

    fn word(&mut self, word: &str, v: V<'g>) -> R<'g> {
        if self.text.as_bytes()[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            return Ok(v);
        }
        self.fail()
    }

    fn value(&mut self) -> R<'g> {
        match self.next() {
            Some(b'"') => {
                self.i += 1;
                self.string()
            }
            Some(b'{') => {
                self.i += 1;
                self.cx.check_stack()?;
                self.object()
            }
            Some(b'[') => {
                self.i += 1;
                self.cx.check_stack()?;
                self.array()
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.word("true", V::Bool(true)),
            Some(b'f') => self.word("false", V::Bool(false)),
            Some(b'n') => self.word("null", V::Null),
            _ => self.fail(),
        }
    }

    fn array(&mut self) -> R<'g> {
        let start = self.values.len();
        if !self.eat(b']') {
            loop {
                let v = self.value()?;
                self.values.push(v);
                if self.eat(b']') {
                    break;
                }
                if !self.eat(b',') {
                    return self.fail();
                }
            }
        }
        let out = self.cx.array_of(&self.values[start..]);
        self.values.truncate(start);
        Ok(out)
    }

    /// A name and the colon behind it.
    fn name(&mut self) -> R<'g, Atom> {
        if !self.eat(b'"') {
            return self.fail();
        }
        let a = match self.plain_string() {
            Some(s) => self.cx.made_atom(s),
            None => {
                let units = self.units()?;
                let s = self.cx.text(Text::from_units(&units));
                self.cx.property_key(s)?
            }
        };
        match self.eat(b':') {
            true => Ok(a),
            false => self.fail(),
        }
    }

    /// Goes past `name":`, when that is what comes.
    #[inline(always)]
    fn is_name(&mut self, name: &str) -> bool {
        let rest = &self.text.as_bytes()[self.i..];
        let n = name.len();
        let is = rest.len() > n + 1 && rest[n + 1] == b':' && rest[n] == b'"';
        let is = is && &rest[..n] == name.as_bytes();
        self.i += if is { n + 2 } else { 0 };
        is
    }

    fn object(&mut self) -> R<'g> {
        if self.eat(b'}') {
            return Ok(V::Obj(self.cx.object()));
        }
        let start = self.values.len();
        let first = self.next().is_some_and(|b| b == b'"');
        let first = self.text.as_bytes()[self.i..].get(1).filter(|_| first);
        let place = first.map_or(0, |b| *b as usize % TEMPLATES);
        // Taken out: objects in this one use the places too.
        let Some(t) = self.templates[place].take() else {
            return self.other_object(place, start, Vec::new());
        };
        let mut same = 0;
        for (name, _) in &t.names {
            if self.next() != Some(b'"') {
                break;
            }
            self.i += 1;
            if !self.is_name(name) {
                self.i -= 1;
                break;
            }
            same += 1;
            let v = self.value()?;
            self.values.push(v);
            if self.eat(b'}') {
                if same < t.names.len() {
                    // It ends early: made like one that was never seen.
                    let names = t.names[..same].iter().map(|n| n.1).collect();
                    self.templates[place] = Some(t);
                    return self.make(start, names, None);
                }
                let values = &self.values[start..];
                let o = self
                    .cx
                    .pools
                    .objs
                    .make(t.shape, Kind::Plain, &[], values, 0);
                self.values.truncate(start);
                self.templates[place] = Some(t);
                return Ok(V::Obj(o));
            }
            if !self.eat(b',') {
                return self.fail();
            }
        }
        let names = t.names[..same].iter().map(|n| n.1).collect();
        self.other_object(place, start, names)
    }

    /// Goes on with an object behind the names there are already.
    fn other_object(&mut self, place: usize, start: usize, mut names: Vec<Atom>) -> R<'g> {
        loop {
            names.push(self.name()?);
            let v = self.value()?;
            self.values.push(v);
            if self.eat(b'}') {
                return self.make(start, names, Some(place));
            }
            if !self.eat(b',') {
                return self.fail();
            }
        }
    }

    fn make(&mut self, start: usize, names: Vec<Atom>, place: Option<usize>) -> R<'g> {
        let mut twice = false;
        let empty = self.cx.object();
        if names.len() < SHARED {
            let mut shape = empty.shape();
            for a in &names {
                twice |= shape.find(*a).is_some();
                if twice {
                    break;
                }
                shape = self.cx.next_shape(shape, *a, DEFAULT);
            }
            if !twice {
                let values = &self.values[start..];
                let o = self.cx.pools.objs.make(shape, Kind::Plain, &[], values, 0);
                self.values.truncate(start);
                if let Some(place) = place {
                    let name = |a: &Atom| (self.cx.atom_name(*a), *a);
                    let names: Vec<_> = names.iter().map(name).collect();
                    // Those are written in another way than they are.
                    if !names.iter().any(|n| n.0.bytes().any(has_escape)) {
                        self.templates[place] = Some(Template { names, shape });
                    }
                }
                return Ok(V::Obj(o));
            }
        }
        for (a, v) in names.iter().zip(&self.values[start..]) {
            self.cx.define(empty, *a, *v, DEFAULT);
        }
        self.values.truncate(start);
        Ok(V::Obj(empty))
    }
}

pub fn json_parse<'g>(cx: Cx<'g>, s: &str) -> R<'g> {
    let mut p = Parser {
        cx,
        text: s,
        i: 0,
        values: Vec::new(),
        templates: [const { None }; TEMPLATES],
    };
    let v = p.value()?;
    match p.next() {
        None => Ok(v),
        Some(_) => p.fail(),
    }
}

// Retain source spans only when a reviver was supplied. Its earlier calls
// can replace later properties, so source belongs to the original value.
struct Parsed<'a, 'g> {
    value: V<'g>,
    source: Option<&'a str>,
    children: std::collections::HashMap<u32, Parsed<'a, 'g>>,
}

impl<'a, 'g> Parser<'a, 'g> {
    fn recorded(&mut self) -> R<'g, Parsed<'a, 'g>> {
        self.cx.check_stack()?;
        let kind = self.next();
        let start = self.i;
        let mut children = std::collections::HashMap::new();
        if !matches!(kind, Some(b'[' | b'{')) {
            let value = self.value()?;
            return Ok(Parsed { value, source: Some(&self.text[start..self.i]), children });
        }
        let array = kind == Some(b'[');
        let end = if array { b']' } else { b'}' };
        self.i += 1;
        let mut items = Vec::new();
        let object = (!array).then(|| self.cx.object());
        if !self.eat(end) {
            loop {
                let key = if array { self.cx.index_atom(items.len()) } else { self.name()? };
                let child = self.recorded()?;
                if let Some(o) = object {
                    self.cx.define(o, key, child.value, DEFAULT);
                } else {
                    items.push(child.value);
                }
                children.insert(key.0, child);
                if self.eat(end) { break; }
                if !self.eat(b',') { return self.fail(); }
            }
        }
        let value = object.map_or_else(|| self.cx.array(items), V::Obj);
        Ok(Parsed { value, source: None, children })
    }
}

/// `JSON.parse(text, reviver)`.
pub(crate) fn parse<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g> {
    let s = cx.to_js(arg(args, 0))?;
    let reviver = arg(args, 1);
    if cx.type_of(reviver) != "function" {
        return match s.ascii() {
            Some(s) => json_parse(cx, s),
            None => json_parse(cx, &s.utf8()),
        };
    }
    let text = s.utf8();
    let mut parser = Parser {
        cx, text: &text, i: 0, values: Vec::new(),
        templates: [const { None }; TEMPLATES],
    };
    let parsed = parser.recorded()?;
    if parser.next().is_some() { return parser.fail(); }
    let holder = cx.object();
    let key = cx.atom("");
    cx.define(holder, key, parsed.value, DEFAULT);
    revive(cx, reviver, V::Obj(holder), key, Some(&parsed))
}

fn revive<'g>(
    cx: Cx<'g>, reviver: V<'g>, holder: V<'g>, key: Atom, parsed: Option<&Parsed<'_, 'g>>,
) -> R<'g> {
    cx.check_stack()?;
    let v = cx.get_atom(holder, key)?;
    let parsed = parsed.filter(|p| p.value.same_value(v));
    if let V::Obj(o) = v {
        let names = if is_array(o) {
            let n = cx.to_num(cx.get_atom(v, cx.names.length)?)? as usize;
            let name = |i| cx.property_key(V::Num(i as f64));
            (0..n).map(name).collect::<Result<_, _>>()?
        } else {
            cx.enum_keys(o)?
        };
        for a in names {
            let child = parsed.and_then(|p| p.children.get(&a.0));
            match revive(cx, reviver, v, a, child)? {
                V::Undef => _ = cx.delete(o, a)?,
                x => {
                    let desc = cx.descriptor(crate::object::Prop::Data(x, DEFAULT));
                    cx.define_result(o, a, desc)?;
                }
            }
        }
    }
    let context = cx.object();
    if let Some(source) = parsed.and_then(|p| p.source) {
        cx.define(context, cx.atom("source"), cx.str(source), DEFAULT);
    }
    cx.call(reviver, holder, &[cx.atom_value(key), v, V::Obj(context)])
}

/// The name of a value, for whoever asks for it.
#[derive(Clone, Copy)]
enum Key {
    Name(Atom),
    Index(usize),
}

// A suspended container. Array lengths and object keys are captured on
// entry, but each value is read only when its turn comes.
struct Frame<'g> {
    object: &'g Obj<'g>,
    next: usize,
    len: usize,
    names: Option<Rc<[Atom]>>,
    slots: Option<&'g Shape<'g>>,
    any: bool,
}

struct Writer<'g> {
    cx: Cx<'g>,
    replacer: V<'g>,
    only: Option<Rc<[Atom]>>,
    gap: String,
    stack: Vec<Frame<'g>>,
    active: crate::value::FastMap<usize, ()>,
    to_json: Atom,
    out: String,
}

fn has_escape(b: u8) -> bool {
    (b < 32) | (b == b'"') | (b == b'\\')
}

impl<'g> Writer<'g> {
    fn escape(&mut self, b: u8) {
        let short = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            8 => "\\b",
            12 => "\\f",
            _ => {
                let _ = write!(self.out, "\\u{b:04x}");
                return;
            }
        };
        self.out.push_str(short);
    }

    fn quote_ascii(&mut self, s: &str) {
        self.out.push('"');
        let mut from = 0;
        let mut at = 0;
        while at < s.len() {
            let rest = &s.as_bytes()[at..];
            // Sixteen at once, without a jump for each.
            if let Some(some) = rest.first_chunk::<16>()
                && !some.iter().fold(false, |any, b| any | has_escape(*b))
            {
                at += 16;
                continue;
            }
            let part = &rest[..rest.len().min(16)];
            match part.iter().position(|b| has_escape(*b)) {
                None => at += part.len(),
                Some(n) => {
                    self.out.push_str(&s[from..at + n]);
                    self.escape(part[n]);
                    at += n + 1;
                    from = at;
                }
            }
        }
        self.out.push_str(&s[from..]);
        self.out.push('"');
    }

    fn quote(&mut self, s: &JsStr) {
        if let Some(s) = s.ascii() {
            return self.quote_ascii(s);
        }
        let View::Wide(units) = s.view() else { return };
        self.out.push('"');
        for c in char::decode_utf16(units.iter().copied()) {
            match c {
                Ok(c) if c.is_ascii() && has_escape(c as u8) => self.escape(c as u8),
                Ok(c) => self.out.push(c),
                // Half of a pair would be no text.
                Err(e) => {
                    let _ = write!(self.out, "\\u{:04x}", e.unpaired_surrogate());
                }
            }
        }
        self.out.push('"');
    }

    fn key(&self, key: Key) -> V<'g> {
        match key {
            Key::Name(a) => self.cx.atom_value(a),
            Key::Index(i) => self.cx.str(&i.to_string()),
        }
    }

    fn line(&mut self, depth: usize) {
        if !self.gap.is_empty() {
            self.out.push('\n');
            (0..depth).for_each(|_| self.out.push_str(&self.gap));
        }
    }

    /// Whether anything was written: functions and undefined are left out.
    fn value(&mut self, holder: V<'g>, key: Key, v: V<'g>) -> R<'g, bool> {
        let cx = self.cx;
        let mut v = v;
        let may = match v {
            V::Obj(o) => !cx.known_absent(o, self.to_json),
            V::Big(_) => true,
            _ => false,
        };
        if may {
            let f = cx.get_atom(v, self.to_json)?;
            if cx.type_of(f) == "function" {
                v = cx.call(f, v, &[self.key(key)])?;
            }
        }
        if !self.replacer.nullish() {
            v = cx.call(self.replacer, holder, &[self.key(key), v])?;
        }
        if let V::Obj(o) = v
            && let Kind::Boxed(p) = &o.kind
        {
            v = p.get();
        }
        match v {
            V::Obj(o) if matches!(o.kind, Kind::RawJson) => {
                let source = cx.get_named(v, "rawJSON")?;
                self.out.push_str(&cx.to_string(source)?);
            }
            V::Big(_) => return cx.type_error("Do not know how to serialize a BigInt"),
            V::Undef | V::Empty | V::Sym(_) | V::Cell(_) => return Ok(false),
            V::Null => self.out.push_str("null"),
            V::Bool(b) => self.out.push_str(if b { "true" } else { "false" }),
            V::Num(n) => match Digits::of(n) {
                Some(d) => self.out.push_str(d.text()),
                None if n.is_finite() => self.out.push_str(&text::number(n)),
                None => self.out.push_str("null"),
            },
            V::Str(s) => self.quote(s),
            V::Obj(_) if cx.type_of(v) == "function" => return Ok(false),
            V::Obj(o) => {
                cx.check_stack()?;
                if self.active.insert(std::ptr::from_ref(o).addr(), ()).is_some() {
                    return cx.type_error("Converting circular structure to JSON");
                }
                // A getter or replacer can keep producing fresh objects.
                if self.stack.len() >= 262_144 {
                    return cx.range_error("Too much nesting in JSON");
                }
                let mut slots = None;
                let (names, len) = if is_array(o) {
                    let n = match o.array() {
                        Some(items) => items.len(),
                        None => cx.to_num(cx.get_atom(v, cx.names.length)?)? as usize,
                    };
                    self.out.push('[');
                    (None, n)
                } else {
                    let names = if let Some(only) = &self.only {
                        only.clone()
                    } else if let Some(names) = cx.listed(o) {
                        let shape = o.shape();
                        if shape.copies() && names.len() == shape.len() {
                            slots = Some(shape);
                        }
                        names
                    } else {
                        cx.enum_keys(o)?.into()
                    };
                    self.out.push('{');
                    let len = names.len();
                    (Some(names), len)
                };
                self.stack.push(Frame { object: o, next: 0, len, names, slots, any: false });
            }
        }
        Ok(true)
    }

    fn finish(&mut self) -> R<'g, ()> {
        let cx = self.cx;
        while let Some(frame) = self.stack.last_mut() {
            let o = frame.object;
            let v = V::Obj(o);
            let i = frame.next;
            if i == frame.len {
                let any = frame.any;
                let close = if frame.names.is_some() { '}' } else { ']' };
                self.stack.pop();
                self.active.remove(&std::ptr::from_ref(o).addr());
                if any {
                    self.line(self.stack.len());
                }
                self.out.push(close);
                continue;
            }
            frame.next += 1;
            let any = frame.any;
            let (key, x) = if let Some(names) = &frame.names {
                let a = names[i];
                let x = if frame.slots.is_some_and(|s| std::ptr::eq(o.shape(), s)) {
                    o.slot(i)
                } else {
                    cx.get_atom(v, a)?
                };
                (Key::Name(a), x)
            } else {
                let x = match o.array().and_then(|items| items.get(i)) {
                    None | Some(V::Empty) => cx.index(v, V::Num(i as f64))?,
                    Some(x) => x,
                };
                (Key::Index(i), x)
            };
            let depth = self.stack.len();
            let before = self.out.len();
            if any {
                self.out.push(',');
            }
            if !self.gap.is_empty() && self.out.len() + depth * self.gap.len() > 1 << 29 {
                return cx.range_error("Invalid string length");
            }
            self.line(depth);
            if let Key::Name(a) = key {
                if let V::Str(name) = cx.atom_value(a) {
                    self.quote(name);
                }
                self.out.push_str(if self.gap.is_empty() { ":" } else { ": " });
            }
            if !self.value(v, key, x)? {
                if matches!(key, Key::Name(_)) {
                    self.out.truncate(before);
                    continue;
                }
                self.out.push_str("null");
            }
            self.stack[depth - 1].any = true;
        }
        Ok(())
    }
}

/// `JSON.stringify(value, replacer, space)`.
pub fn json_text<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g> {
    let gap = match arg(args, 2) {
        V::Num(n) => " ".repeat(n.clamp(0.0, 10.0) as usize),
        V::Str(s) => s.utf8().chars().take(10).collect(),
        _ => String::new(),
    };
    let (mut replacer, mut only) = (V::Undef, None);
    match arg(args, 1) {
        r if cx.type_of(r) == "function" => replacer = r,
        V::Obj(o) if is_array(o) => {
            let mut names = Vec::new();
            for k in cx.list(V::Obj(o))? {
                if matches!(k, V::Str(_) | V::Num(_)) {
                    let a = cx.to_key(k)?;
                    if !names.contains(&a) {
                        names.push(a);
                    }
                }
            }
            only = Some(names.into());
        }
        _ => {}
    }
    let mut w = Writer {
        cx,
        replacer,
        only,
        gap,
        stack: Vec::new(),
        active: Default::default(),
        to_json: cx.atom("toJSON"),
        out: String::new(),
    };
    let mut holder = V::Undef;
    let key = cx.atom("");
    if !replacer.nullish() {
        let o = cx.object();
        cx.define(o, key, arg(args, 0), DEFAULT);
        holder = V::Obj(o);
    }
    if !w.value(holder, Key::Name(key), arg(args, 0))? {
        return Ok(V::Undef);
    }
    w.finish()?;
    Ok(cx.text(match w.out.is_ascii() {
        true => Text::ascii_owned(w.out),
        false => text::text(&w.out),
    }))
}
