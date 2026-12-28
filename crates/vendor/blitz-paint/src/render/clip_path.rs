use super::{ElementCx, insets_from_taffy_rect};
use crate::kurbo_css::{CssBox, NonUniformRoundedRectRadii};
use kurbo::{Affine, BezPath, Circle, Ellipse, Insets, Point, Rect, Shape, SvgArc, Vec2};
use peniko::Fill;
use style::values::computed::basic_shape::{BasicShape, ClipPath};
use style::values::computed::{Angle, BorderCornerRadius, CSSPixelLength, LengthPercentage};
use style::values::generics::basic_shape::{
    ArcSize, ArcSweep, AxisEndPoint, CommandEndPoint, ControlPoint, ControlReference, FillRule,
    GenericBasicShape, GenericPathOrShapeFunction, GenericShapeCommand, GenericShapeRadius,
    ShapeBox, ShapeGeometryBox,
};
use style::values::generics::position::{GenericPosition, GenericPositionOrAuto};

impl ElementCx<'_, '_> {
    /// Compute the rectangle (in scaled pixels, relative to the border box origin) described by
    /// the CSS 2 `clip` property, if it applies. `clip` only applies to absolutely positioned
    /// elements; `auto` components resolve to the corresponding border box edge.
    pub(super) fn css_clip_rect(&self) -> Option<Rect> {
        use style::computed_values::position::T as Position;
        use style::values::computed::LengthOrAuto;
        use style::values::generics::ClipRectOrAuto;

        if !matches!(
            self.style.get_box().position,
            Position::Absolute | Position::Fixed
        ) {
            return None;
        }
        let ClipRectOrAuto::Rect(rect) = &self.style.get_effects().clip else {
            return None;
        };

        let border_box = self.frame.border_box;
        let resolve = |component: &LengthOrAuto, auto: f64| match component {
            LengthOrAuto::Auto => auto,
            LengthOrAuto::LengthPercentage(length) => length.px() as f64 * self.scale,
        };
        let x0 = resolve(&rect.left, 0.0);
        let y0 = resolve(&rect.top, 0.0);
        let x1 = resolve(&rect.right, border_box.width());
        let y1 = resolve(&rect.bottom, border_box.height());

        Some(Rect::new(x0, y0, x1.max(x0), y1.max(y0)))
    }

    /// Krate patch: return the path in device pixels, with its own fill rule.
    /// A geometry box alone follows the curved edges of the box, whereas a
    /// shape uses its rectangle as the origin and percentage basis.
    pub(super) fn clip_path_shape(&self) -> Option<(BezPath, Fill)> {
        match self.style.get_clip_path() {
            ClipPath::None | ClipPath::Url(_) => None,
            ClipPath::Shape(shape, geometry_box) => {
                let fill = match shape.as_ref() {
                    GenericBasicShape::Polygon(polygon) => polygon.fill,
                    GenericBasicShape::PathOrShape(GenericPathOrShapeFunction::Path(path)) => {
                        path.fill
                    }
                    GenericBasicShape::PathOrShape(GenericPathOrShapeFunction::Shape(shape)) => {
                        shape.fill
                    }
                    _ => FillRule::Nonzero,
                };
                let reference = self
                    .reference_rect(geometry_box)
                    .scale_from_origin(1.0 / self.scale);
                let mut path = self.basic_shape_to_path(shape, reference)?;
                path.apply_affine(Affine::scale(self.scale));
                Some((
                    path,
                    if fill == FillRule::Evenodd {
                        Fill::EvenOdd
                    } else {
                        Fill::NonZero
                    },
                ))
            }
            ClipPath::Box(geometry_box) => {
                let path = match geometry_box {
                    ShapeGeometryBox::ShapeBox(ShapeBox::PaddingBox) => {
                        self.frame.padding_box_path()
                    }
                    ShapeGeometryBox::FillBox
                    | ShapeGeometryBox::ShapeBox(ShapeBox::ContentBox) => {
                        self.frame.content_box_path()
                    }
                    ShapeGeometryBox::ShapeBox(ShapeBox::MarginBox) => {
                        self.reference_rect(geometry_box).into_path(0.1)
                    }
                    _ => self.frame.border_box_path(),
                };
                Some((path, Fill::NonZero))
            }
        }
    }

