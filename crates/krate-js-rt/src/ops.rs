//! Operators, conversions and iteration.

use crate::slot::Slot;
use crate::co::Answer;
use crate::object::{IterState, Kind, Obj, Prop};
use crate::rt::{FnKind, Ctx, Cx, P};
use crate::regs::{In, Out, cut};
use crate::grown::Short;
use crate::text::Digits;
use crate::value::*;
use std::cell::RefCell;

/// `a % b`. The one of the system's library takes a hundred instructions, and
/// most are of whole numbers.
#[inline]
pub fn rem(a: f64, b: f64) -> f64 {
    let (x, y) = (cut(a), cut(b));
    if x > 0 && y > 0 && f64::from(x) == a && f64::from(y) == b {
        return f64::from(x as u32 % y as u32);
    }
    a % b
}

#[inline(always)]
pub fn to_int32(n: f64) -> i32 {
    match crate::regs::low(n) {
        Some(i) => i,
        None => to_int32_slow(n),
    }
}

#[cold]
#[inline(never)]
fn to_int32_slow(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    (n.trunc() % 4_294_967_296.0) as i64 as i32
}

fn sorted_as(o: std::cmp::Ordering, op: u8) -> bool {
    match op {
        0 => o.is_lt(),
        1 => o.is_le(),
        2 => o.is_gt(),
        _ => o.is_ge(),
    }
}

#[inline(always)]
fn ordered(a: f64, b: f64, op: u8) -> bool {
    match op {
        0 => a < b,
        1 => a <= b,
        2 => a > b,
        _ => a >= b,
    }
}

/// `v === n` for a number that is known to be one.
#[inline(always)]
pub fn is_num(v: V<'_>, n: f64) -> bool {
    matches!(v, V::Num(x) if x == n)
}

/// `v === "text"`, with a text of ASCII, which is also the name `l`.
#[inline(always)]
pub fn is_text(v: V<'_>, l: &crate::rt::Lit, text: &str) -> bool {
    let V::Str(s) = v else { return false };
    let a = s.atom.get();
    // Texts that have different names are different.
    if a != 0 && a & Atom::DYNAMIC == 0 {
        return a == l.a().0;
    }
    reads(s, text)
}

#[inline(never)]
fn reads(s: &JsStr, text: &str) -> bool {
    s.ascii() == Some(text)
}

/// The text a `switch` looks at when all its cases are texts of ASCII.
#[inline(always)]
pub fn cases<'t>(v: V<'t>) -> &'t str {
    match v {
        V::Str(s) => s.ascii().unwrap_or(NO_CASE),
        _ => NO_CASE,
    }
}

/// No case is this text: it is not ASCII.
const NO_CASE: &str = "\u{80}";

/// The number a `switch` looks at when all its cases are small whole numbers.
#[inline(always)]
pub fn whole(v: V<'_>) -> i32 {
    match v {
        V::Num(n) => {
            let i = crate::regs::cut(n);
            if f64::from(i) == n { i } else { i32::MIN }
        }
        _ => i32::MIN,
    }
}

/// The number in a variable that always holds one, as the compiler knows.
#[inline(always)]
pub fn as_n(v: V<'_>) -> f64 {
    match v {
        V::Num(n) => n,
        _ => {
            std::hint::cold_path();
            debug_assert!(false, "a variable that always holds a number");
            f64::NAN
        }
    }
}

/// The same of a boolean.
#[inline(always)]
pub fn as_b(v: V<'_>) -> bool {
    match v {
        V::Bool(b) => b,
        _ => {
            std::hint::cold_path();
            debug_assert!(false, "a variable that always holds a boolean");
            false
        }
    }
}

/// `typeof v === name`, without the name when it is one of the simple ones.
#[inline(always)]
pub fn is_type(cx: Cx<'_>, v: V<'_>, name: &str) -> bool {
    match name {
        "undefined" => matches!(v, V::Undef | V::Empty | V::Cell(_)),
        "boolean" => matches!(v, V::Bool(_)),
        "number" => matches!(v, V::Num(_)),
        "string" => matches!(v, V::Str(_)),
        "symbol" => matches!(v, V::Sym(_)),
        "bigint" => matches!(v, V::Big(_)),
        "function" => match v {
            V::Obj(o) => match &o.kind {
                Kind::Func(..) => true,
                Kind::Proxy => is_type_slow(cx, v, name),
                _ => false,
            },
            _ => false,
        },
        _ => is_type_slow(cx, v, name),
    }
}

