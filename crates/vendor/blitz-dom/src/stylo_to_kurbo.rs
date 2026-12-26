use euclid::default::Rect;
use kurbo::{Affine, Vec2};
use style::{
    properties::generated::style_structs::Box as BoxStyleStruct,
    values::{
        computed::{CSSPixelLength, Rotate},
        generics::transform::{Scale, Translate},
    },
};

/// The action of a CSS transform on the local z=0 plane. The two
/// numerators and their homogeneous divisor are in device coordinates.
/// A constant divisor is normalized to one for the affine fast path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneTransform {
    xy: Affine,
    w: [f64; 3],
    pub(crate) back_facing: bool,
}

impl PlaneTransform {
    fn flat(xy: Affine) -> Self {
        Self {
            xy,
            w: [0., 0., 1.],
            back_facing: false,
        }
    }

    pub fn affine(self) -> Option<Affine> {
        (self.w == [0., 0., 1.]).then_some(self.xy)
    }

    pub fn project(self, p: kurbo::Point) -> Option<kurbo::Point> {
        let [g, h, i] = self.w;
        let w = g * p.x + h * p.y + i;
        if w <= 0. || !w.is_finite() {
            return None;
        }
        self.divide(p, w)
    }

    // CSSOM bounds use the signed coordinates of all four corners,
    // even if part or all of the box is behind the viewer. At w=0 the
    // homogeneous coordinates are left unscaled. Paint and hit tests
    // instead use project() and discard nonpositive w.
    pub(crate) fn project_corner(self, p: kurbo::Point) -> Option<kurbo::Point> {
        let [g, h, i] = self.w;
        let w = g * p.x + h * p.y + i;
        self.divide(p, if w == 0. { 1. } else { w })
    }

    fn divide(self, p: kurbo::Point, w: f64) -> Option<kurbo::Point> {
        let q = self.xy * p;
        let q = kurbo::Point::new(q.x / w, q.y / w);
        q.is_finite().then_some(q)
    }

    pub fn inverse(self) -> Option<Self> {
        if let Some(t) = self.affine() {
            return (t.determinant() != 0.).then(|| Self::flat(t.inverse()));
        }
        let [a, b, c, d, e, f] = self.xy.as_coeffs();
        let [g, h, i] = self.w;
        let det = a * (d * i - f * h) + c * (f * g - b * i) + e * (b * h - d * g);
        if det == 0. || !det.is_finite() {
            return None;
        }
        Some(Self {
            xy: Affine::new(
                [
                    d * i - f * h,
                    f * g - b * i,
                    e * h - c * i,
                    a * i - e * g,
                    c * f - d * e,
                    b * e - a * f,
                ]
                .map(|v| v / det),
            ),
            w: [b * h - d * g, c * g - a * h, a * d - c * b].map(|v| v / det),
            back_facing: self.back_facing,
        })
    }

    pub fn transform_rect_bbox(self, rect: kurbo::Rect) -> kurbo::Rect {
        use kurbo::{Point, Rect};
        if let Some(t) = self.affine() {
            return t.transform_rect_bbox(rect);
        }
        let corners = [
            Point::new(rect.x0, rect.y0),
            Point::new(rect.x1, rect.y0),
            Point::new(rect.x1, rect.y1),
            Point::new(rect.x0, rect.y1),
        ]
        .map(|p| self.project(p));
        let mut visible = corners.into_iter().flatten();
        let Some(p) = visible.next() else {
            return Rect::ZERO;
        };
        if corners.contains(&None) {
            // The horizon crosses the box. Do not cull finite portions
            // of it; the painter intersects this with its viewport.
            return Rect::new(-1e6, -1e6, 1e6, 1e6);
        }
        visible.fold(Rect::new(p.x, p.y, p.x, p.y), |bbox, pt| bbox.union_pt(pt))
    }

    pub(crate) fn at_scale(self, scale: f64) -> Self {
        let [a, b, c, d, x, y] = self.xy.as_coeffs();
        let [g, h, i] = self.w;
        Self {
            xy: Affine::new([a, b, c, d, x * scale, y * scale]),
            w: [g / scale, h / scale, i],
            back_facing: self.back_facing,
        }
    }
}

/// Retain the public affine-only conversion for other Blitz consumers.
pub fn resolve_2d_transform(
    box_styles: &BoxStyleStruct,
    reference_box: Rect<CSSPixelLength>,
) -> Option<Affine> {
    resolve_plane_transform(box_styles, reference_box, None)?.affine()
}

