use super::ElementCx;
use crate::color::{Color, ToColorColor as _};
use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::CopyStyleGetters;
use blitz_dom::local_name;
use kurbo::{Affine, BezPath, Cap, Circle, Join, Rect, Stroke};
use style::computed_value_flags::ComputedValueFlags;
use style::values::computed::{Appearance, ColorOrAuto, Resize};
use peniko::{Fill, Gradient};

const FIELD_DARK: Color = Color::from_rgba8(59, 59, 59, 255);
const BORDER_DARK: Color = Color::from_rgba8(133, 133, 133, 255);
const BORDER_LIGHT: Color = Color::from_rgba8(118, 118, 118, 255);
const BUTTON_LIGHT: Color = Color::from_rgba8(239, 239, 239, 255);

/// The highlight and the contrasting face used behind it.
struct Accent {
    fill: Color,
    dark: bool,
    disabled: bool,
}

impl Accent {
    fn face(&self) -> Color {
        if self.dark { FIELD_DARK } else { Color::WHITE }
    }
}

impl ElementCx<'_, '_> {
    /// Leave the legend's part of the top border open, including when
    /// the legend itself has a transparent background.
    pub(super) fn draw_fieldset_border(&self, scene: &mut impl PaintScene, legend: &blitz_dom::Node) {
        let layout = legend.final_layout();
        let bb = self.frame.border_box;
        let left = f64::from(layout.location.x) * self.scale;
        let right = left + f64::from(layout.size.width) * self.scale;
        let bottom = bb.y0 + self.frame.border_width.y0;
        let mut clip = BezPath::new();
        clip.move_to((bb.x0, bb.y0));
        clip.line_to((left, bb.y0));
        clip.line_to((left, bottom));
        clip.line_to((right, bottom));
        clip.line_to((right, bb.y0));
        clip.line_to((bb.x1, bb.y0));
        clip.line_to((bb.x1, bb.y1));
        clip.line_to((bb.x0, bb.y1));
        clip.close_path();
        scene.push_clip_layer(Fill::NonZero, self.transform, &clip);
        self.draw_border(scene);
        scene.pop_layer();
    }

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
        let cx = if !self.style.writing_mode.is_bidi_ltr() {
            content.x0 + 8.0 * s
        } else {
            content.x1 - 8.0 * s
        };
        let cy = (content.y0 + content.y1) / 2.0;
        let mut path = BezPath::new();
        path.move_to((cx - 3.5 * s, cy - 1.75 * s));
        path.line_to((cx, cy + 1.75 * s));
        path.line_to((cx + 3.5 * s, cy - 1.75 * s));
        let stroke = Stroke::new(2.0 * s)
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

    fn dark(&self) -> bool {
        self.context.dom.scrollbar_dark(self.node.id)
    }

    fn is_color_input(&self) -> bool {
        self.element.name.local == local_name!("input")
            && self.node.attr(local_name!("type")).is_some_and(|kind| kind.eq_ignore_ascii_case("color"))
    }

    fn is_range_input(&self) -> bool {
        self.element.name.local == local_name!("input")
            && self.node.attr(local_name!("type")).is_some_and(|kind| kind.eq_ignore_ascii_case("range"))
    }

    fn custom_frame(&self) -> bool {
        self.style.get_box().appearance == Appearance::None
            || self.style.flags.contains(ComputedValueFlags::HAS_AUTHOR_OR_USER_SPECIFIED_BORDER_BACKGROUND)
    }

    fn disabled(&self) -> bool {
        if self.element.has_attr(local_name!("disabled")) {
            return true;
        }
        let dom = self.context.dom;
        let mut child = self.node;
        while let Some(parent) = child.parent.and_then(|id| dom.get_node(id)) {
            if parent.data.is_element_with_tag_name(&local_name!("fieldset"))
                && parent.attr(local_name!("disabled")).is_some()
            {
                // Only the first legend is exempt, and an outer fieldset
                // can still disable a control within that legend.
                let is_legend = |node: &blitz_dom::Node| {
                    node.data.is_element_with_tag_name(&local_name!("legend"))
                };
                if !is_legend(child)
                    || parent.children.iter().find(|&&id| dom.get_node(id).is_some_and(is_legend))
                        != Some(&child.id)
                {
                    return true;
                }
            }
            child = parent;
        }
        false
    }

