//! `ArrayBuffer`, the typed arrays over it and `DataView`.

use crate::builtins::methods;
use crate::object::{C, Elem, IterState, Kind, Obj};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, P, arg};
use crate::value::{R, V};
use std::cell::RefCell;

const MAX_BYTES: f64 = 268_435_456.0;

/// The constructors, in the order of `Ctx::typed_protos`.
pub(crate) const KINDS: usize = 11;

/// A typed array: where its elements are.
#[derive(Clone, Copy)]
pub struct View<'g> {
    pub elem: Elem,
    /// Always an `ArrayBuffer`.
    pub buffer: &'g Obj<'g>,
    /// In bytes.
    pub at: u32,
    /// In elements.
    pub len: u32,
}

impl Elem {
    pub fn size(self) -> usize {
        match self {
            Elem::I8 | Elem::U8 | Elem::Clamped => 1,
            Elem::I16 | Elem::U16 => 2,
            Elem::I32 | Elem::U32 | Elem::F32 => 4,
            Elem::F64 | Elem::I64 | Elem::U64 => 8,
        }
    }

    pub fn big(self) -> bool {
        matches!(self, Elem::I64 | Elem::U64)
    }

    fn name(self) -> &'static str {
        match self {
            Elem::I8 => "Int8Array",
            Elem::U8 => "Uint8Array",
            Elem::Clamped => "Uint8ClampedArray",
            Elem::I16 => "Int16Array",
            Elem::U16 => "Uint16Array",
            Elem::I32 => "Int32Array",
            Elem::U32 => "Uint32Array",
            Elem::F32 => "Float32Array",
            Elem::F64 => "Float64Array",
            Elem::I64 => "BigInt64Array",
            Elem::U64 => "BigUint64Array",
        }
    }
}

fn integer(n: f64) -> i64 {
    i64::from(crate::ops::to_int32(n))
}

/// The bytes of a value of this type, least first.
fn encode<'g>(cx: Cx<'g>, e: Elem, v: V<'g>) -> R<'g, [u8; 8]> {
    let mut out = [0; 8];
    if e.big() {
        let n = cx.as_big(v)?;
        let low = crate::bigint::low_bits(n, 64, false);
        let low = low.iter_u64_digits().next().unwrap_or(0);
        return Ok(low.to_le_bytes());
    }
    let n = cx.to_num(v)?;
    match e {
        Elem::I8 | Elem::U8 => out[0] = integer(n) as u8,
        Elem::Clamped => out[0] = n.clamp(0.0, 255.0).round_ties_even() as u8,
        Elem::I16 | Elem::U16 => out[..2].copy_from_slice(&(integer(n) as u16).to_le_bytes()),
        Elem::I32 | Elem::U32 => out[..4].copy_from_slice(&(integer(n) as u32).to_le_bytes()),
        Elem::F32 => out[..4].copy_from_slice(&(n as f32).to_le_bytes()),
        _ => out.copy_from_slice(&n.to_le_bytes()),
    }
    Ok(out)
}

fn decode<'g>(cx: Cx<'g>, e: Elem, b: [u8; 8]) -> V<'g> {
    let four = [b[0], b[1], b[2], b[3]];
    V::Num(match e {
        Elem::I8 => f64::from(b[0] as i8),
        Elem::U8 | Elem::Clamped => f64::from(b[0]),
        Elem::I16 => f64::from(i16::from_le_bytes([b[0], b[1]])),
        Elem::U16 => f64::from(u16::from_le_bytes([b[0], b[1]])),
        Elem::I32 => f64::from(i32::from_le_bytes(four)),
        Elem::U32 => f64::from(u32::from_le_bytes(four)),
        Elem::F32 => f64::from(f32::from_le_bytes(four)),
        Elem::F64 => f64::from_le_bytes(b),
        Elem::I64 => return cx.big(i64::from_le_bytes(b).into()),
        Elem::U64 => return cx.big(u64::from_le_bytes(b).into()),
    })
}

