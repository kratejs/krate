//! Text drawn as the platform's browser draws it. The rasterizer blends
//! coverage as it is; Skia, and so Chromium, first runs it through a table for
//! the colour of the text, which makes light text on dark much fuller on
//! Windows. Glyphs are turned into coverage masks here (hinted vertically, at
//! quarter pixels, as before), cached, run through that table and put into the
//! tile. On macOS Core Text supplies masks for ordinary grayscale runs.
//!
//! A run that nothing later covers goes straight into the pixels of the tile,
//! which is also the only place where subpixel (LCD) text can be drawn. Any
//! other run is drawn as an image in its place among the commands.

#[cfg(target_os = "macos")]
pub(crate) mod mac;

use anyrender::recording::{GlyphRunCommand, RenderCommand};
use anyrender::{Paint, PaintScene};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, OnceLock, RwLock};

/// The order of the coloured parts of a pixel, for subpixel text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lcd {
    None,
    Rgb,
    Bgr,
}

/// How coverage becomes pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextRendering {
    /// The gamma text is blended in: 0 for sRGB, 1 for none.
    pub gamma: f32,
    /// Skia's contrast boost, 0 to 1.
    pub contrast: f32,
    pub lcd: Lcd,
}

impl TextRendering {
    /// Coverage as it is.
    pub const PLAIN: Self = Self {
        gamma: 1.0,
        contrast: 0.0,
        lcd: Lcd::None,
    };

    /// What Chromium builds Skia with on Windows.
    pub const WINDOWS: Self = Self {
        gamma: 0.0,
        contrast: 1.0,
        lcd: Lcd::None,
    };

    /// The platform defaults. macOS uses Core Text with CSS smoothing
    /// at a pixel-aligned baseline and falls back to unhinted outlines.
    fn platform() -> Option<Self> {
        if cfg!(target_os = "ios") {
            None
        } else if cfg!(windows) {
            Some(Self::WINDOWS)
        } else {
            Some(Self::PLAIN)
        }
    }

    /// `off`, or a list such as `gamma=0,contrast=1,lcd=rgb` over `base`.
    pub fn parse(text: &str, base: Self) -> Option<Self> {
        let mut out = base;
        for part in text.split(',') {
            let part = part.trim();
            if part == "off" {
                return None;
            }
            let Some((name, value)) = part.split_once('=') else {
                continue;
            };
            let number = || value.parse::<f32>().ok().filter(|v| v.is_finite());
            match name {
                "gamma" => out.gamma = number().map_or(out.gamma, |v| v.clamp(0.0, 3.9)),
                "contrast" => out.contrast = number().map_or(out.contrast, |v| v.clamp(0.0, 1.0)),
                "lcd" => {
                    out.lcd = match value {
                        "rgb" => Lcd::Rgb,
                        "bgr" => Lcd::Bgr,
                        _ => Lcd::None,
                    }
                }
                _ => {}
            }
        }
        Some(out)
    }
}

fn setting() -> &'static RwLock<Option<TextRendering>> {
    static SETTING: OnceLock<RwLock<Option<TextRendering>>> = OnceLock::new();
    SETTING.get_or_init(|| RwLock::new(from_env(TextRendering::platform())))
}

/// `KRATE_TEXT` over what the system says, to compare and to diagnose.
fn from_env(system: Option<TextRendering>) -> Option<TextRendering> {
    match std::env::var("KRATE_TEXT") {
        Ok(text) => TextRendering::parse(&text, system.unwrap_or(TextRendering::PLAIN)),
        Err(_) => system,
    }
}

/// How text is drawn now.
pub fn text_rendering() -> Option<TextRendering> {
    *setting().read().unwrap_or_else(|e| e.into_inner())
}

/// Takes the settings of the system, which a window system knows. Call it
/// before anything is drawn. `KRATE_TEXT` still has the last word.
pub fn set_system_text_rendering(system: TextRendering) {
    *setting().write().unwrap_or_else(|e| e.into_inner()) = from_env(Some(system));
}

impl Hash for TextRendering {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.gamma.to_bits(), self.contrast.to_bits(), self.lcd).hash(h);
    }
}

// The tables, as SkMaskGamma builds them.

fn to_linear(gamma: f32, v: f32) -> f32 {
    if gamma == 0.0 {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    } else {
        v.powf(gamma)
    }
}

fn from_linear(gamma: f32, v: f32) -> f32 {
    if gamma == 0.0 {
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    } else {
        v.powf(1.0 / gamma)
    }
}

