//! The checks of stylesheets. They read declarations and need no more of CSS
//! than its blocks.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::{FONT_SERVICE, Found, LAYER, NO_BACKDROP, NO_BLUR, blurs, pixels};
use crate::project::SourceFile;

pub const ONE_LAYER: &str =
    "set will-change only on the element that is about to animate, and remove it afterwards";

static ICON_FONT: LazyLock<Regex> = LazyLock::new(|| {
    let names = r"(?i)icon|symbol|awesome|material|glyph|emoji|codicon|feather|lucide|phosphor|remix|fontello|\bfa[- ]|ionicons";
    Regex::new(names).expect("a valid pattern")
});

static LENGTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(-?[0-9.]+)(px|rem|em)?").expect("a valid pattern"));

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Rule,
    FontFace,
    Keyframes,
    /// A step of an animation.
    Frame,
    /// Any other rule with an `@`.
    Group,
}

struct Block {
    kind: Kind,
    selector: String,
    line: usize,
    declared: HashMap<String, String>,
}

/// The text without comments. Every line stays where it is.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let end = rest[start + 2..].find("*/");
        let end = end.map_or(rest.len(), |n| start + 2 + n + 2);
        out.extend(rest[start..end].chars().filter(|c| *c == '\n'));
        out.push(' ');
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

pub fn check(f: &SourceFile, found: &mut Found) {
    let text = without_comments(&f.text);
    let mut reader = Reader {
        f,
        found,
        open: Vec::new(),
    };
    let (mut start, mut line, mut begun) = (0, 1, None);
    // A quote or a bracket may hold what looks like the end of a declaration.
    let (mut quote, mut brackets) = (None, 0u32);
    let mut bytes = text.bytes().enumerate();
    while let Some((at, b)) = bytes.next() {
        match b {
            b'\n' => line += 1,
            b' ' | b'\t' | b'\r' | b';' | b'}' => {}
            _ => {
                begun.get_or_insert(line);
            }
        }
        match (quote, b) {
            (Some(q), _) if b == q || b == b'\n' => quote = None,
            (Some(_), b'\\') => {
                if let Some((_, b'\n')) = bytes.next() {
                    line += 1;
                }
            }
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'(') => brackets += 1,
            (None, b')') => brackets = brackets.saturating_sub(1),
            (None, b';') if brackets > 0 => {}
            (None, b'{' | b';' | b'}') => {
                let part = text[start..at].trim();
                let from = begun.take().unwrap_or(line);
                if b == b'{' {
                    reader.enter(part, from);
                } else {
                    reader.declare(part, from);
                }
                if b == b'}' {
                    reader.leave();
                }
                (start, brackets) = (at + 1, 0);
            }
            _ => {}
        }
    }
}

struct Reader<'r> {
    f: &'r SourceFile,
    found: &'r mut Found,
    open: Vec<Block>,
}

/// Whether a list of selectors takes elements by their tags alone.
fn takes_many(selector: &str) -> bool {
    let mut parts = selector.split(',').map(str::trim);
    parts.any(|p| !p.is_empty() && !p.starts_with('@') && !p.contains(['.', '#', '[']))
}

/// The parts of a value between commas that are in no bracket.
fn parts(value: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0i32;
    value.split(move |c| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        c == ',' && depth == 0
    })
}

