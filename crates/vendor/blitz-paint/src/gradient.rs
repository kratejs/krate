use crate::color::ToColorColor;
use color::{ColorSpaceTag, DynamicColor, HueDirection};
use style::color::mix::{ColorInterpolationMethod, HueInterpolationMethod};
use kurbo::{self, Affine, Point, Rect, Vec2};
use peniko::{self, ColorStop, Gradient, LinearGradientPosition, SweepGradientPosition};
use style::color::AbsoluteColor;
use style::{
    OwnedSlice,
    values::{
        computed::{
            Angle, AngleOrPercentage, CSSPixelLength, Gradient as StyloGradient, LengthPercentage,
            LineDirection, Percentage,
        },
        generics::{
            NonNegative,
            color::GenericColor,
            image::{
                EndingShape, GenericCircle, GenericEllipse, GenericEndingShape, GenericGradient,
                GenericGradientItem, GradientFlags, ShapeExtent,
            },
            position::GenericPosition,
        },
        specified::{
            percentage::ToPercentage,
            position::{HorizontalPositionKeyword, VerticalPositionKeyword},
        },
    },
};

type GradientItem<T> = GenericGradientItem<GenericColor<Percentage>, T>;
type LinearGradient<'a> = (
    &'a LineDirection,
    &'a [GradientItem<LengthPercentage>],
    GradientFlags,
);
type RadialGradient<'a> = (
    &'a EndingShape<NonNegative<CSSPixelLength>, NonNegative<LengthPercentage>>,
    &'a GenericPosition<LengthPercentage, LengthPercentage>,
    &'a OwnedSlice<GenericGradientItem<GenericColor<Percentage>, LengthPercentage>>,
    GradientFlags,
);
type ConicGradient<'a> = (
    &'a Angle,
    &'a GenericPosition<LengthPercentage, LengthPercentage>,
    &'a OwnedSlice<GenericGradientItem<GenericColor<Percentage>, AngleOrPercentage>>,
    GradientFlags,
);

pub(crate) fn to_peniko_gradient(
    gradient: &StyloGradient,
    origin_rect: Rect,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    match gradient {
        // https://developer.mozilla.org/en-US/docs/Web/CSS/gradient/linear-gradient
        GenericGradient::Linear {
            direction,
            items,
            flags,
            color_interpolation_method,
            // compat_mode,
            ..
        } => linear_gradient(
            (direction, items, *flags),
            origin_rect,
            *color_interpolation_method,
            scale,
            current_color,
        ),
        GenericGradient::Radial {
            shape,
            position,
            items,
            flags,
            color_interpolation_method,
            // compat_mode,
            ..
        } => radial_gradient((shape, position, items, *flags), origin_rect, *color_interpolation_method, scale, current_color),
        GenericGradient::Conic {
            angle,
            position,
            items,
            flags,
            color_interpolation_method,
            ..
        } => conic_gradient((angle, position, items, *flags), origin_rect, *color_interpolation_method, scale, current_color),
    }
}