fn bytes<'g>(buffer: &'g Obj<'g>) -> &'g RefCell<Vec<u8>> {
    match &buffer.kind {
        Kind::Buffer(b) => b,
        _ => unreachable!("views are over buffers"),
    }
}

/// The bytes of `size` at `at`.
fn load(buffer: &Obj<'_>, at: usize, size: usize) -> [u8; 8] {
    let mut out = [0; 8];
    if let Kind::Buffer(b) = &buffer.kind
        && let Some(from) = b.borrow().get(at..at + size)
    {
        out[..size].copy_from_slice(from);
    }
    out
}

fn store(buffer: &Obj<'_>, at: usize, value: &[u8]) {
    if let Kind::Buffer(b) = &buffer.kind
        && let Some(to) = b.borrow_mut().get_mut(at..at + value.len())
    {
        to.copy_from_slice(value);
    }
}

impl<'g> View<'g> {
    pub fn get(&self, cx: Cx<'g>, i: usize) -> Option<V<'g>> {
        (i < self.len as usize).then(|| {
            let size = self.elem.size();
            let b = load(self.buffer, self.at as usize + i * size, size);
            decode(cx, self.elem, b)
        })
    }

    /// Writes past the end go nowhere; the value is converted all the same.
    pub fn set(&self, cx: Cx<'g>, i: usize, v: V<'g>) -> R<'g, ()> {
        let b = encode(cx, self.elem, v)?;
        if i < self.len as usize {
            let size = self.elem.size();
            store(self.buffer, self.at as usize + i * size, &b[..size]);
        }
        Ok(())
    }

    pub fn byte_len(&self) -> usize {
        self.len as usize * self.elem.size()
    }

    fn values(&self, cx: Cx<'g>) -> Vec<V<'g>> {
        (0..self.len as usize)
            .filter_map(|i| self.get(cx, i))
            .collect()
    }
}

fn view<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, View<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Typed(v),
            ..
        }) => Ok(**v),
        _ => cx.type_error("this is not a typed array."),
    }
}

/// An index or a length: a whole number that is not negative.
fn index<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, usize> {
    if matches!(v, V::Undef) {
        return Ok(0);
    }
    let n = cx.to_num(v)?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    if !(0.0..=MAX_BYTES).contains(&n) {
        return cx.range_error("Invalid array length or offset");
    }
    Ok(n as usize)
}

impl<'g> Ctx<'g> {
    /// An `ArrayBuffer` with these bytes.
    pub fn new_buffer(&'g self, data: Vec<u8>) -> &'g Obj<'g> {
        self.alloc(P::ArrayBuffer, Kind::Buffer(Box::new(RefCell::new(data))))
    }

    /// A `Uint8Array` with these bytes.
    pub fn bytes(&'g self, data: Vec<u8>) -> V<'g> {
        let len = data.len() as u32;
        let buffer = self.new_buffer(data);
        V::Obj(self.new_view(
            View {
                elem: Elem::U8,
                buffer,
                at: 0,
                len,
            },
            None,
        ))
    }

    /// The bytes of an `ArrayBuffer`, a typed array or a `DataView`.
    pub fn read_bytes(&'g self, v: V<'g>) -> Option<Vec<u8>> {
        let (buffer, at, len) = match v {
            V::Obj(o) => match &o.kind {
                Kind::Buffer(b) => return Some(b.borrow().clone()),
                Kind::Typed(v) => (v.buffer, v.at as usize, v.byte_len()),
                Kind::DataView(v) => (v.buffer, v.at as usize, v.len as usize),
                _ => return None,
            },
            _ => return None,
        };
        bytes(buffer).borrow().get(at..at + len).map(<[u8]>::to_vec)
    }

    fn new_view(&'g self, view: View<'g>, proto: Option<&'g Obj<'g>>) -> &'g Obj<'g> {
        let proto = proto
            .or_else(|| self.typed_protos[view.elem as usize].get())
            .unwrap_or_else(|| self.proto(P::Bytes));
        self.alloc_with(proto, Kind::Typed(Box::new(view)))
    }

    /// A typed array of the same type as `like`, with these values.
    fn typed_of(&'g self, e: Elem, values: &[V<'g>]) -> R<'g, V<'g>> {
        let buffer = self.new_buffer(vec![0; values.len() * e.size()]);
        let view = View {
            elem: e,
            buffer,
            at: 0,
            len: values.len() as u32,
        };
        for (i, v) in values.iter().enumerate() {
            view.set(self, i, *v)?;
        }
        Ok(V::Obj(self.new_view(view, None)))
    }

