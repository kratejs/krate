//! Krate patch: paints the bars `blitz_dom` places (its `scrollbars` module).

use anyrender::PaintScene;
use blitz_dom::node::{ScrollbarColor, ScrollbarRef};
use blitz_dom::{BaseDocument, ScrollbarGeometry, ScrollbarPart, WebkitLook};
use blitz_traits::node_id::NodeId;
use kurbo::{Affine, BezPath, Rect, Shape, Stroke};
use peniko::{Color, Fill};
use style::properties::ComputedValues;
use taffy::AbsoluteAxis;

use crate::color::ToColorColor as _;

struct Palette {
    track: Color,
    thumb: Color,
    thumb_hover: Color,
    thumb_active: Color,
    arrow_off: Color,
    /// Around an overlay thumb, so that it shows over its own color.
    stroke: Color,
}

fn palette(dark: bool, classic: bool) -> Palette {
    let rgb = |r, g, b| Color::from_rgba8(r, g, b, 255);
    let rgba = Color::from_rgba8;
    match (classic, dark) {
        (true, false) => Palette {
            track: rgb(252, 252, 252),
            thumb: rgb(139, 139, 139),
            thumb_hover: rgb(99, 99, 99),
            thumb_active: rgb(99, 99, 99),
            arrow_off: rgb(195, 195, 195),
            stroke: Color::TRANSPARENT,
        },
        (true, true) => Palette {
            track: rgb(44, 44, 44),
            thumb: rgb(159, 159, 159),
            thumb_hover: rgb(209, 209, 209),
            thumb_active: rgb(209, 209, 209),
            arrow_off: rgb(101, 101, 101),
            stroke: Color::TRANSPARENT,
        },
        (false, false) => Palette {
            track: Color::TRANSPARENT,
            thumb: rgba(128, 128, 128, 178),
            thumb_hover: rgba(152, 152, 152, 222),
            thumb_active: rgba(170, 170, 170, 255),
            arrow_off: Color::TRANSPARENT,
            stroke: rgba(255, 255, 255, 102),
        },
        (false, true) => Palette {
            track: Color::TRANSPARENT,
            thumb: rgba(214, 214, 214, 178),
            thumb_hover: rgba(190, 190, 190, 222),
            thumb_active: rgba(172, 172, 172, 255),
            arrow_off: Color::TRANSPARENT,
            stroke: rgba(0, 0, 0, 102),
        },
    }
}

/// Draws the bars of one box, or of the page under the id of the root
/// element. `transform` takes CSS px of the geometry times `scale`. With
/// `apart`, each track and each thumb goes between markers of its own (see
/// `BAR_MARK`).
pub(crate) fn draw(
    scene: &mut impl PaintScene,
    dom: &BaseDocument,
    node_id: NodeId,
    transform: Affine,
    scale: f64,
    apart: bool,
) {
    let opacity = dom.scrollbar_opacity(node_id);
    if opacity == 0.0 {
        return;
    }
    let look = dom.webkit_scrollbar(node_id);
    for axis in [AbsoluteAxis::Vertical, AbsoluteAxis::Horizontal] {
        let scrollbar = ScrollbarRef { node_id, axis };
        let Some(mut geometry) = dom.scrollbar_geometry(scrollbar) else {
            continue;
        };
        // On whole device pixels: a thumb that moved less than one draws
        // what it drew, and no tile changes.
        geometry.thumb = geometry.thumb.map(|t| {
            let snap = |v: f64| (v * scale).round() / scale;
            Rect::new(snap(t.x0), snap(t.y0), snap(t.x1), snap(t.y1))
        });
        let bar = Bar {
            dom,
            scrollbar,
            geometry,
            transform: transform * Affine::scale(scale),
            opacity,
        };
        for thumb in [false, true] {
            if apart {
                scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &super::BAR_MARK);
            }
            match &look {
                Some(look) => bar.custom(scene, look, thumb),
                None => bar.standard(scene, thumb),
            }
            if apart {
                scene.pop_layer();
            }
        }
    }
}

struct Bar<'a> {
    dom: &'a BaseDocument,
    scrollbar: ScrollbarRef,
    geometry: ScrollbarGeometry,
    transform: Affine,
    opacity: f32,
}

