//! Writing values as wire JSON, from serde types and from [`Value`].

use std::fmt::Write as _;

use bytes::Bytes;
use serde::ser::{self, Serialize};

use super::date::{DATE_TOKEN, Date};
use super::{MAX_BLOBS, Value, WireError};

impl ser::Error for WireError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        WireError::new(format!("wire: encode: {msg}"))
    }
}

type Parts = (String, Vec<Bytes>);

pub(super) fn to_parts<T: Serialize + ?Sized>(value: &T) -> Result<Parts, WireError> {
    let mut out = Writer::default();
    value.serialize(&mut out)?;
    Ok((out.json, out.blobs))
}

pub(super) fn value_to_parts(value: &Value) -> Result<Parts, WireError> {
    let mut out = Writer::default();
    out.value(value)?;
    Ok((out.json, out.blobs))
}

/// Appends `s` as a JSON string literal, escaped as Go's encoding/json does
/// without HTML escaping.
pub fn write_string(out: &mut String, s: &str) {
    out.push('"');
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let escape = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\u{8}' => "\\b",
            '\u{c}' => "\\f",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            '\u{2028}' => "\\u2028",
            '\u{2029}' => "\\u2029",
            '\0'..'\x20' => "",
            _ => continue,
        };
        out.push_str(&s[start..i]);
        if escape.is_empty() {
            let _ = write!(out, "\\u{:04x}", c as u32);
        } else {
            out.push_str(escape);
        }
        start = i + c.len_utf8();
    }
    out.push_str(&s[start..]);
    out.push('"');
}

/// The key that must wrap an object whose only key is `key`, if any.
fn wrap_key(key: &str) -> Option<&'static str> {
    Some(match key {
        "$b" | "$b$" => "$b$",
        "$d" | "$d$" => "$d$",
        "$m" | "$m$" => "$m$",
        "$s" | "$s$" => "$s$",
        _ => return None,
    })
}

/// Whether a sequence is a list of bytes, which is one binary value. The
/// element alone does not tell it for an empty list.
fn is_bytes<I>() -> bool {
    ["&alloc::vec::Vec<u8>", "&[u8]"].contains(&std::any::type_name::<I>())
}

#[derive(Default)]
struct Writer {
    json: String,
    blobs: Vec<Bytes>,
}

impl Writer {
    fn float(&mut self, f: f64) -> Result<(), WireError> {
        if !f.is_finite() {
            return Err(WireError::new(
                "wire: encode: NaN and infinities have no wire form",
            ));
        }
        let abs = f.abs();
        if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
            let text = format!("{f:e}");
            match text.split_once('e') {
                Some((digits, exp)) if !exp.starts_with('-') => {
                    let _ = write!(self.json, "{digits}e+{exp}");
                }
                _ => self.json.push_str(&text),
            }
        } else {
            let _ = write!(self.json, "{f}");
        }
        Ok(())
    }

    fn blob(&mut self, data: Bytes) -> Result<(), WireError> {
        if self.blobs.len() >= MAX_BLOBS {
            return Err(WireError::new(format!(
                "wire: encode: more than {MAX_BLOBS} blobs in one frame"
            )));
        }
        let _ = write!(self.json, "{{\"$b\":{}}}", self.blobs.len());
        self.blobs.push(data);
        Ok(())
    }

    /// Protects the object written since `start` when its only key could be
    /// read as a tag.
    fn close_object(&mut self, start: usize, len: usize, first: Option<&'static str>) {
        self.json.push('}');
        if let (1, Some(wrap)) = (len, first) {
            self.json.insert_str(start, &format!("{{\"{wrap}\":"));
            self.json.push('}');
        }
    }

    fn list(&mut self, items: &[Value]) -> Result<(), WireError> {
        self.json.push('[');
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.json.push(',');
            }
            self.value(item)?;
        }
        self.json.push(']');
        Ok(())
    }

    fn value(&mut self, v: &Value) -> Result<(), WireError> {
        match v {
            Value::Null => self.json.push_str("null"),
            Value::Bool(b) => self.json.push_str(if *b { "true" } else { "false" }),
            Value::Int(i) => {
                let _ = write!(self.json, "{i}");
            }
            Value::UInt(u) => {
                let _ = write!(self.json, "{u}");
            }
            Value::Float(f) => self.float(*f)?,
            Value::String(s) => write_string(&mut self.json, s),
            Value::Bytes(b) => self.blob(b.clone())?,
            Value::Date(d) => {
                if !d.encodable() {
                    return Err(WireError::new("wire: encode: year outside 0 to 9999"));
                }
                let _ = write!(self.json, "{{\"$d\":\"{d}\"}}");
            }
            Value::Array(a) => self.list(a)?,
            Value::Set(a) => {
                self.json.push_str("{\"$s\":");
                self.list(a)?;
                self.json.push('}');
            }
            Value::Map(entries) => {
                self.json.push_str("{\"$m\":[");
                for (i, (k, v)) in entries.iter().enumerate() {
                    self.json.push_str(if i > 0 { ",[" } else { "[" });
                    self.value(k)?;
                    self.json.push(',');
                    self.value(v)?;
                    self.json.push(']');
                }
                self.json.push_str("]}");
            }
            Value::Object(members) => {
                let start = self.json.len();
                self.json.push('{');
                for (i, (k, v)) in members.iter().enumerate() {
                    if i > 0 {
                        self.json.push(',');
                    }
                    write_string(&mut self.json, k);
                    self.json.push(':');
                    self.value(v)?;
                }
                let first = members.first().and_then(|(k, _)| wrap_key(k));
                self.close_object(start, members.len(), first);
            }
        }
        Ok(())
    }
}