/// Coverage to alpha for text of one channel value. The colour under it is
/// guessed to be the opposite one, as Skia does.
fn correcting_table(value: u8, gamma: f32, contrast: f32) -> [u8; 256] {
    let src = f32::from(value) / 255.0;
    let dst = 1.0 - src;
    let (lin_src, lin_dst) = (to_linear(gamma, src), to_linear(gamma, dst));
    let contrast = contrast * lin_dst;
    std::array::from_fn(|i| {
        let a = i as f32 / 255.0;
        let a = a + (1.0 - a) * contrast * a;
        let out = if (src - dst).abs() < 1.0 / 256.0 {
            a
        } else {
            let out = from_linear(gamma, lin_src * a + (1.0 - a) * lin_dst);
            (out - dst) / (src - dst)
        };
        (out * 255.0).round().clamp(0.0, 255.0) as u8
    })
}

/// Skia keeps three bits of each channel to choose a table.
fn canonical(v: u8) -> u8 {
    let top = v >> 5;
    top << 5 | top << 2 | top >> 1
}

/// The table values for a colour: of its luminance for greyscale text, of
/// each channel for subpixel text.
fn table_values([r, g, b, _]: [u8; 4], lcd: bool) -> [u8; 3] {
    let [r, g, b] = [canonical(r), canonical(g), canonical(b)];
    if lcd {
        return [r, g, b];
    }
    let lum = (u32::from(r) * 54 + u32::from(g) * 183 + u32::from(b) * 19) >> 8;
    [canonical(lum as u8); 3]
}

// Masks.

/// Coverage of a glyph, or of its three parts of each pixel.
struct Mask {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    data: Box<[u8]>,
    #[cfg(target_os = "macos")]
    smoothed: bool,
}

/// Adds the signed area a line leaves to its right to each pixel. `width` is
/// that of a row, with two columns more than the outline needs.
fn add_line(area: &mut [f32], width: usize, from: Point, to: Point) {
    let (from_x, from_y) = (from.x as f32, from.y as f32);
    let (to_x, to_y) = (to.x as f32, to.y as f32);
    if (from_y - to_y).abs() < 1e-6 {
        return;
    }
    let (sign, x0, y0, x1, y1) = if from_y < to_y {
        (1.0, from_x, from_y, to_x, to_y)
    } else {
        (-1.0, to_x, to_y, from_x, from_y)
    };
    let slope = (x1 - x0) / (y1 - y0);
    let mut x = x0 - y0.min(0.0) * slope;
    let rows = area.len() / width;
    for y in (y0.max(0.0) as usize)..rows.min(y1.ceil().max(0.0) as usize) {
        let row = &mut area[y * width..(y + 1) * width];
        let dy = ((y + 1) as f32).min(y1) - (y as f32).max(y0);
        let next = x + slope * dy;
        let d = dy * sign;
        let (lo, hi) = if x < next { (x, next) } else { (next, x) };
        let lo = lo.max(0.0);
        let hi = hi.max(lo).min((width - 2) as f32);
        let lo_floor = lo.floor();
        let first = lo_floor as usize;
        let end = hi.ceil() as usize;
        if end <= first + 1 {
            let middle = 0.5 * (x + next) - lo_floor;
            row[first] += d - d * middle;
            row[first + 1] += d * middle;
        } else {
            let s = 1.0 / (hi - lo);
            let lo_part = lo - lo_floor;
            let a0 = 0.5 * s * (1.0 - lo_part) * (1.0 - lo_part);
            let hi_part = hi - hi.ceil() + 1.0;
            let last = 0.5 * s * hi_part * hi_part;
            row[first] += d * a0;
            if end == first + 2 {
                row[first + 1] += d * (1.0 - a0 - last);
            } else {
                let a1 = s * (1.5 - lo_part);
                row[first + 1] += d * (a1 - a0);
                for cell in &mut row[first + 2..end - 1] {
                    *cell += d * s;
                }
                let a2 = a1 + (end - first - 3) as f32 * s;
                row[end - 1] += d * (1.0 - a2 - last);
            }
            row[end] += d * last;
        }
        x = next;
    }
}

/// Nonzero coverage of a path in a box of pixels whose corner is the origin.
fn coverage(path: &BezPath, width: usize, height: usize) -> Vec<u8> {
    let stride = width + 2;
    let mut area = vec![0.0f32; stride * height];
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    kurbo::flatten(path, 0.05, |el| match el {
        PathEl::MoveTo(p) => {
            add_line(&mut area, stride, at, start);
            (start, at) = (p, p);
        }
        PathEl::LineTo(p) => {
            add_line(&mut area, stride, at, p);
            at = p;
        }
        PathEl::ClosePath => {
            add_line(&mut area, stride, at, start);
            at = start;
        }
        _ => {}
    });
    add_line(&mut area, stride, at, start);
    let mut out = Vec::with_capacity(width * height);
    for row in area.chunks_exact(stride) {
        let mut sum = 0.0;
        out.extend(row[..width].iter().map(|cell| {
            sum += cell;
            (sum.abs().min(1.0) * 255.0 + 0.5) as u8
        }));
    }
    out
}

