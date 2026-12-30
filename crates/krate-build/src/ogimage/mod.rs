//! The JSX subset of ImageResponse (Open Graph and Twitter card images)
//! drawn to a PNG (Go's internal/ogimage): a flexbox layout, text set with
//! the built-in Go fonts or supplied TrueType and OpenType fonts, colours,
//! gradients, borders, shadows and images.
//!
//! Anything outside the subset is reported instead of being drawn wrong:
//! [`render`] returns an [`ImageError`] listing every unsupported property,
//! value, element or character.

mod color;
mod layout;
mod paint;
mod style;
mod svg;
mod text;

use base64::Engine;
use serde::Deserialize;

/// The largest canvas side, so a mistake cannot ask for a huge image.
pub const MAX_DIMENSION: i64 = 4096;

/// What ImageResponse hands over: the canvas, fonts and the element tree.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Spec {
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub fonts: Vec<FontSpec>,
    #[serde(default)]
    pub tree: Option<SpecNode>,
}

/// A TrueType or OpenType font (base64 data) for a family.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FontSpec {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub data: String,
    #[serde(default)]
    pub weight: i64,
    #[serde(default)]
    pub style: String,
}

/// An element or a text run of the tree.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SpecNode {
    /// "element" or "text".
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub attrs: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub style: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub src: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub children: Vec<SpecNode>,
}

/// Decodes the JSON ImageResponse produces.
pub fn parse_spec(data: &str) -> Result<Spec, String> {
    serde_json::from_str(data).map_err(|e| format!("unreadable image spec: {e}"))
}

/// How a render failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    /// The tree uses features the renderer does not draw.
    Unsupported(Vec<String>),
    Other(String),
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageError::Unsupported(list) => write!(
                f,
                "ImageResponse uses features the image renderer does not support:\n  - {}",
                list.join("\n  - ")
            ),
            ImageError::Other(m) => f.write_str(m),
        }
    }
}

/// The distinct issues of a render, in the order found.
#[derive(Default)]
pub(crate) struct Issues(Vec<String>);

impl Issues {
    pub fn add(&mut self, msg: String) {
        if !self.0.contains(&msg) {
            self.0.push(msg);
        }
    }

    fn check(&mut self) -> Result<(), ImageError> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut list = std::mem::take(&mut self.0);
        list.sort();
        Err(ImageError::Unsupported(list))
    }
}

/// Draws the spec to a PNG.
pub fn render(spec: &Spec) -> Result<Vec<u8>, ImageError> {
    let Some(tree) = &spec.tree else {
        return Err(ImageError::Other(
            "ImageResponse needs an element to draw".into(),
        ));
    };
    let (w, h) = (spec.width, spec.height);
    if w <= 0 || h <= 0 || w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(ImageError::Other(format!(
            "image size {w}x{h} is outside 1 to {MAX_DIMENSION} pixels"
        )));
    }
    let mut is = Issues::default();
    let fonts = text::FontSet::new(&spec.fonts, &mut is);
    let root_style = style::Style::default();
    let Some(mut root) = layout::build(tree, &root_style, "root", &mut is) else {
        return Err(ImageError::Other(
            "ImageResponse needs an element to draw".into(),
        ));
    };
    load_images(&mut root, &mut is);
    is.check()?;
    // The root fills the canvas.
    (root.x, root.y, root.w, root.h) = (0.0, 0.0, w as f64, h as f64);
    if root.is_text() {
        is.add("root: the top-level value must be an element, not text".into());
        is.check()?;
    }
    layout::Layouter::new(&fonts, &mut is).layout_node(&mut root);
    is.check()?;
    // An opaque white page behind transparent areas, like a screenshot.
    let mut canvas = paint::Canvas::white(w as usize, h as usize);
    root.paint_tree(&mut canvas, 0.0, 0.0);
    let img = canvas.into_image();
    // The page is opaque, so the alpha channel carries nothing: RGB.
    let rgb: Vec<u8> = img
        .as_raw()
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Best,
        image::codecs::png::FilterType::Adaptive,
    );
    image::ImageEncoder::write_image(
        enc,
        &rgb,
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| ImageError::Other(e.to_string()))?;
    Ok(out)
}

/// Decodes every `<img>` (data: URIs; the caller inlines files and remote
/// images first).
fn load_images(n: &mut layout::Node, is: &mut Issues) {
    if n.tag == "img" && n.img.is_none() {
        match decode_src(&n.src) {
            Ok(img) => n.img = Some(img),
            Err(e) => is.add(format!("{}: <img src>: {e}", n.path)),
        }
        if n.st.width.auto() && n.st.height.auto() && n.img.is_none() {
            is.add(format!("{}: <img> needs a width and height", n.path));
        }
    }
    for c in &mut n.children {
        load_images(c, is);
    }
}

fn decode_src(src: &str) -> Result<image::RgbaImage, String> {
    let Some(rest) = src.strip_prefix("data:") else {
        let short: String = src.chars().take(40).collect();
        let short = if short.len() < src.len() {
            format!("{short}...")
        } else {
            short
        };
        return Err(format!(
            "{short:?} is not a data: URI; ImageResponse inlines local files and remote URLs before rendering"
        ));
    };
    let (meta, payload) = rest.split_once(',').ok_or("malformed data: URI")?;
    let raw = if meta.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .map_err(|e| format!("unreadable base64 image: {e}"))?
    } else {
        percent_decode(payload).ok_or("unreadable image data")?
    };
    if meta.contains("svg") {
        return Err("SVG images are not supported; use PNG, JPEG, GIF or WebP".into());
    }
    image::load_from_memory(&raw)
        .map(|i| i.to_rgba8())
        .map_err(|e| {
            format!("cannot decode the image (PNG, JPEG, GIF and WebP are supported): {e}")
        })
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
