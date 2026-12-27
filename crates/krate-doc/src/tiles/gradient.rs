//! CSS gradients. Compute coverage with the normal path painter,
//! but keep interpolation at floating-point precision until the final
//! ordered dither. Only allocate the portion of the ramp in this raster.
use super::{Frame, picture};
use anyrender::recording::{FillCommand, RenderCommand};
use anyrender::{Paint, PaintScene};
use kurbo::{Affine, Point, Rect, Shape, Vec2};
use peniko::color::{ColorSpaceTag, Interpolator, Srgb};
use peniko::{Extend, Gradient, GradientKind, ImageQuality, InterpolationAlphaSpace};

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

/// Inverse mapping from the raster to the position along the CSS ramp.
enum Geometry {
    Linear { base: f64, x: f64, y: f64 },
    Radial { offset: Vec2, radius: f64 },
    Sweep { offset: Vec2, start: f64, span: f64 },
}

impl Geometry {
    fn new(kind: GradientKind, start: Point, dx: Vec2, dy: Vec2) -> Option<Self> {
        match kind {
            GradientKind::Linear(pos) => {
                let dir = pos.end - pos.start;
                let len = dir.hypot2();
                (len > 0. && len.is_finite()).then(|| Self::Linear {
                    base: (start - pos.start).dot(dir) / len,
                    x: dx.dot(dir) / len,
                    y: dy.dot(dir) / len,
                })
            }
            GradientKind::Radial(pos)
                if pos.start_center == pos.end_center
                    && pos.start_radius == 0.
                    && pos.end_radius > 0. =>
            {
                Some(Self::Radial {
                    offset: start - pos.start_center,
                    radius: f64::from(pos.end_radius),
                })
            }
            GradientKind::Sweep(pos) if pos.end_angle > pos.start_angle => Some(Self::Sweep {
                offset: start - pos.center,
                start: f64::from(pos.start_angle),
                span: f64::from(pos.end_angle - pos.start_angle),
            }),
            _ => None,
        }
    }

    fn position(&self, x: f64, y: f64, dx: Vec2, dy: Vec2) -> f64 {
        match *self {
            Self::Linear { base, x: a, y: b } => base + a * x + b * y,
            Self::Radial { offset, radius } => (offset + dx * x + dy * y).hypot2().sqrt() / radius,
            Self::Sweep {
                offset,
                start,
                span,
            } => {
                let v = offset + dx * x + dy * y;
                (v.y.atan2(v.x).rem_euclid(std::f64::consts::TAU) - start) / span
            }
        }
    }
}

/// Keep coincident stops. A position exactly on a hard stop takes the
/// colour on the right, and no zero-length segment is interpolated.
fn sample(g: &Gradient, colors: &[[f64; 4]], mixes: &[Interpolator], t: f64) -> [f64; 4] {
    let t = if g.extend == Extend::Repeat {
        t.rem_euclid(1.)
    } else {
        t
    };
    let i = g.stops.partition_point(|s| f64::from(s.offset) <= t);
    if i == 0 {
        return colors[0];
    }
    if i == g.stops.len() {
        return colors[i - 1];
    }
    let a = &g.stops[i - 1];
    let b = &g.stops[i];
    let amount = (t - f64::from(a.offset)) / (f64::from(b.offset) - f64::from(a.offset));
    if g.interpolation_cs == ColorSpaceTag::Srgb {
        return std::array::from_fn(|k| {
            let start = colors[i - 1][k];
            start + (colors[i][k] - start) * amount
        });
    }
    let [r, g, b, a] = mixes[i - 1]
        .eval(amount as f32)
        .to_alpha_color::<Srgb>()
        .components;
    premultiply(r, g, b, a)
}

fn premultiply(r: f32, g: f32, b: f32, a: f32) -> [f64; 4] {
    [r, g, b, 1.].map(|v| f64::from(v) * f64::from(a) * 255.)
}