    fn reference_rect(&self, geometry_box: &ShapeGeometryBox) -> Rect {
        match geometry_box {
            ShapeGeometryBox::ShapeBox(ShapeBox::PaddingBox) => self.frame.padding_box(),
            ShapeGeometryBox::FillBox | ShapeGeometryBox::ShapeBox(ShapeBox::ContentBox) => {
                self.frame.content_box()
            }
            ShapeGeometryBox::ShapeBox(ShapeBox::MarginBox) => {
                let margin = self
                    .node
                    .final_layout()
                    .margin
                    .map(|m| f64::from(m) * self.scale);
                self.frame.border_box + insets_from_taffy_rect(margin)
            }
            _ => self.frame.border_box,
        }
    }

    /// Convert a CSS basic-shape to a kurbo BezPath
    fn basic_shape_to_path(&self, shape: &BasicShape, reference_box: Rect) -> Option<BezPath> {
        let w = reference_box.width();
        let h = reference_box.height();
        let ox = reference_box.x0;
        let oy = reference_box.y0;

        match shape {
            GenericBasicShape::Circle(circle) => {
                let (cx, cy) = resolve_position(&circle.position, w, h, ox, oy);
                // A circle percentage is relative to the normalized diagonal.
                let r = match &circle.radius {
                    GenericShapeRadius::Length(lp) => {
                        resolve_lp(&lp.0, w.hypot(h) / std::f64::consts::SQRT_2)
                    }
                    radius => {
                        let x = axis_radius(radius, w, cx - ox);
                        let y = axis_radius(radius, h, cy - oy);
                        match radius {
                            GenericShapeRadius::ClosestSide => x.min(y),
                            GenericShapeRadius::FarthestSide => x.max(y),
                            _ => x.hypot(y),
                        }
                    }
                };
                Some(Circle::new(Point::new(cx, cy), r).into_path(0.1))
            }
            GenericBasicShape::Ellipse(ellipse) => {
                let (cx, cy) = resolve_position(&ellipse.position, w, h, ox, oy);
                let rx = axis_radius(&ellipse.semiaxis_x, w, cx - ox);
                let ry = axis_radius(&ellipse.semiaxis_y, h, cy - oy);
                Some(Ellipse::new(Point::new(cx, cy), (rx, ry), 0.0).into_path(0.1))
            }
            GenericBasicShape::Polygon(polygon) => {
                let mut path = BezPath::new();
                let coords = &polygon.coordinates;

                if coords.is_empty() {
                    return None;
                }

                for (i, coord) in coords.iter().enumerate() {
                    let x = ox + resolve_lp(&coord.0, w);
                    let y = oy + resolve_lp(&coord.1, h);
                    if i == 0 {
                        path.move_to(Point::new(x, y));
                    } else {
                        path.line_to(Point::new(x, y));
                    }
                }
                path.close_path();

                Some(path)
            }
            GenericBasicShape::Rect(inset_rect) => {
                // inset() function: inset(top right bottom left round border-radius)
                let top = resolve_lp(&inset_rect.rect.0, h);
                let right = resolve_lp(&inset_rect.rect.1, w);
                let bottom = resolve_lp(&inset_rect.rect.2, h);
                let left = resolve_lp(&inset_rect.rect.3, w);

                let x0 = ox + left;
                let y0 = oy + top;
                // Insets that meet or cross leave an empty region, which hides the
                // element. The clamp keeps the rect empty instead of inverted.
                let x1 = (ox + w - right).max(x0);
                let y1 = (oy + h - bottom).max(y0);

                // Chromium resolves percentages in "round" against the
                // reference box, then fits the corners to the inset rectangle.
                let rect = Rect::new(x0, y0, x1, y1);
                let radius = |r: &BorderCornerRadius| {
                    Vec2::new(resolve_lp(&r.0.width.0, w), resolve_lp(&r.0.height.0, h))
                };
                let round = &inset_rect.round;
                let radii = NonUniformRoundedRectRadii {
                    top_left: radius(&round.top_left),
                    top_right: radius(&round.top_right),
                    bottom_right: radius(&round.bottom_right),
                    bottom_left: radius(&round.bottom_left),
                };
                Some(CssBox::new(rect, Insets::ZERO, Insets::ZERO, 0.0, radii).border_box_path())
            }
            GenericBasicShape::PathOrShape(path_or_shape) => match path_or_shape {
                GenericPathOrShapeFunction::Path(path) => svg_path_to_bezpath(
                    path.commands(),
                    |v| *v as f64,
                    |v| *v as f64,
                    |v| *v as f64,
                )
                .map(|mut p| {
                    p.apply_affine(kurbo::Affine::translate((ox, oy)));
                    p
                }),
                GenericPathOrShapeFunction::Shape(shape) => svg_path_to_bezpath(
                    &shape.commands,
                    move |v: &LengthPercentage| {
                        v.resolve(CSSPixelLength::new(w as f32)).px() as f64
                    },
                    move |v: &LengthPercentage| {
                        v.resolve(CSSPixelLength::new(h as f32)).px() as f64
                    },
                    move |v: &Angle| v.degrees() as f64,
                )
                .map(|mut p| {
                    p.apply_affine(kurbo::Affine::translate((ox, oy)));
                    p
                }),
            },
        }
    }
}