    /// `new Uint8Array(...)` and its relatives.
    fn construct_typed(&'g self, e: Elem, args: &[V<'g>]) -> R<'g> {
        if self.new_target.get().nullish() {
            return self.type_error(&format!("Constructor {} requires 'new'", e.name()));
        }
        // A class that extends the constructor gives its own prototype.
        let proto = match self.new_target.replace(V::Undef) {
            nt @ V::Obj(_) => self.get_atom(nt, self.names.prototype)?.obj(),
            _ => None,
        };
        let size = e.size();
        let fresh = |len: usize| View {
            elem: e,
            buffer: self.new_buffer(vec![0; len * size]),
            at: 0,
            len: len as u32,
        };
        let view = match arg(args, 0) {
            V::Obj(o) if matches!(o.kind, Kind::Buffer(_)) => {
                let total = bytes(o).borrow().len();
                let at = index(self, arg(args, 1))?;
                if !at.is_multiple_of(size) {
                    return self.range_error(&format!(
                        "start offset of {} should be a multiple of {size}",
                        e.name()
                    ));
                }
                let len = match arg(args, 2) {
                    V::Undef => {
                        if !total.is_multiple_of(size) {
                            return self.range_error(&format!(
                                "byte length of {} should be a multiple of {size}",
                                e.name()
                            ));
                        }
                        total.checked_sub(at).map(|n| n / size)
                    }
                    n => Some(index(self, n)?),
                };
                match len {
                    Some(len) if at + len * size <= total => View {
                        elem: e,
                        buffer: o,
                        at: at as u32,
                        len: len as u32,
                    },
                    _ => return self.range_error("Invalid typed array length"),
                }
            }
            v @ V::Obj(_) => {
                let list = if self.get_atom(v, self.names.iterator)?.nullish() {
                    self.array_like(v)?
                } else {
                    self.list(v)?
                };
                let view = fresh(list.len());
                for (i, x) in list.into_iter().enumerate() {
                    view.set(self, i, x)?;
                }
                view
            }
            n => {
                let n = index(self, n)?;
                if (n * size) as f64 > MAX_BYTES {
                    return self.range_error("Invalid typed array length");
                }
                fresh(n)
            }
        };
        Ok(V::Obj(self.new_view(view, proto)))
    }
}

/// The array method on the elements. A callback sees the typed array itself,
/// and its elements as they are when it is called.
fn as_array<'g>(cx: Cx<'g>, this: V<'g>, name: &str, args: &[V<'g>]) -> R<'g> {
    let values = view(cx, this)?.values(cx);
    let list = cx.array(values);
    let f = arg(args, 0);
    let calls = matches!(
        name,
        "every" | "some" | "find" | "findIndex" | "findLast" | "findLastIndex" | "forEach" | "map" | "filter"
            | "reduce" | "reduceRight"
    );
    if !calls || cx.type_of(f) != "function" {
        return cx.call_named(list, name, args);
    }
    let mut args = args.to_vec();
    args[0] = cx.func(&OVER, &[f, this]);
    cx.call_named(list, name, &args)
}

