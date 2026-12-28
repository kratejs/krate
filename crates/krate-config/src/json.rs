//! A JSON value and codec that behave like Go's encoding/json: the scanner's
//! syntax errors and offsets, string unquoting, number literals kept as
//! written, and MarshalIndent output with HTML-safe escaping.

use std::collections::BTreeMap;
use std::fmt;

/// A parsed JSON value. Objects keep their keys in document order (duplicates
/// included) and numbers keep their literal text, as Go's decoder sees them.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// The kind word Go's UnmarshalTypeError uses for a value.
    pub fn kind_word(&self) -> &'static str {
        match self {
            Json::Null => "null",
            Json::Bool(_) => "bool",
            Json::Number(_) => "number",
            Json::String(_) => "string",
            Json::Array(_) => "array",
            Json::Object(_) => "object",
        }
    }

    /// Looks up a key the way a Go map decoded from this object would (the
    /// last duplicate wins).
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(pairs) => pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }

    /// An object built from sorted map entries.
    pub fn sorted_object<I: IntoIterator<Item = (String, Json)>>(items: I) -> Json {
        let map: BTreeMap<String, Json> = items.into_iter().collect();
        Json::Object(map.into_iter().collect())
    }

    /// Go's float64 formatting of a number.
    pub fn float(f: f64) -> Json {
        Json::Number(format_float(f))
    }

    pub fn int(n: i64) -> Json {
        Json::Number(n.to_string())
    }

    /// The value after a round trip through Go's `any`: objects become maps
    /// (last duplicate wins, keys sorted) and numbers float64. Fails like Go
    /// when a number does not fit a float64.
    pub fn go_any_roundtrip(&self) -> Result<Json, String> {
        Ok(match self {
            Json::Number(s) => Json::float(parse_go_float(s).ok_or_else(|| {
                format!("json: cannot unmarshal number {s} into Go value of type float64")
            })?),
            Json::Array(items) => Json::Array(
                items
                    .iter()
                    .map(Json::go_any_roundtrip)
                    .collect::<Result<_, _>>()?,
            ),
            Json::Object(pairs) => {
                let mut map = BTreeMap::new();
                for (k, v) in pairs {
                    map.insert(k.clone(), v.go_any_roundtrip()?);
                }
                Json::Object(map.into_iter().collect())
            }
            other => other.clone(),
        })
    }
}

/// Go's strconv.ParseFloat(s, 64) for a JSON number literal: None on overflow.
pub fn parse_go_float(s: &str) -> Option<f64> {
    let f: f64 = s.parse().ok()?;
    if f.is_infinite() { None } else { Some(f) }
}

/// A Go json.SyntaxError.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub msg: String,
    /// Bytes read when the error occurred, including the offending byte.
    pub offset: usize,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for SyntaxError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    BeginValueOrEmpty,
    BeginValue,
    BeginStringOrEmpty,
    BeginString,
    EndValue,
    EndTop,
    InString,
    InStringEsc,
    InStringEscU(u8),
    Neg,
    One,
    Zero,
    Dot,
    Dot0,
    E,
    ESign,
    E0,
    Lit(&'static [u8], u8, &'static str),
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Parse {
    ObjectKey,
    ObjectValue,
    ArrayValue,
}

// Validation is iterative. Bound recursive decode, serialization and drop.
const MAX_NESTING_DEPTH: usize = 256;

/// A port of Go's JSON scanner state machine, used only for validation.
struct Scanner {
    step: Step,
    parse: Vec<Parse>,
    end_top: bool,
    err: Option<SyntaxError>,
    bytes: usize,
}

fn is_space(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\r' || c == b'\n'
}

/// Go's quoteChar.
fn quote_char(c: u8) -> String {
    match c {
        b'\'' => "'\\''".to_string(),
        b'"' => "'\"'".to_string(),
        _ => {
            let q = go_quote(&String::from_utf8_lossy(&[c]));
            let q = if c >= 0x80 {
                // strconv.Quote of an invalid single byte gives "\x80".
                format!("\"\\x{c:02x}\"")
            } else {
                q
            };
            format!("'{}'", &q[1..q.len() - 1])
        }
    }
}

impl Scanner {
    fn new() -> Self {
        Scanner {
            step: Step::BeginValue,
            parse: Vec::new(),
            end_top: false,
            err: None,
            bytes: 0,
        }
    }

    fn error(&mut self, c: u8, context: &str) -> bool {
        self.step = Step::Error;
        self.err = Some(SyntaxError {
            msg: format!("invalid character {} {}", quote_char(c), context),
            offset: self.bytes,
        });
        false
    }