    /// Native controls ignore CSS borders on checkboxes and radio buttons.
    /// On a text field or button a custom background or border switches
    /// the whole box back to CSS painting.
    pub(super) fn has_native_frame(&self) -> bool {
        if self.style.get_box().appearance == Appearance::None {
            return false;
        }
        match self.element.name.local {
            local_name!("input") => match self.node.attr(local_name!("type")) {
                Some("checkbox" | "radio") => return true,
                _ if self.is_range_input() => return true,
                Some("button" | "reset" | "submit") => {}
                // Construction already classified missing and invalid types.
                _ if self.text_input.is_some() || self.is_color_input()
                    || self.context.dom.date_button(self.node.id).is_some() => {}
                _ => return false,
            },
            local_name!("button") | local_name!("textarea") | local_name!("select") => {}
            _ => return false,
        }
        !self.custom_frame()
    }

    /// Keep the CSS border widths for layout. Chromium draws just one
    /// pixel of border on an unstyled native field, even for a 2px inset.
    pub(super) fn draw_native_frame(&self, scene: &mut impl PaintScene) {
        let button = match self.element.name.local {
            local_name!("button") => true,
            local_name!("input") => match self.node.attr(local_name!("type")) {
                Some("checkbox" | "radio") => return,
                _ if self.is_range_input() => return,
                Some("submit" | "reset" | "button") => true,
                _ => self.is_color_input(),
            },
            _ => false,
        };
        let dark = self.dark();
        let disabled = self.disabled();
        let (background, border) = match (dark, disabled, button) {
            (false, false, true) => (BUTTON_LIGHT, BORDER_LIGHT),
            (false, false, false) => (Color::WHITE, BORDER_LIGHT),
            (true, false, true) => (Color::from_rgba8(107, 107, 107, 255), Color::TRANSPARENT),
            (true, false, false) => (FIELD_DARK, BORDER_DARK),
            // Effective fills measured on black and white pages. The
            // translucent border goes beside the face, not over it.
            (false, true, true) => (
                Color::from_rgba8(216, 216, 216, 112), Color::from_rgba8(153, 153, 153, 117),
            ),
            (false, true, false) if self.element.name.local == local_name!("select") => (
                Color::from_rgba8(244, 244, 244, 121), Color::from_rgba8(128, 128, 128, 66),
            ),
            (false, true, false) => (
                Color::from_rgba8(245, 245, 245, 173), Color::from_rgba8(128, 128, 128, 94),
            ),
            (true, true, true) => (Color::from_rgba8(54, 54, 54, 255), Color::TRANSPARENT),
            (true, true, false) => (FIELD_DARK.with_alpha(0.68), Color::from_rgba8(98, 98, 98, 255)),
        };
        let bb = self.frame.border_box;
        let s = self.scale.min(bb.width()).min(bb.height());
        let radius = if button { 2.0 * s } else { s };
        let inset = if disabled && !dark { s } else { 0.0 };
        scene.fill(
            Fill::NonZero, self.transform, background, None,
            &bb.inset(-inset).to_rounded_rect(radius - inset), AntiAliasing::Enabled,
        );
        if s > 0.0 && border != Color::TRANSPARENT {
            scene.stroke(
                &Stroke::new(s), self.transform, border, None,
                &bb.inset(-s / 2.0).to_rounded_rect(radius - s / 2.0), AntiAliasing::Enabled,
            );
        }
    }

    /// Resolve currentColor at the control. An authored highlight is
    /// composited over the canvas before choosing a contrasting glyph.
    fn accent(&self) -> Accent {
        let dark = self.dark();
        if self.element.name.local == local_name!("input") && self.disabled() {
            return Accent {
                fill: if dark {
                    Color::from_rgba8(117, 117, 117, 255)
                } else if self.is_range_input() {
                    Color::from_rgba8(203, 203, 203, 255)
                } else {
                    Color::from_rgba8(209, 209, 209, 255)
                },
                dark,
                disabled: true,
            };
        }
        match &self.style.get_inherited_ui().accent_color {
            ColorOrAuto::Auto => Accent {
                fill: if dark {
                    Color::from_rgba8(153, 200, 255, 255)
                } else {
                    Color::from_rgba8(0, 117, 255, 255)
                },
                dark,
                disabled: false,
            },
            ColorOrAuto::Color(c) => {
                let color = c.resolve_to_absolute(&self.style.clone_color()).as_srgb_color();
                let canvas = if dark { Color::from_rgba8(18, 18, 18, 255) } else { Color::WHITE };
                let fill = canvas.lerp_rect(color.with_alpha(1.0), color.components[3]);
                let dark = if dark {
                    crate::color::contrast_ratio(fill, FIELD_DARK) >= 3.0
                } else {
                    crate::color::contrast_ratio(fill, Color::WHITE) < 3.0
                };
                Accent { fill, dark, disabled: false }
            }
        }
    }

