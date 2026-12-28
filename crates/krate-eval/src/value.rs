//! Evaluator values.
//!
//! A [`Value`] is a JavaScript value as seen at build time, plus
//! [`Value::Unknown`] for anything the evaluator cannot know. Objects have
//! identity and interior mutability (`Rc<RefCell<_>>`), because JavaScript
//! objects are shared and mutable; they live for one page evaluation and are
//! never sent across threads. Values may borrow strings and AST nodes from
//! the page's oxc arena (`'a`).

use std::cell::{Ref, RefCell, RefMut};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

use indexmap::IndexMap;
use num_bigint::BigInt;
use oxc_ast::ast::{ArrowFunctionExpression, Class, Function, JSXElement, JSXFragment};
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxBuildHasher;

use crate::builtins::{Intrinsic, Native};
use crate::number::array_index;
use crate::regex::CompiledRegex;
use crate::strings::cmp_utf16;

/// A JavaScript string: borrowed from the arena or a builtin table, or an
/// owned, cheaply cloned buffer. Always well-formed UTF-16 (no lone
/// surrogates); operations that would produce one decline.
#[derive(Clone)]
pub enum JsStr<'a> {
    Borrowed(&'a str),
    Shared(Rc<str>),
}

/// Precomputed static strings for small array indices (0..=255).
const SMALL_INT_STRS: [&str; 256] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32",
    "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48",
    "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61", "62", "63", "64",
    "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75", "76", "77", "78", "79", "80",
    "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95", "96",
    "97", "98", "99", "100", "101", "102", "103", "104", "105", "106", "107", "108", "109", "110",
    "111", "112", "113", "114", "115", "116", "117", "118", "119", "120", "121", "122", "123",
    "124", "125", "126", "127", "128", "129", "130", "131", "132", "133", "134", "135", "136",
    "137", "138", "139", "140", "141", "142", "143", "144", "145", "146", "147", "148", "149",
    "150", "151", "152", "153", "154", "155", "156", "157", "158", "159", "160", "161", "162",
    "163", "164", "165", "166", "167", "168", "169", "170", "171", "172", "173", "174", "175",
    "176", "177", "178", "179", "180", "181", "182", "183", "184", "185", "186", "187", "188",
    "189", "190", "191", "192", "193", "194", "195", "196", "197", "198", "199", "200", "201",
    "202", "203", "204", "205", "206", "207", "208", "209", "210", "211", "212", "213", "214",
    "215", "216", "217", "218", "219", "220", "221", "222", "223", "224", "225", "226", "227",
    "228", "229", "230", "231", "232", "233", "234", "235", "236", "237", "238", "239", "240",
    "241", "242", "243", "244", "245", "246", "247", "248", "249", "250", "251", "252", "253",
    "254", "255",
];

impl<'a> JsStr<'a> {
    pub fn as_str(&self) -> &str {
        match self {
            JsStr::Borrowed(s) => s,
            JsStr::Shared(s) => s,
        }
    }

    #[inline]
    pub(crate) fn small_index(i: usize) -> Option<JsStr<'static>> {
        SMALL_INT_STRS.get(i).copied().map(JsStr::Borrowed)
    }
}

impl Deref for JsStr<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for JsStr<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}
impl Eq for JsStr<'_> {}

impl std::borrow::Borrow<str> for JsStr<'_> {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl Hash for JsStr<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialOrd for JsStr<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for JsStr<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        cmp_utf16(self, other)
    }
}

impl fmt::Debug for JsStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for JsStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<'a> From<&'a str> for JsStr<'a> {
    fn from(s: &'a str) -> Self {
        JsStr::Borrowed(s)
    }
}

impl From<String> for JsStr<'_> {
    fn from(s: String) -> Self {
        JsStr::Shared(Rc::from(s))
    }
}

/// A JavaScript value.
#[derive(Clone, Debug)]
pub enum Value<'a> {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(JsStr<'a>),
    BigInt(Rc<BigInt>),
    Object(Obj<'a>),
    /// A builtin function such as `Math.max` or `Array.prototype.map`.
    Native(Native),
    /// A builtin non-callable object such as `Math` or `Array.prototype`.
    Intrinsic(Intrinsic),
    /// A value the evaluator does not know.
    Unknown,
}

impl<'a> Value<'a> {
    pub fn str(s: impl Into<JsStr<'a>>) -> Self {
        Value::String(s.into())
    }