/// The box of a glyph's outline, y down, its origin at (`x`, 0).
#[derive(Default)]
struct Pen {
    path: BezPath,
    x: f64,
    /// x moves by this much for each pixel down: synthetic italic.
    skew: f64,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> Point {
        let (x, y) = (f64::from(x), -f64::from(y));
        Point::new(x + self.skew * y + self.x, y)
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.at(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.at(x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.path.quad_to(self.at(cx, cy), self.at(x, y));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.path
            .curve_to(self.at(ax, ay), self.at(bx, by), self.at(x, y));
    }
    fn close(&mut self) {
        self.path.close_path();
    }
}

/// The hinting of the rasterizer: vertical only, advances left alone.
const HINTING: HintingOptions = HintingOptions {
    engine: skrifa::outline::Engine::AutoFallback,
    target: skrifa::outline::Target::Smooth {
        mode: skrifa::outline::SmoothMode::Lcd,
        symmetric_rendering: false,
        preserve_linear_metrics: true,
    },
};

/// What all glyphs of a run share.
struct Face<'a> {
    font: FontRef<'a>,
    #[cfg(target_os = "macos")]
    data: &'a peniko::FontData,
    #[cfg(target_os = "macos")]
    smooth: bool,
    /// Of the font, its size, instance and shape.
    key: u64,
    size: f32,
    coords: Vec<NormalizedCoord>,
    hint: bool,
    skew: f64,
    embolden: f64,
    lcd: bool,
}

#[derive(Default)]
struct Cache {
    #[cfg(target_os = "macos")]
    native: mac::Fonts,
    masks: HashMap<(u64, u32, u8), Option<Rc<Mask>>>,
    bytes: usize,
    hinting: HashMap<u64, Option<Rc<HintingInstance>>>,
}

/// Masks each thread that draws tiles may keep.
const CACHE_BYTES: usize = 4 << 20;
const CACHE_HINTING: usize = 64;
/// Larger text is left to the rasterizer.
const LARGEST_PPEM: f32 = 192.0;

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

impl Cache {
    fn mask(&mut self, face: &Face, glyph: u32, phase: u8) -> Option<Rc<Mask>> {
        let key = (face.key, glyph, phase);
        if let Some(mask) = self.masks.get(&key) {
            return mask.clone();
        }
        let mask = self.make(face, glyph, phase).map(Rc::new);
        let size = mask.as_ref().map_or(0, |m| m.data.len()) + 64;
        if self.bytes + size > CACHE_BYTES {
            self.masks.clear();
            self.bytes = 0;
        }
        self.bytes += size;
        self.masks.insert(key, mask.clone());
        mask
    }