// Two consecutive CSS backgrounds can share a raster when they cover the
// same whole pixels. Retain the normal painter for partial coverage,
// blending, non-rectangular clips and independently composited layers.
fn overlay<'a>(frame: &'a Frame, commands: &[u32]) -> Option<&'a FillCommand> {
    let &i = commands.first()?;
    let scene = &frame.scene.commands;
    let RenderCommand::Fill(base) = &scene[i as usize] else {
        return None;
    };
    // A solid colour has no clip of its own. A gradient has an extra
    // PushClipLayer/PopLayer around the fill, which we reuse for both.
    let offset = match &base.brush {
        Paint::Solid(color) if color.components[3] == 1. => 1,
        Paint::Gradient(bg) if i > 0 => {
            let RenderCommand::PushClipLayer(a) = &scene[i as usize - 1] else {
                return None;
            };
            if !matches!(scene.get(i as usize + 1), Some(RenderCommand::PopLayer))
                || a.transform != base.transform
                || a.clip != base.shape
                || !bg.stops.iter().all(|s| s.color.components[3] == 1.)
            {
                return None;
            }
            2
        }
        _ => return None,
    };
    if !commands
        .get(..offset + 3)?
        .iter()
        .copied()
        .eq(i..i + offset as u32 + 3)
    {
        return None;
    }
    let start = i as usize + offset;
    let [
        RenderCommand::PushClipLayer(b),
        RenderCommand::Fill(top),
        RenderCommand::PopLayer,
    ] = &scene[start..start + 3]
    else {
        return None;
    };
    let Paint::Gradient(fg) = &top.brush else {
        return None;
    };
    let [_, xy, yx, _, _, _] = base.transform.as_coeffs();
    if xy != 0.
        || yx != 0.
        || base.transform != top.transform
        || b.transform != base.transform
        || b.clip != base.shape
        || base.shape != top.shape
        || !super::is_rect(&base.shape)
        || anchor(frame, i) != anchor(frame, i + offset as u32 + 1)
        || !fg.stops.iter().any(|s| s.color.components[3] < 1.)
    {
        return None;
    }
    let bounds = base
        .transform
        .transform_rect_bbox(base.shape.bounding_box());
    (bounds == bounds.round()).then_some(top)
}

pub(super) fn fill(
    painter: &mut impl PaintScene,
    cmd: &FillCommand,
    frame: &Frame,
    commands: &[u32],
    origin: (i32, i32),
    size: (u32, u32),
) -> Option<u32> {
    let backing = match &cmd.brush {
        Paint::Solid(color) => Some((overlay(frame, commands)?, color.to_rgba8())),
        Paint::Gradient(_) => None,
        _ => return None,
    };
    let index = commands[0];
    let area = Rect::from_origin_size(
        (f64::from(origin.0), f64::from(origin.1)),
        (f64::from(size.0), f64::from(size.1)),
    )
    .intersect(cmd.transform.transform_rect_bbox(cmd.shape.bounding_box()))
    .expand();
    if area.is_zero_area() {
        return Some(index + 1);
    }
    let (w, h) = (area.width() as u32, area.height() as u32);
    if w == 0 || h == 0 || w > 4096 || h > 4096 || w * h > 1_048_576 {
        return None;
    }
    let anchor = anchor(frame, index);
    let mut data = Vec::new();
    let next = if let Some((top, color)) = backing {
        data = [color.r, color.g, color.b, 255].repeat((w * h) as usize);
        if !raster(top, area, anchor, &mut data) {
            return None;
        }
        index + 4
    } else {
        if !raster(cmd, area, anchor, &mut data) {
            return None;
        }
        // The final PopLayer closes the identical clip that is already open.
        if let Some(top) = overlay(frame, commands)
            && raster(top, area, anchor, &mut data)
        {
            index + 4
        } else {
            index + 1
        }
    };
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
    Some(next)
}

