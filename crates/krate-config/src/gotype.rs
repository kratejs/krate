//! Go encoding/json semantics for the config types: decoding into existing
//! values with case-insensitive field names, type errors that keep going,
//! custom unmarshalers that stop the decode, and omitempty encoding.

use std::collections::BTreeMap;
use std::fmt;

use crate::json::{Json, parse_go_float};

/// The reflect.Kind of a Go type, as describeUnmarshalError reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Int,
    Float,
    Bool,
    String,
    Slice,
    Map,
    Struct,
    Interface,
}

/// A static description of a Go type: what the schema, the unknown-key walk
/// and error messages need from reflection.
#[derive(Clone, Copy)]
pub enum Ty {
    Str,
    Bool,
    Int,
    Float,
    Any,
    Map(fn() -> Ty),
    Slice(fn() -> Ty),
    Ptr(fn() -> Ty),
    Struct(&'static StructInfo),
}

impl Ty {
    /// The type behind any pointers.
    pub fn deref(self) -> Ty {
        let mut t = self;
        while let Ty::Ptr(inner) = t {
            t = inner();
        }
        t
    }
}

/// One field of a described struct.
pub struct FieldInfo {
    /// JSON name; None for `json:"-"` fields.
    pub name: Option<&'static str>,
    pub ty: fn() -> Ty,
}

/// A described struct: its Go name and fields in declaration order.
pub struct StructInfo {
    pub go_name: &'static str,
    pub fields: &'static [FieldInfo],
}

impl StructInfo {
    /// The JSON keys of the struct, or None when it has none.
    pub fn json_keys(&self) -> Vec<&'static str> {
        self.fields.iter().filter_map(|f| f.name).collect()
    }

    pub fn field(&self, name: &str) -> Option<&FieldInfo> {
        self.fields.iter().find(|f| f.name == Some(name))
    }
}

/// A Go json.UnmarshalTypeError.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeError {
    pub value: String,
    pub kind: Kind,
    pub go_type: String,
    pub strukt: String,
    pub field: String,
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.strukt.is_empty() || !self.field.is_empty() {
            write!(
                f,
                "json: cannot unmarshal {} into Go struct field {}.{} of type {}",
                self.value, self.strukt, self.field, self.go_type
            )
        } else {
            write!(
                f,
                "json: cannot unmarshal {} into Go value of type {}",
                self.value, self.go_type
            )
        }
    }
}

/// An error out of a Go json decode: a type error, a plain message, or a
/// message wrapping another error (fmt.Errorf with %w).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Type(TypeError),
    Msg(String),
    Wrap(String, Box<DecodeError>),
}

impl DecodeError {
    /// errors.As for *json.UnmarshalTypeError.
    pub fn as_type(&self) -> Option<&TypeError> {
        match self {
            DecodeError::Type(t) => Some(t),
            DecodeError::Msg(_) => None,
            DecodeError::Wrap(_, inner) => inner.as_type(),
        }
    }