    /// `None` for a glyph with no ink.
    fn make(&mut self, face: &Face, glyph: u32, phase: u8) -> Option<Mask> {
        #[cfg(target_os = "macos")]
        if crate::fonts::han::is_native(face.data) {
            let bounds = self.native.bounds(face, glyph)?;
            return self.native.mask(face, glyph, phase, bounds);
        }
        let outlines = face.font.outline_glyphs();
        let outline = outlines.get(GlyphId::new(glyph))?;
        let location = LocationRef::new(&face.coords);
        let size = Size::new(face.size);
        let hinting = if face.hint {
            if self.hinting.len() >= CACHE_HINTING && !self.hinting.contains_key(&face.key) {
                self.hinting.clear();
            }
            self.hinting
                .entry(face.key)
                .or_insert_with(|| {
                    HintingInstance::new(&outlines, size, location, HINTING)
                        .ok()
                        .map(Rc::new)
                })
                .clone()
        } else {
            None
        };
        let mut pen = Pen {
            x: f64::from(phase) / 4.0,
            skew: face.skew,
            ..Pen::default()
        };
        match &hinting {
            Some(hinting) => outline.draw(DrawSettings::hinted(hinting, false), &mut pen),
            None => outline.draw(DrawSettings::unhinted(size, location), &mut pen),
        }
        .ok()?;
        let path = pen.path;
        if path.elements().is_empty() {
            return None;
        }
        let bounds = path
            .bounding_box()
            .inflate(face.embolden, face.embolden)
            .expand();
        // A pixel more on each side: the subpixel filter reaches it.
        let margin = f64::from(u8::from(face.lcd));
        let left = bounds.x0 - margin;
        let width = (bounds.width() + 2.0 * margin) as usize;
        let height = bounds.height() as usize;
        if width == 0 || height == 0 || width > 1024 || height > 1024 {
            return None;
        }
        #[cfg(target_os = "macos")]
        if let Some(mask) = self.native.mask(face, glyph, phase, bounds) {
            return Some(mask);
        }
        let parts = if face.lcd { 3 } else { 1 };
        let to_box =
            Affine::scale_non_uniform(parts as f64, 1.0) * Affine::translate((-left, -bounds.y0));
        let mut data = coverage(&(to_box * &path), width * parts, height);
        if face.embolden > 0.0 {
            // Skia makes a bold face from a regular one with an outline
            // around it, here the union of the glyph and its stroke.
            let stroked = kurbo::stroke(
                path.elements().iter().copied(),
                &kurbo::Stroke::new(2.0 * face.embolden),
                &kurbo::StrokeOpts::default(),
                0.05,
            );
            let stroke = coverage(&(to_box * &stroked), width * parts, height);
            for (a, b) in data.iter_mut().zip(stroke) {
                let (x, y) = (u32::from(*a), u32::from(b));
                *a = (x + y - (x * y + 127) / 255) as u8;
            }
        }
        if face.lcd {
            // Each part is the mean of itself and its neighbours, a box a
            // pixel wide, as in DirectWrite's subpixel textures.
            for row in data.chunks_exact_mut(width * parts) {
                let mut left = 0u32;
                for i in 0..row.len() {
                    let here = u32::from(row[i]);
                    let right = row.get(i + 1).map_or(0, |v| u32::from(*v));
                    row[i] = ((left + here + right + 1) / 3) as u8;
                    left = here;
                }
            }
        }
        Some(Mask {
            left: left as i32,
            top: bounds.y0 as i32,
            width: width as u32,
            height: height as u32,
            data: data.into(),
            #[cfg(target_os = "macos")]
            smoothed: false,
        })
    }
}

/// A box of whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Box2 {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Box2 {
    fn rect(self) -> Rect {
        Rect::new(
            f64::from(self.x0),
            f64::from(self.y0),
            f64::from(self.x1),
            f64::from(self.y1),
        )
    }
}

/// A run of glyphs ready to be put somewhere.
struct Run {
    glyphs: Vec<(Rc<Mask>, i32, i32)>,
    ink: Box2,
    color: [u8; 4],
    lcd: Option<Lcd>,
}