    pub fn is_unknown(&self) -> bool {
        matches!(self, Value::Unknown)
    }

    pub fn is_nullish(&self) -> bool {
        matches!(self, Value::Undefined | Value::Null)
    }

    pub fn as_number(&self) -> Option<f64> {
        if let Value::Number(n) = self {
            Some(*n)
        } else {
            None
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        if let Value::String(s) = self {
            Some(s.as_str())
        } else {
            None
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        if let Value::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    pub fn as_object(&self) -> Option<&Obj<'a>> {
        if let Value::Object(o) = self {
            Some(o)
        } else {
            None
        }
    }

    /// True for primitives (not objects, builtins or unknown).
    pub fn is_primitive(&self) -> bool {
        matches!(
            self,
            Value::Undefined
                | Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::BigInt(_)
        )
    }

    /// True when the value, or anything reachable from it, is unknown.
    pub fn contains_unknown(&self) -> bool {
        let mut seen = rustc_hash::FxHashSet::default();
        self.contains_unknown_in(&mut seen)
    }

    fn contains_unknown_in(&self, seen: &mut rustc_hash::FxHashSet<*const ()>) -> bool {
        match self {
            Value::Unknown => true,
            Value::Object(o) => {
                // Shared objects and cycles need one visit, even in a
                // collection with hundreds of thousands of distinct rows.
                if !seen.insert(o.ptr()) {
                    return false;
                }
                let d = o.borrow();
                let in_props = d.props.values().any(|p| match &p.slot {
                    Slot::Data(v) => v.contains_unknown_in(seen),
                    Slot::Accessor { .. } => false,
                });
                in_props
                    || match &d.kind {
                        ObjectKind::Array(items) => {
                            items.iter().flatten().any(|v| v.contains_unknown_in(seen))
                        }
                        ObjectKind::Map(c) | ObjectKind::Set(c) => {
                            c.entries.iter().flatten().any(|(k, v)| {
                                k.contains_unknown_in(seen) || v.contains_unknown_in(seen)
                            })
                        }
                        _ => false,
                    }
            }
            _ => false,
        }
    }

    /// SameValue (Object.is).
    pub fn same_value(&self, other: &Value<'a>) -> bool {
        match (self, other) {
            (Value::Number(a), Value::Number(b)) => {
                (a.is_nan() && b.is_nan())
                    || (a == b && a.is_sign_negative() == b.is_sign_negative())
            }
            _ => self.same_value_zero(other),
        }
    }

    /// SameValueZero (includes, Map and Set keys).
    pub fn same_value_zero(&self, other: &Value<'a>) -> bool {
        match (self, other) {
            (Value::Number(a), Value::Number(b)) => (a.is_nan() && b.is_nan()) || a == b,
            _ => self.strict_equals_non_number(other),
        }
    }

    /// IsStrictlyEqual (===).
    pub fn strict_equals(&self, other: &Value<'a>) -> bool {
        match (self, other) {
            (Value::Number(a), Value::Number(b)) => a == b,
            _ => self.strict_equals_non_number(other),
        }
    }

    fn strict_equals_non_number(&self, other: &Value<'a>) -> bool {
        match (self, other) {
            (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::BigInt(a), Value::BigInt(b)) => a == b,
            (Value::Object(a), Value::Object(b)) => a.ptr_eq(b),
            (Value::Native(a), Value::Native(b)) => a == b,
            (Value::Intrinsic(a), Value::Intrinsic(b)) => a == b,
            _ => false,
        }
    }
}

/// A shared, mutable JavaScript object.
#[derive(Clone)]
pub struct Obj<'a>(Rc<RefCell<ObjectData<'a>>>);

/// Ordinary functions and their prototypes refer to each other. Page
/// lowering owns a private realm, so once it finishes we can sever the
/// back edges without changing constructor identity during evaluation.
#[derive(Default)]
pub(crate) struct PagePrototypes<'a>(Vec<std::rc::Weak<RefCell<ObjectData<'a>>>>);

impl<'a> PagePrototypes<'a> {
    pub(crate) fn track(&mut self, prototype: &Obj<'a>) {
        self.0.push(Rc::downgrade(&prototype.0));
    }
}