/// A sequence, map or struct being written.
struct Compound<'a> {
    out: &'a mut Writer,
    start: usize,
    len: usize,
    first: Option<&'static str>,
    /// Closes the wrapper of an enum variant.
    variant: bool,
    /// It was a number, which has no end.
    number: bool,
    /// The seconds and nanoseconds of a time of the standard library, which
    /// is a date and not an object.
    time: Option<[u64; 2]>,
    is_time: bool,
}

/// How serde hands over a `SystemTime`: as a struct with this name and these
/// fields.
pub(super) const TIME: (&str, [&str; 2]) =
    ("SystemTime", ["secs_since_epoch", "nanos_since_epoch"]);

/// How `serde_json` hands over a number of its own when a crate of the program
/// turns on `arbitrary_precision`: as a struct with this field and its text.
const NUMBER: &str = "$serde_json::private::Number";

impl<'a> Compound<'a> {
    fn open(out: &'a mut Writer, bracket: char, variant: Option<&str>) -> Self {
        if let Some(name) = variant {
            out.json.push('{');
            write_string(&mut out.json, name);
            out.json.push(':');
        }
        let start = out.json.len();
        out.json.push(bracket);
        Self {
            out,
            start,
            len: 0,
            first: None,
            variant: variant.is_some(),
            number: false,
            time: None,
            is_time: false,
        }
    }

    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WireError> {
        if self.len > 0 {
            self.out.json.push(',');
        }
        self.len += 1;
        value.serialize(&mut *self.out)
    }

    fn key(&mut self, key: &str) {
        if self.len > 0 {
            self.out.json.push(',');
        } else {
            self.first = wrap_key(key);
        }
        self.len += 1;
        write_string(&mut self.out.json, key);
        self.out.json.push(':');
    }

    /// Writes a number in the place of the object that it came as.
    fn number<T: Serialize + ?Sized>(&mut self, text: &T) -> Result<(), WireError> {
        let (text, _) = to_parts(text)?;
        self.out.json.truncate(self.start);
        self.out.json.push_str(text.trim_matches('"'));
        self.number = true;
        Ok(())
    }

    /// Takes a field of a time.
    fn time<T: Serialize + ?Sized>(&mut self, at: usize, value: &T) -> Result<(), WireError> {
        let (text, _) = to_parts(value)?;
        let number = text.parse().map_err(ser::Error::custom)?;
        self.time.get_or_insert_default()[at] = number;
        Ok(())
    }