/// Resolve a length or percentage in CSS pixels.
fn resolve_lp(lp: &LengthPercentage, basis: f64) -> f64 {
    let basis_css = CSSPixelLength::new(basis as f32);
    lp.resolve(basis_css).px() as f64
}

/// Resolve a position (or auto => center) to absolute coordinates
fn resolve_position(
    position: &GenericPositionOrAuto<style::values::computed::Position>,
    w: f64,
    h: f64,
    ox: f64,
    oy: f64,
) -> (f64, f64) {
    match position {
        GenericPositionOrAuto::Auto => (ox + w / 2.0, oy + h / 2.0),
        GenericPositionOrAuto::Position(pos) => {
            let x = ox + resolve_lp(&pos.horizontal, w);
            let y = oy + resolve_lp(&pos.vertical, h);
            (x, y)
        }
    }
}

/// An ellipse resolves each keyword against the two sides on that axis.
fn axis_radius(radius: &GenericShapeRadius<LengthPercentage>, size: f64, center: f64) -> f64 {
    let a = center.abs();
    let b = (size - center).abs();
    match radius {
        GenericShapeRadius::Length(lp) => resolve_lp(&lp.0, size),
        GenericShapeRadius::ClosestSide | GenericShapeRadius::ClosestCorner => a.min(b),
        GenericShapeRadius::FarthestSide | GenericShapeRadius::FarthestCorner => a.max(b),
    }
}

type GenericPathCommand<Angle, N> = GenericShapeCommand<Angle, N, GenericPosition<N, N>, N>;

/// Convert an SVG path() to a kurbo BezPath.
/// The returned path is in the path's own coordinate system (origin at 0,0).
/// The caller is responsible for translating it to the reference box origin.
fn svg_path_to_bezpath<Angle: Copy, N>(
    commands: &[GenericPathCommand<Angle, N>],
    resolve_x: impl Fn(&N) -> f64,
    resolve_y: impl Fn(&N) -> f64,
    resolve_angle: impl Fn(&Angle) -> f64,
) -> Option<BezPath> {
    if commands.is_empty() {
        return None;
    }

    let mut bez = BezPath::new();
    let mut cur = Point::ZERO;
    let mut subpath_start = cur;
    // Tracks the last control point for smooth continuation.
    let mut last_control: Option<Point> = None;

    for cmd in commands {
        match &cmd {
            GenericShapeCommand::Close => {
                bez.close_path();
                cur = subpath_start;
                last_control = None;
            }
            GenericShapeCommand::Move { point } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                bez.move_to(p);
                cur = p;
                subpath_start = p;
                last_control = None;
            }
            GenericShapeCommand::Line { point } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                bez.line_to(p);
                cur = p;
                last_control = None;
            }
            GenericShapeCommand::HLine { x } => {
                cur.x = resolve_axis_endpoint(x, cur.x, &resolve_x);
                bez.line_to(cur);
                last_control = None;
            }
            GenericShapeCommand::VLine { y } => {
                cur.y = resolve_axis_endpoint(y, cur.y, &resolve_y);
                bez.line_to(cur);
                last_control = None;
            }
            GenericShapeCommand::CubicCurve {
                point,
                control1,
                control2,
            } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c1 = resolve_control_point(control1, cur, p, &resolve_x, &resolve_y);
                let c2 = resolve_control_point(control2, cur, p, &resolve_x, &resolve_y);
                bez.curve_to(c1, c2, p);
                last_control = Some(c2);
                cur = p;
            }
            GenericShapeCommand::QuadCurve { point, control1 } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c1 = resolve_control_point(control1, cur, p, &resolve_x, &resolve_y);
                bez.quad_to(c1, p);
                last_control = Some(c1);
                cur = p;
            }
            GenericShapeCommand::SmoothCubic { point, control2 } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c2 = resolve_control_point(control2, cur, p, &resolve_x, &resolve_y);
                let c1 = reflect_point(last_control, cur);
                bez.curve_to(c1, c2, p);
                last_control = Some(c2);
                cur = p;
            }
            GenericShapeCommand::SmoothQuad { point } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c1 = reflect_point(last_control, cur);
                bez.quad_to(c1, p);
                last_control = Some(c1);
                cur = p;
            }
            GenericShapeCommand::Arc {
                point,
                radii,
                arc_sweep,
                arc_size,
                rotate,
            } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let svg_arc = SvgArc {
                    from: cur,
                    to: p,
                    radii: Vec2 {
                        x: resolve_x(&radii.rx),
                        y: resolve_y(radii.ry.as_ref().unwrap_or(&radii.rx)),
                    },
                    x_rotation: resolve_angle(rotate).to_radians(),
                    large_arc: matches!(arc_size, ArcSize::Large),
                    sweep: matches!(arc_sweep, ArcSweep::Cw),
                };
                if let Some(arc) = kurbo::Arc::from_svg_arc(&svg_arc) {
                    bez.extend(arc.append_iter(0.1));
                } else if p != cur {
                    // Zero radii draw a line, without discarding the clip.
                    bez.line_to(p);
                }
                last_control = None;
                cur = p;
            }
        }
    }

    Some(bez)
}