impl Reader<'_> {
    fn warn(&mut self, line: usize, message: String, hint: &str) {
        let warning = self.f.at_line(line, LAYER, message, hint);
        self.found.warnings.push(warning);
    }

    fn enter(&mut self, prelude: &str, line: usize) {
        let name = prelude.to_ascii_lowercase();
        let kind = if name.starts_with("@font-face") {
            Kind::FontFace
        } else if name.starts_with("@keyframes") || name.starts_with("@-webkit-keyframes") {
            Kind::Keyframes
        } else if self.open.last().is_some_and(|b| b.kind == Kind::Keyframes) {
            Kind::Frame
        } else if name.starts_with('@') {
            Kind::Group
        } else {
            Kind::Rule
        };
        self.open.push(Block {
            kind,
            selector: prelude.to_owned(),
            line,
            declared: HashMap::new(),
        });
    }

    fn leave(&mut self) {
        let Some(block) = self.open.pop() else {
            return;
        };
        if block.kind != Kind::FontFace {
            return;
        }
        let get = |name| block.declared.get(name).map_or("", |v| &**v);
        let family = get("font-family").trim_matches(['"', '\'']);
        let sent = get("src").to_ascii_lowercase().contains("url(");
        if sent && !family.is_empty() && !ICON_FONT.is_match(family) {
            let what = format!("the font \"{family}\"");
            self.found
                .font(self.f, block.line, &what, family.to_owned());
        }
    }

    fn declare(&mut self, text: &str, line: usize) {
        let Some(block) = self.open.last_mut() else {
            if text.starts_with("@import") && FONT_SERVICE.is_match(text) {
                let key = format!("{}:{line}", self.f.rel);
                self.found.font(self.f, line, "a font service", key);
            }
            return;
        };
        let Some((name, value)) = text.split_once(':') else {
            return;
        };
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
        let twice =
            name == "-webkit-backdrop-filter" && block.declared.contains_key("backdrop-filter");
        block.declared.insert(name.clone(), value.to_owned());
        let (kind, selector) = (block.kind, block.selector.clone());
        let none = ["none", "initial", "unset", "auto", "inherit"];
        let none = none.iter().any(|n| value.eq_ignore_ascii_case(n));
        if kind == Kind::FontFace || none || twice {
            return;
        }
        match &*name {
            "backdrop-filter" | "-webkit-backdrop-filter" => self.warn(
                line,
                "backdrop-filter gives the element its own compositing layer and re-renders what is behind it".into(),
                NO_BACKDROP,
            ),
            "filter" | "-webkit-filter" => {
                for (written, size) in blurs(value) {
                    if size >= 16.0 {
                        let message = format!("filter: blur({written}) is a large blur; the element is rasterised into a separate layer");
                        self.warn(line, message, NO_BLUR);
                    } else if size > 0.0 && kind == Kind::Frame {
                        self.warn(
                            line,
                            "an animated blur re-rasterises the element on every frame".into(),
                            "animate opacity or transform instead, or swap between two pre-blurred images",
                        );
                    }
                }
            }
            "box-shadow" if kind == Kind::Rule && takes_many(&selector) => {
                if let Some(big) = parts(value).find(|s| is_big_shadow(s)) {
                    let message = format!("a big box-shadow ({}) on `{selector}` is painted for every matching element", big.trim());
                    self.warn(line, message, "give the shadow to a class used on a few elements, or reduce the blur below 40px");
                }
            }
            "will-change" => {
                if selector.contains('*') || kind == Kind::Rule && takes_many(&selector) {
                    let message = format!("will-change on `{selector}` promotes every matching element to its own layer");
                    self.warn(line, message, ONE_LAYER);
                } else {
                    self.found.layers.push(line);
                }
            }
            _ => {}
        }
    }
}

/// The third and fourth length of a shadow are its blur and its spread.
fn is_big_shadow(shadow: &str) -> bool {
    // Colors hold numbers too.
    let mut depth = 0u32;
    let plain: String = shadow
        .chars()
        .filter(|c| {
            depth += u32::from(*c == '(');
            let outside = depth == 0;
            depth -= u32::from(*c == ')' && depth > 0);
            outside
        })
        .collect();
    let lengths: Vec<f64> = plain
        .split_whitespace()
        .filter_map(|w| {
            let c = LENGTH.captures(w).filter(|c| c[0].len() == w.len())?;
            Some(pixels(&c[1], c.get(2).map_or("", |u| u.as_str())))
        })
        .collect();
    let [_, _, blur, rest @ ..] = &lengths[..] else {
        return false;
    };
    blur + rest.first().map_or(0.0, |s| s.abs()) >= 40.0
}