    pub fn wrap(prefix: impl Into<String>, inner: DecodeError) -> DecodeError {
        DecodeError::Wrap(prefix.into(), Box::new(inner))
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Type(t) => t.fmt(f),
            DecodeError::Msg(m) => f.write_str(m),
            DecodeError::Wrap(p, inner) => write!(f, "{p}{inner}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// The state of one json.Unmarshal call.
#[derive(Default)]
pub struct Dec {
    stack: Vec<&'static str>,
    strukt: Option<&'static str>,
    saved: Option<DecodeError>,
}

impl Dec {
    pub fn new() -> Self {
        Self::default()
    }

    /// Go's addErrorContext.
    fn add_context(&self, err: DecodeError) -> DecodeError {
        if self.strukt.is_none() && self.stack.is_empty() {
            return err;
        }
        match err {
            DecodeError::Type(mut t) => {
                t.strukt = self.strukt.unwrap_or("").to_string();
                let mut parts: Vec<&str> = self.stack.clone();
                if !t.field.is_empty() {
                    parts.push(&t.field);
                }
                t.field = parts.join(".");
                DecodeError::Type(t)
            }
            other => other,
        }
    }

    /// Records a type error; decoding continues and the first one wins.
    pub fn type_error(&mut self, value: &str, ty: Ty, go_type: &str) {
        let kind = kind_of(ty);
        let err = DecodeError::Type(TypeError {
            value: value.to_string(),
            kind,
            go_type: go_type.to_string(),
            strukt: String::new(),
            field: String::new(),
        });
        if self.saved.is_none() {
            self.saved = Some(self.add_context(err));
        }
    }

    /// The error a custom unmarshaler returned, with the current context.
    pub fn fatal(&self, err: DecodeError) -> DecodeError {
        self.add_context(err)
    }

    /// Pushes a path element that is not a struct field of the decoded
    /// value (Go's embedded struct names).
    pub fn push_prefix(&mut self, name: &'static str) {
        self.stack.push(name);
    }

    pub fn pop_prefix(&mut self) {
        self.stack.pop();
    }

    /// Ends the decode: the saved error, if any.
    pub fn finish(self) -> Result<(), DecodeError> {
        match self.saved {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

fn kind_of(ty: Ty) -> Kind {
    match ty.deref() {
        Ty::Str => Kind::String,
        Ty::Bool => Kind::Bool,
        Ty::Int => Kind::Int,
        Ty::Float => Kind::Float,
        Ty::Any => Kind::Interface,
        Ty::Map(_) => Kind::Map,
        Ty::Slice(_) => Kind::Slice,
        Ty::Struct(_) => Kind::Struct,
        Ty::Ptr(_) => unreachable!(),
    }
}

/// Runs a nested json.Unmarshal (inside a custom UnmarshalJSON) and returns
/// its error, as Go's Unmarshal does.
pub fn unmarshal<T: GoType>(v: &Json, target: &mut T) -> Result<(), DecodeError> {
    let mut d = Dec::new();
    target.decode(v, &mut d)?;
    d.finish()
}

/// A Go type with encoding/json behaviour.
pub trait GoType {
    fn ty() -> Ty;
    /// The Go type name used in error text (reflect.Type.String()).
    fn go_type() -> String;
    /// Decodes v into self like Go decodes into an existing value. Err is
    /// a failure that stops the whole decode (a custom unmarshaler's error).
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError>;
    fn encode(&self) -> Json;
    /// Go's isEmptyValue for omitempty.
    fn is_empty(&self) -> bool;
}

impl GoType for String {
    fn ty() -> Ty {
        Ty::Str
    }
    fn go_type() -> String {
        "string".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::String(s) => *self = s.clone(),
            Json::Null => {}
            other => d.type_error(other.kind_word(), Self::ty(), &Self::go_type()),
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        Json::String(self.clone())
    }
    fn is_empty(&self) -> bool {
        self.is_empty()
    }
}

impl GoType for bool {
    fn ty() -> Ty {
        Ty::Bool
    }
    fn go_type() -> String {
        "bool".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Bool(b) => *self = *b,
            Json::Null => {}
            other => d.type_error(other.kind_word(), Self::ty(), &Self::go_type()),
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        Json::Bool(*self)
    }
    fn is_empty(&self) -> bool {
        !*self
    }
}

impl GoType for i64 {
    fn ty() -> Ty {
        Ty::Int
    }
    fn go_type() -> String {
        "int".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Number(n) => match n.parse::<i64>() {
                Ok(i) if !n.starts_with('+') => *self = i,
                _ => d.type_error(&format!("number {n}"), Self::ty(), &Self::go_type()),
            },
            Json::Null => {}
            other => d.type_error(other.kind_word(), Self::ty(), &Self::go_type()),
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        Json::int(*self)
    }
    fn is_empty(&self) -> bool {
        *self == 0
    }
}

impl GoType for f64 {
    fn ty() -> Ty {
        Ty::Float
    }
    fn go_type() -> String {
        "float64".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Number(n) => match parse_go_float(n) {
                Some(f) => *self = f,
                None => d.type_error(&format!("number {n}"), Self::ty(), &Self::go_type()),
            },
            Json::Null => {}
            other => d.type_error(other.kind_word(), Self::ty(), &Self::go_type()),
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        Json::float(*self)
    }
    fn is_empty(&self) -> bool {
        *self == 0.0
    }
}

/// A Go `any` (interface{}) value as encoding/json produces it.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Any {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Any>),
    Object(BTreeMap<String, Any>),
}

impl Any {
    /// The `any` value of a parsed JSON value; a number that overflows
    /// float64 is a type error, as in Go.
    pub fn from_json(v: &Json, d: &mut Dec) -> Any {
        match v {
            Json::Null => Any::Null,
            Json::Bool(b) => Any::Bool(*b),
            Json::Number(n) => match parse_go_float(n) {
                Some(f) => Any::Number(f),
                None => {
                    d.type_error(&format!("number {n}"), Ty::Float, "float64");
                    Any::Null
                }
            },
            Json::String(s) => Any::String(s.clone()),
            Json::Array(items) => Any::Array(items.iter().map(|i| Any::from_json(i, d)).collect()),
            Json::Object(pairs) => {
                let mut m = BTreeMap::new();
                for (k, v) in pairs {
                    let val = Any::from_json(v, d);
                    m.insert(k.clone(), val);
                }
                Any::Object(m)
            }
        }
    }

    /// The `any` value of JSON known to be in range (tests, literals).
    pub fn from_json_lossy(v: &Json) -> Any {
        let mut d = Dec::new();
        Any::from_json(v, &mut d)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Any::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, Any>> {
        match self {
            Any::Object(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<Any>> {
        match self {
            Any::Array(a) => Some(a),
            _ => None,
        }
    }

    /// Go's %T of the dynamic value.
    pub fn go_type_name(&self) -> &'static str {
        match self {
            Any::Null => "<nil>",
            Any::Bool(_) => "bool",
            Any::Number(_) => "float64",
            Any::String(_) => "string",
            Any::Array(_) => "[]interface {}",
            Any::Object(_) => "map[string]interface {}",
        }
    }
}

impl GoType for Any {
    fn ty() -> Ty {
        Ty::Any
    }
    fn go_type() -> String {
        "interface {}".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        *self = Any::from_json(v, d);
        Ok(())
    }
    fn encode(&self) -> Json {
        match self {
            Any::Null => Json::Null,
            Any::Bool(b) => Json::Bool(*b),
            Any::Number(f) => Json::float(*f),
            Any::String(s) => Json::String(s.clone()),
            Any::Array(a) => Json::Array(a.iter().map(GoType::encode).collect()),
            Any::Object(m) => {
                Json::Object(m.iter().map(|(k, v)| (k.clone(), v.encode())).collect())
            }
        }
    }
    fn is_empty(&self) -> bool {
        matches!(self, Any::Null)
    }
}

/// A Go pointer: None is nil.
impl<T: GoType + Default> GoType for Option<T> {
    fn ty() -> Ty {
        Ty::Ptr(T::ty)
    }
    fn go_type() -> String {
        format!("*{}", T::go_type())
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        if matches!(v, Json::Null) {
            *self = None;
            return Ok(());
        }
        self.get_or_insert_with(T::default).decode(v, d)
    }
    fn encode(&self) -> Json {
        match self {
            Some(v) => v.encode(),
            None => Json::Null,
        }
    }
    fn is_empty(&self) -> bool {
        self.is_none()
    }
}

/// A Go slice whose nil and empty states encode alike (omitempty fields).
impl<T: GoType + Default> GoType for Vec<T> {
    fn ty() -> Ty {
        Ty::Slice(T::ty)
    }
    fn go_type() -> String {
        format!("[]{}", T::go_type())
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Array(items) => {
                // Go decodes into the existing elements, then truncates.
                for (i, item) in items.iter().enumerate() {
                    if i >= self.len() {
                        self.push(T::default());
                    }
                    self[i].decode(item, d)?;
                }
                self.truncate(items.len());
            }
            Json::Null => self.clear(),
            other => d.type_error(other.kind_word(), Self::ty(), &Self::go_type()),
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        if self.is_empty() {
            return Json::Null;
        }
        Json::Array(self.iter().map(GoType::encode).collect())
    }
    fn is_empty(&self) -> bool {
        self.is_empty()
    }
}

/// A Go slice whose nil state matters: it encodes as null when nil and []
/// when empty.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NilVec<T>(pub Option<Vec<T>>);

impl<T> NilVec<T> {
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, Vec::len)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.as_deref().unwrap_or(&[]).iter()
    }
    pub fn as_slice(&self) -> &[T] {
        self.0.as_deref().unwrap_or(&[])
    }
    pub fn is_nil(&self) -> bool {
        self.0.is_none()
    }
}

impl<T: GoType + Default> GoType for NilVec<T> {
    fn ty() -> Ty {
        Ty::Slice(T::ty)
    }
    fn go_type() -> String {
        format!("[]{}", T::go_type())
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Array(items) => {
                let vec = self.0.get_or_insert_with(Vec::new);
                for (i, item) in items.iter().enumerate() {
                    if i >= vec.len() {
                        vec.push(T::default());
                    }
                    vec[i].decode(item, d)?;
                }
                vec.truncate(items.len());
            }
            Json::Null => self.0 = None,
            other => d.type_error(other.kind_word(), Self::ty(), &Self::go_type()),
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        match &self.0 {
            None => Json::Null,
            Some(v) => Json::Array(v.iter().map(GoType::encode).collect()),
        }
    }
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A Go map[string]T; None is a nil map.
#[derive(Debug, Clone, PartialEq)]
pub struct GoMap<T>(pub Option<BTreeMap<String, T>>);

impl<T> Default for GoMap<T> {
    fn default() -> Self {
        GoMap(None)
    }
}

impl<T> GoMap<T> {
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, BTreeMap::len)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn is_nil(&self) -> bool {
        self.0.is_none()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &T)> {
        self.0.iter().flat_map(|m| m.iter())
    }
    pub fn get(&self, k: &str) -> Option<&T> {
        self.0.as_ref().and_then(|m| m.get(k))
    }
    pub fn insert(&mut self, k: String, v: T) {
        self.0.get_or_insert_with(BTreeMap::new).insert(k, v);
    }
    pub fn from_map(m: BTreeMap<String, T>) -> Self {
        GoMap(Some(m))
    }
}

impl<T: GoType + Default> GoType for GoMap<T> {
    fn ty() -> Ty {
        Ty::Map(T::ty)
    }
    fn go_type() -> String {
        format!("map[string]{}", T::go_type())
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Object(pairs) => {
                let map = self.0.get_or_insert_with(BTreeMap::new);
                for (k, item) in pairs {
                    let mut elem = T::default();
                    elem.decode(item, d)?;
                    map.insert(k.clone(), elem);
                }
            }
            Json::Null => self.0 = None,
            other => d.type_error(other.kind_word(), Self::ty(), &Self::go_type()),
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        match &self.0 {
            None => Json::Null,
            Some(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), v.encode())).collect()),
        }
    }
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Decodes an object into a struct's fields with Go's matching rules: the
/// exact JSON name first, then a case-insensitive match. `set` decodes one
/// field by index.
pub fn decode_struct(
    info: &'static StructInfo,
    v: &Json,
    d: &mut Dec,
    ty: Ty,
    mut set: impl FnMut(usize, &Json, &mut Dec) -> Result<(), DecodeError>,
) -> Result<(), DecodeError> {
    let pairs = match v {
        Json::Object(pairs) => pairs,
        Json::Null => return Ok(()),
        other => {
            d.type_error(other.kind_word(), ty, info.go_name);
            return Ok(());
        }
    };
    for (key, val) in pairs {
        let idx = info
            .fields
            .iter()
            .position(|f| f.name == Some(key.as_str()))
            .or_else(|| {
                info.fields
                    .iter()
                    .position(|f| f.name.is_some_and(|n| fold_eq(n, key)))
            });
        let Some(idx) = idx else { continue };
        let name = info.fields[idx].name.unwrap_or("");
        let saved_len = d.stack.len();
        let saved_struct = d.strukt;
        d.strukt = Some(short_name(info.go_name));
        d.stack.push(name);
        set(idx, val, d)?;
        d.stack.truncate(saved_len);
        d.strukt = saved_struct;
    }
    Ok(())
}

/// The name part of a qualified Go type name ("config.Config" -> "Config").
fn short_name(go_name: &str) -> &str {
    go_name.rsplit('.').next().unwrap_or(go_name)
}

/// Go's foldName comparison: ASCII case-insensitive, plus the Unicode
/// special folds for 'k' (Kelvin sign) and 's' (long s).
fn fold_eq(a: &str, b: &str) -> bool {
    fn fold(s: &str) -> String {
        s.chars()
            .map(|c| match c {
                '\u{212A}' => 'k',
                '\u{17F}' => 's',
                c => c.to_lowercase().next().unwrap_or(c),
            })
            .collect()
    }
    fold(a) == fold(b)
}

/// Declares config structs with their Go JSON layout. Each field is
/// `name: Type => "json"` (or `=> "json", omitempty`), or `skip name: Type`
/// for `json:"-"` fields.
#[macro_export]
macro_rules! go_struct {
    (
        $(#[$meta:meta])*
        pub struct $name:ident as $goname:literal {
            $( $(#[$fmeta:meta])* $fvis:vis $field:ident : $fty:ty => $json:tt $(, $omit:ident)? ; )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Default)]
        pub struct $name {
            $( $(#[$fmeta])* $fvis $field: $fty, )*
        }

        impl $name {
            pub const INFO: $crate::gotype::StructInfo = $crate::gotype::StructInfo {
                go_name: $goname,
                fields: &[ $( $crate::gotype::FieldInfo {
                    name: $crate::go_struct!(@name $json),
                    ty: <$fty as $crate::gotype::GoType>::ty,
                }, )* ],
            };
            #[allow(dead_code)]
            pub(crate) fn decode_fields(
                &mut self,
                v: &$crate::json::Json,
                d: &mut $crate::gotype::Dec,
            ) -> Result<(), $crate::gotype::DecodeError> {
                static INFO: $crate::gotype::StructInfo = $name::INFO;
                $crate::gotype::decode_struct(
                    &INFO,
                    v,
                    d,
                    $crate::gotype::Ty::Struct(&INFO),
                    |idx, val, d| {
                        let mut i = 0usize;
                        $(
                            if idx == i {
                                return $crate::gotype::GoType::decode(&mut self.$field, val, d);
                            }
                            i += 1;
                        )*
                        let _ = (i, val, d);
                        Ok(())
                    },
                )
            }
            pub(crate) fn encode_fields(&self) -> $crate::json::Json {
                let mut out: Vec<(String, $crate::json::Json)> = Vec::new();
                $(
                    $crate::go_struct!(@enc out, self.$field, $json $(, $omit)?);
                )*
                $crate::json::Json::Object(out)
            }
        }
    };
    (@name -) => { None };
    (@name $json:literal) => { Some($json) };
    (@enc $out:ident, $val:expr, -) => {};
    (@enc $out:ident, $val:expr, $json:literal) => {
        $out.push(($json.to_string(), $crate::gotype::GoType::encode(&$val)));
    };
    (@enc $out:ident, $val:expr, $json:literal, omitempty) => {
        if !$crate::gotype::GoType::is_empty(&$val) {
            $out.push(($json.to_string(), $crate::gotype::GoType::encode(&$val)));
        }
    };
}

/// Implements GoType for a go_struct! type with the default struct decoding.
#[macro_export]
macro_rules! go_struct_impl {
    ($name:ident) => {
        impl $crate::gotype::GoType for $name {
            fn ty() -> $crate::gotype::Ty {
                static INFO: $crate::gotype::StructInfo = $name::INFO;
                $crate::gotype::Ty::Struct(&INFO)
            }
            fn go_type() -> String {
                $name::INFO.go_name.to_string()
            }
            fn decode(
                &mut self,
                v: &$crate::json::Json,
                d: &mut $crate::gotype::Dec,
            ) -> Result<(), $crate::gotype::DecodeError> {
                self.decode_fields(v, d)
            }
            fn encode(&self) -> $crate::json::Json {
                self.encode_fields()
            }
            fn is_empty(&self) -> bool {
                false
            }
        }
    };
}
