//! Fonts and text runs of the image renderer: the Go fonts built in, and
//! the TrueType or OpenType fonts an ImageResponse supplies.

use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont};
use base64::Engine;

use super::Issues;
use super::color::Rgba;
use super::paint::Canvas;
use super::style::Style;

/// The Go fonts (Bigelow & Holmes, BSD licence; see fonts/README), the
/// faces Go's renderer draws with when no family matches.
const BUILT_IN: &[(&[u8], i64, bool)] = &[
    (include_bytes!("fonts/Go-Regular.ttf"), 400, false),
    (include_bytes!("fonts/Go-Bold.ttf"), 700, false),
    (include_bytes!("fonts/Go-Italic.ttf"), 400, true),
    (include_bytes!("fonts/Go-Bold-Italic.ttf"), 700, true),
];

struct Entry {
    /// Lower-cased family; empty for a built-in face.
    family: String,
    weight: i64,
    italic: bool,
    font: FontArc,
}

/// The fonts of one render.
pub(crate) struct FontSet {
    entries: Vec<Entry>,
}

/// A font at a size: pixels per em as in Go (72 DPI, so points are pixels).
#[derive(Clone)]
pub(crate) struct Face {
    font: FontArc,
    scale: PxScale,
}

impl Face {
    fn new(font: &FontArc, size: f64) -> Face {
        let upem = font.units_per_em().unwrap_or(1000.0);
        let size = if size > 0.0 { size as f32 } else { 16.0 };
        Face {
            scale: PxScale::from(size * font.height_unscaled() / upem),
            font: font.clone(),
        }
    }

    /// Ascent and line height (ascent, descent and line gap), in pixels.
    fn metrics(&self) -> (f64, f64) {
        let s = self.font.as_scaled(self.scale);
        let ascent = s.ascent() as f64;
        (ascent, ascent - s.descent() as f64 + s.line_gap() as f64)
    }

    fn has_glyph(&self, c: char) -> bool {
        self.font.glyph_id(c) != GlyphId(0)
    }

    fn advance(&self, prev: Option<GlyphId>, c: char) -> (GlyphId, f64) {
        let s = self.font.as_scaled(self.scale);
        let id = s.glyph_id(c);
        let kern = prev.map_or(0.0, |p| s.kern(p, id));
        (id, (kern + s.h_advance(id)) as f64)
    }

    /// The width of `text` with `spacing` added after every character.
    pub fn measure(&self, text: &str, spacing: f64) -> f64 {
        let mut w = 0.0;
        let mut prev = None;
        for c in text.chars() {
            let (id, adv) = self.advance(prev, c);
            w += adv;
            prev = Some(id);
        }
        w + spacing * text.chars().count() as f64
    }

    /// Draws `text` with its baseline origin at (x, y).
    pub fn draw(&self, canvas: &mut Canvas, text: &str, x: f64, y: f64, color: Rgba, spacing: f64) {
        let s = self.font.as_scaled(self.scale);
        let mut cx = x;
        let mut prev = None;
        for c in text.chars() {
            let id = s.glyph_id(c);
            if spacing == 0.0
                && let Some(p) = prev
            {
                cx += s.kern(p, id) as f64;
            }
            let glyph =
                id.with_scale_and_position(self.scale, ab_glyph::point(cx as f32, y as f32));
            if let Some(outlined) = self.font.outline_glyph(glyph) {
                let b = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    canvas.over(
                        b.min.x as i64 + gx as i64,
                        b.min.y as i64 + gy as i64,
                        color,
                        cov as f64,
                    );
                });
            }
            cx += s.h_advance(id) as f64 + spacing;
            prev = Some(id);
        }
    }
}

/// A laid out block of text.
pub(crate) struct TextRun {
    pub lines: Vec<String>,
    pub widths: Vec<f64>,
    pub face: Face,
    pub line_h: f64,
    pub ascent: f64,
    pub w: f64,
    pub h: f64,
}

impl FontSet {
    pub fn new(specs: &[super::FontSpec], is: &mut Issues) -> FontSet {
        let mut entries = Vec::new();
        for sp in specs {
            let Ok(data) = base64::engine::general_purpose::STANDARD.decode(&sp.data) else {
                is.add(format!("font {:?}: unreadable data", sp.name));
                continue;
            };
            match FontArc::try_from_vec(data) {
                Ok(font) => entries.push(Entry {
                    family: sp.name.to_lowercase(),
                    weight: if sp.weight == 0 { 400 } else { sp.weight },
                    italic: sp.style == "italic",
                    font,
                }),
                Err(e) => is.add(format!(
                    "font {:?}: only TrueType and OpenType (.ttf, .otf) fonts are supported ({e})",
                    sp.name
                )),
            }
        }
        for (data, weight, italic) in BUILT_IN {
            if let Ok(font) = FontArc::try_from_slice(data) {
                entries.push(Entry {
                    family: String::new(),
                    weight: *weight,
                    italic: *italic,
                    font,
                });
            }
        }
        FontSet { entries }
    }

