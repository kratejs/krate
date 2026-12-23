//! What kind of thing a recorded drawing command is, for a painter that
//! draws some commands itself and leaves the rest to the CPU rasterizer.

use anyrender::recording::RenderCommand;
use anyrender::{BoxShadowKind, Paint};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, PathEl, Point, QuadBez, Rect};
use peniko::{BlendMode, Compose, Mix};

/// The outline of a path, when it is a simple one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outline {
    /// An axis-aligned rectangle.
    Rect(Rect),
    /// A rectangle with circular corners: top left, top right, bottom
    /// right, bottom left.
    Rounded(Rect, [f64; 4]),
    Other,
}

const EPS: f64 = 0.02;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= EPS
}

/// Recognizes rectangles and rounded rectangles however the path was built
/// (lines, quadratic or cubic arcs, any number of pieces per corner).
pub fn outline(path: &BezPath) -> Outline {
    let els = path.elements();
    if els.len() < 4 || !matches!(els[0], PathEl::MoveTo(_)) {
        return Outline::Other;
    }
    let bounds = {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        let mut see = |p: &Point| {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        };
        for el in els {
            match el {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => see(p),
                PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => see(p),
                PathEl::ClosePath => {}
            }
        }
        Rect::new(x0, y0, x1, y1)
    };
    if !(bounds.width() > 0.0 && bounds.height() > 0.0) {
        return Outline::Other;
    }
    // Corner radius seen so far, per corner; -1 before the corner was met.
    let mut radii = [-1.0f64; 4];
    let mut curved = false;
    let corner_of = |p: Point| -> usize {
        let left = p.x < bounds.center().x;
        let top = p.y < bounds.center().y;
        match (left, top) {
            (true, true) => 0,
            (false, true) => 1,
            (false, false) => 2,
            (true, false) => 3,
        }
    };
    let on_edge = |p: Point| {
        near(p.x, bounds.x0) || near(p.x, bounds.x1) || near(p.y, bounds.y0) || near(p.y, bounds.y1)
    };
    // A curve piece must lie on a circle that touches the two edges of its
    // corner. The radius follows from an end point that is on an edge.
    let mut arc = |from: Point, mid: [Point; 3], to: Point| -> bool {
        let corner = corner_of(mid[1]);
        let (cx, cy) = match corner {
            0 => (bounds.x0, bounds.y0),
            1 => (bounds.x1, bounds.y0),
            2 => (bounds.x1, bounds.y1),
            _ => (bounds.x0, bounds.y1),
        };
        let radius_from = |p: Point| -> Option<f64> {
            if near(p.y, cy) {
                Some((p.x - cx).abs())
            } else if near(p.x, cx) {
                Some((p.y - cy).abs())
            } else {
                None
            }
        };
        let r = match radii[corner] {
            r if r >= 0.0 => r,
            _ => match radius_from(from).or_else(|| radius_from(to)) {
                Some(r) => r,
                None => return false,
            },
        };
        if r <= EPS {
            // A corner without a radius, written as a curve of no length.
            radii[corner] = 0.0;
            return [from, mid[0], mid[1], mid[2], to]
                .iter()
                .all(|p| near(p.x, cx) && near(p.y, cy));
        }
        radii[corner] = r;
        let centre = Point::new(
            if cx == bounds.x0 { cx + r } else { cx - r },
            if cy == bounds.y0 { cy + r } else { cy - r },
        );
        [from, mid[0], mid[1], mid[2], to]
            .iter()
            .all(|p| ((*p - centre).hypot() - r).abs() <= 0.05)
    };
    let mut start = Point::ZERO;
    let mut at = Point::ZERO;
    let mut closed = false;
    for (i, el) in els.iter().enumerate() {
        match *el {
            PathEl::MoveTo(p) => {
                if i != 0 {
                    return Outline::Other;
                }
                start = p;
                at = p;
            }
            PathEl::LineTo(p) => {
                // Along one edge of the bounds.
                let horizontal = near(p.y, at.y) && (near(p.y, bounds.y0) || near(p.y, bounds.y1));
                let vertical = near(p.x, at.x) && (near(p.x, bounds.x0) || near(p.x, bounds.x1));
                if !(horizontal || vertical) {
                    return Outline::Other;
                }
                at = p;
            }
            PathEl::QuadTo(c, p) => {
                let q = QuadBez::new(at, c, p);
                if !arc(at, [q.eval(0.25), q.eval(0.5), q.eval(0.75)], p) {
                    return Outline::Other;
                }
                curved = true;
                at = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                let q = CubicBez::new(at, c1, c2, p);
                if !arc(at, [q.eval(0.25), q.eval(0.5), q.eval(0.75)], p) {
                    return Outline::Other;
                }
                curved = true;
                at = p;
            }
            PathEl::ClosePath => {
                if i != els.len() - 1 {
                    return Outline::Other;
                }
                closed = true;
            }
        }
    }
    // An open path is filled as if closed, by a straight line.
    let closing_ok = (near(at.x, start.x) && near(at.y, start.y))
        || (near(at.x, start.x) && (near(at.x, bounds.x0) || near(at.x, bounds.x1)))
        || (near(at.y, start.y) && (near(at.y, bounds.y0) || near(at.y, bounds.y1)));
    let _ = closed;
    if !closing_ok || !on_edge(start) {
        return Outline::Other;
    }
    if !curved {
        // Four corners, each visited: the lines went all the way round.
        let mut seen = [false; 4];
        for el in els {
            if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
                let corner_x = near(p.x, bounds.x0) || near(p.x, bounds.x1);
                let corner_y = near(p.y, bounds.y0) || near(p.y, bounds.y1);
                if corner_x && corner_y {
                    seen[corner_of(*p)] = true;
                }
            }
        }
        return if seen == [true; 4] {
            Outline::Rect(bounds)
        } else {
            Outline::Other
        };
    }
    let radii = radii.map(|r| r.max(0.0));
    // Corners must fit: two radii on one edge may not overlap.
    let fits = radii[0] + radii[1] <= bounds.width() + EPS
        && radii[3] + radii[2] <= bounds.width() + EPS
        && radii[0] + radii[3] <= bounds.height() + EPS
        && radii[1] + radii[2] <= bounds.height() + EPS;
    if fits {
        Outline::Rounded(bounds, radii)
    } else {
        Outline::Other
    }
}