impl Drop for PagePrototypes<'_> {
    fn drop(&mut self) {
        for weak in &self.0 {
            if let Some(proto) = weak.upgrade()
                && let Ok(mut data) = proto.try_borrow_mut()
            {
                data.props.swap_remove(&JsStr::Borrowed("constructor"));
            }
        }
    }
}

impl fmt::Debug for Obj<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.try_borrow() {
            Ok(d) => write!(f, "Obj({})", d.kind.class_name()),
            Err(_) => f.write_str("Obj(<borrowed>)"),
        }
    }
}

impl<'a> Obj<'a> {
    pub(crate) fn new(data: ObjectData<'a>) -> Self {
        Obj(Rc::new(RefCell::new(data)))
    }

    pub fn ptr_eq(&self, other: &Obj<'a>) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// The object's identity, valid while it lives.
    pub fn ptr(&self) -> *const () {
        Rc::as_ptr(&self.0).cast()
    }

    pub fn borrow(&self) -> Ref<'_, ObjectData<'a>> {
        self.0.borrow()
    }

    pub(crate) fn borrow_mut(&self) -> RefMut<'_, ObjectData<'a>> {
        self.0.borrow_mut()
    }

    /// The object's class.
    pub fn class(&self) -> ObjectClass {
        self.borrow().kind.class()
    }

    /// The elements of an array (None for holes), or None for non-arrays.
    pub fn array_elements(&self) -> Option<Vec<Option<Value<'a>>>> {
        match &self.borrow().kind {
            ObjectKind::Array(items) => Some(items.clone()),
            _ => None,
        }
    }

    /// Own enumerable string keys in property order, excluding array
    /// elements.
    pub fn enumerable_keys(&self) -> Vec<String> {
        let d = self.borrow();
        d.ordered_keys()
            .into_iter()
            .filter(|k| d.props[k].enumerable)
            .map(|k| k.to_string())
            .collect()
    }

    /// Own enumerable string-keyed data properties in property order, or
    /// None when one of them is an accessor.
    pub fn own_entries(&self) -> Option<Vec<(String, Value<'a>)>> {
        let d = self.borrow();
        let mut out = Vec::new();
        for key in d.ordered_keys() {
            let p = &d.props[&key];
            if !p.enumerable {
                continue;
            }
            match &p.slot {
                Slot::Data(v) => out.push((key.to_string(), v.clone())),
                Slot::Accessor { .. } => return None,
            }
        }
        Some(out)
    }

    /// The prototype: `Value::Null`, an intrinsic prototype or an object.
    pub fn proto(&self) -> Value<'a> {
        self.borrow().proto.clone()
    }

    /// Map or Set entries (keys and values; for a Set they are equal).
    pub fn collection_entries(&self) -> Option<Vec<(Value<'a>, Value<'a>)>> {
        match &self.borrow().kind {
            ObjectKind::Map(c) | ObjectKind::Set(c) => {
                Some(c.entries.iter().flatten().cloned().collect())
            }
            _ => None,
        }
    }

    /// The time value of a Date.
    pub fn date_value(&self) -> Option<f64> {
        match &self.borrow().kind {
            ObjectKind::Date(t) => Some(*t),
            _ => None,
        }
    }

    /// The JSX node and scope of a JSX value.
    pub fn jsx(&self) -> Option<JsxValue<'a>> {
        match &self.borrow().kind {
            ObjectKind::Jsx(j) => Some(j.clone()),
            _ => None,
        }
    }

    /// The AST node a user function runs (None for builtins, bound and host
    /// functions).
    pub fn function_node(&self) -> Option<FuncNode<'a>> {
        match &self.borrow().kind {
            ObjectKind::Function(c) => Some(c.node),
            _ => None,
        }
    }

    /// The host function of a host function object.
    /// The module of a closure (where its code is).
    pub fn function_module(&self) -> Option<ModuleId> {
        match &self.borrow().kind {
            ObjectKind::Function(c) => Some(c.env.module),
            _ => None,
        }
    }

    pub fn host_function(&self) -> Option<crate::host::HostFn<'a>> {
        match &self.borrow().kind {
            ObjectKind::Host(h) => Some(h.clone()),
            _ => None,
        }
    }

    /// `source` and `flags` of a RegExp.
    pub fn regexp(&self) -> Option<(String, String)> {
        match &self.borrow().kind {
            ObjectKind::RegExp(r) => Some((r.source.clone(), r.flags.as_string())),
            _ => None,
        }
    }
}