    /// The font of a style: the first requested family that exists (the
    /// closest weight and style), else the built-in sans.
    fn resolve(&self, st: &Style) -> &FontArc {
        let italic = st.font_style == "italic";
        for fam in &st.font_family {
            let fam = fam.to_lowercase();
            let best = self
                .entries
                .iter()
                .filter(|e| !e.family.is_empty() && e.family == fam)
                .min_by(|a, b| {
                    let score = |e: &Entry| {
                        (e.weight - st.font_weight).abs() as f64
                            + if e.italic != italic { 1000.0 } else { 0.0 }
                    };
                    score(a).total_cmp(&score(b))
                });
            if let Some(e) = best {
                return &e.font;
            }
        }
        let bold = st.font_weight >= 600;
        let score = |e: &Entry| {
            (if (e.weight >= 600) != bold { 10 } else { 0 })
                + (if e.italic != italic { 5 } else { 0 })
        };
        let built_in = self.entries.iter().filter(|e| e.family.is_empty());
        // The first of equal scores wins, as in Go.
        let mut best: Option<&Entry> = None;
        for e in built_in {
            if best.is_none_or(|b| score(e) < score(b)) {
                best = Some(e);
            }
        }
        &best.expect("the built-in fonts parse").font
    }

    /// Breaks `text` into lines for the style; `max_w` < 0 is unconstrained.
    pub fn layout_text(
        &self,
        text: &str,
        st: &Style,
        max_w: f64,
        path: &str,
        is: &mut Issues,
    ) -> TextRun {
        let face = Face::new(self.resolve(st), st.font_size);
        let (ascent, natural) = face.metrics();
        let line_h = st.line_height_for(natural);
        let text = transform(text, st.text_transform);

        // Characters the font lacks would draw as empty boxes: report them.
        let mut missing: Vec<char> = Vec::new();
        for c in text.chars() {
            if c.is_whitespace() || missing.contains(&c) {
                continue;
            }
            if !face.has_glyph(c) {
                missing.push(c);
            }
        }
        if !missing.is_empty() {
            let list: Vec<String> = missing.iter().map(char::to_string).collect();
            is.add(format!(
                "{path}: the font has no glyph for {}; supply a font that has them in ImageResponse options.fonts",
                list.join(" ")
            ));
        }

        let pre = matches!(st.white_space, "pre" | "pre-wrap");
        let nowrap = matches!(st.white_space, "nowrap" | "pre");
        let paragraphs: Vec<String> = if pre {
            text.split('\n').map(str::to_owned).collect()
        } else {
            vec![text.split_whitespace().collect::<Vec<_>>().join(" ")]
        };
        let spacing = st.letter_spacing;
        let mut lines = Vec::new();
        for para in &paragraphs {
            let words: Vec<&str> = if pre {
                vec![para.as_str()]
            } else {
                para.split(' ').collect()
            };
            let mut cur = String::new();
            for word in words {
                let attempt = if cur.is_empty() {
                    word.to_owned()
                } else {
                    format!("{cur} {word}")
                };
                if !nowrap
                    && max_w >= 0.0
                    && !cur.is_empty()
                    && face.measure(&attempt, spacing) > max_w + 0.01
                {
                    lines.push(std::mem::replace(&mut cur, word.to_owned()));
                    continue;
                }
                cur = attempt;
            }
            lines.push(cur);
        }
        // An ellipsis for a single line that overflows.
        if st.text_overflow == "ellipsis"
            && max_w >= 0.0
            && lines.len() == 1
            && face.measure(&lines[0], spacing) > max_w
        {
            let mut chars: Vec<char> = lines[0].chars().collect();
            while !chars.is_empty() {
                let s: String = chars.iter().collect::<String>() + "\u{2026}";
                if face.measure(&s, spacing) <= max_w {
                    break;
                }
                chars.pop();
            }
            lines[0] = chars.into_iter().collect::<String>() + "\u{2026}";
        }
        let widths: Vec<f64> = lines.iter().map(|l| face.measure(l, spacing)).collect();
        let w = widths.iter().copied().fold(0.0, f64::max);
        TextRun {
            h: line_h * lines.len() as f64,
            lines,
            widths,
            ascent: ascent + (line_h - natural) / 2.0,
            line_h,
            w,
            face,
        }
    }
}

fn transform(s: &str, mode: &str) -> String {
    match mode {
        "uppercase" => s.to_uppercase(),
        "lowercase" => s.to_lowercase(),
        "capitalize" => {
            let mut prev = ' ';
            s.chars()
                .flat_map(|c| {
                    let out: Vec<char> = if prev.is_whitespace() {
                        c.to_uppercase().collect()
                    } else {
                        vec![c]
                    };
                    prev = c;
                    out
                })
                .collect()
        }
        _ => s.to_owned(),
    }
}
