//! CPU painting of a laid-out document.

use anyrender::{AntiAliasing, PaintScene, Scene};
use blitz_dom::BaseDocument;
use kurbo::{Affine, Rect};
use std::io::Write;

/// The largest side of a picture. The CPU renderer addresses pixels with
/// 16 bits; the tiled raster has no such limit but the buffer has.
pub const MAX_SIDE: u32 = 32_000;

/// Opaque RGBA8 pixels.
#[derive(Clone, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Set when the page was taller or wider than the renderer can address.
    pub truncated: bool,
}

/// Opaque tiles already composite over white. Record a dark canvas as a
/// fill below the author's backgrounds so it also participates in tile keys
/// and damage tracking. The root uses the same scheme as its scrollbars.
pub(crate) fn canvas_scene(doc: &BaseDocument, width: u32, height: u32) -> Scene {
    let mut scene = Scene::new();
    if doc
        .try_root_element()
        .is_some_and(|root| doc.scrollbar_dark(root.id))
    {
        scene.fill(
            peniko::Fill::NonZero,
            Affine::IDENTITY,
            peniko::Color::from_rgb8(18, 18, 18),
            None,
            &Rect::new(0.0, 0.0, f64::from(width), f64::from(height)),
            AntiAliasing::Enabled,
        );
    }
    scene
}

pub fn render(doc: &mut BaseDocument, width: u32, height: u32, scale: f64) -> Image {
    let w = width.clamp(1, MAX_SIDE);
    let h = height.clamp(1, MAX_SIDE);
    let frame = crate::tiles::Frame::record(doc, w, h, scale);
    Image {
        width: w,
        height: h,
        rgba: crate::tiles::raster_frame(&frame),
        truncated: w != width || h != height,
    }
}

/// One raster of the whole area, without tiles. Only for checking the
/// tiles against: see `tiles::raster_frame` for why the two differ.
pub fn render_whole(doc: &mut BaseDocument, width: u32, height: u32, scale: f64) -> Image {
    let w = width.clamp(1, MAX_SIDE);
    let h = height.clamp(1, MAX_SIDE);
    let mut scene = canvas_scene(doc, w, h);
    // Keep the fixed-layer markers so the whole raster uses the same
    // page and viewport origins for dither as the individual tiles.
    let scroll = doc.viewport_scroll();
    let offset = (
        (scroll.x * scale).round() as i64,
        (scroll.y * scale).round() as i64,
    );
    blitz_paint::paint_scene_with_surfaces(
        &mut scene,
        doc,
        scale,
        w,
        h,
        0.0,
        0.0,
        Some(crate::tiles::raster_surface),
    );
    let rgba = crate::tiles::raster_scene(scene, w, h, scale, offset, true);
    Image {
        width: w,
        height: h,
        rgba,
        truncated: w != width || h != height,
    }
}

impl Image {
    pub fn write_png(&self, out: impl Write) -> Result<(), png::EncodingError> {
        let mut enc = png::Encoder::new(out, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header()?.write_image_data(&self.rgba)
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({} by {})", self.width, self.height)
    }
}