/// Calls `env[0]` for the typed array `env[1]`. The last three arguments are
/// the element, its place and the array.
static OVER: FnInfo = FnInfo::new(
    "",
    |cx, env, this, args| {
        let mut args = args.to_vec();
        if let [.., x, V::Num(i), list] = &mut args[..] {
            *x = view(cx, env[1])?.get(cx, *i as usize).unwrap_or_default();
            *list = env[1];
        }
        cx.call(env[0], this, &args)
    },
    0,
    FnKind::Arrow,
);

/// Writes `values` back, for the methods that change the array in place.
fn write_back<'g>(cx: Cx<'g>, v: View<'g>, values: V<'g>) -> R<'g, ()> {
    for (i, x) in cx.list(values)?.into_iter().enumerate() {
        v.set(cx, i, x)?;
    }
    Ok(())
}

fn numeric_order<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (a, b) = (arg(args, 0), arg(args, 1));
    let order = match (a, b) {
        (V::Num(a), V::Num(b)) => a.total_cmp(&b),
        _ if cx.compare(a, b, 0)? => std::cmp::Ordering::Less,
        _ if cx.compare(a, b, 2)? => std::cmp::Ordering::Greater,
        _ => std::cmp::Ordering::Equal,
    };
    Ok(V::Num(f64::from(order as i8)))
}
static NUMERIC_ORDER: FnInfo = FnInfo::new("", numeric_order, 2, FnKind::Arrow);

fn sorted<'g>(cx: Cx<'g>, v: View<'g>, by: V<'g>) -> R<'g> {
    let by = if matches!(by, V::Undef) {
        cx.func(&NUMERIC_ORDER, &[])
    } else {
        by
    };
    let values = v.values(cx);
    cx.call_named(cx.array(values), "sort", &[by])
}

fn part<'g>(cx: Cx<'g>, v: View<'g>, args: &[V<'g>]) -> R<'g, (usize, usize)> {
    let n = v.len as usize;
    let from = cx.relative(arg(args, 0), n, 0)?;
    let to = cx.relative(arg(args, 1), n, n)?;
    Ok((from, to.max(from)))
}

macro_rules! borrowed {
    ($($name:literal $len:literal)*) => {
        methods! { $($name $len |cx, this, args| as_array(cx, this, $name, args);)* }
    };
}
static BORROWED: &[FnInfo] = borrowed! {
    "every" 1 "find" 1 "findIndex" 1 "findLast" 1 "findLastIndex" 1 "forEach" 1 "includes" 1
    "indexOf" 1 "join" 1 "lastIndexOf" 1 "reduce" 1 "reduceRight" 1 "some" 1 "toLocaleString" 0
};