// 6. Current Transformation Matrix
//
// The transformation matrix is computed from the transform, transform-origin, translate, rotate, scale, and offset properties as follows:
//
//   - Start with the identity matrix.
//   - Translate by the computed X, Y, and Z values of transform-origin.
//   - Translate by the computed X, Y, and Z values of translate.
//   - Rotate by the computed <angle> about the specified axis of rotate.
//   - Scale by the computed X, Y, and Z values of scale.
//   - Translate and rotate by the transform specified by offset.
//   - Multiply by each of the transform functions in transform from left to right.
//   - Translate by the negated computed X, Y and Z values of transform-origin.
//
// <https://drafts.csswg.org/css-transforms-2/#ctm>
pub(crate) fn resolve_plane_transform(
    box_styles: &BoxStyleStruct,
    reference_box: Rect<CSSPixelLength>,
    perspective: Option<(f64, Vec2)>,
) -> Option<PlaneTransform> {
    use euclid::default::Transform3D;
    use style::values::generics::transform::get_normalized_vector_and_angle;

    // Krate patch: compose in 3D first. A flat element can use an exact
    // affine projection whenever its homogeneous divisor is constant.
    // In particular, rotations about X or Y change the visible extent,
    // and one rotation can bring depth from an earlier operation back
    // into view. Projecting the individual functions would lose that.
    let mut m = if box_styles.transform.0.is_empty() {
        if matches!(box_styles.translate, Translate::None)
            && matches!(box_styles.rotate, Rotate::None)
            && matches!(box_styles.scale, Scale::None)
        {
            return None;
        }
        Transform3D::<f64>::identity()
    } else {
        let (matrix, _) = box_styles
            .transform
            .to_transform_3d_matrix_f64(Some(&reference_box))
            .ok()?;
        if !matrix.is_invertible() {
            return Some(PlaneTransform::flat(Affine::scale(0.)));
        }
        if matrix.is_2d() {
            matrix.cast::<f32>().cast::<f64>()
        } else {
            matrix
        }
    };
    if let Scale::Scale(x, y, z) = box_styles.scale {
        m = m.then(&Transform3D::scale(x as f64, y as f64, z as f64));
    }
    let axis = match box_styles.rotate {
        Rotate::None => None,
        Rotate::Rotate(angle) => Some((0., 0., 1., angle.radians64())),
        Rotate::Rotate3D(x, y, z, angle) => {
            Some(get_normalized_vector_and_angle(x, y, z, angle.radians64()))
        }
    };
    if let Some((x, y, z, radians)) = axis {
        m = m.then(&Transform3D::rotation(
            x as f64,
            y as f64,
            z as f64,
            euclid::Angle::radians(radians),
        ));
    }
    if let Translate::Translate(x, y, z) = &box_styles.translate {
        m = m.then(&Transform3D::translation(
            x.resolve(reference_box.width()).px() as f64,
            y.resolve(reference_box.height()).px() as f64,
            z.px() as f64,
        ));
    }

    let origin = &box_styles.transform_origin;
    let z = origin.depth.px() as f64;
    let x = origin.horizontal.resolve(reference_box.width()).px() as f64;
    let y = origin.vertical.resolve(reference_box.height()).px() as f64;
    m = Transform3D::translation(-x, -y, -z)
        .then(&m)
        .then(&Transform3D::translation(x, y, z));
    if let Some((distance, eye)) = perspective {
        m = m
            .then(&Transform3D::translation(-eye.x, -eye.y, 0.))
            .then(&Transform3D::perspective(distance.max(1.)))
            .then(&Transform3D::translation(eye.x, eye.y, 0.));
    }
    let empty = PlaneTransform::flat(Affine::scale(0.));
    if !m.is_invertible() {
        return Some(empty);
    }
    let xy = [m.m11, m.m12, m.m21, m.m22, m.m41, m.m42];
    let w = [m.m14, m.m24, m.m44];
    if !xy.iter().chain(&w).all(|v| v.is_finite()) {
        return Some(empty);
    }
    // Only the original 3D matrix can distinguish a back face from a
    // mirrored front face. CSSOM still needs both projected rectangles.
    let back_facing = m.is_backface_visible();
    if w[0] != 0. || w[1] != 0. || w[2] <= 0. {
        return Some(PlaneTransform {
            xy: Affine::new(xy),
            w,
            back_facing,
        });
    }
    let resolved = Affine::new(xy.map(|v| v / w[2]));
    (back_facing || resolved != Affine::IDENTITY).then_some(PlaneTransform {
        back_facing,
        ..PlaneTransform::flat(resolved)
    })
}
