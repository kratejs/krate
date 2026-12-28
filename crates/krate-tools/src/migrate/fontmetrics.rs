//! Google font metrics from the project's `next` package (Go's
//! fontmetrics.go) and the literal parser next/font options use (litParser
//! in fonts_local.go).

use std::cell::OnceCell;
use std::collections::BTreeMap;

use krate_config::json::Json;

use super::util::{fp, re};

const FONT_METRICS_FILE: &str = "node_modules/next/dist/server/capsize-font-metrics.json";

#[derive(Clone, Debug, Default)]
struct FontMetrics {
    category: String,
    ascent: f64,
    descent: f64,
    line_gap: f64,
    units_per_em: f64,
    x_width_avg: f64,
}

/// Font metrics read from the installed `next` package (never fetched).
#[derive(Debug, Default)]
pub(crate) struct FontMetricsSource {
    root: String,
    table: OnceCell<Option<Json>>,
}

impl FontMetricsSource {
    pub(crate) fn new(root: &str) -> Self {
        FontMetricsSource {
            root: root.to_string(),
            table: OnceCell::new(),
        }
    }

    fn load(&self) -> Option<&Json> {
        self.table
            .get_or_init(|| {
                let mut dir = self.root.clone();
                for _ in 0..5 {
                    if let Ok(data) = std::fs::read(fp::join(&[&dir, FONT_METRICS_FILE])) {
                        return krate_config::json::parse(&data)
                            .ok()
                            .filter(|v| matches!(v, Json::Object(_)));
                    }
                    let parent = fp::dir(&dir);
                    if parent == dir {
                        break;
                    }
                    dir = parent;
                }
                None
            })
            .as_ref()
    }

    fn get(&self, key: &str) -> Option<FontMetrics> {
        let raw = self.load()?.get(key)?;
        let num = |k: &str| -> Option<f64> {
            match raw.get(k) {
                None | Some(Json::Null) => Some(0.0),
                Some(Json::Number(n)) => n.parse().ok(),
                _ => None,
            }
        };
        let m = FontMetrics {
            category: match raw.get("category") {
                None | Some(Json::Null) => String::new(),
                Some(Json::String(s)) => s.clone(),
                _ => return None,
            },
            ascent: num("ascent")?,
            descent: num("descent")?,
            line_gap: num("lineGap")?,
            units_per_em: num("unitsPerEm")?,
            x_width_avg: num("xWidthAvg")?,
        };
        (m.units_per_em > 0.0).then_some(m)
    }

    /// The metric-adjusted fallback face of a Google font family, as
    /// next/font computes it.
    pub(crate) fn fallback_for(&self, family: &str) -> Option<FallbackFace> {
        let m = self.get(&font_metrics_key(family))?;
        if m.x_width_avg <= 0.0 {
            return None;
        }
        let (local, key) = if m.category == "serif" {
            ("Times New Roman", "timesNewRoman")
        } else {
            ("Arial", "arial")
        };
        let base = self.get(key)?;
        if base.x_width_avg <= 0.0 {
            return None;
        }
        let size_adjust = (m.x_width_avg / m.units_per_em) / (base.x_width_avg / base.units_per_em);
        let pct = |v: f64| format!("{:.2}", (v / (m.units_per_em * size_adjust) * 100.0).abs());
        Some(FallbackFace {
            name: format!("{family} Fallback"),
            local: local.into(),
            ascent: pct(m.ascent),
            descent: pct(m.descent),
            line_gap: pct(m.line_gap),
            size_adjust: format!("{:.2}", (size_adjust * 100.0).abs()),
        })
    }
}

re!(FONT_KEY_WORD, r"^\w|[A-Z]|\b\w");

/// next's formatName: first letter lower case, later words capitalised, no
/// spaces.
fn font_metrics_key(family: &str) -> String {
    let mut i = 0;
    let out = FONT_KEY_WORD.replace_all(family, |c: &regex::Captures| {
        i += 1;
        if i == 1 {
            c[0].to_lowercase()
        } else {
            c[0].to_uppercase()
        }
    });
    out.split_whitespace().collect()
}

/// A local() face that stands in for a web font until it loads.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FallbackFace {
    pub name: String,
    local: String,
    ascent: String,
    descent: String,
    line_gap: String,
    size_adjust: String,
}

impl FallbackFace {
    /// The @font-face rule, in the form next/font writes.
    pub(crate) fn css(&self) -> String {
        format!(
            "@font-face {{\n  font-family: {};\n  src: local({});\n  ascent-override: {}%;\n  descent-override: {}%;\n  line-gap-override: {}%;\n  size-adjust: {}%;\n}}\n",
            krate_config::json::go_quote(&self.name),
            krate_config::json::go_quote(&self.local),
            self.ascent,
            self.descent,
            self.line_gap,
            self.size_adjust
        )
    }
}

/// A JSON-like JS literal value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Lit {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Lit>),
    Obj(BTreeMap<String, Lit>),
}