fn linear_gradient(
    gradient: LinearGradient,
    rect: Rect,
    method: ColorInterpolationMethod,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    let (direction, items, flags) = gradient;

    // Krate patch: each tile has its own gradient line.
    let center = rect.center();
    let (start, end) = match direction {
        LineDirection::Angle(angle) => {
            let angle = -angle.radians64() + std::f64::consts::PI;
            let offset_length =
                rect.width() / 2.0 * angle.sin().abs() + rect.height() / 2.0 * angle.cos().abs();
            let offset_vec = Vec2::new(angle.sin(), angle.cos()) * offset_length;
            (center - offset_vec, center + offset_vec)
        }
        LineDirection::Horizontal(horizontal) => {
            let start = Point::new(rect.x0, rect.y0 + rect.height() / 2.0);
            let end = Point::new(rect.x1, rect.y0 + rect.height() / 2.0);
            match horizontal {
                HorizontalPositionKeyword::Right => (start, end),
                HorizontalPositionKeyword::Left => (end, start),
            }
        }
        LineDirection::Vertical(vertical) => {
            let start = Point::new(rect.x0 + rect.width() / 2.0, rect.y0);
            let end = Point::new(rect.x0 + rect.width() / 2.0, rect.y1);
            match vertical {
                VerticalPositionKeyword::Top => (end, start),
                VerticalPositionKeyword::Bottom => (start, end),
            }
        }
        LineDirection::Corner(horizontal, vertical) => {
            let (start_x, end_x) = match horizontal {
                HorizontalPositionKeyword::Right => (rect.x0, rect.x1),
                HorizontalPositionKeyword::Left => (rect.x1, rect.x0),
            };
            let (start_y, end_y) = match vertical {
                VerticalPositionKeyword::Top => (rect.y1, rect.y0),
                VerticalPositionKeyword::Bottom => (rect.y0, rect.y1),
            };
            // The line is perpendicular to the diagonal between the
            // other two corners. The named corner projects to the end.
            let w = end_x - start_x;
            let h = end_y - start_y;
            let half = Vec2::new(h, w) * (w * h / (w * w + h * h).max(f64::MIN_POSITIVE));
            (center - half, center + half)
        }
    };

    let gradient_length = CSSPixelLength::new((start.distance(end) / scale) as f32);
    let repeating = flags.contains(GradientFlags::REPEATING);

    let mut gradient = peniko::Gradient::new_linear(start, end).with_extend(if repeating {
        peniko::Extend::Repeat
    } else {
        peniko::Extend::Pad
    });

    set_interpolation(&mut gradient, method);
    let (first_offset, last_offset) = resolve_length_color_stops(
        current_color,
        items,
        gradient_length,
        &mut gradient,
        repeating,
    );
    if repeating && gradient.stops.len() > 1 {
        gradient.kind = peniko::GradientKind::Linear(LinearGradientPosition {
            start: start + (end - start) * first_offset as f64,
            end: end + (start - end) * (1.0 - last_offset) as f64,
        });
    }

    (gradient, None)
}

fn radial_gradient(
    gradient: RadialGradient,
    rect: Rect,
    method: ColorInterpolationMethod,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    let (shape, position, items, flags) = gradient;
    let repeating = flags.contains(GradientFlags::REPEATING);

    let mut gradient = peniko::Gradient::new_radial((0.0, 0.0), 1.0).with_extend(if repeating {
        peniko::Extend::Repeat
    } else {
        peniko::Extend::Pad
    });

    // Krate patch: resolve lengths in CSS pixels. Circular corner
    // distances use the hypotenuse, even for off-center gradients.
    let width = rect.width() / scale;
    let height = rect.height() / scale;
    let x = resolve_gradient_length(&position.horizontal, width);
    let y = resolve_gradient_length(&position.vertical, height);
    let extent = |kind: ShapeExtent| {
        let near = matches!(kind, ShapeExtent::ClosestSide | ShapeExtent::ClosestCorner | ShapeExtent::Contain);
        let corner = matches!(kind, ShapeExtent::FarthestCorner | ShapeExtent::ClosestCorner | ShapeExtent::Cover);
        let distance = |p: f64, size: f64| {
            let (a, b) = (p.abs(), (size - p).abs());
            if near { a.min(b) } else { a.max(b) }
        };
        (distance(x, width), distance(y, height), near, corner)
    };
    let (rx, ry) = match shape {
        GenericEndingShape::Circle(circle) => {
            let r = match circle {
                GenericCircle::Radius(radius) => radius.0.px() as f64,
                GenericCircle::Extent(kind) => {
                    let (a, b, near, corner) = extent(*kind);
                    if corner { a.hypot(b) } else if near { a.min(b) } else { a.max(b) }
                }
            };
            (r, r)
        }
        GenericEndingShape::Ellipse(GenericEllipse::Extent(kind)) => {
            let (a, b, _, corner) = extent(*kind);
            let factor = if corner { std::f64::consts::SQRT_2 } else { 1.0 };
            (a * factor, b * factor)
        }
        GenericEndingShape::Ellipse(GenericEllipse::Radii(a, b)) => (
            resolve_gradient_length(&a.0, width),
            resolve_gradient_length(&b.0, height),
        ),
    };
    set_interpolation(&mut gradient, method);
    let (first, last) = resolve_length_color_stops(
        current_color, items, CSSPixelLength::new(rx.max(1e-6) as f32), &mut gradient, repeating,
    );
    if rx <= 0.0 || ry <= 0.0 {
        if let Some(stop) = gradient.stops.last().copied() {
            gradient.stops.clear();
            gradient.stops.push(stop);
        }
        return (gradient, None);
    }
    let period = last - first;
    if repeating && first != 0.0 && gradient.stops.len() > 1 {
        // Radius zero may fall inside a repetition. Split there and move
        // the earlier stops to the end, keeping the seam a hard stop.
        let shift = (-first / period).rem_euclid(1.0);
        if shift > 0.0 && shift < 1.0 {
            let middle = sample(&gradient, shift);
            let split = gradient.stops.partition_point(|s| s.offset < shift);
            gradient.stops.rotate_left(split);
            for stop in gradient.stops.iter_mut() {
                stop.offset = (stop.offset - shift).rem_euclid(1.0);
            }
            gradient.stops.insert(0, ColorStop { color: middle, offset: 0.0 });
            gradient.stops.push(ColorStop { color: middle, offset: 1.0 });
        }
    }
    let factor = scale * f64::from(period);
    let transform = Affine::scale_non_uniform(rx * factor, ry * factor)
        .then_translate(Vec2::new(rect.x0 + scale * x, rect.y0 + scale * y));
    (gradient, Some(transform))
}