    fn push(&mut self, c: u8, p: Parse) -> bool {
        self.parse.push(p);
        if self.parse.len() <= MAX_NESTING_DEPTH {
            return true;
        }
        self.error(c, "exceeded max depth (256)")
    }

    fn pop(&mut self) {
        self.parse.pop();
        if self.parse.is_empty() {
            self.step = Step::EndTop;
            self.end_top = true;
        } else {
            self.step = Step::EndValue;
        }
    }

    /// Feeds one byte; false on error.
    fn feed(&mut self, c: u8) -> bool {
        match self.step {
            Step::Error => false,
            Step::BeginValueOrEmpty => {
                if is_space(c) {
                    return true;
                }
                if c == b']' {
                    return self.end_value(c);
                }
                self.begin_value(c)
            }
            Step::BeginValue => self.begin_value(c),
            Step::BeginStringOrEmpty => {
                if is_space(c) {
                    return true;
                }
                if c == b'}' {
                    let n = self.parse.len();
                    self.parse[n - 1] = Parse::ObjectValue;
                    return self.end_value(c);
                }
                self.begin_string(c)
            }
            Step::BeginString => self.begin_string(c),
            Step::EndValue => self.end_value(c),
            Step::EndTop => {
                if !is_space(c) {
                    self.error(c, "after top-level value");
                    return false;
                }
                true
            }
            Step::InString => {
                if c == b'"' {
                    self.step = Step::EndValue;
                    return true;
                }
                if c == b'\\' {
                    self.step = Step::InStringEsc;
                    return true;
                }
                if c < 0x20 {
                    return self.error(c, "in string literal");
                }
                true
            }
            Step::InStringEsc => match c {
                b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => {
                    self.step = Step::InString;
                    true
                }
                b'u' => {
                    self.step = Step::InStringEscU(0);
                    true
                }
                _ => self.error(c, "in string escape code"),
            },
            Step::InStringEscU(n) => {
                if c.is_ascii_hexdigit() {
                    self.step = if n == 3 {
                        Step::InString
                    } else {
                        Step::InStringEscU(n + 1)
                    };
                    return true;
                }
                self.error(c, "in \\u hexadecimal character escape")
            }
            Step::Neg => {
                if c == b'0' {
                    self.step = Step::Zero;
                    return true;
                }
                if (b'1'..=b'9').contains(&c) {
                    self.step = Step::One;
                    return true;
                }
                self.error(c, "in numeric literal")
            }
            Step::One => {
                if c.is_ascii_digit() {
                    return true;
                }
                self.zero(c)
            }
            Step::Zero => self.zero(c),
            Step::Dot => {
                if c.is_ascii_digit() {
                    self.step = Step::Dot0;
                    return true;
                }
                self.error(c, "after decimal point in numeric literal")
            }
            Step::Dot0 => {
                if c.is_ascii_digit() {
                    return true;
                }
                if c == b'e' || c == b'E' {
                    self.step = Step::E;
                    return true;
                }
                self.end_value(c)
            }
            Step::E => {
                if c == b'+' || c == b'-' {
                    self.step = Step::ESign;
                    return true;
                }
                self.e_sign(c)
            }
            Step::ESign => self.e_sign(c),
            Step::E0 => {
                if c.is_ascii_digit() {
                    return true;
                }
                self.end_value(c)
            }
            Step::Lit(rest, i, name) => {
                let want = rest[i as usize];
                if c == want {
                    self.step = if (i as usize) + 1 == rest.len() {
                        Step::EndValue
                    } else {
                        Step::Lit(rest, i + 1, name)
                    };
                    return true;
                }
                let ctx = format!("in literal {name} (expecting '{}')", want as char);
                self.error(c, &ctx)
            }
        }
    }

    fn zero(&mut self, c: u8) -> bool {
        if c == b'.' {
            self.step = Step::Dot;
            return true;
        }
        if c == b'e' || c == b'E' {
            self.step = Step::E;
            return true;
        }
        self.end_value(c)
    }

    fn e_sign(&mut self, c: u8) -> bool {
        if c.is_ascii_digit() {
            self.step = Step::E0;
            return true;
        }
        self.error(c, "in exponent of numeric literal")
    }