    /// The value fills a clipped track from inline-start. Range inputs
    /// and progress share the track, while meters use a status color.
    fn draw_bar(&self, scene: &mut impl PaintScene, bb: Rect, fraction: f64, accent: Accent) {
        let meter = self.element.name.local == local_name!("meter");
        let (track, border) = match (accent.dark, accent.disabled, meter) {
            (true, true, _) => (Color::from_rgba8(54, 54, 54, 255), Color::from_rgba8(98, 98, 98, 255)),
            (false, true, _) => (BUTTON_LIGHT.with_alpha(0.3), BORDER_LIGHT.with_alpha(0.3)),
            (true, false, _) => (FIELD_DARK, BORDER_DARK),
            (false, false, true) => (BUTTON_LIGHT, Color::from_rgba8(203, 203, 203, 255)),
            (false, false, false) => (BUTTON_LIGHT, BORDER_LIGHT.with_alpha(0.5)),
        };
        let height = if self.element.name.local == local_name!("input") {
            8.0 * self.scale
        } else {
            bb.height() / 2.0
        };
        let bb = Rect::from_center_size(bb.center(), (bb.width(), height));
        if bb.width() <= 0.0 || bb.height() <= 0.0 {
            return;
        }
        let radius = bb.width().min(bb.height()) / 2.0;
        let rounded = bb.to_rounded_rect(radius);
        scene.fill(Fill::NonZero, self.transform, track, None, &rounded, AntiAliasing::Enabled);
        if fraction > 0.0 {
            let width = (bb.width() * fraction.min(1.0)).round().min(bb.width());
            let x = if !self.style.writing_mode.is_bidi_ltr() { bb.x1 - width } else { bb.x0 };
            scene.push_clip_layer(Fill::NonZero, self.transform, &rounded);
            scene.fill(
                Fill::NonZero, self.transform, accent.fill, None,
                &Rect::new(x, bb.y0, x + width, bb.y1), AntiAliasing::Enabled,
            );
            scene.pop_layer();
        }
        let stroke = self.scale.min(radius);
        scene.stroke(
            &Stroke::new(stroke), self.transform, border, None,
            &bb.inset(-stroke / 2.0).to_rounded_rect(radius - stroke / 2.0), AntiAliasing::Enabled,
        );
    }

    fn draw_range(&self, scene: &mut impl PaintScene) {
        let min = self.number_attr(local_name!("min")).unwrap_or(0.0);
        let max = self.number_attr(local_name!("max")).unwrap_or(100.0).max(min);
        let moved = self.text_input.and_then(|i| i.editor.raw_text().parse::<f64>().ok());
        let value = moved
            .filter(|v| v.is_finite())
            .or_else(|| self.number_attr(local_name!("value")))
            .unwrap_or((min + max) / 2.0)
            .clamp(min, max);
        let fraction = if max > min { (value - min) / (max - min) } else { 0.0 };
        let bb = self.frame.content_box();
        let s = self.scale;
        let thumb = (bb.width().min(16.0 * s) / 2.0).max(0.0);
        let distance = thumb + (bb.width() - 2.0 * thumb).max(0.0) * fraction;
        let x = if !self.style.writing_mode.is_bidi_ltr() {
            bb.x1 - distance
        } else {
            bb.x0 + distance
        };
        let accent = self.accent();
        let fill = accent.fill;
        if self.style.get_box().appearance != Appearance::None && bb.width() > 2.0 * s {
            let track = bb.inset((-s, 0.0));
            self.draw_bar(scene, track, (distance - s) / track.width(), accent);
        }
        scene.fill(
            Fill::NonZero, self.transform, fill, None,
            &Circle::new((x.round(), bb.center().y), (thumb - 0.5 * s).max(0.0)),
            AntiAliasing::Enabled,
        );
    }

