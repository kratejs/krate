//! A pull parser for the JSON section of a frame. It is hand-written because
//! JavaScript sends lone surrogates, which general JSON parsers refuse.

use std::borrow::Cow;
use std::ops::Range;

use bytes::Bytes;

use super::{Date, Value, WireError};

/// Deepest nesting a frame may have.
pub const MAX_DEPTH: usize = 512;

pub struct Reader<'a> {
    src: &'a [u8],
    pos: usize,
    blobs: &'a [Bytes],
    max_depth: usize,
}

type Res<T> = Result<T, WireError>;

/// A reserved single key: a tag, or the escape that protects a user object.
enum Sole {
    Tag(u8),
    Escape,
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a [u8], blobs: &'a [Bytes]) -> Self {
        Self {
            src,
            pos: 0,
            blobs,
            max_depth: MAX_DEPTH,
        }
    }

    #[cfg(test)]
    pub fn with_max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    fn fail<T>(&self, message: impl std::fmt::Display) -> Res<T> {
        // The JSON section starts at offset 4 of its frame.
        Err(WireError::new(format!(
            "wire: decode at byte {}: {message}",
            self.pos + 4
        )))
    }

    fn peek(&mut self) -> u8 {
        while let Some(b' ' | b'\t' | b'\r' | b'\n') = self.src.get(self.pos) {
            self.pos += 1;
        }
        self.src.get(self.pos).copied().unwrap_or(0)
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == c && self.pos < self.src.len();
        if found {
            self.pos += 1;
        }
        found
    }

    fn expect(&mut self, c: u8, what: &str) -> Res<()> {
        if self.eat(c) {
            return Ok(());
        }
        self.fail(what)
    }

    /// Checks that nothing follows the value.
    pub fn finish(&mut self) -> Res<()> {
        self.peek();
        if self.pos < self.src.len() {
            return self.fail("trailing data after the value");
        }
        Ok(())
    }

    /// Visits the members of a plain object. `member` must consume the value.
    pub fn object(&mut self, mut member: impl FnMut(&mut Self, &str) -> Res<()>) -> Res<()> {
        self.expect(b'{', "expected an object")?;
        if self.eat(b'}') {
            return Ok(());
        }
        loop {
            let key = self.key()?;
            member(self, &key)?;
            if self.eat(b',') {
                continue;
            }
            return self.expect(b'}', "expected ',' or '}'");
        }
    }

    /// Visits the elements of a plain array. `element` must consume each one.
    pub fn array(&mut self, mut element: impl FnMut(&mut Self) -> Res<()>) -> Res<()> {
        self.expect(b'[', "expected an array")?;
        if self.eat(b']') {
            return Ok(());
        }
        loop {
            element(self)?;
            if self.eat(b',') {
                continue;
            }
            return self.expect(b']', "expected ',' or ']'");
        }
    }

    fn key(&mut self) -> Res<Cow<'a, str>> {
        if self.peek() != b'"' {
            return self.fail("expected an object key");
        }
        let key = self.raw_string()?;
        self.expect(b':', "expected ':' after key")?;
        Ok(key)
    }

    pub fn string(&mut self) -> Res<Cow<'a, str>> {
        if self.peek() != b'"' {
            return self.fail("expected a string");
        }
        self.raw_string()
    }

    pub fn int(&mut self) -> Res<i64> {
        self.peek();
        let start = self.pos;
        let token = self.number_token()?;
        token.parse().or_else(|_| {
            self.pos = start;
            self.fail(format_args!("{token:?} is not an int64"))
        })
    }

    pub fn bool(&mut self) -> Res<bool> {
        match self.peek() {
            b't' if self.literal("true") => Ok(true),
            b'f' if self.literal("false") => Ok(false),
            _ => self.fail("expected a boolean"),
        }
    }

    /// Checks and consumes the next value and returns where its text is.
    pub fn skip(&mut self) -> Res<Range<usize>> {
        self.peek();
        let start = self.pos;
        self.skip_value(0)?;
        Ok(start..self.pos)
    }

    pub fn value(&mut self) -> Res<Value> {
        self.value_at(0)
    }

    fn deeper(&self, depth: usize) -> Res<()> {
        if depth >= self.max_depth {
            return self.fail(format_args!("nesting deeper than {}", self.max_depth));
        }
        Ok(())
    }

    fn value_at(&mut self, depth: usize) -> Res<Value> {
        self.deeper(depth)?;
        match self.peek() {
            b'"' => Ok(Value::String(self.raw_string()?.into_owned())),
            b'[' => self.list(depth).map(Value::Array),
            b'{' => match self.sole_key() {
                Some((Sole::Escape, at)) => {
                    self.pos = at;
                    if self.peek() != b'{' {
                        return self.fail("an escaped tag must wrap an object");
                    }
                    let members = self.members(depth + 1)?;
                    self.expect(b'}', "expected '}' closing the tagged object")?;
                    Ok(Value::Object(members))
                }
                Some((Sole::Tag(tag), at)) => {
                    self.pos = at;
                    let value = self.tagged(tag, depth + 1)?;
                    self.expect(b'}', "unexpected extra members in tagged value")?;
                    Ok(value)
                }
                None => self.members(depth).map(Value::Object),
            },
            b't' if self.literal("true") => Ok(Value::Bool(true)),
            b'f' if self.literal("false") => Ok(Value::Bool(false)),
            b'n' if self.literal("null") => Ok(Value::Null),
            b'-' | b'0'..=b'9' => {
                let token = self.number_token()?;
                if token != "-0" {
                    if let Ok(i) = token.parse() {
                        return Ok(Value::Int(i));
                    }
                    if let Ok(u) = token.parse() {
                        return Ok(Value::UInt(u));
                    }
                }
                match token.parse::<f64>() {
                    Ok(f) if f.is_finite() => Ok(Value::Float(f)),
                    _ => self.fail(format_args!("{token:?} is not a float64")),
                }
            }
            _ => self.fail("unexpected input"),
        }
    }

    fn members(&mut self, depth: usize) -> Res<Vec<(String, Value)>> {
        let mut out = Vec::new();
        self.object(|r, key| {
            let value = r.value_at(depth + 1)?;
            out.push((key.to_owned(), value));
            Ok(())
        })?;
        Ok(out)
    }

    fn list(&mut self, depth: usize) -> Res<Vec<Value>> {
        let mut out = Vec::new();
        self.array(|r| {
            out.push(r.value_at(depth + 1)?);
            Ok(())
        })?;
        Ok(out)
    }

    fn tagged(&mut self, tag: u8, depth: usize) -> Res<Value> {
        match tag {
            b'b' => {
                self.peek();
                let token = self.number_token()?;
                let blob = token.parse().ok().and_then(|i: usize| self.blobs.get(i));
                match blob {
                    Some(b) => Ok(Value::Bytes(b.clone())),
                    None => self.fail(format_args!(
                        "blob index {token} out of range ({} blobs)",
                        self.blobs.len()
                    )),
                }
            }
            b'd' => {
                let text = self.string()?;
                match Date::parse(&text) {
                    Some(d) => Ok(Value::Date(d)),
                    None => self.fail(format_args!("bad time {text:?}")),
                }
            }
            b's' => {
                self.deeper(depth)?;
                self.list(depth).map(Value::Set)
            }
            _ => {
                self.deeper(depth)?;
                let mut out = Vec::new();
                self.array(|r| {
                    r.expect(b'[', "expected a [key, value] pair")?;
                    let key = r.value_at(depth + 2)?;
                    r.expect(b',', "expected ',' after $m key")?;
                    let value = r.value_at(depth + 2)?;
                    r.expect(b']', "$m pair must hold exactly a key and a value")?;
                    out.push((key, value));
                    Ok(())
                })?;
                Ok(Value::Map(out))
            }
        }
    }

    /// Looks ahead in the object at the current position. When its only
    /// member has a reserved key, returns that key and where its value starts.
    fn sole_key(&mut self) -> Option<(Sole, usize)> {
        let start = self.pos;
        let found = self.look_for_sole_key();
        self.pos = start;
        found
    }

    fn look_for_sole_key(&mut self) -> Option<(Sole, usize)> {
        self.pos += 1;
        if self.peek() != b'"' || !matches!(self.src.get(self.pos + 1), Some(b'$' | b'\\')) {
            return None;
        }
        let key = self.raw_string().ok()?;
        let sole = match key.as_bytes() {
            [b'$', t @ (b'b' | b'd' | b'm' | b's')] => Sole::Tag(*t),
            [b'$', b'b' | b'd' | b'm' | b's', b'$'] => Sole::Escape,
            _ => return None,
        };
        if !self.eat(b':') {
            return None;
        }
        self.peek();
        let at = self.pos;
        self.skip_value(0).ok()?;
        (self.peek() == b'}').then_some((sole, at))
    }

    fn literal(&mut self, text: &str) -> bool {
        let end = self.pos + text.len();
        let found = self.src.get(self.pos..end) == Some(text.as_bytes())
            && !self.src.get(end).is_some_and(u8::is_ascii_alphanumeric);
        if found {
            self.pos = end;
        }
        found
    }

    fn digits(&self, mut i: usize) -> Option<usize> {
        let start = i;
        while self.src.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        (i > start).then_some(i)
    }

    fn number_end(&self) -> Option<usize> {
        let mut i = self.pos;
        if self.src.get(i) == Some(&b'-') {
            i += 1;
        }
        i = if self.src.get(i) == Some(&b'0') {
            i + 1
        } else {
            self.digits(i)?
        };
        if self.src.get(i) == Some(&b'.') {
            i = self.digits(i + 1)?;
        }
        if let Some(b'e' | b'E') = self.src.get(i) {
            i += 1;
            if let Some(b'+' | b'-') = self.src.get(i) {
                i += 1;
            }
            i = self.digits(i)?;
        }
        Some(i)
    }

    fn number_token(&mut self) -> Res<&'a str> {
        let Some(end) = self.number_end() else {
            return self.fail("expected a number");
        };
        let token = std::str::from_utf8(&self.src[self.pos..end]).unwrap_or_default();
        self.pos = end;
        Ok(token)
    }

    /// Parses the string whose opening quote is at the current position.
    fn raw_string(&mut self) -> Res<Cow<'a, str>> {
        let start = self.pos + 1;
        let mut i = start;
        loop {
            match self.src.get(i) {
                Some(b'"') => {
                    self.pos = i + 1;
                    return Ok(String::from_utf8_lossy(&self.src[start..i]));
                }
                Some(b'\\') => return self.escaped_string(start, i),
                Some(0..0x20) => {
                    self.pos = i;
                    return self.fail("control character in string");
                }
                Some(_) => i += 1,
                None => {
                    self.pos = self.src.len();
                    return self.fail("unterminated string");
                }
            }
        }
    }

    fn escaped_string(&mut self, start: usize, mut i: usize) -> Res<Cow<'a, str>> {
        let mut out = self.src[start..i].to_vec();
        while let Some(&c) = self.src.get(i) {
            match c {
                b'"' => {
                    self.pos = i + 1;
                    let text = String::from_utf8(out)
                        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                    return Ok(Cow::Owned(text));
                }
                0..0x20 => {
                    self.pos = i;
                    return self.fail("control character in string");
                }
                b'\\' => {
                    let Some(&e) = self.src.get(i + 1) else { break };
                    i += 2;
                    match e {
                        b'"' | b'\\' | b'/' => out.push(e),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let Some(hi) = self.hex4(i) else {
                                self.pos = i;
                                return self.fail("bad \\u escape");
                            };
                            i += 4;
                            let mut decoded = char::from_u32(hi);
                            if let (0xD800..0xDC00, Some(b"\\u")) = (hi, self.src.get(i..i + 2))
                                && let Some(lo @ 0xDC00..0xE000) = self.hex4(i + 2)
                            {
                                decoded =
                                    char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00));
                                i += 6;
                            }
                            // A lone surrogate has no UTF-8 form.
                            let ch = decoded.unwrap_or(char::REPLACEMENT_CHARACTER);
                            out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        other => {
                            self.pos = i - 1;
                            return self.fail(format_args!("bad escape \\{}", other as char));
                        }
                    }
                }
                _ => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        self.pos = self.src.len();
        self.fail("unterminated string")
    }

    fn hex4(&self, at: usize) -> Option<u32> {
        self.src
            .get(at..at + 4)?
            .iter()
            .try_fold(0, |n, c| (*c as char).to_digit(16).map(|d| n << 4 | d))
    }

    fn skip_value(&mut self, depth: usize) -> Res<()> {
        self.deeper(depth)?;
        match self.peek() {
            b'"' => self.raw_string().map(drop),
            b'{' => self.object(|r, _| r.skip_value(depth + 1)),
            b'[' => self.array(|r| r.skip_value(depth + 1)),
            b't' if self.literal("true") => Ok(()),
            b'f' if self.literal("false") => Ok(()),
            b'n' if self.literal("null") => Ok(()),
            b'-' | b'0'..=b'9' => self.number_token().map(drop),
            _ => self.fail("unexpected input"),
        }
    }
}