/// A transform that keeps rectangles axis-aligned: a translation with a
/// positive scale. Returns the scale factors.
pub fn axis_aligned(t: Affine) -> Option<(f64, f64)> {
    let [a, b, c, d, _, _] = t.as_coeffs();
    (b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0).then_some((a, d))
}

/// Whether every edge of a device rectangle is on a pixel boundary.
pub fn snapped(r: Rect) -> bool {
    let on = |v: f64| (v - v.round()).abs() < 1.0 / 256.0;
    on(r.x0) && on(r.y0) && on(r.x1) && on(r.y1)
}

pub fn is_normal_blend(blend: BlendMode) -> bool {
    blend.mix == Mix::Normal && blend.compose == Compose::SrcOver
}

/// Why a command is not drawn as a primitive, or `None` when it is one of
/// the kinds a primitive painter can take: a solid fill of a pixel-aligned
/// rectangle or of a rounded rectangle, an outer box shadow that also
/// lies under its box, a clip to a pixel-aligned rectangle, the end of a
/// layer.
pub fn fallback_reason(cmd: &RenderCommand) -> Option<&'static str> {
    match cmd {
        RenderCommand::PopLayer => None,
        RenderCommand::PushClipLayer(c) => {
            if axis_aligned(c.transform).is_none() {
                return Some("clip: transform");
            }
            match outline(&c.clip) {
                Outline::Rect(r) if snapped(c.transform.transform_rect_bbox(r)) => None,
                Outline::Rect(_) => Some("clip: between pixels"),
                Outline::Rounded(..) => Some("clip: rounded"),
                Outline::Other => Some("clip: path"),
            }
        }
        RenderCommand::PushLayer(c) => {
            if c.filter.is_some() || c.backdrop_filter.is_some() {
                Some("layer: filter")
            } else if !is_normal_blend(c.blend) {
                Some("layer: blend mode")
            } else if c.alpha < 1.0 {
                Some("layer: group opacity")
            } else {
                Some("layer: isolated")
            }
        }
        RenderCommand::PushMaskLayer(_) => Some("mask"),
        RenderCommand::Stroke(_) => Some("stroke"),
        RenderCommand::GlyphRun(_) => Some("text"),
        RenderCommand::Fill(c) => {
            let solid = match &c.brush {
                Paint::Solid(_) => true,
                Paint::Gradient(g) => {
                    return Some(match (&g.kind, g.stops.len()) {
                        (peniko::GradientKind::Linear(_), 2) => "fill: linear gradient, 2 stops",
                        (peniko::GradientKind::Linear(_), _) => "fill: linear gradient, more stops",
                        (peniko::GradientKind::Radial(_), _) => "fill: radial gradient",
                        (peniko::GradientKind::Sweep(_), _) => "fill: conic gradient",
                    })
                }
                Paint::Image(_) => return Some("fill: image"),
                _ => false,
            };
            if !solid {
                return Some("fill: pattern or custom paint");
            }
            if axis_aligned(c.transform).is_none() {
                return Some("fill: transform");
            }
            match outline(&c.shape) {
                Outline::Rect(r) if snapped(c.transform.transform_rect_bbox(r)) => None,
                Outline::Rect(_) => Some("fill: rectangle between pixels"),
                Outline::Rounded(..) => None,
                Outline::Other => Some("fill: path"),
            }
        }
        RenderCommand::BoxShadow(c) => {
            if axis_aligned(c.transform).is_none() {
                Some("shadow: transform")
            } else if !matches!(c.kind, BoxShadowKind::OutsetUnclipped) {
                // An inset shadow, or an outer one that leaves the box out.
                Some("shadow: inset or cut out")
            } else {
                let r = c.box_shape.radii;
                let circular = [r.top_left, r.top_right, r.bottom_right, r.bottom_left]
                    .iter()
                    .all(|v| near(v.x, v.y));
                if circular {
                    None
                } else {
                    Some("shadow: elliptical corners")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{RoundedRect, Shape};

    #[test]
    fn outlines() {
        let r = Rect::new(10.0, 20.0, 110.0, 60.0);
        assert_eq!(outline(&r.to_path(0.1)), Outline::Rect(r));
        let rr = RoundedRect::from_rect(r, (4.0, 8.0, 0.0, 12.0));
        match outline(&rr.to_path(0.01)) {
            Outline::Rounded(b, radii) => {
                assert_eq!(b, r);
                for (got, want) in radii.iter().zip([4.0, 8.0, 0.0, 12.0]) {
                    assert!((got - want).abs() < 0.05, "{radii:?}");
                }
            }
            other => panic!("{other:?}"),
        }
        let circle = kurbo::Circle::new((50.0, 50.0), 20.0);
        assert!(matches!(
            outline(&circle.to_path(0.01)),
            Outline::Rounded(..)
        ));
        let ellipse = kurbo::Ellipse::new((50.0, 50.0), (30.0, 20.0), 0.0);
        assert_eq!(outline(&ellipse.to_path(0.01)), Outline::Other);
        let mut triangle = BezPath::new();
        triangle.move_to((0.0, 0.0));
        triangle.line_to((10.0, 0.0));
        triangle.line_to((0.0, 10.0));
        triangle.close_path();
        assert_eq!(outline(&triangle), Outline::Other);
        // A border side: a trapezoid.
        let mut side = BezPath::new();
        side.move_to((0.0, 0.0));
        side.line_to((10.0, 0.0));
        side.line_to((9.0, 1.0));
        side.line_to((1.0, 1.0));
        side.close_path();
        assert_eq!(outline(&side), Outline::Other);
        assert!(snapped(Rect::new(1.0, 2.0, 3.0, 4.0)));
        assert!(!snapped(Rect::new(1.0, 2.5, 3.0, 4.0)));
    }
}