/// The glyphs of a command moved by `shift`, or `None` when the rasterizer
/// has to draw them: outlines, rotated or very large text, colour fonts.
fn run(
    cmd: &GlyphRunCommand,
    shift: Affine,
    lcd: Lcd,
    size: (u32, u32),
    cache: &mut Cache,
) -> Option<Run> {
    if !matches!(cmd.style, peniko::Style::Fill(_)) || !cmd.anti_aliasing.is_enabled() {
        return None;
    }
    let Paint::Solid(color) = &cmd.brush else {
        return None;
    };
    let [a, b, c, d, e, f] = (shift * cmd.transform).as_coeffs();
    if b != 0.0 || c != 0.0 || a != d || a <= 0.0 {
        return None;
    }
    let skew = match cmd.glyph_transform.map(Affine::as_coeffs) {
        None => 0.0,
        Some([1.0, 0.0, k, 1.0, 0.0, 0.0]) => k,
        Some(_) => return None,
    };
    let ppem = cmd.font_size * a as f32;
    if !(ppem > 0.0 && ppem <= LARGEST_PPEM) {
        return None;
    }
    let font = FontRef::from_index(cmd.font_data.data.data(), cmd.font_data.index).ok()?;
    let painted = [b"COLR", b"CBDT", b"sbix", b"SVG "]
        .iter()
        .any(|tag| font.table_data(skrifa::Tag::new(tag)).is_some());
    if painted {
        return None;
    }
    let embolden = cmd.embolden.x.max(0.0) * a;
    let lcd = (lcd != Lcd::None).then_some(lcd);
    let mut h = DefaultHasher::new();
    (cmd.font_data.data.id(), cmd.font_data.index).hash(&mut h);
    (ppem.to_bits(), cmd.hint, skew.to_bits(), embolden.to_bits()).hash(&mut h);
    (lcd.is_some(), &cmd.normalized_coords).hash(&mut h);
    let face = Face {
        #[cfg(target_os = "macos")]
        data: &cmd.font_data,
        #[cfg(target_os = "macos")]
        smooth: cmd.hint,
        font,
        key: h.finish(),
        size: ppem,
        coords: cmd
            .normalized_coords
            .iter()
            .map(|c| NormalizedCoord::from_bits(*c))
            .collect(),
        hint: cmd.hint && !cfg!(target_os = "macos"),
        skew,
        embolden,
        lcd: lcd.is_some(),
    };
    #[cfg(target_os = "macos")]
    if crate::fonts::han::is_native(face.data)
        && (face.lcd || face.embolden != 0. || face.skew != 0. || cache.native.font(&face).is_none())
    {
        return None;
    }
    let mut out = Run {
        glyphs: Vec::with_capacity(cmd.glyphs.len()),
        ink: Box2 {
            x0: i32::MAX,
            y0: i32::MAX,
            x1: i32::MIN,
            y1: i32::MIN,
        },
        color: {
            let c = color.to_rgba8();
            [c.r, c.g, c.b, c.a]
        },
        lcd,
    };
    let reach = f64::from(ppem) * 2.0 + 2.0;
    for glyph in &cmd.glyphs {
        // The nearest quarter pixel across; a whole pixel down when hinted.
        let x = ((a * f64::from(glyph.x) + e) * 4.0 + 0.5).floor();
        // Far down a page the sums of its boxes are off by a little. A line
        // between two pixels goes to the same one all the same.
        // A CSS layout unit just below the half-pixel boundary still
        // belongs to the previous row. Keep all six fractional bits.
        let y = ((d * f64::from(glyph.y) + f) * 64.0 + 0.5).floor() / 64.0;
        // A partial repaint can put a positive baseline just above its
        // local origin. Half-pixel ties must go the same way there too.
        let y = if cmd.hint || cfg!(target_os = "macos") {
            (y + 0.5).floor()
        } else {
            y.floor()
        };
        let (x, phase) = ((x / 4.0).floor(), x.rem_euclid(4.0) as u8);
        if x < -reach
            || y < -reach
            || x > f64::from(size.0) + reach
            || y > f64::from(size.1) + reach
        {
            continue;
        }
        let Some(mask) = cache.mask(&face, glyph.id, phase) else {
            continue;
        };
        let (x, y) = (x as i32 + mask.left, y as i32 + mask.top);
        out.ink.x0 = out.ink.x0.min(x);
        out.ink.y0 = out.ink.y0.min(y);
        out.ink.x1 = out.ink.x1.max(x + mask.width as i32);
        out.ink.y1 = out.ink.y1.max(y + mask.height as i32);
        out.glyphs.push((mask, x, y));
    }
    Some(out)
}

/// Source over destination, rounded as the rasterizer does it, so that text put
/// on the pixels and text drawn as an image come out the same.
fn over(source: u32, under: u8, alpha: u32) -> u8 {
    (source + ((u32::from(under) * (255 - alpha) + 255) >> 8)).min(255) as u8
}

/// Puts a run over premultiplied RGBA of `size` whose corner is at `origin`.
fn blend(run: &Run, rgba: &mut [u8], size: (u32, u32), origin: (i32, i32), how: TextRendering) {
    let lcd = run.lcd;
    let values = table_values(run.color, lcd.is_some());
    let tables = values.map(|v| table(v, how));
    let [r, g, b, alpha] = run.color.map(u32::from);
    let color = [r, g, b];
    let div = |v: u32| (v + 127) / 255;
    let (width, height) = (size.0 as i32, size.1 as i32);
    #[cfg(target_os = "macos")]
    let native = mac::transfer(run.color, how);
    #[cfg(target_os = "macos")]
    let premul = color.map(|v| div(v * alpha));
    for (mask, x, y) in &run.glyphs {
        #[cfg(target_os = "macos")]
        let tables = if mask.smoothed {
            [&native; 3]
        } else {
            [&tables[0], &tables[1], &tables[2]]
        };
        let (x, y) = (x - origin.0, y - origin.1);
        let columns = (-x).max(0)..(width - x).min(mask.width as i32);
        let rows = (-y).max(0)..(height - y).min(mask.height as i32);
        if columns.is_empty() {
            continue;
        }
        let parts = if lcd.is_some() { 3 } else { 1 };
        for row in rows {
            let from = (row as usize * mask.width as usize + columns.start as usize) * parts;
            let to = ((y + row) as usize * width as usize + (x + columns.start) as usize) * 4;
            let count = columns.len();
            let covered = &mask.data[from..from + count * parts];
            let pixels = &mut rgba[to..to + count * 4];
            for (covered, pixel) in covered.chunks_exact(parts).zip(pixels.chunks_exact_mut(4)) {
                if covered.iter().all(|c| *c == 0) {
                    continue;
                }
                let own = |i: usize, table: usize| {
                    div(u32::from(tables[table][covered[i] as usize]) * alpha)
                };
                // Each channel has its own coverage over an opaque pixel.
                // Elsewhere their mean is the coverage of the pixel.
                let parts_alpha = match lcd {
                    Some(order) if pixel[3] == 255 => {
                        let [first, last] = if order == Lcd::Bgr { [2, 0] } else { [0, 2] };
                        [own(first, 0), own(1, 1), own(last, 2)]
                    }
                    Some(_) => [(own(0, 1) + own(1, 1) + own(2, 1) + 1) / 3; 3],
                    None => [own(0, 1); 3],
                };
                // Chromium scales the premultiplied colour by coverage
                // and scales the destination by the resulting alpha.
                // The two fixed-point products round independently.
                #[cfg(target_os = "macos")]
                if lcd.is_none() {
                    let coverage = u32::from(tables[1][covered[0] as usize]) + 1;
                    let a = (alpha * coverage) >> 8;
                    for c in 0..3 {
                        pixel[c] = ((premul[c] * coverage >> 8)
                            + (u32::from(pixel[c]) * (256 - a) >> 8))
                            as u8;
                    }
                    pixel[3] = over(a, pixel[3], a);
                    continue;
                }
                for c in 0..3 {
                    let a = parts_alpha[c];
                    pixel[c] = over(div(color[c] * a), pixel[c], a);
                }
                let a = parts_alpha[1];
                pixel[3] = over(a, pixel[3], a);
            }
        }
    }
}