    fn begin_value(&mut self, c: u8) -> bool {
        if is_space(c) {
            return true;
        }
        match c {
            b'{' => {
                self.step = Step::BeginStringOrEmpty;
                self.push(c, Parse::ObjectKey)
            }
            b'[' => {
                self.step = Step::BeginValueOrEmpty;
                self.push(c, Parse::ArrayValue)
            }
            b'"' => {
                self.step = Step::InString;
                true
            }
            b'-' => {
                self.step = Step::Neg;
                true
            }
            b'0' => {
                self.step = Step::Zero;
                true
            }
            b't' => {
                self.step = Step::Lit(b"rue", 0, "true");
                true
            }
            b'f' => {
                self.step = Step::Lit(b"alse", 0, "false");
                true
            }
            b'n' => {
                self.step = Step::Lit(b"ull", 0, "null");
                true
            }
            b'1'..=b'9' => {
                self.step = Step::One;
                true
            }
            _ => self.error(c, "looking for beginning of value"),
        }
    }

    fn begin_string(&mut self, c: u8) -> bool {
        if is_space(c) {
            return true;
        }
        if c == b'"' {
            self.step = Step::InString;
            return true;
        }
        self.error(c, "looking for beginning of object key string")
    }

    fn end_value(&mut self, c: u8) -> bool {
        let n = self.parse.len();
        if n == 0 {
            self.step = Step::EndTop;
            self.end_top = true;
            if !is_space(c) {
                self.error(c, "after top-level value");
                return false;
            }
            return true;
        }
        if is_space(c) {
            self.step = Step::EndValue;
            return true;
        }
        match self.parse[n - 1] {
            Parse::ObjectKey => {
                if c == b':' {
                    self.parse[n - 1] = Parse::ObjectValue;
                    self.step = Step::BeginValue;
                    return true;
                }
                self.error(c, "after object key")
            }
            Parse::ObjectValue => {
                if c == b',' {
                    self.parse[n - 1] = Parse::ObjectKey;
                    self.step = Step::BeginString;
                    return true;
                }
                if c == b'}' {
                    self.pop();
                    return true;
                }
                self.error(c, "after object key:value pair")
            }
            Parse::ArrayValue => {
                if c == b',' {
                    self.step = Step::BeginValue;
                    return true;
                }
                if c == b']' {
                    self.pop();
                    return true;
                }
                self.error(c, "after array element")
            }
        }
    }

    fn eof(&mut self) -> bool {
        if self.err.is_some() {
            return false;
        }
        if self.end_top {
            return true;
        }
        self.feed(b' ');
        if self.end_top {
            return true;
        }
        if self.err.is_none() {
            self.err = Some(SyntaxError {
                msg: "unexpected end of JSON input".into(),
                offset: self.bytes,
            });
        }
        false
    }
}

/// Go's checkValid: the first syntax error in data, if any.
pub fn check_valid(data: &[u8]) -> Result<(), SyntaxError> {
    let mut s = Scanner::new();
    for &c in data {
        s.bytes += 1;
        if !s.feed(c) {
            return Err(s.err.take().expect("scanner error"));
        }
    }
    if !s.eof() {
        return Err(s.err.take().expect("scanner error"));
    }
    Ok(())
}

/// Parses JSON with Go's syntax rules and error messages.
pub fn parse(data: &[u8]) -> Result<Json, SyntaxError> {
    check_valid(data)?;
    let mut p = Parser { data, pos: 0 };
    Ok(p.value())
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.pos < self.data.len() && is_space(self.data[self.pos]) {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Json {
        self.ws();
        match self.data[self.pos] {
            b'{' => {
                self.pos += 1;
                let mut pairs = Vec::new();
                loop {
                    self.ws();
                    if self.data[self.pos] == b'}' {
                        self.pos += 1;
                        break;
                    }
                    let key = self.string();
                    self.ws();
                    self.pos += 1; // ':'
                    let v = self.value();
                    pairs.push((key, v));
                    self.ws();
                    if self.data[self.pos] == b',' {
                        self.pos += 1;
                    }
                }
                Json::Object(pairs)
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.ws();
                    if self.data[self.pos] == b']' {
                        self.pos += 1;
                        break;
                    }
                    items.push(self.value());
                    self.ws();
                    if self.data[self.pos] == b',' {
                        self.pos += 1;
                    }
                }
                Json::Array(items)
            }
            b'"' => Json::String(self.string()),
            b't' => {
                self.pos += 4;
                Json::Bool(true)
            }
            b'f' => {
                self.pos += 5;
                Json::Bool(false)
            }
            b'n' => {
                self.pos += 4;
                Json::Null
            }
            _ => {
                let start = self.pos;
                while self.pos < self.data.len()
                    && matches!(
                        self.data[self.pos],
                        b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'
                    )
                {
                    self.pos += 1;
                }
                Json::Number(String::from_utf8_lossy(&self.data[start..self.pos]).into_owned())
            }
        }
    }

    fn string(&mut self) -> String {
        let start = self.pos;
        self.pos += 1;
        while self.data[self.pos] != b'"' {
            if self.data[self.pos] == b'\\' {
                self.pos += 1;
            }
            self.pos += 1;
        }
        self.pos += 1;
        unquote(&self.data[start..self.pos])
    }
}

