//! Opaque sRGB gradients. Compute coverage with the normal path painter,
//! but keep interpolation at floating-point precision until the final
//! ordered dither. Only allocate the portion of the ramp in this raster.
use super::{Frame, picture};
use anyrender::recording::FillCommand;
use anyrender::{Paint, PaintScene};
use kurbo::{Affine, Point, Rect, Shape};
use peniko::color::{ColorSpaceTag, Srgb};
use peniko::{Extend, GradientKind, ImageQuality};

/// Anchor the pattern to the page, or to the viewport for fixed layers.
/// Partial repaints must sample the same thresholds as a complete tile.
pub(super) fn anchor(frame: &Frame, command: u32) -> (i64, i64) {
    let layer = frame.layers.partition_point(|layer| layer.end <= command);
    if frame.layers.get(layer).is_some_and(|l| l.fixed) {
        (-(frame.origin.0 as i64), -(frame.origin.1 as i64))
    } else {
        frame.page_origin
    }
}

// In Chromium's software captures the 8x8 threshold pattern restarts
// at pixel 255 and then every 254 pixels across the page.
fn coordinate(v: i64) -> u32 {
    let tile = (v - 1).max(0) / 254;
    (v - tile * 254) as u32 & 7
}

fn threshold(x: u32, y: u32) -> f64 {
    // Interleave three pairs of low bits in order of decreasing weight.
    let n = (x & 1) * 48 ^ (y & 1) * 32 ^ (x & 2) * 6 ^ (y & 2) * 4 ^ (x >> 2) * 3 ^ (y >> 2) * 2;
    (f64::from(n) + 0.5) / 64.0
}

pub(super) fn fill(
    painter: &mut impl PaintScene,
    cmd: &FillCommand,
    frame: &Frame,
    index: u32,
    origin: (i32, i32),
    size: (u32, u32),
) -> bool {
    let Paint::Gradient(g) = &cmd.brush else {
        return false;
    };
    if g.interpolation_cs != ColorSpaceTag::Srgb
        || !(2..=16).contains(&g.stops.len())
        || g.stops
            .windows(2)
            .any(|pair| pair[0].offset >= pair[1].offset)
        || g.stops.first().unwrap().offset != 0.0
        || g.stops.last().unwrap().offset != 1.0
        || g.extend == Extend::Reflect
    {
        return false;
    }
    let mut colors = [[0.0; 3]; 16];
    for (color, stop) in colors.iter_mut().zip(g.stops.iter()) {
        let [r, g, b, a] = stop.color.to_alpha_color::<Srgb>().components;
        if a != 1.0 || !stop.offset.is_finite() {
            return false;
        }
        *color = [r, g, b].map(|v| f64::from(v) * 255.);
    }
    let inverse = (cmd.transform * cmd.brush_transform.unwrap_or(Affine::IDENTITY)).inverse();
    if !inverse.is_finite() {
        return false;
    }
    let area = Rect::from_origin_size(
        (f64::from(origin.0), f64::from(origin.1)),
        (f64::from(size.0), f64::from(size.1)),
    )
    .intersect(cmd.transform.transform_rect_bbox(cmd.shape.bounding_box()))
    .expand();
    if area.is_zero_area() {
        return true;
    }
    let (w, h) = (area.width() as u32, area.height() as u32);
    if w == 0 || h == 0 || w > 4096 || h > 4096 || w * h > 1_048_576 {
        return false;
    }
    let (ax, ay) = anchor(frame, index);
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    let start = inverse * Point::new(area.x0 + 0.5, area.y0 + 0.5);
    let [a, b, c, d, _, _] = inverse.as_coeffs();
    let (dx, dy) = (kurbo::Vec2::new(a, b), kurbo::Vec2::new(c, d));
    let (base, step_x, step_y, radial) = match g.kind {
        GradientKind::Linear(pos) => {
            let dir = pos.end - pos.start;
            let len = dir.hypot2();
            if len <= 0. || !len.is_finite() {
                return false;
            }
            (
                (start - pos.start).dot(dir) / len,
                dx.dot(dir) / len,
                dy.dot(dir) / len,
                None,
            )
        }
        GradientKind::Radial(pos)
            if pos.start_center == pos.end_center
                && pos.start_radius == 0.
                && pos.end_radius > 0. =>
        {
            (
                0.,
                0.,
                0.,
                Some((start - pos.start_center, f64::from(pos.end_radius))),
            )
        }
        _ => return false,
    };
    let phases: Vec<_> = (0..w)
        .map(|x| coordinate(ax + area.x0 as i64 + i64::from(x)))
        .collect();
    for y in 0..h {
        let row = coordinate(ay + area.y0 as i64 + i64::from(y));
        let fy = f64::from(y);
        for (x, &phase) in phases.iter().enumerate() {
            let fx = x as f64;
            let t = if let Some((v, radius)) = radial {
                (v + dx * fx + dy * fy).hypot2().sqrt() / radius
            } else {
                base + step_x * fx + step_y * fy
            };
            let t = if g.extend == Extend::Repeat {
                t.rem_euclid(1.)
            } else {
                t.clamp(0., 1.)
            };
            let mut i = 1;
            while i + 1 < g.stops.len() && t > f64::from(g.stops[i].offset) {
                i += 1
            }
            let lo = f64::from(g.stops[i - 1].offset);
            let f = (t - lo) / (f64::from(g.stops[i].offset) - lo);
            let bias = threshold(phase, row);
            for k in 0..3 {
                let a = colors[i - 1][k];
                data.push((a + (colors[i][k] - a) * f + bias) as u8);
            }
            data.push(255);
        }
    }
    let image = picture(data, w, h, (0., 0.))
        .image
        .with_quality(ImageQuality::Low);
    let shift = Affine::translate((-f64::from(origin.0), -f64::from(origin.1)));
    let brush = cmd.transform.inverse() * Affine::translate(area.origin().to_vec2());
    painter.fill(
        cmd.fill,
        shift * cmd.transform,
        Paint::Image(image.as_ref()),
        Some(brush),
        &cmd.shape,
        cmd.anti_aliasing,
    );
    true
}