    fn end_list(self) {
        self.out.json.push(']');
        if self.variant {
            self.out.json.push('}');
        }
    }

    fn end_object(self) -> Result<(), WireError> {
        if self.number {
            return Ok(());
        }
        if let Some([seconds, nanos]) = self.time {
            self.out.json.truncate(self.start);
            let millis = seconds
                .saturating_mul(1000)
                .saturating_add(nanos / 1_000_000);
            let date = Date(i64::try_from(millis).unwrap_or(i64::MAX));
            return self.out.value(&Value::Date(date));
        }
        self.out.close_object(self.start, self.len, self.first);
        if self.variant {
            self.out.json.push('}');
        }
        Ok(())
    }
}

macro_rules! ints {
    ($($method:ident: $ty:ty),*) => {$(
        fn $method(self, v: $ty) -> Result<(), WireError> {
            let _ = write!(self.json, "{v}");
            Ok(())
        }
    )*};
}

impl<'a> ser::Serializer for &'a mut Writer {
    type Ok = ();
    type Error = WireError;
    type SerializeSeq = Compound<'a>;
    type SerializeTuple = Compound<'a>;
    type SerializeTupleStruct = Compound<'a>;
    type SerializeTupleVariant = Compound<'a>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = Compound<'a>;
    type SerializeStructVariant = Compound<'a>;

    ints!(serialize_i8: i8, serialize_i16: i16, serialize_i32: i32, serialize_i64: i64,
          serialize_u8: u8, serialize_u16: u16, serialize_u32: u32, serialize_u64: u64,
          serialize_i128: i128, serialize_u128: u128);

    fn collect_seq<I>(self, items: I) -> Result<(), WireError>
    where
        I: IntoIterator,
        I::Item: Serialize,
    {
        let bytes = is_bytes::<I>();
        let items = items.into_iter();
        if bytes {
            let all: Result<Vec<u8>, WireError> = items.map(|b| b.serialize(Byte)).collect();
            return self.blob(all?.into());
        }
        let mut out = Compound::open(self, '[', None);
        for item in items {
            out.element(&item)?;
        }
        out.end_list();
        Ok(())
    }

    fn serialize_bool(self, v: bool) -> Result<(), WireError> {
        self.json.push_str(if v { "true" } else { "false" });
        Ok(())
    }

    fn serialize_f32(self, v: f32) -> Result<(), WireError> {
        self.float(v.into())
    }

    fn serialize_f64(self, v: f64) -> Result<(), WireError> {
        self.float(v)
    }

    fn serialize_char(self, v: char) -> Result<(), WireError> {
        self.serialize_str(v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, v: &str) -> Result<(), WireError> {
        write_string(&mut self.json, v);
        Ok(())
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), WireError> {
        self.blob(Bytes::copy_from_slice(v))
    }

    fn serialize_none(self) -> Result<(), WireError> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), WireError> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), WireError> {
        self.json.push_str("null");
        Ok(())
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<(), WireError> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<(), WireError> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<(), WireError> {
        if name != DATE_TOKEN {
            return value.serialize(self);
        }
        self.json.push_str("{\"$d\":");
        value.serialize(&mut *self)?;
        self.json.push('}');
        Ok(())
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), WireError> {
        self.json.push('{');
        write_string(&mut self.json, variant);
        self.json.push(':');
        value.serialize(&mut *self)?;
        self.json.push('}');
        Ok(())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Compound<'a>, WireError> {
        Ok(Compound::open(self, '[', None))
    }

    fn serialize_tuple(self, _: usize) -> Result<Compound<'a>, WireError> {
        self.serialize_seq(None)
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Compound<'a>, WireError> {
        self.serialize_seq(None)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a>, WireError> {
        Ok(Compound::open(self, '[', Some(variant)))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Compound<'a>, WireError> {
        Ok(Compound::open(self, '{', None))
    }

    fn serialize_struct(
        self,
        name: &'static str,
        fields: usize,
    ) -> Result<Compound<'a>, WireError> {
        let mut out = Compound::open(self, '{', None);
        out.is_time = name == TIME.0 && fields == TIME.1.len();
        Ok(out)
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a>, WireError> {
        Ok(Compound::open(self, '{', Some(variant)))
    }
}