/// Go's strconv.FormatFloat(x, 'f', -1, 64).
pub(crate) fn format_num(x: f64) -> String {
    krate_config::json::format_float_f(x)
}

/// Reads a JSON-like JS literal: strings, numbers, booleans, null, arrays
/// and objects, with comments and trailing commas.
pub(crate) struct LitParser<'s> {
    s: &'s str,
    i: usize,
}

fn word_byte(c: u8) -> bool {
    c == b'_' || c == b'$' || c.is_ascii_alphanumeric()
}

impl<'s> LitParser<'s> {
    pub(crate) fn new(s: &'s str) -> Self {
        LitParser { s, i: 0 }
    }

    fn b(&self) -> &[u8] {
        self.s.as_bytes()
    }

    fn skip(&mut self) {
        while self.i < self.s.len() {
            let rest = &self.s[self.i..];
            if matches!(self.b()[self.i], b' ' | b'\t' | b'\r' | b'\n') {
                self.i += 1;
            } else if rest.starts_with("//") {
                while self.i < self.s.len() && self.b()[self.i] != b'\n' {
                    self.i += 1;
                }
            } else if rest.starts_with("/*") {
                match self.s[self.i + 2..].find("*/") {
                    None => {
                        self.i = self.s.len();
                        return;
                    }
                    Some(end) => self.i += end + 4,
                }
            } else {
                return;
            }
        }
    }

    pub(crate) fn value(&mut self) -> Result<Lit, String> {
        self.skip();
        if self.i >= self.s.len() {
            return Err("unexpected end of options".into());
        }
        let c = self.b()[self.i];
        match c {
            b'"' | b'\'' | b'`' => return self.str().map(Lit::Str),
            b'[' => {
                self.i += 1;
                let mut arr = Vec::new();
                loop {
                    self.skip();
                    if self.i < self.s.len() && self.b()[self.i] == b']' {
                        self.i += 1;
                        return Ok(Lit::Arr(arr));
                    }
                    arr.push(self.value()?);
                    self.skip();
                    if self.i < self.s.len() && self.b()[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut obj = BTreeMap::new();
                loop {
                    self.skip();
                    if self.i < self.s.len() && self.b()[self.i] == b'}' {
                        self.i += 1;
                        return Ok(Lit::Obj(obj));
                    }
                    let key = self.key()?;
                    self.skip();
                    if self.i >= self.s.len() || self.b()[self.i] != b':' {
                        return Err(format!(
                            "option {} is not a plain key: value pair",
                            krate_config::json::go_quote(&key)
                        ));
                    }
                    self.i += 1;
                    let v = self.value().map_err(|e| {
                        format!(
                            "option {} is not a literal: {e}",
                            krate_config::json::go_quote(&key)
                        )
                    })?;
                    obj.insert(key, v);
                    self.skip();
                    if self.i < self.s.len() && self.b()[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b'-' | b'.' | b'0'..=b'9' => {
                let start = self.i;
                while self.i < self.s.len() && b"-+.eE0123456789".contains(&self.b()[self.i]) {
                    self.i += 1;
                }
                let text = &self.s[start..self.i];
                return text.parse::<f64>().map(Lit::Num).map_err(|_| {
                    format!(
                        "strconv.ParseFloat: parsing {}: invalid syntax",
                        krate_config::json::go_quote(text)
                    )
                });
            }
            _ => {}
        }
        let start = self.i;
        while self.i < self.s.len() && word_byte(self.b()[self.i]) {
            self.i += 1;
        }
        match &self.s[start..self.i] {
            "true" => Ok(Lit::Bool(true)),
            "false" => Ok(Lit::Bool(false)),
            "null" | "undefined" => Ok(Lit::Null),
            w => Err(format!(
                "{} is not a literal (an imported or computed value cannot be migrated)",
                krate_config::json::go_quote(w)
            )),
        }
    }

    fn key(&mut self) -> Result<String, String> {
        self.skip();
        if self.i < self.s.len() && matches!(self.b()[self.i], b'"' | b'\'') {
            return self.str();
        }
        let start = self.i;
        while self.i < self.s.len() && word_byte(self.b()[self.i]) {
            self.i += 1;
        }
        if start == self.i {
            return Err("unsupported option syntax (spread or computed key)".into());
        }
        Ok(self.s[start..self.i].to_string())
    }

    fn str(&mut self) -> Result<String, String> {
        let q = self.b()[self.i];
        self.i += 1;
        let start = self.i;
        while self.i < self.s.len() && self.b()[self.i] != q {
            if self.b()[self.i] == b'\\' {
                self.i += 1;
            }
            self.i += 1;
        }
        if self.i >= self.s.len() {
            return Err("unterminated string".into());
        }
        let raw = &self.s[start..self.i];
        self.i += 1;
        if q == b'`' && raw.contains("${") {
            return Err("template literal with ${} is not a literal".into());
        }
        Ok(krate_diag::escape::unescape_js_string(raw))
    }
}
