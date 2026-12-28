//! Cached grayscale masks drawn by Core Text from the same face used to shape
//! the run. All native handles, including the reusable canvas, stay on the
//! thread that owns the glyph cache.
#![allow(unsafe_code)]

use super::{Face, Mask};
use anyrender::{PaintScene, recording::GlyphRunCommand};
use kurbo::Rect;
use kurbo::{Affine, BezPath};
use objc2_core_foundation::{CFArray, CFData, CFNumber, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetData, CGColorSpace, CGContext, CGImageAlphaInfo,
    CGImageByteOrderInfo,
};
use objc2_core_graphics::{CGPath, CGPathElement, CGPathElementType};
use objc2_core_text::{CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromData};
use skrifa::{FontRef, MetadataProvider, instance::NormalizedCoord};
use std::{collections::HashMap, ptr::NonNull};

#[derive(Default)]
pub(super) struct Fonts {
    descriptors: HashMap<(u64, u32), Option<CFRetained<CTFontDescriptor>>>,
    fonts: HashMap<u64, Option<CFRetained<CTFont>>>,
    bytes: usize,
    canvas: Option<Canvas>,
}

const MAX_BYTES: usize = 16 << 20;
const MAX_FACES: usize = 64;

fn descriptor(bytes: &[u8], index: u32) -> Option<CFRetained<CTFontDescriptor>> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: Core Text returns a retained array of CTFontDescriptor objects.
    // The data belongs to Core Foundation, independent of the borrowed bytes.
    let list = unsafe {
        let list = CTFontManagerCreateFontDescriptorsFromData(&data);
        CFRetained::cast_unchecked::<CFArray<CTFontDescriptor>>(list)
    };
    list.get(index as usize)
}

fn sized(
    font: &FontRef<'_>,
    coords: &[NormalizedCoord],
    size: f32,
    mut desc: CFRetained<CTFontDescriptor>,
) -> Option<CFRetained<CTFont>> {
    // Core Text takes design coordinates. Undo the normalization used by
    // the shaper, including a possible non-linear avar mapping.
    let axes = font.axes();
    if axes.len() > 16 {
        return None;
    }
    for (i, axis) in axes.iter().enumerate() {
        let coord = coords.get(i).copied().unwrap_or_default();
        let t = coord.to_f32();
        let def = axis.default_value();
        let (mut low, mut high) = if t < 0.0 {
            (axis.min_value(), def)
        } else {
            (def, axis.max_value())
        };
        let mut value = def + t * (high - low);
        if font.table_data(skrifa::Tag::new(b"avar")).is_some() && t != 0.0 {
            let mut result = [Default::default(); 16];
            for _ in 0..20 {
                axes.location_to_slice([(axis.tag(), value)], &mut result[..axes.len()]);
                if result[i] == coord {
                    break;
                }
                if result[i] < coord {
                    low = value;
                } else {
                    high = value;
                }
                value = (low + high) * 0.5;
            }
        }
        // Many design coordinates (for example a requested weight)
        // are integers. Recover them exactly when they map to the same
        // normalized location instead of introducing sub-unit mask drift.
        if value.fract() != 0.0 {
            let mut result = [Default::default(); 16];
            axes.location_to_slice([(axis.tag(), value.round())], &mut result[..axes.len()]);
            if result[i] == coord {
                value = value.round();
            }
        }
        let id = CFNumber::new_i32(u32::from_be_bytes(axis.tag().to_be_bytes()) as i32);
        // SAFETY: the axis identifier and value came from this exact face.
        desc = unsafe { desc.copy_with_variation(&id, value as f64) };
    }
    // SAFETY: a live descriptor, finite point size and no custom matrix.
    Some(unsafe { CTFont::with_font_descriptor(&desc, f64::from(size), std::ptr::null()) })
}

impl Fonts {
    pub(super) fn bounds(&mut self, face: &Face<'_>, glyph: u32) -> Option<Rect> {
        let font = self.font(face)?;
        // SAFETY: The font is retained and the transform is the identity.
        let path = unsafe { font.path_for_glyph(glyph.try_into().ok()?, std::ptr::null())? };
        let rect = CGPath::bounding_box(Some(&path));
        let x = rect.origin.x;
        let y = -rect.origin.y;
        let bounds = Rect::new(x, y - rect.size.height, x + rect.size.width + 1., y).expand();
        (bounds.is_finite() && bounds.width() <= 1024. && bounds.height() <= 1024.)
            .then_some(bounds)
    }

