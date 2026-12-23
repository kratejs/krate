use super::ElementCx;
use crate::color::{Color, ToColorColor as _};
use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::CopyStyleGetters;
use blitz_dom::local_name;
use kurbo::{Affine, BezPath, Cap, Circle, Join, Point, RoundedRect, Stroke, Vec2};
use peniko::Fill;

impl ElementCx<'_, '_> {
    /// Krate patch: whether this is a select drawn by the engine.
    pub(super) fn is_native_select(&self) -> bool {
        self.element.name.local == local_name!("select")
            && !self.element.is_list_box()
            && self.style.get_box().appearance != style::values::computed::Appearance::None
    }

    /// Krate patch: whether the text editor of this element holds the
    /// label of a select.
    pub(crate) fn is_native_select_label(&self) -> bool {
        self.element.name.local == local_name!("select") && !self.element.is_list_box()
    }

    /// Krate patch: the arrow of a closed select with a native appearance.
    fn draw_select_arrow(&self, scene: &mut impl PaintScene) {
        let content = self.frame.content_box();
        let s = self.scale;
        // The arrow has the last 16px of the content box.
        let cx = content.x1 - 8.0 * s;
        let cy = (content.y0 + content.y1) / 2.0;
        let mut path = BezPath::new();
        path.move_to((cx - 3.5 * s, cy - 1.75 * s));
        path.line_to((cx, cy + 1.75 * s));
        path.line_to((cx + 3.5 * s, cy - 1.75 * s));
        let stroke = Stroke::new(1.5 * s)
            .with_join(Join::Round)
            .with_caps(Cap::Round);
        scene.stroke(
            &stroke,
            self.transform,
            self.style.clone_color().as_srgb_color(),
            None,
            &path,
            AntiAliasing::Enabled,
        );
    }

    /// Krate patch: a number attribute of the element.
    fn number_attr(&self, name: blitz_dom::LocalName) -> Option<f64> {
        self.node
            .attr(name)
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|value| value.is_finite())
    }

    /// Krate patch: a plain rendering of `<progress>` and `<meter>`: a track
    /// and the part of it the value covers. Upstream draws neither.
    fn draw_bar(&self, scene: &mut impl PaintScene, fraction: Option<f64>, fill: Color) {
        let bb = self.frame.border_box;
        let radius = (bb.height() / 2.0).min(bb.width() / 2.0);
        scene.fill(
            Fill::NonZero,
            self.transform,
            Color::from_rgba8(239, 239, 239, 255),
            None,
            &bb.to_rounded_rect(radius),
            AntiAliasing::Enabled,
        );
        if let Some(fraction) = fraction {
            let filled = kurbo::Rect::new(
                bb.x0,
                bb.y0,
                bb.x0 + bb.width() * fraction.clamp(0.0, 1.0),
                bb.y1,
            );
            scene.push_clip_layer(Fill::NonZero, self.transform, &bb.to_rounded_rect(radius));
            scene.fill(
                Fill::NonZero,
                self.transform,
                fill,
                None,
                &filled,
                AntiAliasing::Enabled,
            );
            scene.pop_layer();
        }
        scene.stroke(
            &Stroke::new(self.scale),
            self.transform,
            Color::from_rgba8(118, 118, 118, 255),
            None,
            &bb.inset(-self.scale / 2.0).to_rounded_rect(radius),
            AntiAliasing::Enabled,
        );
    }

    /// Krate patch: a plain rendering of a range input: a track with the
    /// part before the value filled, and a round thumb.
    fn draw_range(&self, scene: &mut impl PaintScene) {
        let min = self.number_attr(local_name!("min")).unwrap_or(0.0);
        let max = self.number_attr(local_name!("max")).unwrap_or(100.0).max(min);
        // Once the user or a script has moved it, its value is in its editor.
        let moved = self.text_input.and_then(|i| i.editor.raw_text().parse::<f64>().ok());
        let value = moved
            .or_else(|| self.number_attr(local_name!("value")))
            .unwrap_or((min + max) / 2.0)
            .clamp(min, max);
        let fraction = if max > min { (value - min) / (max - min) } else { 0.0 };
        let bb = self.frame.border_box;
        let s = self.scale;
        let thumb = (bb.height().min(16.0 * s) / 2.0).max(1.0);
        let cy = (bb.y0 + bb.y1) / 2.0;
        let x = bb.x0 + thumb + (bb.width() - 2.0 * thumb).max(0.0) * fraction;
        let accent = Color::from_rgba8(0, 117, 255, 255);
        let track = kurbo::Rect::new(bb.x0, cy - 2.0 * s, bb.x1, cy + 2.0 * s);
        scene.fill(
            Fill::NonZero,
            self.transform,
            Color::from_rgba8(239, 239, 239, 255),
            None,
            &track.to_rounded_rect(2.0 * s),
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            self.transform,
            accent,
            None,
            &kurbo::Rect::new(bb.x0, cy - 2.0 * s, x, cy + 2.0 * s).to_rounded_rect(2.0 * s),
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            self.transform,
            accent,
            None,
            &Circle::new((x, cy), thumb),
            AntiAliasing::Enabled,
        );
    }

    pub(super) fn draw_input(&self, scene: &mut impl PaintScene) {
        if self.is_native_select() {
            self.draw_select_arrow(scene);
            return;
        }
        if self.element.name.local == local_name!("progress") {
            let max = self.number_attr(local_name!("max")).filter(|m| *m > 0.0).unwrap_or(1.0);
            let fraction = self.number_attr(local_name!("value")).map(|v| v / max);
            self.draw_bar(scene, fraction, Color::from_rgba8(0, 117, 255, 255));
            return;
        }
        if self.element.name.local == local_name!("meter") {
            let min = self.number_attr(local_name!("min")).unwrap_or(0.0);
            let max = self.number_attr(local_name!("max")).unwrap_or(1.0).max(min);
            let value = self.number_attr(local_name!("value")).unwrap_or(min);
            let fraction = if max > min { (value - min) / (max - min) } else { 0.0 };
            self.draw_bar(scene, Some(fraction), Color::from_rgba8(16, 124, 16, 255));
            return;
        }
        if self.element.name.local != local_name!("input") {
            return;
        }
        if self.node.attr(local_name!("type")) == Some("range") {
            self.draw_range(scene);
            return;
        }
        let Some(checked) = self.element.checkbox_input_checked() else {
            return;
        };

        let type_attr = self.node.attr(local_name!("type"));
        let disabled = self.node.attr(local_name!("disabled")).is_some();

        // TODO this should be coming from css accent-color, but I couldn't find how to retrieve it
        let accent_color = if disabled {
            Color::from_rgba8(209, 209, 209, 255)
        } else {
            self.style.clone_color().as_srgb_color()
        };

        let width = self.frame.border_box.width();
        let height = self.frame.border_box.height();
        let min_dimension = width.min(height);
        let scale = (min_dimension - 4.0).max(0.0) / 16.0;

        let frame = self.frame.border_box.to_rounded_rect(scale * 2.0);

        match type_attr {
            Some("checkbox") => {
                draw_checkbox(scene, checked, frame, self.transform, accent_color, scale);
            }
            Some("radio") => {
                let center = frame.center();
                draw_radio_button(scene, checked, center, self.transform, accent_color, scale);
            }
            _ => {}
        }
    }
}