fn hex4(b: &[u8]) -> Option<u32> {
    if b.len() < 6 || b[0] != b'\\' || b[1] != b'u' {
        return None;
    }
    let s = std::str::from_utf8(&b[2..6]).ok()?;
    u32::from_str_radix(s, 16).ok()
}

/// Go's unquote of a validated string literal (quotes included).
fn unquote(lit: &[u8]) -> String {
    let s = &lit[1..lit.len() - 1];
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == b'\\' {
            match s[i + 1] {
                b'b' => out.push('\u{8}'),
                b'f' => out.push('\u{c}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let r = hex4(&s[i..]).unwrap_or(0xFFFD);
                    i += 6;
                    if (0xD800..0xE000).contains(&r) {
                        if let Some(r2) = hex4(&s[i..])
                            && (0xD800..0xDC00).contains(&r)
                            && (0xDC00..0xE000).contains(&r2)
                        {
                            let c = 0x10000 + ((r - 0xD800) << 10) + (r2 - 0xDC00);
                            out.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
                            i += 6;
                            continue;
                        }
                        out.push('\u{FFFD}');
                        continue;
                    }
                    out.push(char::from_u32(r).unwrap_or('\u{FFFD}'));
                    continue;
                }
                other => out.push(other as char),
            }
            i += 2;
            continue;
        }
        if c < 0x80 {
            out.push(c as char);
            i += 1;
            continue;
        }
        let (ch, size) = decode_rune(&s[i..]);
        out.push(ch);
        i += size;
    }
    out
}

/// Go's utf8.DecodeRune: U+FFFD with width 1 for an invalid sequence.
fn decode_rune(b: &[u8]) -> (char, usize) {
    let n = match b[0] {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return ('\u{FFFD}', 1),
    };
    if b.len() >= n
        && let Ok(s) = std::str::from_utf8(&b[..n])
        && let Some(c) = s.chars().next()
    {
        return (c, n);
    }
    ('\u{FFFD}', 1)
}

/// Go's encoding/json formatting of a float64 (ES6 number-to-string rules).
pub fn format_float(f: f64) -> String {
    let abs = f.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        let s = format!("{f:e}");
        let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let (sign, digits) = match exp.strip_prefix('-') {
            Some(d) => ('-', d),
            None => ('+', exp),
        };
        // strconv pads the exponent to two digits; encoding/json then strips
        // the pad of a negative single-digit exponent.
        let digits = if sign == '+' && digits.len() < 2 {
            format!("0{digits}")
        } else {
            digits.to_string()
        };
        return format!("{mant}e{sign}{digits}");
    }
    let s = format!("{f}");
    if s == "-0" { "-0".into() } else { s }
}

/// Go's strconv.FormatFloat(f, 'f', -1, 64).
pub fn format_float_f(f: f64) -> String {
    format!("{f}")
}

/// Go's %v of a float64 (strconv 'g' with the shortest digits).
pub fn format_float_g(f: f64) -> String {
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let e = format!("{f:e}");
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if !(-4..6).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{mant}e{sign}{:02}", exp.abs());
    }
    format!("{f}")
}

/// Go's strconv.Quote.
pub fn go_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{b}' => out.push_str("\\v"),
            c if is_go_printable(c) => out.push(c),
            c if (c as u32) < 0x80 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push('"');
    out
}

/// An approximation of Go's unicode.IsPrint for strconv.Quote: printable
/// ASCII, and non-ASCII characters outside the control, format, separator
/// and unassigned ranges that matter in config values.
fn is_go_printable(c: char) -> bool {
    let u = c as u32;
    if u < 0x80 {
        return (0x20..0x7f).contains(&u);
    }
    if (0x80..0xa0).contains(&u) || u == 0xad {
        return false;
    }
    if matches!(u, 0x2028 | 0x2029 | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0xfeff) {
        return false;
    }
    if (0xd800..0xe000).contains(&u) || (0xe000..0xf900).contains(&u) {
        return false;
    }
    if matches!(u, 0xfff9..=0xfffb | 0xfffe | 0xffff) {
        return false;
    }
    if u == 0x3000
        || (0x2000..=0x200a).contains(&u)
        || u == 0xa0
        || u == 0x1680
        || u == 0x202f
        || u == 0x205f
    {
        // Space separators other than U+0020 are not printable for Go.
        return false;
    }
    true
}