    pub(super) fn font(&mut self, face: &Face<'_>) -> Option<CFRetained<CTFont>> {
        if let Some(font) = self.fonts.get(&face.key) {
            return font.clone();
        }
        let bytes = face.data.data.data();
        let key = (face.data.data.id(), face.data.index);
        if let Some(d) = crate::fonts::han::descriptor(face.data) {
            let font = sized(&face.font, &face.coords, face.size, d);
            if self.fonts.len() >= MAX_FACES {
                self.fonts.clear();
            }
            self.fonts.insert(face.key, font.clone());
            return font;
        }
        if bytes.len() > MAX_BYTES {
            return None;
        }
        if !self.descriptors.contains_key(&key) {
            if self.bytes + bytes.len() > MAX_BYTES || self.descriptors.len() >= MAX_FACES {
                self.descriptors.clear();
                self.fonts.clear();
                self.bytes = 0;
            }
            self.descriptors
                .insert(key, descriptor(bytes, face.data.index));
            self.bytes += bytes.len();
        }
        let font = self
            .descriptors
            .get(&key)?
            .clone()
            .and_then(|d| sized(&face.font, &face.coords, face.size, d));
        if self.fonts.len() >= MAX_FACES {
            self.fonts.clear();
        }
        self.fonts.insert(face.key, font.clone());
        font
    }

    pub(super) fn mask(
        &mut self,
        face: &Face<'_>,
        glyph: u32,
        phase: u8,
        bounds: Rect,
    ) -> Option<Mask> {
        if face.lcd || face.embolden != 0.0 || face.skew != 0.0 {
            return None;
        }
        let font = self.font(face)?;
        let glyph = u16::try_from(glyph).ok()?;
        // SAFETY: font is retained for this operation.
        if glyph as isize >= unsafe { font.glyph_count() } {
            return None;
        }
        let rect = bounds.inflate(2., 2.);
        let w = rect.width() as usize;
        let h = rect.height() as usize;
        if self
            .canvas
            .as_ref()
            .is_none_or(|c| c.width < w || c.height < h)
        {
            self.canvas = Some(Canvas::new(w.next_power_of_two(), h.next_power_of_two())?);
        }
        let canvas = self.canvas.as_mut()?;
        let pos = CGPoint::new(
            f64::from(phase) * 0.25 - rect.x0,
            canvas.height as f64 + rect.y0,
        );
        CGContext::set_should_smooth_fonts(Some(&canvas.context), face.smooth);
        let mut data = canvas.draw(&font, glyph, pos, w, h, face.smooth)?;
        // The guard pixels are needed while drawing, but they must not
        // make text inside a clip appear to cross the clip edge.
        let first = data.iter().position(|&v| v != 0)? / w;
        let last = data.iter().rposition(|&v| v != 0)? / w;
        let (mut start, mut end) = (w, 0);
        for row in data[first * w..(last + 1) * w].chunks_exact(w) {
            if let Some(x) = row.iter().position(|&v| v != 0) {
                start = start.min(x);
                end = end.max(row.iter().rposition(|&v| v != 0)? + 1);
            }
        }
        let width = end - start;
        let height = last + 1 - first;
        for y in 0..height {
            let src = (first + y) * w + start;
            data.copy_within(src..src + width, y * width);
        }
        data.truncate(width * height);
        Some(Mask {
            left: rect.x0 as i32 + start as i32,
            top: rect.y0 as i32 + first as i32,
            width: width as u32,
            height: height as u32,
            data: data.into_boxed_slice(),
            smoothed: face.smooth,
        })
    }
}

struct Canvas {
    context: CFRetained<CGContext>,
    width: usize,
    height: usize,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Option<Self> {
        let space = CGColorSpace::new_device_rgb()?;
        let info = CGImageAlphaInfo::NoneSkipLast.0 | CGImageByteOrderInfo::Order32Big.0;
        // SAFETY: a null data pointer asks Core Graphics to own the buffer.
        // The caller bounds the dimensions. Each pixel is four bytes.
        let context = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                info,
            )
        }?;
        let ctx = Some(&*context);
        // SAFETY: initialize the full storage including the unused byte of
        // each RGBX pixel and any columns outside the first glyph.
        let raw = NonNull::new(CGBitmapContextGetData(ctx))?;
        unsafe {
            raw.as_ptr()
                .cast::<u8>()
                .write_bytes(255, width * height * 4)
        };
        CGContext::set_allows_antialiasing(ctx, true);
        CGContext::set_should_antialias(ctx, true);
        CGContext::set_allows_font_smoothing(ctx, true);
        CGContext::set_should_smooth_fonts(ctx, true);
        CGContext::set_allows_font_subpixel_positioning(ctx, true);
        CGContext::set_should_subpixel_position_fonts(ctx, true);
        CGContext::set_allows_font_subpixel_quantization(ctx, false);
        CGContext::set_should_subpixel_quantize_fonts(ctx, false);
        Some(Self {
            context,
            width,
            height,
        })
    }

    fn draw(
        &mut self,
        font: &CTFont,
        glyph: u16,
        position: CGPoint,
        w: usize,
        h: usize,
        smooth: bool,
    ) -> Option<Vec<u8>> {
        let ctx = Some(&*self.context);
        let rect = CGRect::new(
            CGPoint::new(0., (self.height - h) as f64),
            CGSize::new(w as f64, h as f64),
        );
        CGContext::set_rgb_fill_color(ctx, 1., 1., 1., 1.);
        CGContext::fill_rect(ctx, rect);
        CGContext::set_rgb_fill_color(ctx, 0., 0., 0., 1.);
        // SAFETY: one glyph and one position are live for the synchronous call.
        unsafe {
            font.draw_glyphs(
                NonNull::from(&glyph),
                NonNull::from(&position),
                1,
                &self.context,
            )
        };
        CGContext::flush(ctx);
        let raw = NonNull::new(CGBitmapContextGetData(ctx))?;
        // SAFETY: the canvas has a stride of width * 4. No other code can
        // draw while this method reads the first h rows into an owned mask.
        let rows =
            unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<u8>(), self.width * 4 * h) };
        let mut data = Vec::with_capacity(w * h);
        for row in rows.chunks_exact(self.width * 4) {
            data.extend(row[..w * 4].chunks_exact(4).map(|p| {
                // Undo the square-root transfer on smoothed RGB masks.
                let bg = u32::from(p[0]);
                255 - if smooth {
                    ((bg * bg + 128) / 255) as u8
                } else {
                    p[0]
                }
            }));
        }
        Some(data)
    }
}