fn conic_gradient(
    gradient: ConicGradient,
    rect: Rect,
    method: ColorInterpolationMethod,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    let (angle, position, items, flags) = gradient;

    let repeating = flags.contains(GradientFlags::REPEATING);
    let mut gradient = peniko::Gradient::new_sweep((0.0, 0.0), 0.0, std::f32::consts::PI * 2.0)
        .with_extend(if repeating {
            peniko::Extend::Repeat
        } else {
            peniko::Extend::Pad
        });

    set_interpolation(&mut gradient, method);
    let (first_offset, last_offset) = resolve_angle_color_stops(
        current_color,
        items,
        CSSPixelLength::new(1.0),
        &mut gradient,
        repeating,
    );
    if repeating && gradient.stops.len() >= 2 {
        gradient.kind = peniko::GradientKind::Sweep(SweepGradientPosition {
            center: Point::new(0.0, 0.0),
            start_angle: std::f32::consts::PI * 2.0 * first_offset,
            end_angle: std::f32::consts::PI * 2.0 * last_offset,
        });
    }

    let gradient_transform = Some(
        Affine::rotate(angle.radians() as f64 - std::f64::consts::PI / 2.0)
            .then_translate(get_translation(position, rect, scale)),
    );

    (gradient, gradient_transform)
}

#[inline]
fn resolve_length_color_stops(
    current_color: &AbsoluteColor,
    items: &[GradientItem<LengthPercentage>],
    gradient_length: CSSPixelLength,
    gradient: &mut Gradient,
    repeating: bool,
) -> (f32, f32) {
    resolve_color_stops(
        current_color,
        items,
        gradient_length,
        gradient,
        repeating,
        |gradient_length: CSSPixelLength, position: &LengthPercentage| -> Option<f32> {
            position
                .to_percentage_of(gradient_length)
                .map(|percentage| percentage.to_percentage().unwrap_or(0.0))
        },
    )
}