/// Coarse object classes for callers that inspect results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectClass {
    Object,
    Array,
    Function,
    Map,
    Set,
    Date,
    RegExp,
    NumberFormat,
    Error,
    Iterator,
    Jsx,
}

/// A property.
#[derive(Clone, Debug)]
pub struct Prop<'a> {
    pub slot: Slot<'a>,
    pub enumerable: bool,
    pub writable: bool,
    pub configurable: bool,
}

impl<'a> Prop<'a> {
    pub fn data(value: Value<'a>) -> Self {
        Prop {
            slot: Slot::Data(value),
            enumerable: true,
            writable: true,
            configurable: true,
        }
    }

    pub fn hidden(value: Value<'a>) -> Self {
        Prop {
            slot: Slot::Data(value),
            enumerable: false,
            writable: true,
            configurable: true,
        }
    }
}

/// A data or accessor property slot.
#[derive(Clone, Debug)]
pub enum Slot<'a> {
    Data(Value<'a>),
    Accessor {
        get: Option<Value<'a>>,
        set: Option<Value<'a>>,
    },
}

pub(crate) type PropMap<'a> = IndexMap<JsStr<'a>, Prop<'a>, FxBuildHasher>;

/// The contents of an object.
#[derive(Debug)]
pub struct ObjectData<'a> {
    pub(crate) kind: ObjectKind<'a>,
    pub(crate) props: PropMap<'a>,
    pub(crate) proto: Value<'a>,
    pub(crate) extensible: bool,
    /// Set by Object.freeze; array elements become read-only.
    pub(crate) frozen: bool,
    /// Allocation epoch, for detecting writes to pre-existing state.
    pub(crate) born: u64,
}

impl<'a> ObjectData<'a> {
    /// Own string keys in [[OwnPropertyKeys]] order: array indices
    /// ascending, then the rest in insertion order. Array elements of an
    /// Array object are not included.
    pub(crate) fn ordered_keys(&self) -> Vec<JsStr<'a>> {
        let mut idx: Vec<(u32, JsStr<'a>)> = Vec::new();
        let mut rest = Vec::with_capacity(self.props.len());
        for k in self.props.keys() {
            if k.as_bytes().first().is_some_and(|b| b.is_ascii_digit())
                && let Some(i) = array_index(k)
            {
                idx.push((i, k.clone()));
            } else {
                rest.push(k.clone());
            }
        }
        if idx.is_empty() {
            return rest;
        }
        idx.sort_by_key(|(i, _)| *i);
        let mut out = Vec::with_capacity(idx.len() + rest.len());
        out.extend(idx.into_iter().map(|(_, k)| k));
        out.extend(rest);
        out
    }
}