// Halve each channel before reducing the colour to the discrete mask
// gamma tables. Halving an already quantized luminance changes the
// selected table for saturated colours.
pub(super) fn transfer(color: [u8; 4], how: super::TextRendering) -> std::sync::Arc<[u8; 256]> {
    let (rgb, settings) = if how == super::TextRendering::PLAIN {
        (
            color.map(|v| v / 2),
            super::TextRendering { gamma: 0., ..how },
        )
    } else {
        (color, how)
    };
    super::table(super::table_values(rgb, false)[1], settings)
}

// Rotations, strokes and large text go through the normal scene painter.
// A native-only face needs Core Text to supply the outlines there too.
pub(crate) fn draw_paths(painter: &mut impl PaintScene, cmd: &GlyphRunCommand, transform: Affine) {
    let data = &cmd.font_data;
    let Ok(face) = FontRef::from_index(data.data.data(), data.index) else {
        return;
    };
    let coords: Vec<_> = cmd
        .normalized_coords
        .iter()
        .map(|v| NormalizedCoord::from_bits(*v))
        .collect();
    let Some(font) =
        crate::fonts::han::descriptor(data).and_then(|d| sized(&face, &coords, cmd.font_size, d))
    else {
        return;
    };
    for glyph in &cmd.glyphs {
        let Ok(id) = glyph.id.try_into() else {
            continue;
        };
        // SAFETY: font is retained, and a null transform requests the original path.
        let Some(path) = (unsafe { font.path_for_glyph(id, std::ptr::null()) }) else {
            continue;
        };
        let mut shape = BezPath::new();
        // SAFETY: apply calls the function synchronously with this exclusive
        // borrow. The callback does not retain the pointer or any CG elements.
        unsafe {
            CGPath::apply(
                Some(&path),
                std::ptr::from_mut(&mut shape).cast(),
                Some(path_element),
            )
        };
        let tr = transform
            * cmd.transform
            * Affine::translate((f64::from(glyph.x), f64::from(glyph.y)))
            * cmd.glyph_transform.unwrap_or(Affine::IDENTITY);
        match &cmd.style {
            peniko::Style::Fill(fill) => painter.fill(
                *fill,
                tr,
                cmd.brush.as_ref(),
                None,
                &shape,
                cmd.anti_aliasing,
            ),
            peniko::Style::Stroke(stroke) => painter.stroke(
                stroke,
                tr,
                cmd.brush.as_ref(),
                None,
                &shape,
                cmd.anti_aliasing,
            ),
        }
    }
}

unsafe extern "C-unwind" fn path_element(
    info: *mut std::ffi::c_void,
    element: NonNull<CGPathElement>,
) {
    use CGPathElementType as Kind;
    // SAFETY: CGPathApply guarantees a live element and the documented
    // point count for each kind. The context is the borrowed destination.
    let out = unsafe { &mut *info.cast::<BezPath>() };
    let el = unsafe { element.as_ref() };
    let p = |i| {
        let point = unsafe { *el.points.as_ptr().add(i) };
        (point.x, -point.y)
    };
    match el.r#type {
        Kind::MoveToPoint => out.move_to(p(0)),
        Kind::AddLineToPoint => out.line_to(p(0)),
        Kind::AddQuadCurveToPoint => out.quad_to(p(0), p(1)),
        Kind::AddCurveToPoint => out.curve_to(p(0), p(1), p(2)),
        Kind::CloseSubpath => out.close_path(),
        _ => {}
    }
}