    /// A custom progress or meter still has its own track and value
    /// inside the CSS content box, even with appearance:none.
    fn draw_css_bar(&self, scene: &mut impl PaintScene, fraction: f64, meter: Option<u32>) {
        let bb = self.frame.content_box();
        if bb.width() <= 0.0 || bb.height() <= 0.0 {
            return;
        }
        let width = (bb.width() * fraction.clamp(0.0, 1.0)).round().min(bb.width());
        let x = if self.style.writing_mode.is_bidi_ltr() { bb.x0 } else { bb.x1 - width };
        let Some(region) = meter else {
            let fill = Rect::new(x, bb.y0, x + width, bb.y1);
            scene.fill(Fill::NonZero, self.transform, color::palette::css::GRAY, None, &bb, AntiAliasing::Enabled);
            scene.fill(Fill::NonZero, self.transform, color::palette::css::GREEN, None, &fill, AntiAliasing::Enabled);
            return;
        };
        let track = Rect::from_center_size(bb.center(), (bb.width(), bb.height() / 2.0));
        let fill = Rect::new(x, track.y0, x + width, track.y1);
        let gradient = |colors: [u32; 4]| {
            let [a,b,c,d] = colors.map(|rgb| Color::from_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255));
            Gradient::new_linear((0.0, track.y0), (0.0, track.y1))
                .with_stops([(0.0, a), (0.2, b), (0.45, c), (0.55, c), (1.0, d)])
        };
        let colors = match region {
            0 => [0xaadd66, 0xcceeaa, 0x77aa33, 0xaadd77],
            1 => [0xffee77, 0xffffcc, 0xddbb33, 0xffee77],
            _ => [0xff7777, 0xffcccc, 0xdd4444, 0xff7777],
        };
        let background = gradient([0xdddddd, 0xeeeeee, 0xcccccc, 0xdddddd]);
        scene.fill(Fill::NonZero, self.transform, &background, None, &track, AntiAliasing::Enabled);
        scene.fill(Fill::NonZero, self.transform, &gradient(colors), None, &fill, AntiAliasing::Enabled);
    }

    fn draw_meter(&self, scene: &mut impl PaintScene) {
        let min = self.number_attr(local_name!("min")).unwrap_or(0.0);
        let max = self.number_attr(local_name!("max")).unwrap_or(1.0).max(min);
        let value = self.number_attr(local_name!("value")).unwrap_or(0.0).clamp(min, max);
        let low = self.number_attr(local_name!("low")).unwrap_or(min).clamp(min, max);
        let high = self.number_attr(local_name!("high")).unwrap_or(max).clamp(low, max);
        let optimum = self.number_attr(local_name!("optimum")).unwrap_or((min + max) / 2.0);
        let fraction = if max > min { (value - min) / (max - min) } else { 0.0 };
        let region = |v| if v < low { -1_i32 } else if v > high { 1 } else { 0 };
        let distance = region(value).abs_diff(region(optimum.clamp(min, max)));
        if self.custom_frame() {
            self.draw_css_bar(scene, fraction, Some(distance));
            return;
        }
        let dark = self.dark();
        let fill = match (dark, distance) {
            (false, 0) => Color::from_rgba8(16, 124, 16, 255),
            (false, 1) => Color::from_rgba8(255, 185, 0, 255),
            (false, _) => Color::from_rgba8(216, 59, 1, 255),
            (true, 0) => Color::from_rgba8(116, 179, 116, 255),
            (true, 1) => Color::from_rgba8(242, 200, 18, 255),
            (true, _) => Color::from_rgba8(233, 143, 109, 255),
        };
        self.draw_bar(scene, self.frame.content_box(), fraction, Accent { fill, dark, disabled: false });
    }

    /// Krate patch: the swatch stays inside the box with appearance:none
    /// as well. Its own border and wrapper are independent of the button.
    fn draw_color_swatch(&self, scene: &mut impl PaintScene) {
        let s = self.scale;
        let content = self.frame.content_box();
        let x = content.x0 + 2.0 * s;
        let y = content.y0 + (content.height() / 2.0).round().min(4.0 * s);
        let width = (content.width() - 4.0 * s).max(2.0 * s);
        let height = (content.height() - 8.0 * s).max(2.0 * s);
        let frame = Rect::new(x, y, x + width, y + height);
        let border = Color::from_rgba8(119, 119, 119, 255);
        scene.fill(Fill::NonZero, self.transform, border, None, &frame, AntiAliasing::Enabled);
        if width > 2.0 * s && height > 2.0 * s {
            let fill = self.node.attr(local_name!("value"))
                .and_then(|value| value.parse::<Color>().ok())
                .unwrap_or(Color::BLACK)
                .with_alpha(1.0);
            scene.fill(Fill::NonZero, self.transform, fill, None, &frame.inset(-s), AntiAliasing::Enabled);
        }
    }

    /// Chromium's automatic focus indicator is centred on the outline
    /// edge, one pixel inside the border for controls with a frame.
    pub(super) fn draw_auto_outline(&self, scene: &mut impl PaintScene) {
        let outline = self.style.get_outline();
        let color = outline
            .outline_color
            .resolve_to_absolute(&self.style.clone_color())
            .as_srgb_color();
        let s = self.scale;
        let widths = self.frame.border_width;
        let inset = widths
            .x0
            .min(widths.x1)
            .min(widths.y0)
            .min(widths.y1)
            .min(s);
        let offset = outline.outline_offset.to_f64_px() * s - inset;
        let bounds = self.frame.border_box.inset(offset);
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return;
        }

        // Two overlapping strokes leave a contrasting outer edge even
        // for inset outlines or a partly transparent outline colour.
        let contrast = if self.dark() {
            Color::from_rgba8(16, 16, 16, 255)
        } else {
            Color::WHITE
        };
        let radii = self.frame.border_radii;
        for (extra, ink) in [(s, contrast), (0., color)] {
            use crate::kurbo_css::{CssBox, NonUniformRoundedRectRadii};
            use kurbo::{Insets, Vec2};

            let adjust = |r: Vec2| {
                let grow = |v: f64| (v + offset).max(3. * s) + extra;
                Vec2::new(grow(r.x), grow(r.y))
            };
            let ring = CssBox::new(
                bounds.inset(extra),
                Insets::ZERO,
                Insets::ZERO,
                0.,
                NonUniformRoundedRectRadii {
                    top_left: adjust(radii.top_left),
                    top_right: adjust(radii.top_right),
                    bottom_right: adjust(radii.bottom_right),
                    bottom_left: adjust(radii.bottom_left),
                },
            );
            let mut path = ring.border_box_path();
            path.close_path();
            scene.stroke(
                &Stroke::new(2. * s),
                self.transform,
                ink,
                None,
                &path,
                AntiAliasing::Enabled,
            );
        }
    }

    /// The two diagonal steps in the unscrolled corner of a textarea.
    pub(super) fn draw_resize_grip(&self, scene: &mut impl PaintScene) {
        if self.element.name.local != local_name!("textarea") || self.style.get_box().resize == Resize::None {
            return;
        }
        let rect = self.frame.padding_box();
        let ltr = self.style.writing_mode.is_bidi_ltr();
        let color = if self.dark() { Color::WHITE } else { Color::BLACK }.with_alpha(0.6);
        let s = self.scale;
        for length in [3, 7] {
            for offset in 0..length {
                let dx = f64::from(offset + 3) * s;
                let dy = f64::from(length - offset + 2) * s;
                if dx > rect.width() || dy > rect.height() {
                    continue;
                }
                let x = if ltr { rect.x1 - dx } else { rect.x0 + dx - s };
                let y = rect.y1 - dy;
                let dot = Rect::new(x, y, x + s, y + s);
                scene.fill(Fill::NonZero, self.transform, color, None, &dot, AntiAliasing::Enabled);
            }
        }
    }

    /// Use the picker button's shadow layout so that the glyph and its
    /// hit target stay together as the field's font and width change.
    fn draw_picker_icon(&self, scene: &mut impl PaintScene, button: &blitz_dom::Node) {
        if self.disabled() || self.element.has_attr(local_name!("readonly")) {
            return;
        }
        let layout = button.final_layout();
        let clock = self.node.attr(local_name!("type")).is_some_and(|t| t.eq_ignore_ascii_case("time"));
        let padding = if clock { 3.0 } else { 2.0 };
        let size = f64::from(layout.size.width.min(layout.size.height)) - 2.0 * padding;
        if size <= 0.0 {
            return;
        }
        let x = f64::from(layout.location.x) + padding;
        let y = f64::from(layout.location.y) + padding;
        let transform = self.transform * Affine::scale(self.scale)
            * Affine::translate((x, y)) * Affine::scale(size / 24.0);
        let ink = if self.dark() { Color::WHITE } else { Color::BLACK };
        let stroke = Stroke::new(2.0);
        let aa = AntiAliasing::Enabled;
        if clock {
            let rim = Circle::new((12.0, 12.0), 9.0);
            scene.stroke(&stroke, transform, ink, None, &rim, aa);
            let mut hands = BezPath::new();
            hands.move_to((12.0, 6.0));
            hands.line_to((12.0, 12.0));
            hands.line_to((16.0, 15.0));
            scene.stroke(&Stroke::new(1.5), transform, ink, None, &hands, aa);
        } else {
            let page = Rect::new(4.0, 5.0, 20.0, 21.0).to_rounded_rect(1.0);
            scene.stroke(&stroke, transform, ink, None, &page, aa);
            for part in [
                Rect::new(4.0, 5.0, 20.0, 9.0),
                Rect::new(7.0, 2.0, 9.0, 6.0),
                Rect::new(15.0, 2.0, 17.0, 6.0),
            ] {
                scene.fill(Fill::NonZero, transform, ink, None, &part, aa);
            }
        }
    }

    pub(super) fn draw_input(&self, scene: &mut impl PaintScene) {
        if self.is_native_select() {
            self.draw_select_arrow(scene);
            return;
        }
        if self.is_color_input() {
            self.draw_color_swatch(scene);
            return;
        }
        if self.element.name.local == local_name!("input")
            && let Some(id) = self.context.dom.date_button(self.node.id)
            && let Some(button) = self.context.dom.get_node(id)
        {
            self.draw_picker_icon(scene, button);
            return;
        }
        if self.is_range_input() {
            self.draw_range(scene);
            return;
        }
        if self.element.name.local == local_name!("progress") {
            let max = self.number_attr(local_name!("max")).filter(|m| *m > 0.0).unwrap_or(1.0);
            let fraction = self.number_attr(local_name!("value")).unwrap_or(0.0) / max;
            if self.custom_frame() {
                self.draw_css_bar(scene, fraction, None);
            } else {
                self.draw_bar(scene, self.frame.content_box(), fraction, self.accent());
            }
            return;
        }
        if self.element.name.local == local_name!("meter") {
            self.draw_meter(scene);
            return;
        }
        if self.style.get_box().appearance == Appearance::None {
            return;
        }
        let Some(checked) = self.element.checkbox_input_checked() else {
            return;
        };
        let bb = self.frame.border_box;
        let size = bb.width().min(bb.height());
        if size <= 0.0 {
            return;
        }
        let s = self.scale.min(size / 2.0);
        let accent = self.accent();
        let dark = if checked { accent.dark } else { self.dark() };
        let border = if checked || accent.disabled { accent.fill } else if dark { BORDER_DARK } else { BORDER_LIGHT };
        let face = if accent.disabled {
            if dark { FIELD_DARK.with_alpha(0.68) } else { Color::WHITE.with_alpha(0.55) }
        } else if dark { FIELD_DARK } else { Color::WHITE };
        let center = bb.center();
        if self.node.attr(local_name!("type")) == Some("radio") {
            scene.fill(
                Fill::NonZero, self.transform, face, None,
                &Circle::new(center, size / 2.0 - s / 2.0), AntiAliasing::Enabled,
            );
            scene.stroke(
                &Stroke::new(s), self.transform, border, None,
                &Circle::new(center, size / 2.0 - s / 2.0), AntiAliasing::Enabled,
            );
            if checked {
                scene.fill(
                    Fill::NonZero, self.transform, accent.fill, None,
                    &Circle::new(center, size * 0.3), AntiAliasing::Enabled,
                );
            }
        } else {
            let frame = Rect::from_center_size(center, (size, size));
            if checked {
                scene.fill(
                    Fill::NonZero, self.transform, accent.fill, None,
                    &frame.to_rounded_rect(2.0 * s), AntiAliasing::Enabled,
                );
                let mut path = BezPath::new();
                path.move_to((2.5, 7.0));
                path.line_to((5.0, 9.5));
                path.line_to((10.5, 2.5));
                path.apply_affine(Affine::scale(size / 13.0).then_translate(frame.origin().to_vec2()));
                scene.stroke(
                    &Stroke::new(size * 0.16).with_join(Join::Round),
                    self.transform, accent.face(), None, &path, AntiAliasing::Enabled,
                );
            } else {
                scene.fill(
                    Fill::NonZero, self.transform, face, None,
                    &frame.to_rounded_rect(2.0 * s), AntiAliasing::Enabled,
                );
                scene.stroke(
                    &Stroke::new(s), self.transform, border, None,
                    &frame.inset(-s / 2.0).to_rounded_rect(1.5 * s), AntiAliasing::Enabled,
                );
            }
        }
    }
}