/// The table for one channel value, made once.
fn table(value: u8, how: TextRendering) -> Arc<[u8; 256]> {
    type Key = (u8, u32, u32);
    static TABLES: OnceLock<RwLock<HashMap<Key, Arc<[u8; 256]>>>> = OnceLock::new();
    let tables = TABLES.get_or_init(Default::default);
    let key = (value, how.gamma.to_bits(), how.contrast.to_bits());
    if let Some(table) = tables.read().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return table.clone();
    }
    let table = Arc::new(correcting_table(value, how.gamma, how.contrast));
    let mut tables = tables.write().unwrap_or_else(|e| e.into_inner());
    tables.insert(key, table.clone());
    table
}

/// The text of one raster: which runs are drawn here and how.
pub(crate) struct Text {
    how: TextRendering,
    size: (u32, u32),
    /// By index into the commands of the raster.
    runs: HashMap<u32, (Run, bool)>,
}

/// An open layer, for whether text in it can go straight to the pixels: the
/// part of the raster it lets through, `None` when it does more than clip.
type Layer<'a> = Option<(Affine, &'a BezPath)>;

// A concave path or a hole may exclude pixels even when all four
// corners are inside. Use direct text only when no contour intersects
// the ink and the whole rectangle has a single winding.
fn clip_covers_ink(clip: &BezPath, ink: Rect) -> bool {
    ink.is_finite()
        && clip.winding(ink.center()).abs() == 1
        && clip.segments().all(|segment| {
            let b = segment.bounding_box();
            b.x1 <= ink.x0 || b.x0 >= ink.x1 || b.y1 <= ink.y0 || b.y0 >= ink.y1
        })
}

#[cfg(test)]
#[test]
fn direct_text_respects_a_hole_inside_the_glyph_bounds() {
    let mut clip = Rect::new(0., 0., 100., 100.).to_path(0.1);
    clip.extend(Rect::new(60., 60., 65., 65.).to_path(0.1));
    assert!(clip_covers_ink(&clip, Rect::new(10., 10., 40., 40.)));
    assert!(!clip_covers_ink(&clip, Rect::new(10., 10., 90., 90.)));
}

