use euclid::default::Rect;
use kurbo::{Affine, Vec2};
use style::{
    properties::generated::style_structs::Box as BoxStyleStruct,
    values::{
        computed::{CSSPixelLength, Rotate},
        generics::transform::{Scale, Translate},
    },
};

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
pub fn resolve_2d_transform(
    box_styles: &BoxStyleStruct,
    reference_box: Rect<CSSPixelLength>,
) -> Option<Affine> {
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
        let (matrix, _) = box_styles.transform.to_transform_3d_matrix_f64(Some(&reference_box)).ok()?;
        if !matrix.is_invertible() {
            return Some(Affine::scale(0.));
        }
        if matrix.m14 != 0. || matrix.m24 != 0. {
            // Keep independent translate, rotate and scale properties even
            // when the transform list requires a projective renderer.
            Transform3D::identity()
        } else if matrix.is_2d() {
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
    let w = m.m44 - m.m34 * z;
    // The whole plane lies on or behind the viewer, or has no inverse.
    // An absent transform means identity, so return an empty projection.
    if w <= 0. || !m.is_invertible() {
        return Some(Affine::scale(0.));
    }
    let coefficients = [
        m.m11, m.m12, m.m21, m.m22, m.m41 - z * m.m31, m.m42 - z * m.m32,
    ].map(|v| v / w);
    if !coefficients.iter().all(|v| v.is_finite()) {
        return None;
    }
    let offset = Affine::translate(Vec2::new(
        origin.horizontal.resolve(reference_box.width()).px() as f64,
        origin.vertical.resolve(reference_box.height()).px() as f64,
    ));
    let resolved = offset * Affine::new(coefficients) * offset.inverse();
    (resolved != Affine::IDENTITY).then_some(resolved)
}