#[inline]
fn resolve_color_stops<T>(
    current_color: &AbsoluteColor,
    items: &[GradientItem<T>],
    gradient_length: CSSPixelLength,
    gradient: &mut Gradient,
    repeating: bool,
    item_resolver: impl Fn(CSSPixelLength, &T) -> Option<f32>,
) -> (f32, f32) {
    // Krate patch: CSS stop fixup. Clamp specified positions in source
    // order and distribute each run of omissions between its two anchors.
    // A hint participates in positioning but is not a color stop.
    let mut positions = smallvec::SmallVec::<[f32; 8]>::new();
    let mut anchor = 0;
    for (i, item) in items.iter().enumerate() {
        let pos = match item {
            GenericGradientItem::SimpleColorStop(_) if i == 0 => Some(0.0),
            GenericGradientItem::SimpleColorStop(_) if i + 1 == items.len() => Some(1.0),
            GenericGradientItem::SimpleColorStop(_) => None,
            GenericGradientItem::ComplexColorStop { position, .. }
            | GenericGradientItem::InterpolationHint(position) => item_resolver(gradient_length, position),
        };
        positions.push(0.0);
        if let Some(end) = pos {
            if i == 0 {
                positions[0] = end;
                continue;
            }
            let start = positions[anchor];
            let end = end.max(start);
            for j in anchor + 1..i {
                positions[j] = start + (end - start) * ((j - anchor) as f32 / (i - anchor) as f32);
            }
            positions[i] = end;
            anchor = i;
        }
    }

    let mut hint = None;
    for (item, offset) in items.iter().zip(positions) {
        let color = match item {
            GenericGradientItem::SimpleColorStop(color)
            | GenericGradientItem::ComplexColorStop { color, .. } =>
                color.resolve_to_absolute(current_color).as_dynamic_color(),
            GenericGradientItem::InterpolationHint(_) => {
                hint = Some(offset);
                continue;
            }
        };
        if let Some(h) = hint.take()
            && let Some(&prev) = gradient.stops.last()
            && offset > prev.offset
        {
            let t = (h - prev.offset) / (offset - prev.offset);
            if t <= 0.0 {
                gradient.stops.push(ColorStop { color, offset: prev.offset });
            } else if t >= 1.0 {
                gradient.stops.push(ColorStop { color: prev.color, offset });
            } else if t != 0.5 {
                // Sample the midpoint transfer curve on both sides of the hint.
                let mix = prev.color.interpolate(color, gradient.interpolation_cs, gradient.hue_direction);
                let exponent = 0.5_f32.log(t);
                // Resolve a hint as nine intermediate stops. Chromium
                // divides the short side in thirds and puts six more
                // samples near the hint on the long side.
                for i in 1..=9 {
                    let f = match (t < 0.5, i) {
                        (true, 1..=3) => t * i as f32 / 3.0,
                        (true, _) => t + (1.0 - t) * (i - 3) as f32 / 13.0,
                        (false, 1..=6) => t * (i + 6) as f32 / 13.0,
                        (false, _) => t + (1.0 - t) * (i - 7) as f32 / 3.0,
                    };
                    gradient.stops.push(ColorStop {
                        color: mix.eval(f.powf(exponent)),
                        offset: prev.offset + (offset - prev.offset) * f,
                    });
                }
            }
        }
        gradient.stops.push(ColorStop { color, offset });
    }
    let Some(&first) = gradient.stops.first() else { return (0.0, 1.0) };
    let last = *gradient.stops.last().unwrap();
    if repeating {
        let span = last.offset - first.offset;
        if span <= 0.0 || !span.is_finite() {
            gradient.stops.clear();
            gradient.stops.push(ColorStop { color: last.color, offset: 0.0 });
            return (0.0, 1.0);
        }
        for stop in gradient.stops.iter_mut() {
            stop.offset = (stop.offset - first.offset) / span;
        }
        return (first.offset, last.offset);
    }
    // Vello rejects out-of-range stops. Clip the ramp, not the individual
    // positions, preserving the colors at both edges and any hard stops.
    let start = sample(gradient, 0.0);
    let end = sample(gradient, 1.0);
    gradient.stops.retain(|s| (0.0..=1.0).contains(&s.offset));
    if gradient.stops.first().is_none_or(|s| s.offset > 0.0) {
        gradient.stops.insert(0, ColorStop { color: start, offset: 0.0 });
    }
    if gradient.stops.last().unwrap().offset < 1.0 {
        gradient.stops.push(ColorStop { color: end, offset: 1.0 });
    }
    (0.0, 1.0)
}

fn sample(gradient: &Gradient, at: f32) -> DynamicColor {
    let i = gradient.stops.partition_point(|s| s.offset < at);
    let Some(a) = i.checked_sub(1).map(|i| gradient.stops[i]) else {
        return gradient.stops[0].color;
    };
    let Some(b) = gradient.stops.get(i) else { return a.color };
    if b.offset == at { return b.color; }
    a.color.interpolate(b.color, gradient.interpolation_cs, gradient.hue_direction)
        .eval((at - a.offset) / (b.offset - a.offset))
}