/// What kind of object this is.
#[derive(Debug)]
pub enum ObjectKind<'a> {
    Ordinary,
    /// Elements; None is a hole.
    Array(Vec<Option<Value<'a>>>),
    Function(Rc<Closure<'a>>),
    Bound(Rc<BoundFunction<'a>>),
    Map(Collection<'a>),
    Set(Collection<'a>),
    Date(f64),
    RegExp(Arc<CompiledRegex>),
    /// An `Intl.NumberFormat` of en-US.
    NumberFormat(crate::number::NumberFormat),
    Error,
    Iterator(IterState<'a>),
    Jsx(JsxValue<'a>),
    /// A function implemented by the embedder.
    Host(crate::host::HostFn<'a>),
}

impl<'a> ObjectKind<'a> {
    /// The closure or host function behind a constructible kind.
    pub(crate) fn clone_callee(&self) -> Option<Result<Rc<Closure<'a>>, crate::host::HostFn<'a>>> {
        match self {
            ObjectKind::Function(c) => Some(Ok(c.clone())),
            ObjectKind::Host(h) => Some(Err(h.clone())),
            _ => None,
        }
    }

    pub fn class(&self) -> ObjectClass {
        match self {
            ObjectKind::Ordinary => ObjectClass::Object,
            ObjectKind::Array(_) => ObjectClass::Array,
            ObjectKind::Function(_) | ObjectKind::Bound(_) | ObjectKind::Host(_) => {
                ObjectClass::Function
            }
            ObjectKind::Map(_) => ObjectClass::Map,
            ObjectKind::Set(_) => ObjectClass::Set,
            ObjectKind::Date(_) => ObjectClass::Date,
            ObjectKind::RegExp(_) => ObjectClass::RegExp,
            ObjectKind::NumberFormat(_) => ObjectClass::NumberFormat,
            ObjectKind::Error => ObjectClass::Error,
            ObjectKind::Iterator(_) => ObjectClass::Iterator,
            ObjectKind::Jsx(_) => ObjectClass::Jsx,
        }
    }

    fn class_name(&self) -> &'static str {
        match self.class() {
            ObjectClass::Object => "Object",
            ObjectClass::Array => "Array",
            ObjectClass::Function => "Function",
            ObjectClass::Map => "Map",
            ObjectClass::Set => "Set",
            ObjectClass::Date => "Date",
            ObjectClass::RegExp => "RegExp",
            ObjectClass::NumberFormat => "Intl.NumberFormat",
            ObjectClass::Error => "Error",
            ObjectClass::Iterator => "Iterator",
            ObjectClass::Jsx => "Jsx",
        }
    }

    pub(crate) fn is_callable(&self) -> bool {
        matches!(
            self,
            ObjectKind::Function(_) | ObjectKind::Bound(_) | ObjectKind::Host(_)
        )
    }
}

/// The AST node a closure runs.
#[derive(Clone, Copy, Debug)]
pub enum FuncNode<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
    /// A class constructor; the constructor method, if any, is found in the
    /// class body.
    Class(&'a Class<'a>),
}

/// How a closure binds `this` and whether it can be constructed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuncKind {
    Normal,
    Arrow,
    Method,
    BaseClass,
    DerivedClass,
}

/// A user function: its node and the scope it closes over.
#[derive(Debug)]
pub struct Closure<'a> {
    pub(crate) node: FuncNode<'a>,
    pub(crate) env: Env<'a>,
    pub(crate) kind: FuncKind,
    /// The object whose prototype `super` property lookups start from.
    pub(crate) home: RefCell<Option<Obj<'a>>>,
    /// For classes: the class's prototype object.
    pub(crate) class_proto: RefCell<Option<Obj<'a>>>,
    /// For derived classes: the parent constructor.
    pub(crate) parent: RefCell<Option<Value<'a>>>,
    /// For classes: instance fields, as evaluated keys and initializers.
    pub(crate) fields: RefCell<Vec<(JsStr<'a>, Option<&'a oxc_ast::ast::Expression<'a>>)>>,
}

/// The result of Function.prototype.bind.
#[derive(Debug)]
pub struct BoundFunction<'a> {
    pub(crate) target: Value<'a>,
    pub(crate) this: Value<'a>,
    pub(crate) args: Vec<Value<'a>>,
}

/// A hashable Map/Set key with SameValueZero equality.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum KeyRepr<'a> {
    Undefined,
    Null,
    Bool(bool),
    Number(u64),
    String(JsStr<'a>),
    BigInt(String),
    Object(usize),
    Native(Native),
    Intrinsic(Intrinsic),
}

impl<'a> KeyRepr<'a> {
    pub(crate) fn of(v: &Value<'a>) -> Option<KeyRepr<'a>> {
        Some(match v {
            Value::Undefined => KeyRepr::Undefined,
            Value::Null => KeyRepr::Null,
            Value::Bool(b) => KeyRepr::Bool(*b),
            Value::Number(n) => {
                let n = if *n == 0.0 {
                    0.0
                } else if n.is_nan() {
                    f64::NAN
                } else {
                    *n
                };
                KeyRepr::Number(n.to_bits())
            }
            Value::String(s) => KeyRepr::String(s.clone()),
            Value::BigInt(b) => KeyRepr::BigInt(b.to_string()),
            Value::Object(o) => KeyRepr::Object(o.ptr() as usize),
            Value::Native(n) => KeyRepr::Native(*n),
            Value::Intrinsic(i) => KeyRepr::Intrinsic(*i),
            Value::Unknown => return None,
        })
    }
}

/// Map and Set storage: insertion-ordered entries with tombstones, so live
/// iterators keep their position across deletions.
#[derive(Debug, Default)]
pub struct Collection<'a> {
    pub(crate) entries: Vec<Option<(Value<'a>, Value<'a>)>>,
    pub(crate) index: rustc_hash::FxHashMap<KeyRepr<'a>, usize>,
}

impl<'a> Collection<'a> {
    pub(crate) fn len(&self) -> usize {
        self.index.len()
    }

    pub(crate) fn get(&self, key: &KeyRepr<'a>) -> Option<&Value<'a>> {
        self.index
            .get(key)
            .and_then(|&i| self.entries[i].as_ref())
            .map(|(_, v)| v)
    }

    pub(crate) fn add(&mut self, repr: KeyRepr<'a>, item: Value<'a>) {
        let item = Self::canonical_key(item);
        self.set(repr, item.clone(), item);
    }

    fn canonical_key(key: Value<'a>) -> Value<'a> {
        match key {
            Value::Number(0.0) => Value::Number(0.0),
            k => k,
        }
    }

    pub(crate) fn set(&mut self, repr: KeyRepr<'a>, key: Value<'a>, value: Value<'a>) {
        if let Some(&i) = self.index.get(&repr) {
            if let Some(e) = self.entries[i].as_mut() {
                e.1 = value;
            }
            return;
        }
        let key = Self::canonical_key(key);
        self.index.insert(repr, self.entries.len());
        self.entries.push(Some((key, value)));
    }

    pub(crate) fn delete(&mut self, key: &KeyRepr<'a>) -> bool {
        match self.index.remove(key) {
            Some(i) => {
                self.entries[i] = None;
                true
            }
            None => false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.index.clear();
        for e in &mut self.entries {
            *e = None;
        }
    }
}

/// Which values an iterator yields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IterKind {
    Keys,
    Values,
    Entries,
}

/// Built-in iterator state.
#[derive(Debug)]
pub enum IterState<'a> {
    Array {
        target: Value<'a>,
        index: usize,
        kind: IterKind,
        done: bool,
    },
    String {
        s: JsStr<'a>,
        pos: usize,
    },
    Map {
        target: Obj<'a>,
        index: usize,
        kind: IterKind,
        done: bool,
    },
    Set {
        target: Obj<'a>,
        index: usize,
        kind: IterKind,
        done: bool,
    },
    /// A precomputed sequence (matchAll results).
    List {
        items: Vec<Value<'a>>,
        index: usize,
    },
}

/// A JSX element or fragment together with the scope its expressions see.
///
/// As in JavaScript, the expressions of an element (attribute values,
/// spreads and children, nested elements included) run once, in source
/// order, when the element is created. Their results are kept in `values`
/// by the span of each expression; the IR builder reads them from
/// there and only walks the node for its structure.
#[derive(Clone, Debug)]
pub struct JsxValue<'a> {
    pub node: JsxNode<'a>,
    pub scope: Env<'a>,
    pub values: Rc<JsxValues<'a>>,
}

/// The results of a JSX tree's expressions at creation, by the span
/// (start, end) of the expression. None when the evaluator declined it.
pub type JsxValues<'a> = Vec<((u32, u32), Option<Value<'a>>)>;

impl<'a> JsxValue<'a> {
    /// The module whose JSX this is.
    pub fn module(&self) -> ModuleId {
        self.scope.module
    }

    /// The creation-time result of an expression of this tree: Some(None)
    /// when it was declined, None when it is not one of the tree's.
    pub fn value_of(&self, span: (u32, u32)) -> Option<Option<Value<'a>>> {
        lookup_jsx_value(&self.values, span)
    }
}

/// Looks up an expression's creation-time result in a JSX tree's values.
pub fn lookup_jsx_value<'a>(values: &JsxValues<'a>, span: (u32, u32)) -> Option<Option<Value<'a>>> {
    values
        .iter()
        .find(|(s, _)| *s == span)
        .map(|(_, v)| v.clone())
}