impl Text {
    /// Prepares the glyph runs among `commands`. `shift` moves them into the
    /// raster, `bounds` gives what a command covers there, and `subpixel` says
    /// whether the pixels are the ones that will be seen.
    pub(crate) fn new<'a>(
        how: TextRendering,
        commands: impl DoubleEndedIterator<Item = (u32, &'a RenderCommand, Rect)> + Clone,
        shift: Affine,
        size: (u32, u32),
        subpixel: bool,
    ) -> Self {
        let lcd = if subpixel { how.lcd } else { Lcd::None };
        let mut runs = HashMap::new();
        // Runs that could go straight to the pixels, by their layers.
        let mut layers: Vec<Layer> = Vec::new();
        CACHE.with_borrow_mut(|cache| {
            for (i, cmd, _) in commands.clone() {
                match cmd {
                    RenderCommand::PushClipLayer(c) => {
                        layers.push(Some((shift * c.transform, &c.clip)));
                    }
                    RenderCommand::PushLayer(c) => {
                        // Blitz uses 1 - EPSILON to preserve an isolated
                        // source-over layer in the recording. At 8-bit
                        // precision that layer is still fully opaque.
                        let plain = c.alpha >= 1.0 - f32::EPSILON
                            && c.blend == peniko::BlendMode::default()
                            // A backdrop filter runs before the foreground
                            // and never filters the glyphs inside the layer.
                            && c.filter.is_none();
                        layers.push(plain.then_some((shift * c.transform, &c.clip)));
                    }
                    RenderCommand::PushMaskLayer(_) => layers.push(None),
                    RenderCommand::PopLayer => {
                        layers.pop();
                    }
                    RenderCommand::GlyphRun(c) => {
                        let Some(mut found) = run(c, shift, lcd, size, cache) else {
                            continue;
                        };
                        let ink = found.ink.rect();
                        let clear = layers.iter().all(|layer| {
                            layer.is_some_and(|(transform, clip)| {
                                clip_covers_ink(clip, transform.inverse().transform_rect_bbox(ink))
                            })
                        });
                        if !clear && found.lcd.is_some() {
                            // Drawn as an image, which has one alpha.
                            let Some(grey) = run(c, shift, Lcd::None, size, cache) else {
                                continue;
                            };
                            found = grey;
                        }
                        runs.insert(i, (found, clear));
                    }
                    _ => {}
                }
            }
            // From the last command back: what covers a run's place later
            // keeps it from being drawn after everything.
            let mut over: Vec<Rect> = Vec::new();
            for (i, cmd, bounds) in commands.rev() {
                match cmd {
                    RenderCommand::PushLayer(c)
                        if c.filter.is_some() || c.backdrop_filter.is_some() =>
                    {
                        over.push(bounds);
                    }
                    RenderCommand::PushMaskLayer(_) => {
                        over.push(Rect::new(f64::MIN, f64::MIN, f64::MAX, f64::MAX))
                    }
                    RenderCommand::PushLayer(_)
                    | RenderCommand::PushClipLayer(_)
                    | RenderCommand::PopLayer => {}
                    RenderCommand::GlyphRun(c) => {
                        let Some((found, direct)) = runs.get_mut(&i) else {
                            over.push(bounds);
                            continue;
                        };
                        let ink = found.ink.rect();
                        *direct &= !over.iter().any(|o| o.intersect(ink).area() > 0.0);
                        if !*direct {
                            over.push(ink);
                            if found.lcd.is_some() {
                                if let Some(grey) = run(c, shift, Lcd::None, size, cache) {
                                    *found = grey;
                                }
                            }
                        }
                    }
                    _ => over.push(bounds),
                }
            }
        });
        Self { how, size, runs }
    }

    /// Draws command `i` in its place if it is text that does not go straight
    /// to the pixels. False if the command is for the rasterizer.
    pub(crate) fn draw(&self, painter: &mut impl PaintScene, i: u32) -> bool {
        let Some((run, direct)) = self.runs.get(&i) else {
            return false;
        };
        if *direct {
            return true;
        }
        // One image of the part of the run that is in the raster.
        let ink = Box2 {
            x0: run.ink.x0.max(0),
            y0: run.ink.y0.max(0),
            x1: run.ink.x1.min(self.size.0 as i32),
            y1: run.ink.y1.min(self.size.1 as i32),
        };
        if ink.x0 >= ink.x1 || ink.y0 >= ink.y1 {
            return true;
        }
        let size = ((ink.x1 - ink.x0) as u32, (ink.y1 - ink.y0) as u32);
        let mut rgba = vec![0; size.0 as usize * size.1 as usize * 4];
        blend(run, &mut rgba, size, (ink.x0, ink.y0), self.how);
        let image = peniko::ImageBrush::new(peniko::ImageData {
            data: peniko::Blob::new(Arc::new(rgba)),
            format: peniko::ImageFormat::Rgba8,
            alpha_type: peniko::ImageAlphaType::AlphaPremultiplied,
            width: size.0,
            height: size.1,
        })
        .with_quality(peniko::ImageQuality::Low);
        painter.draw_image(
            image.as_ref(),
            Affine::translate((f64::from(ink.x0), f64::from(ink.y0))),
        );
        true
    }

    /// Whether anything is left to put on the pixels.
    pub(crate) fn waiting(&self) -> bool {
        self.runs.values().any(|(_, direct)| *direct)
    }