static TYPED: &[FnInfo] = methods! {
    "toString" 0 |cx, this, _| as_array(cx, this, "join", &[]);
    "at" 1 |cx, this, args| {
        let v = view(cx, this)?;
        let n = cx.to_num(arg(args, 0))?;
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        let i = if n < 0.0 { f64::from(v.len) + n } else { n };
        Ok(if i < 0.0 { None } else { v.get(cx, i as usize) }.unwrap_or_default())
    };
    "fill" 1 |cx, this, args| {
        let v = view(cx, this)?;
        let b = encode(cx, v.elem, arg(args, 0))?;
        let (from, to) = part(cx, v, args.get(1..).unwrap_or(&[]))?;
        let size = v.elem.size();
        for i in from..to {
            store(v.buffer, v.at as usize + i * size, &b[..size]);
        }
        Ok(this)
    };
    "slice" 2 |cx, this, args| {
        let v = view(cx, this)?;
        let (from, to) = part(cx, v, args)?;
        let values: Vec<_> = (from..to).filter_map(|i| v.get(cx, i)).collect();
        cx.typed_of(v.elem, &values)
    };
    "subarray" 2 |cx, this, args| {
        let v = view(cx, this)?;
        let (from, to) = part(cx, v, args)?;
        let part = View {
            at: v.at + (from * v.elem.size()) as u32,
            len: (to - from) as u32,
            ..v
        };
        Ok(V::Obj(cx.new_view(part, this.obj().and_then(Obj::proto))))
    };
    "set" 1 |cx, this, args| {
        let v = view(cx, this)?;
        let from = cx.to_num(arg(args, 1))?;
        let from = if from.is_nan() { 0.0 } else { from.trunc() };
        // Copied first: the source may be a view of the same bytes.
        let values = cx.array_like(arg(args, 0))?;
        if from < 0.0 || from + values.len() as f64 > f64::from(v.len) {
            return cx.range_error("offset is out of bounds");
        }
        for (i, x) in values.into_iter().enumerate() {
            v.set(cx, from as usize + i, x)?;
        }
        Ok(V::Undef)
    };
    "copyWithin" 2 |cx, this, args| {
        let v = view(cx, this)?;
        let n = v.len as usize;
        let to = cx.relative(arg(args, 0), n, 0)?;
        let (from, end) = part(cx, v, args.get(1..).unwrap_or(&[]))?;
        let count = (end - from).min(n - to);
        let size = v.elem.size();
        if count > 0 {
            let at = v.at as usize;
            bytes(v.buffer)
                .borrow_mut()
                .copy_within(at + from * size..at + (from + count) * size, at + to * size);
        }
        Ok(this)
    };
    "map" 1 |cx, this, args| {
        let v = view(cx, this)?;
        let out = as_array(cx, this, "map", args)?;
        let values = cx.list(out)?;
        cx.typed_of(v.elem, &values)
    };
    "filter" 1 |cx, this, args| {
        let v = view(cx, this)?;
        let out = as_array(cx, this, "filter", args)?;
        let values = cx.list(out)?;
        cx.typed_of(v.elem, &values)
    };
    "reverse" 0 |cx, this, _| {
        let v = view(cx, this)?;
        let mut values = v.values(cx);
        values.reverse();
        write_back(cx, v, cx.array(values))?;
        Ok(this)
    };
    "toReversed" 0 |cx, this, _| {
        let v = view(cx, this)?;
        let mut values = v.values(cx);
        values.reverse();
        cx.typed_of(v.elem, &values)
    };
    "sort" 1 |cx, this, args| {
        let v = view(cx, this)?;
        let out = sorted(cx, v, arg(args, 0))?;
        write_back(cx, v, out)?;
        Ok(this)
    };
    "toSorted" 1 |cx, this, args| {
        let v = view(cx, this)?;
        let out = sorted(cx, v, arg(args, 0))?;
        let values = cx.list(out)?;
        cx.typed_of(v.elem, &values)
    };
    "with" 2 |cx, this, args| {
        let v = view(cx, this)?;
        let n = cx.to_num(arg(args, 0))?.trunc();
        let i = if n < 0.0 { f64::from(v.len) + n } else { n };
        if !(0.0..f64::from(v.len)).contains(&i) {
            return cx.range_error("Invalid typed array index");
        }
        let mut values = v.values(cx);
        values[i as usize] = arg(args, 1);
        cx.typed_of(v.elem, &values)
    };
    "keys" 0 |cx, this, _| entries(cx, this, 0);
    "values" 0 |cx, this, _| entries(cx, this, 1);
    "entries" 0 |cx, this, _| entries(cx, this, 2);
    "@@iterator" 0 |cx, this, _| entries(cx, this, 1);
};

fn entries<'g>(cx: Cx<'g>, this: V<'g>, what: u8) -> R<'g> {
    view(cx, this)?;
    match this {
        V::Obj(o) => Ok(cx.iter_object(IterState::Array(o, 0, what))),
        _ => Ok(V::Undef),
    }
}