impl Bar<'_> {
    fn hovered(&self, part: ScrollbarPart) -> bool {
        self.dom.hovered_scrollbar() == Some(self.scrollbar)
            && self.dom.hovered_scrollbar_part() == Some(part)
    }

    fn pressed(&self, part: ScrollbarPart) -> bool {
        if part == ScrollbarPart::Thumb {
            self.dom.scrollbar_drag_target() == Some(self.scrollbar)
        } else {
            self.dom.pressed_scrollbar() == Some((self.scrollbar, part))
        }
    }

    fn fill(&self, scene: &mut impl PaintScene, shape: &impl Shape, color: Color) {
        if color.components[3] == 0.0 {
            return;
        }
        scene.fill(
            Fill::NonZero,
            self.transform,
            color.multiply_alpha(self.opacity),
            None,
            shape,
            Default::default(),
        );
    }

    /// The thumb, or everything under it.
    fn standard(&self, scene: &mut impl PaintScene, thumb_only: bool) {
        let node = self.dom.get_node(self.scrollbar.node_id);
        let author = match node.map(|n| n.scrollbar_color()) {
            Some(ScrollbarColor::Colors { thumb, track }) => {
                Some((thumb.as_srgb_color(), track.as_srgb_color()))
            }
            _ => None,
        };
        let dark = self.dom.scrollbar_dark(self.scrollbar.node_id);
        let colors = palette(dark, self.geometry.classic);
        let thumb_color = |part| match author {
            Some((base, _)) if self.pressed(part) => crate::color::blend_for_contrast(base, 1.3),
            Some((base, _)) if self.hovered(part) => crate::color::blend_for_contrast(base, 1.8),
            Some((base, _)) => base,
            None if self.pressed(part) => colors.thumb_active,
            None if self.hovered(part) => colors.thumb_hover,
            None => colors.thumb,
        };
        let geometry = &self.geometry;
        let track = author.map_or(colors.track, |(_, track)| track);
        if !thumb_only {
            if geometry.classic {
                self.fill(scene, &geometry.bar, track);
                if let Some(corner) = geometry.corner {
                    self.fill(scene, &corner, track);
                }
            } else if author.is_some() {
                self.fill(scene, &geometry.bar, track);
            }
            if let Some([back, forward]) = geometry.buttons {
                let parts = [
                    (back, ScrollbarPart::ButtonBack, -1.0),
                    (forward, ScrollbarPart::ButtonForward, 1.0),
                ];
                for (button, part, direction) in parts {
                    let color = if geometry.thumb.is_some() {
                        thumb_color(part)
                    } else {
                        author.map_or(colors.arrow_off, |(thumb, _)| thumb.multiply_alpha(0.4))
                    };
                    self.fill(scene, &arrow(button, self.scrollbar.axis, direction), color);
                }
            }
            return;
        }
        if let Some(thumb) = geometry.thumb {
            let radius = thumb.width().min(thumb.height()) / 2.0;
            let color = thumb_color(ScrollbarPart::Thumb);
            self.fill(scene, &thumb.to_rounded_rect(radius), color);
            // Overlay thumbs only, and not an author's color.
            if author.is_none() && !geometry.classic {
                scene.stroke(
                    &Stroke::new(1.0),
                    self.transform,
                    colors.stroke.multiply_alpha(self.opacity),
                    None,
                    &thumb.inset(-0.5).to_rounded_rect(radius - 0.5),
                    Default::default(),
                );
            }
        }
    }

    /// `::-webkit-scrollbar`: backgrounds, radii and borders of the parts.
    fn custom(&self, scene: &mut impl PaintScene, look: &WebkitLook, thumb_only: bool) {
        let geometry = &self.geometry;
        if !thumb_only {
            self.part(scene, geometry.bar, look.bar.as_deref());
            self.part(scene, geometry.track, look.track.as_deref());
            if self.dom.hovered_scrollbar() == Some(self.scrollbar) {
                self.part(scene, geometry.track, look.track_hover.as_deref());
            }
            if let Some(corner) = geometry.corner {
                self.part(scene, corner, look.corner.as_deref());
            }
        } else if let Some(thumb) = geometry.thumb {
            let over = self.hovered(ScrollbarPart::Thumb) || self.pressed(ScrollbarPart::Thumb);
            let hover = look.thumb_hover.as_deref().filter(|_| over);
            // The hovered style holds only what the hover rules set.
            let style = hover
                .filter(|style| background(style).components[3] > 0.0)
                .or(look.thumb.as_deref());
            self.part(scene, thumb, style);
        }
    }

    fn part(&self, scene: &mut impl PaintScene, rect: Rect, style: Option<&ComputedValues>) {
        let Some(style) = style else {
            return;
        };
        if style.get_box().display.is_none() {
            return;
        }
        let border = style.get_border();
        let width = border.border_top_width.0.to_f64_px();
        let clip = style.get_background().background_clip.0.first().copied();
        use style::properties::longhands::background_clip::single_value::computed_value::T as Clip;
        let inside = matches!(clip, Some(Clip::PaddingBox | Clip::ContentBox));
        let radius = border
            .border_top_left_radius
            .0
            .width
            .0
            .resolve(style::values::computed::Length::new(
                rect.width().min(rect.height()) as f32,
            ))
            .px() as f64;
        let radius = radius.min(rect.width().min(rect.height()) / 2.0);
        let filled = if inside { rect.inset(-width) } else { rect };
        if filled.width() <= 0.0 || filled.height() <= 0.0 {
            return;
        }
        let inner = (radius - if inside { width } else { 0.0 }).max(0.0);
        self.fill(scene, &filled.to_rounded_rect(inner), background(style));
        let color = border
            .border_top_color
            .resolve_to_absolute(&style.get_inherited_text().color)
            .as_srgb_color();
        if width > 0.0 && color.components[3] > 0.0 {
            scene.stroke(
                &Stroke::new(width),
                self.transform,
                color.multiply_alpha(self.opacity),
                None,
                &rect.inset(-width / 2.0).to_rounded_rect((radius - width / 2.0).max(0.0)),
                Default::default(),
            );
        }
    }
}

fn background(style: &ComputedValues) -> Color {
    style
        .get_background()
        .background_color
        .resolve_to_absolute(&style.get_inherited_text().color)
        .as_srgb_color()
}

/// The triangle of an arrow button, pointing back (-1) or forward (1).
fn arrow(button: Rect, axis: AbsoluteAxis, direction: f64) -> BezPath {
    let vertical = axis == AbsoluteAxis::Vertical;
    let thickness = if vertical {
        button.width()
    } else {
        button.height()
    };
    let (half, depth) = if thickness >= 14.0 {
        (4.5, 5.0)
    } else {
        (3.0, 3.0)
    };
    let center = button.center();
    let point = |along: f64, across: f64| {
        if vertical {
            (center.x + across, center.y + along)
        } else {
            (center.x + along, center.y + across)
        }
    };
    let mut path = BezPath::new();
    path.move_to(point(direction * depth / 2.0, 0.0));
    path.line_to(point(-direction * depth / 2.0, half));
    path.line_to(point(-direction * depth / 2.0, -half));
    path.close_path();
    path
}
