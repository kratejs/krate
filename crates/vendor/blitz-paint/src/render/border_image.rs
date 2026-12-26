//! Krate patch: stretch the nine slices of a generated CSS border image.
//! A gradient has no intrinsic dimensions, so its source is the complete
//! border image area. Each patch samples that same original gradient.

use super::ElementCx;
use anyrender::{AntiAliasing, Paint, PaintScene};
use blitz_dom::CopyStyleGetters;
use kurbo::{Affine, Rect};
use peniko::Fill;
use style::values::{
    computed::{
        CSSPixelLength, NonNegativeLengthOrNumber, NonNegativeNumberOrPercentage,
        NumberOrPercentage, border::BorderImageSideWidth,
    },
    generics::image::GenericImage,
    specified::border::BorderImageRepeatKeyword,
};

/// Use the same area for culling, opacity layers and painting.
pub(super) fn area(styles: &super::ComputedValues, bb: Rect, bw: kurbo::Insets, scale: f64) -> Rect {
    let style = styles.get_border();
    if !matches!(&style.border_image_source, GenericImage::Gradient(_)) {
        return bb;
    }
        let outset = |v: &NonNegativeLengthOrNumber, width: f64| match v {
            NonNegativeLengthOrNumber::Number(n) => n.0 as f64 * width,
            NonNegativeLengthOrNumber::Length(l) => l.0.px() as f64 * scale,
        };
        let o = &style.border_image_outset;
        Rect::new(
            bb.x0 - outset(&o.3, bw.x0),
            bb.y0 - outset(&o.0, bw.y0),
            bb.x1 + outset(&o.1, bw.x1),
            bb.y1 + outset(&o.2, bw.y1),
        )
}

impl ElementCx<'_, '_> {
    pub(super) fn draw_gradient_border(&self, scene: &mut impl PaintScene) -> bool {
        let style = self.style.get_border();
        let GenericImage::Gradient(image) = &style.border_image_source else {
            return false;
        };
        let repeat = &style.border_image_repeat;
        if repeat.0 != BorderImageRepeatKeyword::Stretch
            || repeat.1 != BorderImageRepeatKeyword::Stretch
        {
            return false;
        }
        let bw = self.frame.border_width;
        let area = area(&self.style, self.frame.border_box, bw, self.scale);
        let (w, h) = (area.width(), area.height());
        if !area.is_finite() || w <= 0.0 || h <= 0.0 {
            return false;
        }
        let slice = |v: &NonNegativeNumberOrPercentage, extent: f64| {
            let value = match v.0 {
                NumberOrPercentage::Number(n) => n as f64 * self.scale,
                NumberOrPercentage::Percentage(p) => p.0 as f64 * extent,
            };
            value.clamp(0., extent)
        };
        let offsets = &style.border_image_slice.offsets;
        let side = |value: &BorderImageSideWidth, border: f64, extent: f64, source: f64| match value {
            BorderImageSideWidth::Auto => source.floor(),
            BorderImageSideWidth::Number(n) => n.0 as f64 * border,
            BorderImageSideWidth::LengthPercentage(l) => (l.0.resolve(
                CSSPixelLength::new((extent / self.scale) as f32),
            ).px() as f64 * self.scale).floor(),
        };
        let widths = &style.border_image_width;
        let left = side(&widths.3, bw.x0, w, slice(&offsets.3, w));
        let right = side(&widths.1, bw.x1, w, slice(&offsets.1, w));
        let top = side(&widths.0, bw.y0, h, slice(&offsets.0, h));
        let bottom = side(&widths.2, bw.y1, h, slice(&offsets.2, h));
        // If opposite widths overlap, reduce all four by the same ratio.
        let factor = 1_f64.min(w / (left + right)).min(h / (top + bottom));
        let sx = [0., slice(&offsets.3, w), w - slice(&offsets.1, w), w];
        let sy = [0., slice(&offsets.0, h), h - slice(&offsets.2, h), h];
        let dx = [area.x0, area.x0 + factor * left, area.x1 - factor * right, area.x1];
        let dy = [area.y0, area.y0 + factor * top, area.y1 - factor * bottom, area.y1];

        let (gradient, local) = crate::gradient::to_peniko_gradient(
            image, Rect::new(0., 0., w, h), self.scale, &self.style.clone_color(),
        );
        for row in 0..3 {
            for col in 0..3 {
                if row == 1 && col == 1 && !style.border_image_slice.fill {
                    continue;
                }
                let src = Rect::new(sx[col], sy[row], sx[col + 1], sy[row + 1]);
                let dest = Rect::new(dx[col], dy[row], dx[col + 1], dy[row + 1]).round();
                if src.width() <= 0. || src.height() <= 0. || dest.width() <= 0. || dest.height() <= 0. {
                    continue;
                }
                let brush = Affine::translate(dest.origin().to_vec2())
                    * Affine::scale_non_uniform(dest.width() / src.width(), dest.height() / src.height())
                    * Affine::translate(-src.origin().to_vec2())
                    * local.unwrap_or(Affine::IDENTITY);
                scene.fill(
                    Fill::NonZero,
                    self.transform,
                    Paint::Gradient(&gradient),
                    Some(brush),
                    &dest,
                    AntiAliasing::Enabled,
                );
            }
        }
        true
    }
}