/// A JSX element or fragment node.
#[derive(Clone, Copy, Debug)]
pub enum JsxNode<'a> {
    Element(&'a JSXElement<'a>),
    Fragment(&'a JSXFragment<'a>),
}

/// A lexical scope at run time: the bindings of one scope instance.
pub type Env<'a> = Rc<Scope<'a>>;

/// A binding. `value` is None while the binding is in its temporal dead zone.
#[derive(Clone, Debug)]
pub(crate) struct Binding<'a> {
    pub(crate) value: Option<Value<'a>>,
    pub(crate) mutable: bool,
}

/// A module of an evaluator's realm (see [`crate::Evaluator::add_module`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModuleId(pub u32);

impl ModuleId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One scope instance. Symbols are those of the scope's module.
#[derive(Debug)]
pub struct Scope<'a> {
    pub(crate) module: ModuleId,
    pub(crate) vars: RefCell<Vec<(SymbolId, Binding<'a>)>>,
    pub(crate) parent: Option<Env<'a>>,
    /// Set on function scopes: `this` and `super` context.
    pub(crate) func: Option<Rc<FuncFrame<'a>>>,
    pub(crate) born: u64,
}

/// Per-call function context.
#[derive(Debug)]
pub(crate) struct FuncFrame<'a> {
    /// None until `super()` returns in a derived constructor.
    pub(crate) this: RefCell<Option<Value<'a>>>,
    pub(crate) home: Option<Obj<'a>>,
    pub(crate) new_target: Value<'a>,
    /// The derived class constructor running, for `super(...)`.
    pub(crate) callee: Option<Rc<Closure<'a>>>,
}