fn draw_checkbox(
    scene: &mut impl PaintScene,
    checked: bool,
    frame: RoundedRect,
    transform: Affine,
    accent_color: Color,
    scale: f64,
) {
    if checked {
        scene.fill(
            Fill::NonZero,
            transform,
            accent_color,
            None,
            &frame,
            AntiAliasing::Enabled,
        );
        //Tick code derived from masonry
        let mut path = BezPath::new();
        path.move_to((2.0, 9.0));
        path.line_to((6.0, 13.0));
        path.line_to((14.0, 2.0));

        path.apply_affine(Affine::translate(Vec2 { x: 2.0, y: 1.0 }).then_scale(scale));

        let style = Stroke {
            width: 2.0 * scale,
            join: Join::Round,
            miter_limit: 10.0,
            start_cap: Cap::Round,
            end_cap: Cap::Round,
            dash_pattern: Default::default(),
            dash_offset: 0.0,
        };

        scene.stroke(
            &style,
            transform,
            Color::WHITE,
            None,
            &path,
            AntiAliasing::Enabled,
        );
    } else {
        scene.fill(
            Fill::NonZero,
            transform,
            Color::WHITE,
            None,
            &frame,
            AntiAliasing::Enabled,
        );
        scene.stroke(
            &Stroke::default(),
            transform,
            accent_color,
            None,
            &frame,
            AntiAliasing::Enabled,
        );
    }
}

fn draw_radio_button(
    scene: &mut impl PaintScene,
    checked: bool,
    center: Point,
    transform: Affine,
    accent_color: Color,
    scale: f64,
) {
    let outer_ring = Circle::new(center, 8.0 * scale);
    let gap = Circle::new(center, 6.0 * scale);
    let inner_circle = Circle::new(center, 4.0 * scale);
    if checked {
        scene.fill(
            Fill::NonZero,
            transform,
            accent_color,
            None,
            &outer_ring,
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            transform,
            Color::WHITE,
            None,
            &gap,
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            transform,
            accent_color,
            None,
            &inner_circle,
            AntiAliasing::Enabled,
        );
    } else {
        const GRAY: Color = color::palette::css::GRAY;
        scene.fill(
            Fill::NonZero,
            transform,
            GRAY,
            None,
            &outer_ring,
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            transform,
            Color::WHITE,
            None,
            &gap,
            AntiAliasing::Enabled,
        );
    }
}