static BUFFER: &[FnInfo] = methods! {
    "slice" 2 |cx, this, args| {
        let Some(Kind::Buffer(b)) = this.obj().map(|o| &o.kind) else {
            return cx.type_error("this is not an ArrayBuffer");
        };
        let n = b.borrow().len();
        let from = cx.relative(arg(args, 0), n, 0)?;
        let to = cx.relative(arg(args, 1), n, n)?;
        let len = to.saturating_sub(from);
        let ctor = cx.get_atom(this, cx.names.constructor)?;
        let species = match ctor {
            V::Undef => V::Undef,
            V::Obj(_) => cx.get_atom(ctor, cx.names.species)?,
            _ => return cx.type_error("constructor is not an object"),
        };
        if species.nullish() {
            let part = b.borrow()[from..from + len].to_vec();
            return Ok(V::Obj(cx.new_buffer(part)));
        }
        // Construction can run arbitrary user code. Read the bytes afterwards.
        let result = cx.construct(species, &[V::Num(len as f64)])?;
        let Some(Kind::Buffer(dest)) = result.obj().map(|o| &o.kind) else {
            return cx.type_error("species did not return an ArrayBuffer");
        };
        if std::ptr::eq(b, dest) || dest.borrow().len() < len {
            return cx.type_error("invalid ArrayBuffer returned by species");
        }
        dest.borrow_mut()[..len].copy_from_slice(&b.borrow()[from..from + len]);
        Ok(result)
    };
};

static BUFFER_STATIC: &[FnInfo] = methods! {
    "isView" 1 |_cx, _, args| Ok(V::Bool(matches!(
        arg(args, 0).obj().map(|o| &o.kind),
        Some(Kind::Typed(_) | Kind::DataView(_))
    )));
};

static BUFFER_CONSTRUCTOR: FnInfo = FnInfo::new(
    "ArrayBuffer",
    |cx, _, _, args| {
        if cx.new_target.get().nullish() {
            return cx.type_error("Constructor ArrayBuffer requires 'new'");
        }
        let new_target = cx.new_target.replace(V::Undef);
        let n = index(cx, arg(args, 0))?;
        cx.new_target.set(new_target);
        let o = cx.alloc_new(P::ArrayBuffer, Kind::Buffer(Box::new(RefCell::new(vec![0; n]))))?;
        Ok(V::Obj(o))
    },
    1,
    FnKind::Ctor,
);

fn data_view<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, View<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::DataView(v),
            ..
        }) => Ok(**v),
        _ => cx.type_error("this is not a DataView"),
    }
}

/// Where in the buffer an access of `size` bytes at `v` of a view is.
fn data_at<'g>(cx: Cx<'g>, view: View<'g>, v: V<'g>, size: usize) -> R<'g, usize> {
    let at = index(cx, v)?;
    if at + size > view.len as usize {
        return cx.range_error("Offset is outside the bounds of the DataView");
    }
    Ok(view.at as usize + at)
}

fn data_get<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], e: Elem) -> R<'g> {
    let v = data_view(cx, this)?;
    let size = e.size();
    let at = data_at(cx, v, arg(args, 0), size)?;
    let mut b = load(v.buffer, at, size);
    if !arg(args, 1).truthy() {
        b[..size].reverse();
    }
    Ok(decode(cx, e, b))
}

fn data_set<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], e: Elem) -> R<'g> {
    let v = data_view(cx, this)?;
    let size = e.size();
    let at = index(cx, arg(args, 0))?;
    let mut b = encode(cx, e, arg(args, 1))?;
    let at = data_at(cx, v, V::Num(at as f64), size)?;
    if !arg(args, 2).truthy() {
        b[..size].reverse();
    }
    store(v.buffer, at, &b[..size]);
    Ok(V::Undef)
}