/// Writes s as a Go JSON string with HTML escaping.
pub fn write_string(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' | '>' | '&' => {
                let b = c as u8;
                out.push_str("\\u00");
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0xf) as usize] as char);
            }
            c if (c as u32) < 0x20 => {
                let b = c as u8;
                out.push_str("\\u00");
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0xf) as usize] as char);
            }
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Go's json.Marshal (compact) of a value.
pub fn marshal(v: &Json) -> String {
    let mut out = String::new();
    write_value(&mut out, v, None, 0);
    out
}

/// Go's json.MarshalIndent(v, "", "  ").
pub fn marshal_indent(v: &Json) -> String {
    let mut out = String::new();
    write_value(&mut out, v, Some("  "), 0);
    out
}

fn newline(out: &mut String, indent: &str, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str(indent);
    }
}

fn write_value(out: &mut String, v: &Json, indent: Option<&str>, depth: usize) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => out.push_str(n),
        Json::String(s) => write_string(out, s),
        Json::Array(items) => {
            out.push('[');
            if !items.is_empty() {
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(ind) = indent {
                        newline(out, ind, depth + 1);
                    }
                    write_value(out, item, indent, depth + 1);
                }
                if let Some(ind) = indent {
                    newline(out, ind, depth);
                }
            }
            out.push(']');
        }
        Json::Object(pairs) => {
            out.push('{');
            if !pairs.is_empty() {
                for (i, (k, item)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(ind) = indent {
                        newline(out, ind, depth + 1);
                    }
                    write_string(out, k);
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    write_value(out, item, indent, depth + 1);
                }
                if let Some(ind) = indent {
                    newline(out, ind, depth);
                }
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_like_go() {
        assert_eq!(format_float(1.0), "1");
        assert_eq!(format_float(0.5), "0.5");
        assert_eq!(format_float(1e21), "1e+21");
        assert_eq!(format_float(1.5e-7), "1.5e-7");
        assert_eq!(format_float(1e-10), "1e-10");
        assert_eq!(format_float(123456789.0), "123456789");
        assert_eq!(format_float(1e20), "100000000000000000000");
        assert_eq!(format_float(-0.0), "-0");
    }

    #[test]
    fn syntax_errors_like_go() {
        let e = check_valid(b"{\"a\": 1,}").unwrap_err();
        assert_eq!(
            e.msg,
            "invalid character '}' looking for beginning of object key string"
        );
        assert_eq!(e.offset, 9);
        let e = check_valid(b"{\"a\": 1").unwrap_err();
        assert_eq!(e.msg, "unexpected end of JSON input");
        let e = check_valid(b"{\"a\": tru}").unwrap_err();
        assert_eq!(
            e.msg,
            "invalid character '}' in literal true (expecting 'e')"
        );
        let e = check_valid(b"// x\n{}").unwrap_err();
        assert_eq!(
            e.msg,
            "invalid character '/' looking for beginning of value"
        );
        assert_eq!(e.offset, 1);
    }

    #[test]
    fn html_escaping() {
        let mut s = String::new();
        write_string(&mut s, "<a & b>\u{2028}\u{1}");
        assert_eq!(s, "\"\\u003ca \\u0026 b\\u003e\\u2028\\u0001\"");
    }

    #[test]
    fn indent_matches_go() {
        let v = parse(br#"{"a":[],"b":{},"c":[1,{"d":null}]}"#).unwrap();
        assert_eq!(
            marshal_indent(&v),
            "{\n  \"a\": [],\n  \"b\": {},\n  \"c\": [\n    1,\n    {\n      \"d\": null\n    }\n  ]\n}"
        );
    }

    #[test]
    fn surrogates() {
        let v = parse(br#""\ud83d\ude00 \ud800x""#).unwrap();
        assert_eq!(v, Json::String("\u{1F600} \u{FFFD}x".into()));
    }
}

#[test]
fn bounded_depth_on_worker_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            for (open, close) in [("[", "]"), (r#"{"k":"#, "}")] {
                for n in [MAX_NESTING_DEPTH, MAX_NESTING_DEPTH + 1, 10000] {
                    let input = format!("{}0{}", open.repeat(n), close.repeat(n));
                    let result = parse(input.as_bytes());
                    if n > MAX_NESTING_DEPTH {
                        assert!(result.unwrap_err().to_string().contains("max depth"));
                    } else {
                        let value = result.unwrap();
                        assert_eq!(marshal(&value), input);
                        drop(marshal_indent(&value));
                        drop(value);
                    }
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