impl<'a> Scope<'a> {
    /// A child scope of `parent`, in its module.
    pub(crate) fn new(parent: Env<'a>, func: Option<Rc<FuncFrame<'a>>>, born: u64) -> Env<'a> {
        Self::new_in(parent.module, Some(parent), func, born)
    }

    pub(crate) fn new_in(
        module: ModuleId,
        parent: Option<Env<'a>>,
        func: Option<Rc<FuncFrame<'a>>>,
        born: u64,
    ) -> Env<'a> {
        Rc::new(Scope {
            module,
            vars: RefCell::new(Vec::new()),
            parent,
            func,
            born,
        })
    }

    /// The module whose code runs in this scope.
    pub fn module(&self) -> ModuleId {
        self.module
    }

    /// Finds the scope instance holding `sym`.
    pub(crate) fn find(self: &Rc<Self>, sym: SymbolId) -> Option<Env<'a>> {
        let mut cur = Some(self.clone());
        while let Some(s) = cur {
            if s.vars.borrow().iter().any(|(id, _)| *id == sym) {
                return Some(s);
            }
            cur = s.parent.clone();
        }
        None
    }

    pub(crate) fn get(&self, sym: SymbolId) -> Option<Binding<'a>> {
        self.vars
            .borrow()
            .iter()
            .find(|(id, _)| *id == sym)
            .map(|(_, b)| b.clone())
    }

    pub(crate) fn declare(&self, sym: SymbolId, value: Option<Value<'a>>, mutable: bool) {
        let mut vars = self.vars.borrow_mut();
        if let Some(slot) = vars.iter_mut().find(|(id, _)| *id == sym) {
            slot.1 = Binding { value, mutable };
        } else {
            vars.push((sym, Binding { value, mutable }));
        }
    }

    pub(crate) fn set(&self, sym: SymbolId, value: Value<'a>) {
        if let Some(slot) = self.vars.borrow_mut().iter_mut().find(|(id, _)| *id == sym) {
            slot.1.value = Some(value);
        }
    }

    /// The nearest function frame.
    pub(crate) fn func_frame(self: &Rc<Self>) -> Option<Rc<FuncFrame<'a>>> {
        let mut cur = Some(self.clone());
        while let Some(s) = cur {
            if let Some(f) = &s.func {
                return Some(f.clone());
            }
            cur = s.parent.clone();
        }
        None
    }
}

#[test]
fn page_releases_function_prototype_cycle_after_lowering() {
    use crate::{BuildClock, EvalContext, EvalLimits, Evaluator};
    use oxc_ast::ast::Statement;
    let arena = oxc_allocator::Allocator::default();
    let parsed =
        oxc_parser::Parser::new(&arena, "function Page() {}", oxc_span::SourceType::tsx()).parse();
    let program = arena.alloc(parsed.program);
    let semantic = oxc_semantic::SemanticBuilder::new().build(program).semantic;
    let Statement::FunctionDeclaration(f) = &program.body[0] else {
        panic!("expected function");
    };
    let ctx = EvalContext::new(BuildClock::fixed(0.0), EvalLimits::default());
    let mut evaluator = Evaluator::for_page(&ctx, &semantic);
    let Value::Object(function) = evaluator.function_value(f) else {
        panic!("expected callable");
    };
    let weak = Rc::downgrade(&function.0);
    drop(function);
    assert!(weak.upgrade().is_some());
    drop(evaluator);
    assert!(weak.upgrade().is_none());
}