#[inline(never)]
fn is_type_slow(_: Cx<'_>, v: V<'_>, name: &str) -> bool {
    fn of(v: V<'_>) -> &'static str {
        match v {
            V::Obj(o) => match &o.kind {
                Kind::Func(..) => "function",
                Kind::Proxy => of(o.env()[0]),
                _ => "object",
            },
            V::Null => "object",
            // The caller looked at the others.
            _ => "no type",
        }
    }
    of(v) == name
}

pub fn to_u32(n: f64) -> u32 {
    to_int32(n) as u32
}

impl<'g> Ctx<'g> {
    /// What `f` captured, a variable that only ever has the function `info`.
    /// Before it does it is `undefined`, and calling that throws.
    #[inline(always)]
    pub fn known(&'g self, f: V<'g>, info: &'static crate::rt::FnInfo) -> R<'g, &'g [V<'g>]> {
        match f {
            V::Obj(o) if o.func().is_some_and(|f| std::ptr::eq(f, info)) => Ok(o.env()),
            f => self.not_yet(In::of(f)),
        }
    }

    /// `f` when it is the function with this description.
    #[inline(always)]
    pub fn is_of(&'g self, f: V<'g>, info: &'static crate::rt::FnInfo) -> Option<&'g Obj<'g>> {
        f.obj().filter(|o| o.func().is_some_and(|f| std::ptr::eq(f, info)))
    }

    #[cold]
    #[inline(never)]
    fn not_yet(&'g self, f: In<'g>) -> R<'g, &'g [V<'g>]> {
        let what = self.show(f.v());
        self.type_error(&format!("{what} is not a function"))
    }

    #[inline(always)]
    pub fn to_num(&'g self, v: V<'g>) -> R<'g, f64> {
        match v {
            V::Num(n) => Ok(n),
            v => self.to_num_slow(In::of(v)),
        }
    }

    #[inline(never)]
    fn to_num_slow(&'g self, v: In<'g>) -> R<'g, f64> {
        let v = v.v();
        Ok(match v {
            V::Num(n) => n,
            V::Undef | V::Empty | V::Cell(_) => f64::NAN,
            V::Null => 0.0,
            V::Bool(b) => b as u8 as f64,
            V::Str(s) => crate::text::parse_number(&s.utf8()),
            V::Sym(_) => return self.type_error("Cannot convert a Symbol value to a number"),
            V::Big(_) => return self.type_error("Cannot convert a BigInt value to a number"),
            V::Obj(_) => {
                let p = self.to_prim(v, "number")?;
                return self.to_num(p);
            }
        })
    }

    pub fn to_prim(&'g self, v: V<'g>, hint: &str) -> R<'g> {
        let V::Obj(o) = v else { return Ok(v) };
        let own = self.get_atom(v, self.names.to_primitive)?;
        if !own.nullish() {
            let result = self.call(own, v, &[self.str(hint)])?;
            if matches!(result, V::Obj(_)) {
                return self.type_error("Cannot convert object to primitive value");
            }
            return Ok(result);
        }
        let date = matches!(o.kind, Kind::Date(_)) && hint == "default";
        let order = if hint == "string" || date {
            ["toString", "valueOf"]
        } else {
            ["valueOf", "toString"]
        };
        self.ordinary_to_primitive(v, order)
    }

    /// The first of the two methods that gives a primitive.
    pub fn ordinary_to_primitive(&'g self, v: V<'g>, order: [&str; 2]) -> R<'g> {
        for name in order {
            let f = self.get_named(v, name)?;
            if f.obj().is_some_and(|f| f.func().is_some()) {
                let p = self.call(f, v, &[])?;
                if p.obj().is_none() {
                    return Ok(p);
                }
            }
        }
        self.type_error("Cannot convert object to primitive value")
    }

    /// `ToString`.
    pub fn to_js(&'g self, v: V<'g>) -> R<'g, &'g JsStr> {
        let v = match v {
            V::Str(s) => return Ok(s),
            V::Num(n) => {
                if (0.0..10.0).contains(&n) && n.fract() == 0.0 {
                    self.unit_str(b'0' as u16 + n as u16)
                } else if let Some(d) = Digits::of(n) {
                    self.text(Text::ascii(d.text()))
                } else {
                    self.str(&crate::text::number(n))
                }
            }
            V::Undef | V::Empty | V::Cell(_) => self.str("undefined"),
            V::Null => self.str("null"),
            V::Bool(true) => self.str("true"),
            V::Bool(false) => self.str("false"),
            V::Sym(_) => return self.type_error("Cannot convert a Symbol value to a string"),
            V::Big(b) => self.str(&b.n.to_string()),
            V::Obj(_) => {
                let p = self.to_prim(v, "string")?;
                return self.to_js(p);
            }
        };
        match v {
            V::Str(s) => Ok(s),
            _ => self.type_error("not a string"),
        }
    }

    pub fn to_string(&'g self, v: V<'g>) -> R<'g, String> {
        Ok(self.to_js(v)?.utf8().into_owned())
    }

    pub fn to_key(&'g self, v: V<'g>) -> R<'g, Atom> {
        Ok(match self.to_prim(v, "string")? {
            V::Sym(a) => a,
            V::Str(s) => self.str_atom(s),
            v => {
                let s = self.to_js(v)?;
                self.str_atom(s)
            }
        })
    }

    /// `ToPropertyKey` for a property that is read or written right away.
    pub fn property_key(&'g self, v: V<'g>) -> R<'g, Atom> {
        Ok(match self.to_prim(v, "string")? {
            V::Sym(a) => a,
            V::Str(s) => self.key_atom(s),
            v => {
                let s = self.to_js(v)?;
                self.key_atom(s)
            }
        })
    }

    #[inline(always)]
    pub fn add_values(&'g self, a: V<'g>, b: V<'g>) -> R<'g> {
        if let (V::Num(a), V::Num(b)) = (a, b) {
            return Ok(V::Num(a + b));
        }
        self.add_in(In::of(a), In::of(b)).r()
    }

    #[inline(never)]
    fn add_in(&'g self, a: In<'g>, b: In<'g>) -> Out<'g> {
        Out::of(self.add_slow(a.v(), b.v()))
    }

    fn add_slow(&'g self, a: V<'g>, b: V<'g>) -> R<'g> {
        let (a, b) = (self.to_prim(a, "default")?, self.to_prim(b, "default")?);
        if matches!(a, V::Str(_)) || matches!(b, V::Str(_)) {
            return self.concat(&[a, b]);
        }
        if matches!(a, V::Big(_)) || matches!(b, V::Big(_)) {
            return self.arith(a, b, crate::bigint::ADD);
        }
        Ok(V::Num(self.to_num(a)? + self.to_num(b)?))
    }

    /// Chains of `+` with a string.
    #[inline(always)]
    pub fn plus(&'g self, parts: &[V<'g>]) -> R<'g> {
        self.plus_in(parts).r()
    }

    #[inline(never)]
    fn plus_in(&'g self, parts: &[V<'g>]) -> Out<'g> {
        Out::of(self.plus_slow(parts))
    }

    fn plus_slow(&'g self, parts: &[V<'g>]) -> R<'g> {
        if parts.iter().all(|p| p.obj().is_none()) {
            return self.concat(parts);
        }
        let parts: Vec<V<'g>> = parts
            .iter()
            .map(|p| self.to_prim(*p, "default"))
            .collect::<Result<_, _>>()?;
        self.concat(&parts)
    }

    /// Template literals.
    pub fn concat(&'g self, parts: &[V<'g>]) -> R<'g> {
        // A long text that was made like this before is going to be added to
        // again: it gets room for that.
        let text = match parts {
            [V::Str(start), V::Str(more)] if start.grows() => start.text.grow(&more.text),
            [V::Str(start), more @ ..] if start.grows() => start.text.grow(&self.joined(more)?),
            parts => self.joined(parts)?,
        };
        let s = self.pools.strs.alloc(JsStr::new(text));
        s.added.set(true);
        Ok(V::Str(s))
    }

    fn joined(&'g self, parts: &[V<'g>]) -> R<'g, Text> {
        // Mostly pieces of ASCII and whole numbers: the room is known before.
        let room = |n: Option<usize>, p: &V<'g>| match p {
            V::Str(s) => Some(n? + s.ascii()?.len()),
            V::Num(_) => Some(n? + 20),
            _ => None,
        };
        if let Some(n) = parts.iter().fold(Some(0), room) {
            let mut short = Short::EMPTY;
            let fits = n <= Short::MOST
                && parts.iter().all(|p| match p {
                    V::Str(s) => short.push(s.ascii().unwrap_or_default()),
                    V::Num(n) => Digits::of(*n).is_some_and(|d| short.push(d.text())),
                    _ => false,
                });
            if fits {
                return Ok(Text::Short(short));
            }
            let mut all = String::with_capacity(n);
            for p in parts {
                match p {
                    V::Str(s) => all.push_str(s.ascii().unwrap_or_default()),
                    V::Num(n) => match Digits::of(*n) {
                        Some(d) => all.push_str(d.text()),
                        None => all.push_str(&crate::text::number(*n)),
                    },
                    _ => {}
                }
            }
            return Ok(Text::ascii_owned(all));
        }
        let mut out = Builder::default();
        for p in parts {
            match p {
                V::Num(n) => out.str(&crate::text::number(*n)),
                p => out.js(self.to_js(*p)?),
            }
        }
        Ok(out.finish())
    }

    pub fn loose_eq(&'g self, a: V<'g>, b: V<'g>) -> R<'g, bool> {
        Ok(match (a, b) {
            _ if a.nullish() || b.nullish() => a.nullish() && b.nullish(),
            (V::Big(x), V::Str(s)) | (V::Str(s), V::Big(x)) => {
                crate::bigint::parse(&s.utf8()).is_some_and(|s| s == x.n)
            }
            (V::Big(x), V::Num(n)) | (V::Num(n), V::Big(x)) => {
                crate::bigint::order(&x.n, n).is_some_and(|o| o.is_eq())
            }
            (V::Big(x), V::Bool(t)) | (V::Bool(t), V::Big(x)) => {
                x.n == num_bigint::BigInt::from(u8::from(t))
            }
            (V::Num(_), V::Num(_))
            | (V::Str(_), V::Str(_))
            | (V::Bool(_), V::Bool(_))
            | (V::Big(_), V::Big(_)) => {
                a.strict_eq(b)
            }
            (V::Obj(_), V::Obj(_)) => a.strict_eq(b),
            (V::Obj(_), _) => {
                let a = self.to_prim(a, "default")?;
                self.loose_eq(a, b)?
            }
            (_, V::Obj(_)) => {
                let b = self.to_prim(b, "default")?;
                self.loose_eq(a, b)?
            }
            (V::Sym(_), _) | (_, V::Sym(_)) => a.strict_eq(b),
            _ => self.to_num(a)? == self.to_num(b)?,
        })
    }

    /// `a < b` and its relatives: 0 is `<`, 1 `<=`, 2 `>`, 3 `>=`.
    #[inline(always)]
    pub fn compare(&'g self, a: V<'g>, b: V<'g>, op: u8) -> R<'g, bool> {
        if let (V::Num(a), V::Num(b)) = (a, b) {
            return Ok(ordered(a, b, op));
        }
        self.compare_slow(In::of(a), In::of(b), op)
    }

    #[inline(never)]
    fn compare_slow(&'g self, a: In<'g>, b: In<'g>, op: u8) -> R<'g, bool> {
        let (a, b) = (a.v(), b.v());
        if let (V::Str(a), V::Str(b)) = (a, b) {
            return Ok(sorted_as(a.order(b), op));
        }
        let num = |a: f64, b: f64| ordered(a, b, op);
        let (a, b) = (self.to_prim(a, "number")?, self.to_prim(b, "number")?);
        if let (V::Str(a), V::Str(b)) = (a, b) {
            return Ok(sorted_as(a.order(b), op));
        }
        let test = |o| sorted_as(o, op);
        let big = |s: &JsStr| crate::bigint::parse(&s.utf8());
        let order = match (a, b) {
            (V::Big(a), V::Big(b)) => Some(a.n.cmp(&b.n)),
            (V::Big(a), V::Str(b)) => big(b).map(|b| a.n.cmp(&b)),
            (V::Str(a), V::Big(b)) => big(a).map(|a| a.cmp(&b.n)),
            (V::Big(a), b) => crate::bigint::order(&a.n, self.to_num(b)?),
            (a, V::Big(b)) => crate::bigint::order(&b.n, self.to_num(a)?).map(|o| o.reverse()),
            (a, b) => return Ok(num(self.to_num(a)?, self.to_num(b)?)),
        };
        Ok(order.is_some_and(test))
    }

    pub fn type_of(&'g self, v: V<'g>) -> &'static str {
        match v {
            V::Undef | V::Empty | V::Cell(_) => "undefined",
            V::Null => "object",
            V::Bool(_) => "boolean",
            V::Num(_) => "number",
            V::Str(_) => "string",
            V::Sym(_) => "symbol",
            V::Big(_) => "bigint",
            V::Obj(o) => match &o.kind {
                Kind::Func(..) => "function",
                Kind::Proxy => self.type_of(o.env()[0]),
                _ => "object",
            },
        }
    }

    /// `v instanceof class` from a place with caches for the two things it asks
    /// the class.
    pub fn instance_at(
        &'g self,
        v: V<'g>,
        class: V<'g>,
        (own, proto): (&crate::object::Ic, &crate::object::Ic),
    ) -> R<'g, bool> {
        // An arrow function may be a bound one, which asks what it binds.
        if let (V::Obj(o), V::Obj(c)) = (v, class)
            && c.func().is_some_and(|f| f.kind != FnKind::Arrow)
            && !matches!(o.kind, Kind::Proxy)
            && self.get(class, self.names.has_instance, own)?.nullish()
            && let V::Obj(proto) = self.get(class, self.names.prototype, proto)?
        {
            return Ok(Self::above(o.proto(), proto));
        }
        self.instance_of(v, class)
    }

    /// Whether `proto` is `at` or one of its prototypes.
    #[inline(always)]
    fn above(at: Option<&'g Obj<'g>>, proto: &'g Obj<'g>) -> bool {
        let mut at = at;
        while let Some(p) = at {
            if std::ptr::eq(p, proto) {
                return true;
            }
            at = p.proto();
        }
        false
    }

    pub fn instance_of(&'g self, v: V<'g>, class: V<'g>) -> R<'g, bool> {
        let V::Obj(_) = class else {
            return self.type_error("Right-hand side of 'instanceof' is not callable");
        };
        let own = self.get_atom(class, self.names.has_instance)?;
        if !own.nullish() {
            return Ok(self.call(own, class, &[v])?.truthy());
        }
        if self.type_of(class) != "function" {
            return self.type_error("Right-hand side of 'instanceof' is not callable");
        }
        self.ordinary_instance(v, class)
    }

    pub(crate) fn ordinary_instance(&'g self, v: V<'g>, class: V<'g>) -> R<'g, bool> {
        let Some(c) = class.obj().filter(|_| self.type_of(class) == "function") else { return Ok(false) };
        if let Some((bound, _)) = crate::builtins::unbind(c, &[]) {
            return self.instance_of(v, bound);
        }
        let V::Obj(o) = v else { return Ok(false) };
        let V::Obj(proto) = self.get_atom(class, self.names.prototype)? else {
            return self.type_error("Function has non-object prototype in instanceof check");
        };
        let mut at = self.prototype_of(o)?;
        while let Some(p) = at {
            if std::ptr::eq(p, proto) {
                return Ok(true);
            }
            at = self.prototype_of(p)?;
        }
        Ok(false)
    }

    /// `k in v`.
    pub fn has_in(&'g self, k: V<'g>, v: V<'g>) -> R<'g, bool> {
        let V::Obj(o) = v else {
            return self.type_error("Cannot use 'in' operator to search for a name in a primitive");
        };
        let a = self.property_key(k)?;
        self.has(o, a)
    }

    pub fn delete_strict(&'g self, v: V<'g>, k: V<'g>) -> R<'g, bool> {
        if !self.delete_key(v, k)? {
            return self.type_error("Cannot delete property");
        }
        Ok(true)
    }

    pub fn delete_key(&'g self, v: V<'g>, k: V<'g>) -> R<'g, bool> {
        match v {
            V::Obj(o) => {
                let a = self.property_key(k)?;
                self.delete(o, a)
            }
            v if v.nullish() => self.type_error("Cannot delete a property of undefined or null"),
            _ => Ok(true),
        }
    }

    /// `v.length`, mostly of arrays and strings.
    #[inline(always)]
    pub fn length(&'g self, v: V<'g>, ic: &crate::object::Ic) -> R<'g> {
        self.length_in(In::of(v), ic).r()
    }

    pub fn length_in(&'g self, v: In<'g>, ic: &crate::object::Ic) -> Out<'g> {
        match v.v() {
            V::Str(s) => Out::of(Ok(V::Num(s.len() as f64))),
            V::Obj(Obj {
                kind: Kind::Array(a),
                ..
            }) => Out::of(Ok(V::Num(a.borrow().len() as f64))),
            _ => self.get_in(v, self.names.length, ic),
        }
    }

    // Iteration.

    #[inline(always)]
    pub fn iter(&'g self, v: V<'g>) -> R<'g, IterState<'g>> {
        match v {
            V::Obj(o) if matches!(o.kind, Kind::Array(_))
                && o.shape().find(self.names.iterator).is_none() => Ok(IterState::Array(o, 0, 1)),
            v => self.iter_other(In::of(v)),
        }
    }

    #[inline(never)]
    fn iter_other(&'g self, v: In<'g>) -> R<'g, IterState<'g>> {
        let v = v.v();
        match v {
            V::Obj(o) => match &o.kind {
                Kind::Map(_) => return Ok(IterState::Table(o, 0, 0, 2)),
                Kind::Set(_) => return Ok(IterState::Table(o, 0, 0, 0)),
                Kind::Iter(_) => return Ok(IterState::Js(o, V::Undef)),
                _ => {}
            },
            V::Str(s) => return Ok(IterState::Str(s, 0)),
            _ => {}
        }
        self.iter_by_method(v)
    }

    pub(crate) fn iter_by_method(&'g self, v: V<'g>) -> R<'g, IterState<'g>> {
        if v.nullish() {
            let what = self.show(v);
            return self.type_error(&format!("{what} is not iterable"));
        }
        let f = self.get_atom(v, self.names.iterator)?;
        if f.nullish() {
            return self.type_error("object is not iterable");
        }
        let V::Obj(it) = self.call(f, v, &[])? else {
            return self.type_error("Result of the Symbol.iterator method is not an object");
        };
        if let Kind::Iter(_) = &it.kind {
            return Ok(IterState::Js(it, V::Undef));
        }
        let next = self.get_atom(V::Obj(it), self.names.next)?;
        Ok(IterState::Js(it, next))
    }

    #[inline(always)]
    pub fn step(&'g self, it: &mut IterState<'g>) -> R<'g, Option<V<'g>>> {
        Ok(match self.step_in(it).r()? {
            V::Empty => None,
            v => Some(v),
        })
    }

    /// What `[a, b] = v` gives its names when nobody can see them before all
    /// of them have a value.
    #[inline(always)]
    pub fn pull<const N: usize>(&'g self, v: V<'g>) -> R<'g, [V<'g>; N]> {
        if let V::Obj(Obj { kind: Kind::Array(l), .. }) = v {
            return Ok(std::array::from_fn(|i| l.get(i).map_or(V::Undef, V::solid)));
        }
        let mut out = [V::Undef; N];
        self.pull_other(In::of(v), &mut out)?;
        Ok(out)
    }

    #[inline(never)]
    fn pull_other(&'g self, v: In<'g>, out: &mut [V<'g>]) -> R<'g, ()> {
        let mut it = self.iter_other(v)?;
        for x in out {
            *x = self.step(&mut it)?.unwrap_or_default();
        }
        self.close(&it)
    }

    /// `step` and `pull` of two in one, for `for (const [k, v] of map)`: no
    /// list is made of an entry that a loop takes apart at once.
    #[inline(never)]
    pub fn step_pair(&'g self, it: &mut IterState<'g>) -> R<'g, Option<[V<'g>; 2]>> {
        if let IterState::Table(o, pos, last, 2) = it
            && let Kind::Map(m) = &o.kind
        {
            return Ok(m.borrow().after(pos, last).map(|(k, v)| [k, v]));
        }
        match self.step(it)? {
            Some(v) => match self.pull(v) {
                Ok(pair) => Ok(Some(pair)),
                Err(e) => {
                    self.close_thrown(it);
                    Err(e)
                }
            },
            None => Ok(None),
        }
    }

    /// The next value, `Empty` at the end.
    fn step_in(&'g self, it: &mut IterState<'g>) -> Out<'g> {
        if let IterState::Array(o, i, 1) = it
            && let Kind::Array(a) = &o.kind
        {
            let at = *i;
            *i += 1;
            return Out::of(Ok(match a.get(at) {
                Some(x) => x.solid(),
                None => V::Empty,
            }));
        }
        self.step_table(it)
    }

    #[inline(never)]
    fn step_table(&'g self, it: &mut IterState<'g>) -> Out<'g> {
        let next = match it {
            IterState::Table(o, pos, last, what @ (0 | 1))
                if let Kind::Map(m) | Kind::Set(m) = &o.kind =>
            {
                let e = m.borrow().after(pos, last);
                e.map(|(k, v)| if *what == 0 { k } else { v })
            }
            _ => return self.step_other(it),
        };
        Out::of(Ok(next.unwrap_or(V::Empty)))
    }

    #[inline(never)]
    fn step_other(&'g self, it: &mut IterState<'g>) -> Out<'g> {
        Out::of(self.step_slow(it).map(|x| x.map_or(V::Empty, V::solid)))
    }

    fn step_slow(&'g self, it: &mut IterState<'g>) -> R<'g, Option<V<'g>>> {
        // `what` of tables and arrays: 0 is keys, 1 values, 2 both.
        let pick = |k: V<'g>, v: V<'g>, what: u8| match what {
            0 => k,
            1 => v,
            _ => self.array(vec![k, v]),
        };
        Ok(match it {
            IterState::Array(o, i, what) => {
                let x = match &o.kind {
                    Kind::Array(a) => a.get(*i),
                    Kind::Typed(v) => v.get(self, *i),
                    #[cfg(feature = "dom")]
                    Kind::Host(h) => self.host_index(h, *i as f64),
                    // Anything else with a length, as a `FileList` of a script.
                    _ => {
                        let length = self.get_named(V::Obj(o), "length")?;
                        if (*i as f64) < self.to_num(length)? {
                            Some(self.get_named(V::Obj(o), &i.to_string())?)
                        } else {
                            None
                        }
                    }
                };
                *i += 1;
                x.map(|x| pick(V::Num(*i as f64 - 1.0), x.solid(), *what))
            }
            IterState::Table(o, pos, last, what) => {
                let e = match &o.kind {
                    Kind::Map(m) | Kind::Set(m) => m.borrow().after(pos, last),
                    _ => None,
                };
                e.map(|(k, v)| pick(k, v, *what))
            }
            IterState::Str(s, i) => {
                let Some(u) = s.unit(*i) else { return Ok(None) };
                *i += 1;
                if (0xd800..0xdc00).contains(&u)
                    && let Some(l @ 0xdc00..0xe000) = s.unit(*i)
                {
                    *i += 1;
                    return Ok(Some(self.text(Text::Wide(Box::new([u, l])))));
                }
                Some(self.unit_str(u))
            }
            IterState::List(l, i) => {
                *i += 1;
                l.get(*i - 1).copied()
            }
            IterState::Js(o, next) => {
                if let Kind::Iter(inner) = &o.kind {
                    // Taken out: the step may run code that uses it again.
                    let helper = matches!(*inner.borrow(), IterState::Helper(_) | IterState::Joint(_));
                    let mut state = inner.replace(if helper {
                        IterState::Running
                    } else {
                        IterState::List(Vec::new(), 0)
                    });
                    let r = self.step(&mut state);
                    inner.replace(state);
                    return r;
                }
                let next = match self.asked(V::Obj(o), *next, &[])? {
                    Answer::Next(v) => Some(v),
                    Answer::Last(_) => None,
                    Answer::Object(r) => {
                        if self.get_atom(r, self.names.done)?.truthy() {
                            None
                        } else {
                            Some(self.get_atom(r, self.names.value)?)
                        }
                    }
                };
                if next.is_none() {
                    // Nothing is left to close.
                    *it = IterState::List(Vec::new(), 0);
                }
                next
            }
            IterState::Running => return self.type_error("Iterator helper is running"),
            IterState::Helper(h) => self.helper_step(h)?,
            IterState::Joint(joint) => joint.step(self)?,
            IterState::Matches(re, s, how) => crate::regexp_api::next_match(self, re, s, how)?,
        })
    }

    /// Tells an iterator that nobody asks for more.
    #[inline(always)]
    pub fn close(&'g self, it: &IterState<'g>) -> R<'g, ()> {
        match it {
            IterState::Helper(_) | IterState::Joint(_) | IterState::Js(..) => self.close_other(it),
            _ => Ok(()),
        }
    }

    #[inline(never)]
    fn close_other(&'g self, it: &IterState<'g>) -> R<'g, ()> {
        match it {
            IterState::Helper(h) => return self.helper_close(h),
            IterState::Joint(joint) => return joint.close(self, Ok(())),
            IterState::Js(o, _) if let Kind::Iter(inner) = &o.kind => {
                if let Ok(inner) = inner.try_borrow() {
                    return self.close(&inner);
                }
            }
            _ => {}
        }
        if let IterState::Js(o, _) = it
            && !matches!(o.kind, Kind::Iter(_))
        {
            let f = self.get_named(V::Obj(o), "return")?;
            if !f.nullish() {
                if !matches!(self.call(f, V::Obj(o), &[])?, V::Obj(_)) {
                    return self.type_error("Iterator return must return an object");
                }
            }
        }
        Ok(())
    }

    /// Closes after an exception, which stays the one on its way.
    pub fn close_thrown(&'g self, it: &IterState<'g>) {
        let e = self.caught();
        if self.close(it).is_err() {
            self.caught();
        }
        self.exc.set(e);
    }

    pub fn close_thrown_object(&'g self, v: V<'g>) {
        let e = self.caught();
        if self.close_object(v).is_err() {
            self.caught();
        }
        self.exc.set(e);
    }

    /// Calls `return` of an async iterator; what to wait for.
    pub fn iter_return(&'g self, it: V<'g>) -> R<'g, Option<V<'g>>> {
        let f = self.get_named(it, "return")?;
        if f.nullish() {
            return Ok(None);
        }
        self.call(f, it, &[]).map(Some)
    }

    pub fn iter_object(&'g self, s: IterState<'g>) -> V<'g> {
        let proto = match &s {
            IterState::Table(o, ..) if matches!(o.kind, Kind::Map(_)) => P::MapIterator,
            IterState::Table(..) => P::SetIterator,
            IterState::Str(..) => P::StringIterator,
            _ => P::CollectionIterator,
        };
        V::Obj(self.alloc(proto, Kind::Iter(Box::new(RefCell::new(s)))))
    }

    /// The iterator of `matchAll`.
    pub fn match_iterator(&'g self, s: IterState<'g>) -> V<'g> {
        V::Obj(self.alloc(P::MatchIterator, Kind::Iter(Box::new(RefCell::new(s)))))
    }

    /// Steps an iteration that an async function keeps in the heap.
    pub fn step_object(&'g self, v: V<'g>) -> R<'g, Option<V<'g>>> {
        match v {
            V::Obj(o) => self.step(&mut IterState::Js(o, V::Undef)),
            _ => Ok(None),
        }
    }

    pub fn close_object(&'g self, v: V<'g>) -> R<'g, ()> {
        if let V::Obj(Obj {
            kind: Kind::Iter(s),
            ..
        }) = v
        {
            if matches!(*s.borrow(), IterState::Running) {
                return self.type_error("Iterator helper is running");
            }
            let previous = s.replace(IterState::Running);
            let result = self.close(&previous);
            s.replace(IterState::List(Vec::new(), 0));
            result?;
        }
        Ok(())
    }

    /// All values of an iterable.
    pub fn list(&'g self, v: V<'g>) -> R<'g, Vec<V<'g>>> {
        if let V::Obj(o) = v
            && let Some(a) = o.array()
        {
            return Ok(a.borrow().iter().map(|v| v.get().solid()).collect());
        }
        if let V::Obj(Obj {
            kind: Kind::Set(t), ..
        }) = v
        {
            let t = t.borrow();
            let mut out = Vec::with_capacity(t.len());
            out.extend(t.entries().map(|e| e.0));
            return Ok(out);
        }
        let mut it = self.iter(v)?;
        let mut out = Vec::new();
        while let Some(x) = self.step(&mut it)? {
            out.push(x);
        }
        Ok(out)
    }

    /// The items of an array or of anything with a length.
    pub fn array_like(&'g self, v: V<'g>) -> R<'g, Vec<V<'g>>> {
        if let V::Obj(o) = v {
            if o.array().is_some() {
                return self.list(v);
            }
            let n = self.get_atom(v, self.names.length)?;
            let n = self.to_num(n)?;
            // An object may claim any length.
            if n > 16_777_216.0 {
                return self.range_error("Invalid array length");
            }
            return (0..n as usize)
                .map(|i| self.index(v, V::Num(i as f64)))
                .collect();
        }
        if let V::Str(_) = v {
            return self.list(v);
        }
        Ok(Vec::new())
    }

    /// The names `for (k in v)` visits.
    pub fn for_in(&'g self, v: V<'g>) -> R<'g, Vec<V<'g>>> {
        let mut out: Vec<Atom> = Vec::new();
        let mut at = match v {
            V::Obj(o) => Some(o),
            V::Str(s) => return Ok((0..s.len()).map(|i| self.str(&i.to_string())).collect()),
            _ => None,
        };
        while let Some(o) = at {
            // No name is twice in one object.
            let first = out.is_empty();
            let mut add = |a: Atom| {
                if first || !out.contains(&a) {
                    out.push(a);
                }
            };
            match self.listed(o) {
                Some(names) => names.iter().for_each(|a| add(*a)),
                None => self.enum_keys(o)?.into_iter().for_each(add),
            }
            at = o.proto();
        }
        Ok(out.into_iter().map(|a| self.atom_value(a)).collect())
    }

    /// An object literal for `n` properties.
    pub fn object_for(&'g self, n: usize) -> V<'g> {
        V::Obj(self.plain(n))
    }

    /// `{ ...v }` without the names of `except`, for `more` properties.
    pub fn copied(&'g self, v: V<'g>, except: &[Atom], more: usize) -> R<'g> {
        let n = v.obj().filter(|o| matches!(o.kind, Kind::Plain)).map_or(0, |o| o.named());
        let to = V::Obj(self.plain(n.saturating_sub(except.len()) + more));
        self.copy_props(to, v, except)?;
        Ok(to)
    }

    /// `{ ...v }` into `to`, without the names in `except`.
    pub fn copy_props(&'g self, to: V<'g>, v: V<'g>, except: &[Atom]) -> R<'g, ()> {
        let V::Obj(to) = to else { return Ok(()) };
        match v {
            V::Str(s) => {
                for i in 0..s.len() {
                    let u = s.unit(i).map_or(V::Undef, |u| self.unit_str(u));
                    self.define(to, self.index_atom(i), u, crate::object::DEFAULT);
                }
            }
            V::Obj(o) if except.is_empty() && self.copy_plain(to, o) => {}
            V::Obj(o) => {
                for a in self.own_keys(o)? {
                    if except.contains(&a) {
                        continue;
                    }
                    let x = match self.own(o, a)? {
                        Some(p) if p.flags() & crate::object::E == 0 => continue,
                        Some(Prop::Data(x, _)) if !matches!(o.kind, Kind::Proxy) => x,
                        Some(_) => self.get_atom(v, a)?,
                        None => continue,
                    };
                    self.define(to, a, x, crate::object::DEFAULT);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The object of a tagged template: the cooked strings with `raw`.
    pub fn template(&'g self, cooked: &[V<'g>], raw: &[V<'g>]) -> V<'g> {
        let t = self.array(cooked.to_vec());
        if let V::Obj(o) = t {
            self.define(o, self.atom("raw"), self.array(raw.to_vec()), 0);
        }
        t
    }

    /// A short text of a value for messages.
    pub fn show(&'g self, v: V<'g>) -> String {
        self.show_in(v, 0)
    }

    fn show_in(&'g self, v: V<'g>, depth: u8) -> String {
        match v {
            V::Undef | V::Empty | V::Cell(_) => "undefined".into(),
            V::Null => "null".into(),
            V::Bool(b) => b.to_string(),
            V::Num(n) => crate::text::number(n),
            V::Str(s) => s.utf8().into_owned(),
            V::Sym(a) => self.atom_name(a),
            V::Big(b) => b.n.to_string(),
            V::Obj(o) => match &o.kind {
                Kind::Func(f) => format!("function {}", f.name),
                Kind::Array(_) if depth > 2 => "...".into(),
                Kind::Array(a) => {
                    let items: Vec<V<'g>> = a.borrow().iter().take(20).map(Slot::get).collect();
                    items
                        .into_iter()
                        .map(|v| self.show_in(v, depth + 1))
                        .collect::<Vec<_>>()
                        .join(",")
                }
                Kind::Error => self.describe(v),
                _ => "[object Object]".into(),
            },
        }
    }
}

/// `arguments`.
pub fn arguments<'g>(cx: Cx<'g>, args: &[V<'g>]) -> V<'g> {
    use crate::object::{DEFAULT, HIDDEN};
    let o = cx.alloc(P::Object, Kind::Arguments);
    for (i, v) in args.iter().enumerate() {
        cx.define(o, cx.index_atom(i), *v, DEFAULT);
    }
    cx.define(o, cx.names.length, V::Num(args.len() as f64), HIDDEN);
    let restricted = cx.func(&crate::builtins::RESTRICTED, &[]);
    cx.define_acc(o, cx.atom("callee"), Some(restricted), Some(restricted), 0);
    let iterator = cx.func(&crate::builtins::ARG_VALUES, &[]);
    cx.define(o, cx.names.iterator, iterator, HIDDEN);
    V::Obj(o)
}