fn raster(cmd: &FillCommand, area: Rect, (ax, ay): (i64, i64), data: &mut Vec<u8>) -> bool {
    let Paint::Gradient(g) = &cmd.brush else {
        return false;
    };
    if !(2..=64).contains(&g.stops.len())
        || g.stops
            .windows(2)
            .any(|pair| pair[0].offset > pair[1].offset)
        || g.stops.first().unwrap().offset != 0.0
        || g.stops.last().unwrap().offset != 1.0
        || g.extend == Extend::Reflect
        || g.interpolation_alpha_space != InterpolationAlphaSpace::Premultiplied
        // The native sweep rasterizer handles exact angular seams.
        || (matches!(g.kind, GradientKind::Sweep(_))
            && g.stops.windows(2).any(|s| s[0].offset == s[1].offset))
    {
        return false;
    }
    let mut colors = [[0.0; 4]; 64];
    for (color, stop) in colors.iter_mut().zip(g.stops.iter()) {
        let [r, g, b, a] = stop.color.to_alpha_color::<Srgb>().components;
        if !(0.0..=1.0).contains(&a) || !stop.offset.is_finite() {
            return false;
        }
        *color = premultiply(r, g, b, a);
    }
    let inverse = (cmd.transform * cmd.brush_transform.unwrap_or(Affine::IDENTITY)).inverse();
    if !inverse.is_finite() {
        return false;
    }
    let (w, h) = (area.width() as u32, area.height() as u32);
    let over = !data.is_empty();
    if !over {
        data.reserve_exact((w * h * 4) as usize);
    }
    let start = inverse * Point::new(area.x0 + 0.5, area.y0 + 0.5);
    let [a, b, c, d, _, _] = inverse.as_coeffs();
    let (dx, dy) = (kurbo::Vec2::new(a, b), kurbo::Vec2::new(c, d));
    let Some(geometry) = Geometry::new(g.kind, start, dx, dy) else {
        return false;
    };
    let mixes: Vec<_> = if g.interpolation_cs == ColorSpaceTag::Srgb {
        Vec::new()
    } else {
        g.stops
            .windows(2)
            .map(|s| {
                s[0].color
                    .interpolate(s[1].color, g.interpolation_cs, g.hue_direction)
            })
            .collect()
    };
    let lookup = |t| sample(g, &colors, &mixes, t);
    // An axis-aligned ramp shares the same floating point sample along
    // a row or column. Only the final threshold depends on both axes.
    let horizontal = match geometry {
        Geometry::Linear { base, x, y: 0. } => Some(
            (0..w)
                .map(|i| lookup(base + x * f64::from(i)))
                .collect::<Vec<_>>(),
        ),
        _ => None,
    };
    let phases: Vec<_> = (0..w)
        .map(|x| coordinate(ax + area.x0 as i64 + i64::from(x)))
        .collect();
    for y in 0..h {
        let row = coordinate(ay + area.y0 as i64 + i64::from(y));
        let fy = f64::from(y);
        let vertical = match geometry {
            Geometry::Linear { base, x: 0., y } => Some(lookup(base + y * fy)),
            _ => None,
        };
        for (x, &phase) in phases.iter().enumerate() {
            let [r, g, b, alpha] = if let Some(ramp) = &horizontal {
                ramp[x]
            } else if let Some(color) = vertical {
                color
            } else {
                lookup(geometry.position(x as f64, fy, dx, dy))
            };
            let bias = threshold(phase, row);
            if over {
                // Keep foreground colour and alpha at full precision until
                // source-over on the already dithered, opaque backing ramp.
                let at = (y as usize * w as usize + x) * 4;
                for (dst, channel) in data[at..at + 3].iter_mut().zip([r, g, b]) {
                    let src = (channel + bias - 0.5).clamp(0., alpha);
                    *dst = (src + f64::from(*dst) * (1. - alpha / 255.)).round() as u8;
                }
                continue;
            }
            // Dither premultiplied colour, never opacity. Compensate
            // for alpha rounding against a neutral background so the
            // error stays bounded on both dark and light surfaces.
            let opacity = alpha.round();
            for channel in [r, g, b] {
                let adjusted = (channel + bias - 0.5).clamp(0., alpha);
                data.push((adjusted + 0.5 + (opacity - alpha) * 0.5).min(opacity) as u8);
            }
            data.push(opacity as u8);
        }
    }
    true
}