macro_rules! accessors {
    ($($get:literal $set:literal $e:ident)*) => {
        methods! { $(
            $get 1 |cx, this, args| data_get(cx, this, args, Elem::$e);
            $set 2 |cx, this, args| data_set(cx, this, args, Elem::$e);
        )* }
    };
}
static DATA: &[FnInfo] = accessors! {
    "getInt8" "setInt8" I8
    "getUint8" "setUint8" U8
    "getInt16" "setInt16" I16
    "getUint16" "setUint16" U16
    "getInt32" "setInt32" I32
    "getUint32" "setUint32" U32
    "getFloat32" "setFloat32" F32
    "getFloat64" "setFloat64" F64
    "getBigInt64" "setBigInt64" I64
    "getBigUint64" "setBigUint64" U64
};

static DATA_CONSTRUCTOR: FnInfo = FnInfo::new(
    "DataView",
    |cx, _, _, args| {
        if cx.new_target.get().nullish() {
            return cx.type_error("Constructor DataView requires 'new'");
        }
        let new_target = cx.new_target.replace(V::Undef);
        let Some(buffer) = arg(args, 0)
            .obj()
            .filter(|o| matches!(o.kind, Kind::Buffer(_)))
        else {
            return cx.type_error("First argument to DataView constructor must be an ArrayBuffer");
        };
        let total = bytes(buffer).borrow().len();
        let at = index(cx, arg(args, 1))?;
        let len = match arg(args, 2) {
            V::Undef => total.checked_sub(at),
            n => Some(index(cx, n)?).filter(|n| at + n <= total),
        };
        let Some(len) = len.filter(|_| at <= total) else {
            return cx.range_error("Invalid DataView offset or length");
        };
        cx.new_target.set(new_target);
        let view = View {
            elem: Elem::U8,
            buffer,
            at: at as u32,
            len: len as u32,
        };
        Ok(V::Obj(cx.alloc_new(P::DataView, Kind::DataView(Box::new(view)))?))
    },
    1,
    FnKind::Ctor,
);

/// A getter of the typed arrays and views.
fn layout<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    let kind = this.obj().map(|o| &o.kind);
    let view = match (kind, cx.to_num(env[1])? as u8) {
        (Some(Kind::Typed(v)), 0) | (Some(Kind::DataView(v)), 1) => Some(v),
        (Some(Kind::Buffer(_)), 2) => None,
        _ => return cx.type_error("Method called on incompatible receiver"),
    };
    let what = cx.to_num(env[0])? as u8;
    Ok(match (what, view, kind) {
        (0, Some(v), _) => V::Num(f64::from(v.len)),
        (1, Some(v), Some(Kind::DataView(_))) => V::Num(f64::from(v.len)),
        (1, Some(v), _) => V::Num(v.byte_len() as f64),
        (2, Some(v), _) => V::Num(f64::from(v.at)),
        (3, Some(v), _) => V::Obj(v.buffer),
        (1, _, Some(Kind::Buffer(b))) => V::Num(b.borrow().len() as f64),
        _ => return cx.type_error("Method called on incompatible receiver"),
    })
}
static LAYOUT: FnInfo = FnInfo::new("", layout, 0, FnKind::Arrow);

fn tag<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    Ok(match this.obj().map(|o| &o.kind) {
        Some(Kind::Typed(v)) => cx.str(v.elem.name()),
        _ => V::Undef,
    })
}
static TAG: FnInfo = FnInfo::new("", tag, 0, FnKind::Arrow);

macro_rules! constructors {
    ($($e:ident)*) => {
        [$((Elem::$e, {
            static F: FnInfo = FnInfo::new("", |cx, _, _, args| cx.construct_typed(Elem::$e, args), 3, FnKind::Ctor);
            &F
        })),*]
    };
}

impl<'g> Ctx<'g> {
    fn getter(&'g self, o: &'g Obj<'g>, name: &str, what: u8) {
        let brand = if std::ptr::eq(o, self.proto(P::Bytes)) {
            0.0
        } else if std::ptr::eq(o, self.proto(P::DataView)) {
            1.0
        } else {
            2.0
        };
        let f = self.func(&LAYOUT, &[V::Num(f64::from(what)), V::Num(brand)]);
        self.name_function(f, self.str(&format!("get {name}")));
        self.define_acc(o, self.atom(name), Some(f), None, C);
    }