fn set_interpolation(gradient: &mut Gradient, method: ColorInterpolationMethod) {
    use style::color::ColorSpace as Css;
    gradient.interpolation_cs = match method.space {
        Css::Srgb => ColorSpaceTag::Srgb,
        Css::SrgbLinear | Css::DisplayP3Linear => ColorSpaceTag::LinearSrgb,
        Css::DisplayP3 => ColorSpaceTag::DisplayP3,
        Css::A98Rgb => ColorSpaceTag::A98Rgb,
        Css::ProphotoRgb => ColorSpaceTag::ProphotoRgb,
        Css::Rec2020 => ColorSpaceTag::Rec2020,
        Css::XyzD50 => ColorSpaceTag::XyzD50,
        Css::XyzD65 => ColorSpaceTag::XyzD65,
        Css::Hsl => ColorSpaceTag::Hsl,
        Css::Hwb => ColorSpaceTag::Hwb,
        Css::Lab => ColorSpaceTag::Lab,
        Css::Lch => ColorSpaceTag::Lch,
        Css::Oklab => ColorSpaceTag::Oklab,
        Css::Oklch => ColorSpaceTag::Oklch,
    };
    gradient.hue_direction = match method.hue {
        HueInterpolationMethod::Shorter | HueInterpolationMethod::Specified => HueDirection::Shorter,
        HueInterpolationMethod::Longer => HueDirection::Longer,
        HueInterpolationMethod::Increasing => HueDirection::Increasing,
        HueInterpolationMethod::Decreasing => HueDirection::Decreasing,
    };
}

#[inline]
fn resolve_angle_color_stops(
    current_color: &AbsoluteColor,
    items: &[GradientItem<AngleOrPercentage>],
    gradient_length: CSSPixelLength,
    gradient: &mut Gradient,
    repeating: bool,
) -> (f32, f32) {
    resolve_color_stops(
        current_color,
        items,
        gradient_length,
        gradient,
        repeating,
        |_gradient_length: CSSPixelLength, position: &AngleOrPercentage| -> Option<f32> {
            match position {
                AngleOrPercentage::Angle(angle) => {
                    Some(angle.radians() / (std::f64::consts::PI * 2.0) as f32)
                }
                AngleOrPercentage::Percentage(percentage) => {
                    Some(percentage.to_percentage().unwrap_or(0.0))
                }
            }
        },
    )
}

#[inline]
fn resolve_gradient_length(value: &LengthPercentage, basis: f64) -> f64 {
    // Percentage resolution can overflow even though computed lengths are finite.
    value
        .resolve(CSSPixelLength::new(basis as f32))
        .px()
        .clamp(f32::MIN, f32::MAX) as f64
}

#[inline]
fn get_translation(
    position: &GenericPosition<LengthPercentage, LengthPercentage>,
    rect: Rect,
    scale: f64,
) -> Vec2 {
    // Krate patch: the tile is in device pixels, but lengths and the
    // percentage basis of a mixed position must agree in CSS pixels.
    Vec2::new(
        rect.x0 + scale * resolve_gradient_length(&position.horizontal, rect.width() / scale),
        rect.y0 + scale * resolve_gradient_length(&position.vertical, rect.height() / scale),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_percentage_overflow_is_clamped() {
        for percentage in [f32::MAX, f32::MIN] {
            let value = LengthPercentage::new_percent(Percentage(percentage));
            assert_eq!(resolve_gradient_length(&value, 300.0), percentage as f64);
        }
    }

    #[test]
    fn finite_gradient_lengths_are_preserved() {
        let length = LengthPercentage::new_length(CSSPixelLength::new(-12.0));
        let percentage = LengthPercentage::new_percent(Percentage(-0.5));
        assert_eq!(resolve_gradient_length(&length, 300.0), -12.0);
        assert_eq!(resolve_gradient_length(&percentage, 300.0), -150.0);
    }
}