/// Resolve a CommandEndPoint to an absolute Point.
/// `ToPosition` is absolute; `ByCoordinate` is relative to `cur`.
fn resolve_endpoint<N>(
    endpoint: &CommandEndPoint<GenericPosition<N, N>, N>,
    cur: Point,
    resolve_x: impl Fn(&N) -> f64,
    resolve_y: impl Fn(&N) -> f64,
) -> Point {
    match endpoint {
        CommandEndPoint::ToPosition(pos) => {
            Point::new(resolve_x(&pos.horizontal), resolve_y(&pos.vertical))
        }
        CommandEndPoint::ByCoordinate(coord) => {
            Point::new(cur.x + resolve_x(&coord.x), cur.y + resolve_y(&coord.y))
        }
    }
}

/// Resolve a ControlPoint to an absolute Point.
/// - `Absolute`: uses the position directly.
/// - `Relative`: the coordinate pair is offset from a base point determined by `ControlReference`:
///   - `Start` (default): relative to the command's starting point (`cur`).
///   - `End`: relative to the command's end point (`end`).
///   - `Origin`: relative to the reference box origin (0,0 in path coordinates).
fn resolve_control_point<N>(
    control_point: &ControlPoint<GenericPosition<N, N>, N>,
    cur: Point,
    end: Point,
    resolve_x: impl Fn(&N) -> f64,
    resolve_y: impl Fn(&N) -> f64,
) -> Point {
    match control_point {
        ControlPoint::Absolute(pos) => {
            Point::new(resolve_x(&pos.horizontal), resolve_y(&pos.vertical))
        }
        ControlPoint::Relative(rel) => {
            let base = match rel.reference {
                ControlReference::Start => cur,
                ControlReference::End => end,
                ControlReference::Origin => Point::ZERO,
            };
            Point::new(
                base.x + resolve_x(&rel.coord.x),
                base.y + resolve_y(&rel.coord.y),
            )
        }
    }
}

/// Reflect a previous control point around the current point.
/// If there is no previous control point (previous command wasn't the matching curve type),
/// returns the current point itself.
fn reflect_point(last_control: Option<Point>, cur: Point) -> Point {
    match last_control {
        Some(ctrl) => Point::new(2.0 * cur.x - ctrl.x, 2.0 * cur.y - ctrl.y),
        None => cur,
    }
}

/// Resolve an AxisEndPoint to an absolute value.
/// `ToPosition` is absolute; `ByCoordinate` is relative to `cur_val`.
fn resolve_axis_endpoint<N>(
    endpoint: &AxisEndPoint<N, N>,
    cur_val: f64,
    resolve: impl Fn(&N) -> f64,
) -> f64 {
    match endpoint {
        AxisEndPoint::ToPosition(pos) => resolve(pos),
        AxisEndPoint::ByCoordinate(val) => cur_val + resolve(val),
    }
}
