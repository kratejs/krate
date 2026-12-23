//! CPU painting of a laid-out document.

use anyrender::ImageRenderer;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::BaseDocument;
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
    let mut renderer = VelloCpuImageRenderer::new(w, h);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    renderer.render_to_vec(
        |scene| blitz_paint::paint_scene(scene, doc, scale, w, h, 0, 0),
        &mut rgba,
    );
    crate::tiles::over_white(&mut rgba);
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