/// Reads one byte back out of a serializer that only knows it as a value.
struct Byte;

macro_rules! no_bytes {
    ($($method:ident($($arg:ty),*) -> $out:ty;)*) => {$(
        fn $method(self $(, _: $arg)*) -> Result<$out, WireError> {
            Err(WireError::new("wire: encode: not a byte"))
        }
    )*};
}

type Never = ser::Impossible<u8, WireError>;

impl ser::Serializer for Byte {
    type Ok = u8;
    type Error = WireError;
    type SerializeSeq = Never;
    type SerializeTuple = Never;
    type SerializeTupleStruct = Never;
    type SerializeTupleVariant = Never;
    type SerializeMap = Never;
    type SerializeStruct = Never;
    type SerializeStructVariant = Never;

    fn serialize_u8(self, v: u8) -> Result<u8, WireError> {
        Ok(v)
    }

    no_bytes! {
        serialize_bool(bool) -> u8;
        serialize_i8(i8) -> u8;
        serialize_i16(i16) -> u8;
        serialize_i32(i32) -> u8;
        serialize_i64(i64) -> u8;
        serialize_u16(u16) -> u8;
        serialize_u32(u32) -> u8;
        serialize_u64(u64) -> u8;
        serialize_f32(f32) -> u8;
        serialize_f64(f64) -> u8;
        serialize_char(char) -> u8;
        serialize_str(&str) -> u8;
        serialize_bytes(&[u8]) -> u8;
        serialize_none() -> u8;
        serialize_unit() -> u8;
        serialize_unit_struct(&'static str) -> u8;
        serialize_unit_variant(&'static str, u32, &'static str) -> u8;
        serialize_seq(Option<usize>) -> Never;
        serialize_tuple(usize) -> Never;
        serialize_tuple_struct(&'static str, usize) -> Never;
        serialize_tuple_variant(&'static str, u32, &'static str, usize) -> Never;
        serialize_map(Option<usize>) -> Never;
        serialize_struct(&'static str, usize) -> Never;
        serialize_struct_variant(&'static str, u32, &'static str, usize) -> Never;
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<u8, WireError> {
        value.serialize(self)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<u8, WireError> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<u8, WireError> {
        self.serialize_unit()
    }
}

macro_rules! lists {
    ($($trait:ident::$method:ident),*) => {$(
        impl ser::$trait for Compound<'_> {
            type Ok = ();
            type Error = WireError;
            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WireError> {
                self.element(value)
            }
            fn end(self) -> Result<(), WireError> {
                self.end_list();
                Ok(())
            }
        }
    )*};
}

lists!(
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field
);

macro_rules! structs {
    ($($trait:ident),*) => {$(
        impl ser::$trait for Compound<'_> {
            type Ok = ();
            type Error = WireError;
            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                key: &'static str,
                value: &T,
            ) -> Result<(), WireError> {
                if key == NUMBER {
                    return self.number(value);
                }
                if let Some(at) = TIME.1.iter().position(|f| self.is_time && *f == key) {
                    return self.time(at, value);
                }
                self.key(key);
                value.serialize(&mut *self.out)
            }
            fn end(self) -> Result<(), WireError> {
                self.end_object()
            }
        }
    )*};
}

structs!(SerializeStruct, SerializeStructVariant);

impl ser::SerializeMap for Compound<'_> {
    type Ok = ();
    type Error = WireError;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), WireError> {
        // Keys that are not strings (integer map keys) take their JSON text.
        let (text, _) = to_parts(key)?;
        match text.strip_prefix('"') {
            Some(_) => {
                let key = super::Reader::new(text.as_bytes(), &[])
                    .string()?
                    .into_owned();
                self.key(&key);
            }
            None => self.key(&text),
        }
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WireError> {
        value.serialize(&mut *self.out)
    }

    fn end(self) -> Result<(), WireError> {
        self.end_object()
    }
}
