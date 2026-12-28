//! Text values (a query string, a form) read into the types a handler asks
//! for.

use std::collections::VecDeque;
use std::fmt;

use serde::de::value::{MapDeserializer, SeqDeserializer};
use serde::de::{self, DeserializeOwned, Deserializer, IntoDeserializer, Visitor};

pub(crate) fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_owned();
    }
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            )
        {
            out.push(h * 16 + l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The pairs of an `application/x-www-form-urlencoded` text.
pub(crate) fn pairs(s: &str) -> Vec<(String, String)> {
    let part = |s: &str| percent_decode(&s.replace('+', " "));
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (part(k), part(v))
        })
        .collect()
}

#[derive(Debug)]
pub(crate) struct ValueError(String);

impl fmt::Display for ValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ValueError {}

impl de::Error for ValueError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        ValueError(msg.to_string())
    }
}

/// Fields by name; a repeated name fills a list.
pub(crate) fn from_pairs<T: DeserializeOwned>(
    pairs: Vec<(String, String)>,
) -> Result<T, ValueError> {
    let mut fields: Vec<(String, Values)> = Vec::new();
    for (k, v) in pairs {
        match fields.iter_mut().find(|(name, _)| *name == k) {
            Some((_, values)) => values.all.push_back(v),
            None => {
                let values = Values {
                    name: k.clone(),
                    all: VecDeque::from([v]),
                };
                fields.push((k, values));
            }
        }
    }
    T::deserialize(MapDeserializer::new(fields.into_iter()))
}

struct Values {
    name: String,
    all: VecDeque<String>,
}

impl Values {
    fn one(mut self) -> String {
        self.all.pop_front().unwrap_or_default()
    }

    fn parse<T: std::str::FromStr<Err: fmt::Display>>(self) -> Result<T, ValueError> {
        let name = self.name.clone();
        self.one()
            .trim()
            .parse()
            .map_err(|e| ValueError(format!("{name}: {e}")))
    }
}

impl IntoDeserializer<'_, ValueError> for Values {
    type Deserializer = Values;
    fn into_deserializer(self) -> Values {
        self
    }
}

macro_rules! numbers {
    ($($method:ident $visit:ident $t:ty),* $(,)?) => {
        $(fn $method<V: Visitor<'de>>(self, v: V) -> Result<V::Value, ValueError> {
            v.$visit(self.parse::<$t>()?)
        })*
    };
}

impl<'de> Deserializer<'de> for Values {
    type Error = ValueError;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, ValueError> {
        v.visit_string(self.one())
    }

    numbers! {
        deserialize_i8 visit_i8 i8, deserialize_i16 visit_i16 i16,
        deserialize_i32 visit_i32 i32, deserialize_i64 visit_i64 i64,
        deserialize_i128 visit_i128 i128, deserialize_u8 visit_u8 u8,
        deserialize_u16 visit_u16 u16, deserialize_u32 visit_u32 u32,
        deserialize_u64 visit_u64 u64, deserialize_u128 visit_u128 u128,
        deserialize_f32 visit_f32 f32, deserialize_f64 visit_f64 f64,
    }

    /// Checkboxes send `on`.
    fn deserialize_bool<V: Visitor<'de>>(self, v: V) -> Result<V::Value, ValueError> {
        let name = self.name.clone();
        match self.one().trim() {
            "true" | "1" | "on" | "yes" => v.visit_bool(true),
            "false" | "0" | "off" | "no" | "" => v.visit_bool(false),
            other => Err(ValueError(format!("{name}: {other:?} is not a boolean"))),
        }
    }

    /// An empty value (a field left blank) is none.
    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, ValueError> {
        if self.all.iter().all(String::is_empty) {
            v.visit_none()
        } else {
            v.visit_some(self)
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, ValueError> {
        let name = self.name;
        v.visit_seq(SeqDeserializer::new(self.all.into_iter().map(|one| {
            Values {
                name: name.clone(),
                all: VecDeque::from([one]),
            }
        })))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, v: V) -> Result<V::Value, ValueError> {
        self.deserialize_seq(v)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        v: V,
    ) -> Result<V::Value, ValueError> {
        v.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        v: V,
    ) -> Result<V::Value, ValueError> {
        v.visit_enum(self.one().into_deserializer())
    }

    serde::forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct tuple_struct map
        struct identifier ignored_any
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "lowercase")]
    enum Sort {
        New,
        Old,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    struct Filter {
        q: String,
        page: Option<u32>,
        #[serde(default)]
        tag: Vec<String>,
        #[serde(default)]
        open: bool,
        sort: Option<Sort>,
        limit: Option<u8>,
    }

    #[test]
    fn a_query_string_fills_a_struct() {
        let f: Filter = from_pairs(pairs(
            "q=a+b%20%C3%A9&page=2&tag=x&tag=y&open=on&sort=old&limit=",
        ))
        .unwrap();
        assert_eq!(
            f,
            Filter {
                q: "a b \u{e9}".into(),
                page: Some(2),
                tag: vec!["x".into(), "y".into()],
                open: true,
                sort: Some(Sort::Old),
                limit: None,
            }
        );
        let e = from_pairs::<Filter>(pairs("q=1&page=two")).unwrap_err();
        assert!(e.to_string().starts_with("page: "), "{e}");
        let e = from_pairs::<Filter>(pairs("page=1")).unwrap_err();
        assert!(e.to_string().contains("missing field `q`"), "{e}");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz%41"), "%zzA");
    }
}