    /// Puts the runs that nothing covers on the raster.
    pub(crate) fn finish(&self, rgba: &mut [u8]) {
        let mut direct: Vec<_> = self.runs.iter().filter(|(_, (_, d))| *d).collect();
        direct.sort_unstable_by_key(|(i, _)| **i);
        for (_, (run, _)) in direct {
            blend(run, rgba, self.size, (0, 0), self.how);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bullet of the built-in font, white, on a raster of one colour.
    fn bullet(how: TextRendering, under: [u8; 4], embolden: f64) -> Vec<[u8; 4]> {
        let font = peniko::FontData::new(peniko::Blob::from(blitz_dom::BULLET_FONT.to_vec()), 0);
        let glyph = FontRef::from_index(blitz_dom::BULLET_FONT, 0)
            .expect("a font")
            .charmap()
            .map('\u{2022}')
            .expect("a bullet");
        let command = RenderCommand::GlyphRun(GlyphRunCommand {
            font_data: font,
            font_size: 23.0,
            hint: true,
            normalized_coords: Vec::new(),
            embolden: kurbo::Vec2::new(embolden, embolden),
            style: peniko::Style::Fill(peniko::Fill::NonZero),
            brush: Paint::Solid(peniko::Color::WHITE),
            brush_alpha: 1.0,
            transform: Affine::IDENTITY,
            glyph_transform: None,
            glyphs: vec![anyrender::Glyph {
                id: glyph.to_u32(),
                x: 3.25,
                y: 22.0,
            }],
            anti_aliasing: anyrender::AntiAliasing::Enabled,
        });
        let list = [(0, &command, Rect::new(0.0, 0.0, 32.0, 32.0))];
        let text = Text::new(how, list.into_iter(), Affine::IDENTITY, (32, 32), true);
        assert!(text.waiting());
        let mut rgba = under.repeat(32 * 32);
        text.finish(&mut rgba);
        rgba.as_chunks::<4>().0.to_vec()
    }

    fn ink(pixels: &[[u8; 4]]) -> u32 {
        pixels.iter().map(|p| u32::from(p[1])).sum()
    }

    const BLACK: [u8; 4] = [0, 0, 0, 255];

    #[test]
    fn light_text_is_fuller_with_the_settings_of_windows() {
        let plain = bullet(TextRendering::PLAIN, BLACK, 0.0);
        let windows = bullet(TextRendering::WINDOWS, BLACK, 0.0);
        assert!(plain.iter().any(|p| p[0] > 0 && p[0] < 255));
        assert!(ink(&windows) > ink(&plain));
        for (p, w) in plain.iter().zip(&windows) {
            assert!(w[1] >= p[1]);
        }
        assert!(ink(&bullet(TextRendering::PLAIN, BLACK, 1.0)) > ink(&plain));
    }

    #[test]
    fn subpixel_text_has_colour_only_over_opaque_pixels() {
        let how = TextRendering {
            lcd: Lcd::Rgb,
            ..TextRendering::WINDOWS
        };
        let coloured = |pixels: &[[u8; 4]]| pixels.iter().any(|p| p[0] != p[2]);
        assert!(coloured(&bullet(how, BLACK, 0.0)));
        assert!(!coloured(&bullet(how, [0; 4], 0.0)));
        let bgr = bullet(
            TextRendering {
                lcd: Lcd::Bgr,
                ..how
            },
            BLACK,
            0.0,
        );
        let swapped: Vec<_> = bgr.iter().map(|&[r, g, b, a]| [b, g, r, a]).collect();
        assert_eq!(swapped, bullet(how, BLACK, 0.0));
    }

    #[test]
    fn settings_are_read_from_a_list() {
        let base = TextRendering::PLAIN;
        let how = TextRendering::parse("gamma=0,contrast=0.5,lcd=bgr", base);
        assert_eq!(
            how,
            Some(TextRendering {
                gamma: 0.0,
                contrast: 0.5,
                lcd: Lcd::Bgr
            })
        );
        assert_eq!(TextRendering::parse("off", base), None);
        assert_eq!(TextRendering::parse("nonsense", base), Some(base));
    }

    #[test]
    fn coverage_of_a_box_is_its_area() {
        let path = Rect::new(0.5, 0.0, 2.25, 1.0).to_path(0.1);
        assert_eq!(coverage(&path, 3, 1), [128, 255, 64]);
    }

    #[test]
    fn plain_rendering_leaves_coverage_alone() {
        for value in [0, 36, 255] {
            let table = correcting_table(value, 1.0, 0.0);
            assert!(table.iter().enumerate().all(|(i, v)| i == *v as usize));
        }
    }

    #[test]
    fn windows_tables_fill_light_text() {
        // White on black: blended in linear light, half coverage is the sRGB
        // value of one half.
        assert_eq!(correcting_table(255, 0.0, 1.0)[128], 188);
        // Black on white: the contrast boost nearly makes up for linear light.
        assert_eq!(correcting_table(0, 0.0, 1.0)[128], 119);
    }
}
