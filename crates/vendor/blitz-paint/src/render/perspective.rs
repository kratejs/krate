//! A flat subtree can be viewed through a projective transform even
//! though PaintScene only exposes affine transforms. Paint in local
//! coordinates first, then map the result into the parent's plane.

use super::{BlitzDomPainter, border_image, create_css_rect, decoration_bounds};
use anyrender::{Paint, PaintScene, Scene, recording::RenderCommand};
use blitz_dom::{Node, PlaneTransform};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Vec2};
use peniko::{Blob, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality};
use std::sync::Arc;

// Bound both live raster sizes and total per-recording work, including
// nested transforms. No CSS dimension is directly used as a buffer size.
const MAX_SIDE: f64 = 8192.;
const MAX_PIXELS: usize = 4 * 1024 * 1024;
const FRAME_PIXELS: usize = 16 * 1024 * 1024;
const MAX_DEPTH: u8 = 8;

fn dimensions(area: Rect) -> Option<(u32, u32, usize)> {
    let (w, h) = (area.width(), area.height());
    if !area.is_finite() || w < 1. || h < 1. || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    let count = w as usize * h as usize;
    (count <= MAX_PIXELS).then_some((w as u32, h as u32, count))
}

impl BlitzDomPainter<'_, '_> {
    pub(super) fn draw_projected(
        &self,
        scene: &mut impl PaintScene,
        node: &Node,
        projection: PlaneTransform,
        parent: Affine,
        clip: Rect,
        raster: crate::SurfaceRasterizer,
    ) {
        let depth = self.surface_depth.get();
        if depth >= MAX_DEPTH {
            return;
        }
        let Some(inverse) = projection.inverse() else {
            return;
        };
        let placement = self.node_transform(node, parent);
        if placement.determinant() == 0. {
            return;
        }
        let initial = Vec2::new(self.initial_x, self.initial_y);
        let visible = placement.inverse().transform_rect_bbox(clip + initial);
        // Keep a sampling margin around the portion of the surface that
        // can reach the viewport, including children outside the box.
        let Some(style) = node.primary_styles() else {
            return;
        };
        let frame = create_css_rect(&style, node.final_layout(), self.scale);
        let mut ink = node
            .scrollable_overflow()
            .union(decoration_bounds(&style, &frame, self.scale));
        ink = ink.union(border_image::area(
            &style,
            frame.border_box,
            frame.border_width,
            self.scale,
        ));
        let source = ink
            .inset(1.)
            .intersect(inverse.transform_rect_bbox(visible).inset(2.))
            .expand();
        let target = projection
            .transform_rect_bbox(source)
            .intersect(visible)
            .expand();
        let Some((w, h, source_count)) = dimensions(source) else {
            return;
        };
        let Some((tw, th, target_count)) = dimensions(target) else {
            return;
        };
        let reserved = self.surface_pixels.get() + source_count + target_count;
        if reserved > FRAME_PIXELS {
            return;
        }
        self.surface_pixels.set(reserved);
        self.surface_depth.set(depth + 1);
        let mut local = Scene::new();
        let location = node.final_layout().location;
        let at = Vec2::new(f64::from(location.x), f64::from(location.y)) * self.scale;
        self.render_flat_element(
            &mut local,
            node.id,
            Affine::translate(-at - source.origin().to_vec2()),
            Rect::new(0., 0., w as f64, h as f64) - initial,
        );
        self.surface_depth.set(depth);
        if local.commands.is_empty() {
            return;
        }

        // Lines remain lines under perspective. Preserve vector coverage
        // at the boundary of a single solid polygon, without resampling.
        if let [RenderCommand::Fill(fill)] = local.commands.as_slice()
            && let Paint::Solid(color) = fill.brush
            && let Some(path) = polygon(&fill.shape, fill.transform, source, projection)
        {
            scene.fill(fill.fill, placement, color, None, &path, fill.anti_aliasing);
            return;
        }

        let pixels = raster(local, w, h, self.scale);
        if pixels.len() != source_count * 4 {
            return;
        }
        let mut out = vec![0; target_count * 4];
        for (i, pixel) in out.chunks_exact_mut(4).enumerate() {
            let x = target.x0 + (i % tw as usize) as f64 + 0.5;
            let y = target.y0 + (i / tw as usize) as f64 + 0.5;
            if let Some(p) = inverse.project(Point::new(x, y)) {
                let p = p - source.origin().to_vec2();
                if p.x >= 0. && p.y >= 0. && p.x < w as f64 && p.y < h as f64 {
                    sample(&pixels, w as usize, h as usize, p, pixel);
                }
            }
        }
        let image = ImageBrush::new(ImageData {
            data: Blob::new(Arc::new(out)),
            format: ImageFormat::Rgba8,
            alpha_type: ImageAlphaType::AlphaPremultiplied,
            width: tw,
            height: th,
        })
        .with_quality(ImageQuality::Low);
        scene.draw_image(
            image.as_ref(),
            placement * Affine::translate(target.origin().to_vec2()),
        );
    }
}

fn polygon(
    path: &BezPath,
    local: Affine,
    src: Rect,
    projection: PlaneTransform,
) -> Option<BezPath> {
    let map = |p| {
        let point = projection.project(local * p + src.origin().to_vec2())?;
        (point.x.abs().max(point.y.abs()) <= MAX_SIDE).then_some(point)
    };
    let mut poly = BezPath::new();
    for el in path.iter() {
        match el {
            PathEl::MoveTo(p) => poly.move_to(map(p)?),
            PathEl::LineTo(p) => poly.line_to(map(p)?),
            PathEl::ClosePath => poly.close_path(),
            _ => return None,
        }
    }
    Some(poly)
}

/// Bilinear filtering of premultiplied channels avoids coloured fringes
/// where the projected group meets the page behind it.
fn sample(pixels: &[u8], w: usize, h: usize, p: Point, out: &mut [u8]) {
    let x = (p.x - 0.5).max(0.);
    let y = (p.y - 0.5).max(0.);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x.fract() as f32, y.fract() as f32);
    for (channel, byte) in out.iter_mut().enumerate() {
        let read = |x, y| pixels[4 * (y * w + x) + channel] as f32;
        let row = |y| read(x0, y) * (1. - fx) + read(x1, y) * fx;
        *byte = (row(y0) * (1. - fy) + row(y1) * fy).round() as u8;
    }
}