    pub(crate) fn install_buffers(&'g self) {
        let buffer = self.proto(P::ArrayBuffer);
        self.add_methods(buffer, BUFFER);
        self.getter(buffer, "byteLength", 1);
        self.define(buffer, self.names.to_string_tag, self.str("ArrayBuffer"), C);
        self.add_class(&BUFFER_CONSTRUCTOR, P::ArrayBuffer, BUFFER_STATIC);

        let data = self.proto(P::DataView);
        self.add_methods(data, DATA);
        for (name, what) in [("byteLength", 1), ("byteOffset", 2), ("buffer", 3)] {
            self.getter(data, name, what);
        }
        self.define(data, self.names.to_string_tag, self.str("DataView"), C);
        self.add_class(&DATA_CONSTRUCTOR, P::DataView, &[]);

        let typed = self.proto(P::Bytes);
        self.add_methods(typed, BORROWED);
        self.add_methods(typed, TYPED);
        for (name, what) in [
            ("length", 0),
            ("byteLength", 1),
            ("byteOffset", 2),
            ("buffer", 3),
        ] {
            self.getter(typed, name, what);
        }
        let f = self.func(&TAG, &[]);
        self.define_acc(typed, self.names.to_string_tag, Some(f), None, C);

        // What all of them inherit from, for code that looks there.
        let base = self.func(&TYPED_BASE, &[]);
        if let V::Obj(base) = base {
            self.add(base, self.names.prototype, V::Obj(typed), 0);
            self.define(typed, self.names.constructor, V::Obj(base), crate::object::HIDDEN);
            self.add_species(base);
            self.add_methods(base, STATICS);
        }
        for (e, info) in constructors!(I8 U8 Clamped I16 U16 I32 U32 F32 F64 I64 U64) {
            let proto = self.alloc_with(typed, Kind::Plain);
            proto.set_proto_of_some();
            self.typed_protos[e as usize].set(Some(proto));
            let V::Obj(f) = self.func(info, &[]) else {
                continue;
            };
            let name = self.str(e.name());
            self.name_function(V::Obj(f), name);
            let size = V::Num(e.size() as f64);
            self.add(f, self.names.prototype, V::Obj(proto), 0);
            self.define(proto, self.names.constructor, V::Obj(f), crate::object::HIDDEN);
            self.define(f, self.atom("BYTES_PER_ELEMENT"), size, 0);
            self.define(proto, self.atom("BYTES_PER_ELEMENT"), size, 0);
            if let V::Obj(base) = base {
                self.set_proto(f, Some(base));
            }
            self.set_global(e.name(), V::Obj(f));
        }
    }
}

static TYPED_BASE: FnInfo = FnInfo::new(
    "TypedArray",
    |cx, _, _, _| cx.type_error("Abstract class TypedArray not directly constructable"),
    0,
    FnKind::Ctor,
);

static STATICS: &[FnInfo] = methods! {
    "from" 1 |cx, this, args| {
        let from = arg(args, 0);
        let mut list = match from {
            V::Obj(_) if !cx.get_atom(from, cx.names.iterator)?.nullish() => cx.list(from)?,
            V::Str(_) => cx.list(from)?,
            _ => cx.array_like(from)?,
        };
        if !arg(args, 1).nullish() {
            for (i, x) in list.iter_mut().enumerate() {
                *x = cx.call(args[1], arg(args, 2), &[*x, V::Num(i as f64)])?;
            }
        }
        cx.construct(this, &[cx.array(list)])
    };
    "of" 0 |cx, this, args| cx.construct(this, &[cx.array(args.to_vec())]);
};
