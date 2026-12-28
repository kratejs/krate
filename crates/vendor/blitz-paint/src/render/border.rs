use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::CopyStyleGetters;
use blitz_dom::node::SpecialElementData;
use kurbo::{
    Affine, BezPath, Cap, Circle, Insets, Join, PathEl, Point, Rect, Shape as _, Stroke, Vec2,
};
use peniko::{Color, Fill};
use smallvec::SmallVec;
use style::{
    computed_values::border_collapse::T as BorderCollapse,
    values::computed::{BorderStyle, OutlineStyle},
};

use crate::{
    color::ToColorColor as _,
    kurbo_css::{CssBox, Edge, NonUniformRoundedRectRadii},
    render::ElementCx,
};

/// Krate patch: adjust the brightest component in sRGB, preserving hue.
/// The bevel colours are quantized to 8-bit channels before painting.
fn shade(color: Color, delta: f32) -> Color {
    let [r, g, b, a] = color.components;
    let value = r.max(g).max(b);
    let target = (value + delta).clamp(0.0, 1.0);
    let channel = |c: f32| {
        let v = if value > 0.0 {
            c * target / value
        } else {
            target
        };
        (v * 256.0_f32.next_down()).floor().clamp(0.0, 255.0) / 255.0
    };
    Color::new([channel(r), channel(g), channel(b), a])
}

/// Chromium uses two lighter shades for near-black colours. Near white
/// the lighter edge keeps the original colour so it stands out on white.
fn beveled_edge_color(color: Color, edge: Edge, inset: bool) -> Color {
    let darker = matches!(edge, Edge::Top | Edge::Left) == inset;
    let luminance = color.split().0.relative_luminance();
    // Thresholds observed at the luminance of #202020 and #ebebeb.
    if luminance <= 0.014444 {
        let dark = shade(color, 0.33);
        if darker { dark } else { shade(dark, 0.33) }
    } else if darker {
        shade(color, -0.33)
    } else if luminance > 0.83077 {
        color
    } else {
        shade(color, 0.33)
    }
}

/// The (outer half, inner half) colours of a single edge of a `groove`/`ridge`
/// border.
///
/// A `groove` looks carved into the page: its outer half is shaded like `inset`
/// and its inner half like `outset`. `ridge` is the reverse (raised).
fn grooved_edge_colors(color: Color, edge: Edge, ridge: bool) -> (Color, Color) {
    let outer = beveled_edge_color(color, edge, !ridge);
    let inner = beveled_edge_color(color, edge, ridge);
    (outer, inner)
}

/// The `(dash, gap)` lengths of a dashed border, as multiples of the border
/// thickness.
///
/// Matches Chrome: borders that are at least 3px use a 2:1 dash-to-gap ratio,
/// while thinner borders use longer dashes and gaps (3:2) so they still read as
/// dashes rather than dots or a solid line. `thickness` and `scale` are in device
/// pixels; the 3px threshold is applied in CSS pixels.
fn dashed_ratios(thickness: f64, scale: f64) -> (f64, f64) {
    if thickness >= 3.0 * scale {
        (2.0, 1.0)
    } else {
        (3.0, 2.0)
    }
}

/// Keep a whole dash at both ends. Choose the number of gaps that
/// minimizes the change to their length, including on short edges.
fn gap_count(span: f64, dash: f64, gap: f64) -> f64 {
    let period = dash + gap;
    let low = (span / period).floor().max(1.0);
    let high = low + 1.0;
    if span / high > dash && period - span / high <= span / low - period {
        high
    } else {
        low
    }
}

/// Blink only carries the pattern around a corner when the inner
/// edge of the border is rounded. A small outer radius still clips
/// the dashes or dots independently anchored to each side.
fn wraps_corners(frame: &CssBox) -> bool {
    let w = frame.border_width;
    let r = frame.border_radii;
    (r.top_left.x > w.x0 && r.top_left.y > w.y0)
        || (r.top_right.x > w.x1 && r.top_right.y > w.y0)
        || (r.bottom_left.x > w.x0 && r.bottom_left.y > w.y1)
        || (r.bottom_right.x > w.x1 && r.bottom_right.y > w.y1)
}

/// Measure the closed contour from the top left tangent with the
/// centreline inset by an integral half-width. The same half-pixel
/// tolerance must be used for the spacing and for walking the path.
fn rounded_pattern(frame: &CssBox, width: f64) -> (BezPath, f64) {
    let inner = frame.border_slice((width / 2.).floor() / width, 1.);
    let bb = inner.border_box;
    let r = inner.border_radii;
    let mut line = BezPath::new();
    let start = if r.top_left.y > 0. { r.top_left.x } else { 0. };
    line.move_to((bb.x0 + start, bb.y0));
    let corners = [
        (Point::new(bb.x1, bb.y0), r.top_right, Vec2::new(1., -1.)),
        (Point::new(bb.x1, bb.y1), r.bottom_right, Vec2::new(1., 1.)),
        (Point::new(bb.x0, bb.y1), r.bottom_left, Vec2::new(-1., 1.)),
        (Point::new(bb.x0, bb.y0), r.top_left, Vec2::new(-1., -1.)),
    ];
    for (corner, radius, sign) in corners {
        if radius.x <= 0. || radius.y <= 0. {
            line.line_to(corner);
            continue;
        }
        let mut count = 1;
        while count < 256
            && radius.x.max(radius.y)
                * (1. - (std::f64::consts::FRAC_PI_4 / f64::from(count)).cos())
                > 0.5
        {
            count *= 2;
        }
        let offset = Vec2::new(radius.x * sign.x, radius.y * sign.y);
        let center = corner - offset;
        for i in 0..=count {
            let step = if sign.x == sign.y { i } else { count - i };
            let angle = std::f64::consts::FRAC_PI_2 * f64::from(step) / f64::from(count);
            line.line_to(center + Vec2::new(offset.x * angle.cos(), offset.y * angle.sin()));
        }
    }
    line.close_path();
    let length = line.perimeter(0.1).floor();
    (line, length)
}

/// A dotted stroke has a short on segment even with round caps.
/// Account for its length when placing the centres of successive dots.
const DOT_SEGMENT: f64 = 0.01;

/// Small round caps flatten to quadratic quarter arcs. Follow the
/// curve at roughly one device pixel per step for these tiny dots.
fn append_dot(path: &mut BezPath, center: Point, radius: f64) {
    if radius > 6. {
        path.extend(Circle::new(center, radius).path_elements(0.01));
        return;
    }
    // Split the quarter turns once for a larger cap.
    let pieces = if radius <= 4. { 4 } else { 8 };
    let count = if pieces == 4 {
        radius.ceil() as usize
    } else {
        2
    };
    let mut axis = Vec2::new(radius, 0.);
    path.move_to(center + axis);
    for _ in 0..pieces {
        let tangent = Vec2::new(-axis.y, axis.x);
        let (control, next) = if pieces == 4 {
            (axis + tangent, tangent)
        } else {
            (
                axis + tangent * (std::f64::consts::SQRT_2 - 1.),
                (axis + tangent) * std::f64::consts::FRAC_1_SQRT_2,
            )
        };
        for i in 1..=count {
            let t = i as f64 / count as f64;
            let p = axis.lerp(control, t).lerp(control.lerp(next, t), t);
            path.line_to(center + p);
        }
        axis = next;
    }
    path.close_path();
}

/// Place the dots along the measured polyline without allocating
/// separate vectors for the flattened path and all its samples.
fn append_rounded_dots(
    path: &mut BezPath,
    line: &BezPath,
    spacing: f64,
    count: usize,
    radius: f64,
) {
    let mut last = Point::ORIGIN;
    let mut distance = 0.;
    let mut i = 0;
    for element in line.iter() {
        match element {
            PathEl::MoveTo(p) => last = p,
            PathEl::LineTo(p) => {
                let len = (p - last).hypot();
                if len > 0. {
                    while i < count && i as f64 * spacing <= distance + len {
                        let t = (i as f64 * spacing - distance) / len;
                        append_dot(path, last.lerp(p, t), radius);
                        i += 1;
                    }
                }
                distance += len;
                last = p;
            }
            _ => {}
        }
    }
}

impl ElementCx<'_, '_> {
    /// Draw all borders for a node
    pub(crate) fn draw_border(&self, scene: &mut impl PaintScene) {
        if self.draw_gradient_border(scene) {
            return;
        }
        let style = &*self.style;
        let border = style.get_border();
        let current_color = style.clone_color();

        // Fast path: a uniform-width, single-color solid border whose corners are
        // all circular arcs (equal x and y radius — sharp rectangles, ordinary
        // rounded rectangles and circles all qualify) can be drawn as a single
        // stroke along its center-line instead of a fill per edge. Besides being
        // faster, this works around Vello seam artifacts at the quarter-arc joins
        // when a thin circular/elliptical border is drawn as the
        // border-box/padding-box annulus.
        //
        // A full ellipse (`border-radius: 50%` on a non-square box) has the same
        // seam problem but no rounded-rect representation, so it is stroked as an
        // ellipse.
        let all_solid = border.border_top_style == BorderStyle::Solid
            && border.border_right_style == BorderStyle::Solid
            && border.border_bottom_style == BorderStyle::Solid
            && border.border_left_style == BorderStyle::Solid;
        if all_solid {
            let color = border
                .border_top_color
                .resolve_to_absolute(&current_color)
                .as_srgb_color();
            let same_color = [
                &border.border_right_color,
                &border.border_bottom_color,
                &border.border_left_color,
            ]
            .iter()
            .all(|c| c.resolve_to_absolute(&current_color).as_srgb_color() == color);
            let bw = self.frame.border_width;
            let uniform_width = bw.x0 == bw.y0 && bw.x0 == bw.x1 && bw.x0 == bw.y1 && bw.x0 > 0.0;
            if same_color && uniform_width && color.components[3] > 0.0 {
                let bb = self.frame.border_box;
                let pb = self.frame.padding_box();
                let width = (bb.width() - pb.width()) / 2.0;
                // Miter join keeps sharp corners square. It has no effect on rounded
                // corners, whose arcs meet the straight edges tangentially.
                let stroke = Stroke::new(width).with_join(Join::Miter);

                if self.frame.is_uniform_corner_border() {
                    let radii = self.frame.border_radii;
                    // The stroke matches the CSS border shape only when each corner is
                    // sharp or its radius is at least the border width (outer radius
                    // `r`, inner radius `r - width`, concentric). For 0 < r < width CSS
                    // draws a rounded outer edge against a sharp inner corner, which a
                    // stroke can't represent — leave those to the per-edge fill.
                    // Kurbo caps each radius separately at half the shorter
                    // side. CSS allows larger corners when their neighbours fit.
                    let cap = bb.width().min(bb.height()) / 2.0;
                    let is_exact = |r: Vec2| r.x == 0.0 || (r.x >= width && r.x <= cap);
                    let stroke_is_exact = is_exact(radii.top_left)
                        && is_exact(radii.top_right)
                        && is_exact(radii.bottom_right)
                        && is_exact(radii.bottom_left);
                    if stroke_is_exact {
                        let half_width = width / 2.0;
                        // Center-line rect, and corner radii shrunk to match.
                        let centerline_box = bb - Insets::uniform(half_width);
                        let centerline_radius = |r: Vec2| (r.x - half_width).max(0.0);
                        let radii = kurbo::RoundedRectRadii::new(
                            centerline_radius(radii.top_left),
                            centerline_radius(radii.top_right),
                            centerline_radius(radii.bottom_right),
                            centerline_radius(radii.bottom_left),
                        );
                        let rr = kurbo::RoundedRect::from_rect(centerline_box, radii);
                        scene.stroke(
                            &stroke,
                            self.transform,
                            color,
                            None,
                            &rr,
                            AntiAliasing::Enabled,
                        );
                        return;
                    }
                } else if self.frame.is_elliptical_border() {
                    // Center-line radii, straight from the boxes.
                    let rx = (bb.width() + pb.width()) / 4.0;
                    let ry = (bb.height() + pb.height()) / 4.0;
                    let e = kurbo::Ellipse::new(bb.center(), (rx, ry), 0.0);
                    scene.stroke(
                        &stroke,
                        self.transform,
                        color,
                        None,
                        &e,
                        AntiAliasing::Enabled,
                    );
                    return;
                }
            }
        }

        self.paint_edges(&self.frame, scene, |edge| {
            let (color, edge_style) = match edge {
                Edge::Top => (&border.border_top_color, border.border_top_style),
                Edge::Right => (&border.border_right_color, border.border_right_style),
                Edge::Bottom => (&border.border_bottom_color, border.border_bottom_style),
                Edge::Left => (&border.border_left_color, border.border_left_style),
            };
            let color = color.resolve_to_absolute(&current_color).as_srgb_color();

            (color, edge_style)
        });
    }

    /// Krate patch: outlines share the edge styles of borders but use
    /// an independent box, including negative offsets over the content.
    pub(crate) fn draw_outline(&self, scene: &mut impl PaintScene) {
        let outline = self.style.get_outline();
        let OutlineStyle::BorderStyle(style) = outline.outline_style else {
            self.draw_auto_outline(scene);
            return;
        };
        let width = self.frame.outline_width;
        if style.none_or_hidden() || width <= 0.0 {
            return;
        }
        let color = outline
            .outline_color
            .resolve_to_absolute(&self.style.clone_color())
            .as_srgb_color();
        if color.components[3] <= 0.0 {
            return;
        }

        let offset = outline.outline_offset.to_f64_px() * self.scale;
        if style == BorderStyle::Solid && offset == 0.0 {
            scene.fill(
                Fill::NonZero,
                self.transform,
                color,
                None,
                &self.frame.outline(),
                AntiAliasing::Enabled,
            );
            return;
        }
        let bb = self.frame.border_box;
        // Clamp the inner edge separately along each axis.
        let x = offset.max(-bb.width() * 0.5) + width;
        let y = offset.max(-bb.height() * 0.5) + width;
        let adjust = |r: Vec2| {
            if r.x == 0.0 || r.y == 0.0 {
                Vec2::ZERO
            } else {
                Vec2::new((r.x + x).max(0.0), (r.y + y).max(0.0))
            }
        };
        let radii = self.frame.border_radii;
        let frame = CssBox::new(
            bb.inflate(x, y),
            Insets::uniform(width),
            Insets::ZERO,
            0.0,
            NonUniformRoundedRectRadii {
                top_left: adjust(radii.top_left),
                top_right: adjust(radii.top_right),
                bottom_right: adjust(radii.bottom_right),
                bottom_left: adjust(radii.bottom_left),
            },
        );
        self.paint_edges(&frame, scene, |_| (color, style));
    }

    fn paint_edges(
        &self,
        frame: &CssBox,
        scene: &mut impl PaintScene,
        edge_style: impl Fn(Edge) -> (Color, BorderStyle),
    ) {
        BorderPainter {
            frame,
            transform: self.transform,
            scale: self.scale,
        }
        .draw(scene, edge_style);
    }
}

struct BorderPainter<'a> {
    frame: &'a CssBox,
    transform: Affine,
    scale: f64,
}

impl BorderPainter<'_> {
    fn draw(&self, scene: &mut impl PaintScene, style: impl Fn(Edge) -> (Color, BorderStyle)) {
        // (colour, path) pairs to be filled. Several entries may share a colour;
        // they are grouped before filling so that adjacent same-coloured regions
        // are drawn together, avoiding anti-aliasing seams between them.
        //
        // At most 8 entries: 4 edges, each of which can contribute 2 (the outer
        // and inner halves of a `groove`/`ridge`).
        let mut borders: SmallVec<[(Color, BezPath); 8]> = SmallVec::new();

        let edges = [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left];
        let sides = edges.map(style);
        let (first, kind) = sides[0];
        let width = self.edge_width(Edge::Top);
        let uniform = sides.iter().all(|s| *s == sides[0])
            && edges.iter().all(|&edge| self.edge_width(edge) == width);
        let patterned = matches!(kind, BorderStyle::Dashed | BorderStyle::Dotted);
        if uniform && patterned && wraps_corners(self.frame) && first.components[3] > 0. {
            // Draw one continuous pattern. Clipping it to four separate
            // wedges leaves an antialiased seam at each diagonal join.
            let mut ring = self.frame.border_box_path();
            ring.close_path();
            ring.extend(&self.frame.padding_box_path());
            ring.close_path();
            scene.push_clip_layer(Fill::EvenOdd, self.transform, &ring);
            if kind == BorderStyle::Dotted {
                self.draw_dotted_border_edge(scene, Edge::Top, first);
            } else {
                self.draw_dashed_border_edge(scene, Edge::Top, first);
            }
            scene.pop_layer();
            return;
        }

        // Identical opaque square corners can overlap.
        let square = uniform && first.components[3] == 1.0 && !self.frame.has_border_radius();
        let overlap = square && patterned;
        let bevel = square
            && matches!(
                kind,
                BorderStyle::Inset | BorderStyle::Outset | BorderStyle::Groove | BorderStyle::Ridge
            );

        for (edge, (color, edge_style)) in edges.into_iter().zip(sides) {
            if color.components[3] <= 0.0 {
                continue;
            }

            match edge_style {
                // `none`/`hidden` produce a zero-width border during layout, but
                // guard against drawing them anyway.
                BorderStyle::None | BorderStyle::Hidden => {}

                BorderStyle::Dotted | BorderStyle::Dashed => {
                    if !overlap {
                        let clip = self.frame.border_edge_shape(edge);
                        scene.push_clip_layer(Fill::NonZero, self.transform, &clip);
                    }
                    if edge_style == BorderStyle::Dotted {
                        self.draw_dotted_border_edge(scene, edge, color);
                    } else {
                        self.draw_dashed_border_edge(scene, edge, color);
                    }
                    if !overlap {
                        scene.pop_layer();
                    }
                }

                // A double border is two solid lines separated by a gap, splitting
                // the border width into three equal parts (outer line / gap / inner
                // line). Both lines share a color, so both rings are placed into a
                // single path.
                BorderStyle::Double => {
                    // Needs at least 3px (one device pixel per line and per gap) to
                    // render as two lines; thinner borders fall back to a solid
                    // fill, matching browser behaviour.
                    let width = self.edge_width(edge);
                    let path = if width < 3.0 {
                        self.frame.border_edge_shape(edge)
                    } else {
                        // Both stripes occupy whole device pixels.
                        let stripe = (width / 3.0).round() / width;
                        let mut path = self.frame.border_slice(0.0, stripe).border_edge_shape(edge);
                        path.extend(
                            &self
                                .frame
                                .border_slice(1.0 - stripe, 1.0)
                                .border_edge_shape(edge),
                        );
                        path
                    };
                    borders.push((color, path));
                }

                // `inset`/`outset` are solid, but each edge is shaded lighter or
                // darker to give a bevelled (3D) appearance.
                BorderStyle::Inset | BorderStyle::Outset => {
                    let inset = edge_style == BorderStyle::Inset;
                    let shade = beveled_edge_color(color, edge, inset);
                    borders.push((shade, self.frame.border_edge_shape(edge)));
                }

                // `groove`/`ridge` split each edge into an outer and an inner half,
                // each shaded as if it were `inset`/`outset`, producing a carved or
                // raised ridge.
                BorderStyle::Groove | BorderStyle::Ridge => {
                    let width = self.edge_width(edge);
                    if width <= 1.0 {
                        borders.push((color, self.frame.border_edge_shape(edge)));
                        continue;
                    }
                    // The upper or left half gets the odd pixel.
                    let half = if matches!(edge, Edge::Top | Edge::Left) {
                        (width / 2.0).ceil() / width
                    } else {
                        (width / 2.0).floor() / width
                    };
                    let ridge = edge_style == BorderStyle::Ridge;
                    let (outer, inner) = grooved_edge_colors(color, edge, ridge);
                    borders.push((
                        outer,
                        self.frame.border_slice(0.0, half).border_edge_shape(edge),
                    ));
                    borders.push((
                        inner,
                        self.frame.border_slice(half, 1.0).border_edge_shape(edge),
                    ));
                }

                // Solid fills the whole edge region with the border colour.
                BorderStyle::Solid => {
                    borders.push((color, self.frame.border_edge_shape(edge)));
                }
            }
        }

        if borders.is_empty() {
            return;
        }

        // Group together identical colors by sorting, then fill each group as a
        // single path.
        borders.sort_unstable_by(|a, b| {
            a.0.components
                .partial_cmp(&b.0.components)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut start = 0;
        while start < borders.len() {
            let color = borders[start].0;
            let mut path = std::mem::take(&mut borders[start].1);
            let mut next = start + 1;
            while next < borders.len() && borders[next].0 == color {
                path.extend(&borders[next].1);
                next += 1;
            }
            // For a two-colour bevel, blend the second shade into the
            // first at their diagonal joins, keeping the background out.
            let fill = if bevel && start == 0 {
                path = self.frame.border_box_path();
                path.extend(&self.frame.padding_box_path());
                Fill::EvenOdd
            } else {
                Fill::NonZero
            };
            scene.fill(
                fill,
                self.transform,
                color,
                None,
                &path,
                AntiAliasing::Enabled,
            );
            start = next;
        }
    }

    /// The border width (in device pixels) of a single edge.
    fn edge_width(&self, edge: Edge) -> f64 {
        match edge {
            Edge::Top => self.frame.border_width.y0,
            Edge::Bottom => self.frame.border_width.y1,
            Edge::Left => self.frame.border_width.x0,
            Edge::Right => self.frame.border_width.x1,
        }
    }

    /// Draw a single `dashed` border edge.
    ///
    /// The dashes are produced by stroking the centre line of the border with a
    /// dash pattern (butt caps give them flat, square ends).
    fn draw_dashed_border_edge(&self, scene: &mut impl PaintScene, edge: Edge, color: Color) {
        let thickness = self.edge_width(edge);
        if thickness <= 0.0 {
            return;
        }

        let (dash_ratio, gap_ratio) = dashed_ratios(thickness, self.scale);

        // Work out the centre line to stroke and the dash/gap lengths along it.
        let rounded = wraps_corners(self.frame);
        let (centerline, dash, gap) = if rounded {
            let (centerline, length) = rounded_pattern(self.frame, thickness);
            if length <= 0. {
                return;
            }
            let dash = dash_ratio * thickness;
            let gaps = gap_count(length, dash, gap_ratio * thickness);
            (centerline, dash, (length / gaps - dash).max(0.01))
        } else {
            // Square corners: stroke a straight line through the middle of the edge,
            // corner to corner. Keep the dash width and distribute the
            // remaining length across the gaps so both ends carry a dash.
            let bb = self.frame.border_box;
            let half = thickness / 2.0;
            let (start, end, length) = match edge {
                Edge::Top => (
                    Point::new(bb.x0, bb.y0 + half),
                    Point::new(bb.x1, bb.y0 + half),
                    bb.width(),
                ),
                Edge::Bottom => (
                    Point::new(bb.x0, bb.y1 - half),
                    Point::new(bb.x1, bb.y1 - half),
                    bb.width(),
                ),
                Edge::Left => (
                    Point::new(bb.x0 + half, bb.y0),
                    Point::new(bb.x0 + half, bb.y1),
                    bb.height(),
                ),
                Edge::Right => (
                    Point::new(bb.x1 - half, bb.y0),
                    Point::new(bb.x1 - half, bb.y1),
                    bb.height(),
                ),
            };
            if length <= 0.0 {
                return;
            }
            let dash0 = dash_ratio * thickness;
            let gap0 = gap_ratio * thickness;
            let span = length - dash0;
            let gap = span / gap_count(span, dash0, gap0) - dash0;

            let mut line = BezPath::new();
            line.move_to(start);
            line.line_to(end);
            if gap <= 0.0 {
                (line, length, length)
            } else if length < 2.0 * dash0 + gap0 {
                // A short edge fits two dashes but not a full gap.
                let factor = length / (2.0 * dash0 + gap0);
                (line, dash0 * factor, gap0 * factor)
            } else {
                (line, dash0, gap)
            }
        };

        let stroke_width = if rounded {
            // The edge clip trims the stroke to the actual border.
            2. * thickness
        } else {
            thickness
        };
        let stroke = Stroke::new(stroke_width)
            .with_caps(Cap::Butt)
            .with_dashes(0.0, [dash, gap]);
        scene.stroke(
            &stroke,
            self.transform,
            color,
            None,
            &centerline,
            AntiAliasing::Enabled,
        );
    }

    /// Draw a single `dotted` border edge.
    ///
    /// Large dots are filled circles (diameter == border thickness). They
    /// can't be produced by stroking, because kurbo doesn't emit zero-length dashes
    /// (so a round-capped dash pattern would render nothing); drawing them
    /// explicitly also lets us anchor a dot in each square corner.
    fn draw_dotted_border_edge(&self, scene: &mut impl PaintScene, edge: Edge, color: Color) {
        let thickness = self.edge_width(edge);
        if thickness <= 0.0 {
            return;
        }
        let radius = thickness / 2.0;

        let mut path = BezPath::new();
        if wraps_corners(self.frame) {
            let (centerline, perimeter) = rounded_pattern(self.frame, thickness);
            if perimeter <= 0. {
                return;
            }
            if thickness <= 3. {
                let stroke = Stroke::new(2. * thickness)
                    .with_caps(Cap::Butt)
                    .with_dashes(0., [thickness, thickness]);
                scene.stroke(
                    &stroke,
                    self.transform,
                    color,
                    None,
                    &centerline,
                    AntiAliasing::Enabled,
                );
                return;
            }
            let count = gap_count(perimeter, thickness, thickness);
            let spacing = (perimeter / count - DOT_SEGMENT).max(0.);
            append_rounded_dots(&mut path, &centerline, spacing, count as usize, radius);
        } else {
            // Square corners: a dot is anchored in each corner (both ends of the
            // edge, inset by the radius so it sits snugly in the corner) and the
            // rest are spread evenly between them.
            let bb = self.frame.border_box;
            let length = match edge {
                Edge::Top | Edge::Bottom => bb.width(),
                Edge::Left | Edge::Right => bb.height(),
            };
            if length <= 0.0 {
                return;
            }
            let dot_center = |along: f64| -> Point {
                match edge {
                    Edge::Top => Point::new(bb.x0 + along, bb.y0 + radius),
                    Edge::Bottom => Point::new(bb.x0 + along, bb.y1 - radius),
                    Edge::Left => Point::new(bb.x0 + radius, bb.y0 + along),
                    Edge::Right => Point::new(bb.x1 - radius, bb.y0 + along),
                }
            };

            let span = length - thickness;
            if thickness <= 3.0 && thickness.fract() == 0.0 {
                // Chromium paints thin dots as squares at an integral pitch.
                // Split any extra pixels between the two end gaps. At 3px,
                // the longest remainder also lengthens both end dots.
                let period = 2.0 * thickness;
                let mut extra = length.round() % period - thickness;
                let mut end_size = thickness;
                if extra == -3.0 {
                    end_size += 1.0;
                    extra = 0.0;
                }
                let square = |at: f64, size: f64| {
                    let center = dot_center(at + size * 0.5);
                    let (w, h) = match edge {
                        Edge::Top | Edge::Bottom => (size, thickness),
                        Edge::Left | Edge::Right => (thickness, size),
                    };
                    Rect::from_center_size(center, (w, h))
                };
                path.extend(square(0.0, end_size).path_elements(0.1));
                let first = end_size + thickness + (extra * 0.5).round();
                let count = ((length - end_size - first) / period).round() as usize;
                for i in 0..count {
                    path.extend(square(first + i as f64 * period, thickness).path_elements(0.1));
                }
                path.extend(square(length - end_size, end_size).path_elements(0.1));
            } else if span <= 0.0 {
                // Edge too short to fit two dots; place a single centred dot.
                let center = dot_center(length / 2.0);
                append_dot(&mut path, center, radius);
            } else {
                // Aim for a centre-to-centre spacing of about two dot diameters,
                // then adjust it so the first and last dots land in the corners.
                let gaps = gap_count(span, thickness, thickness) as usize;
                let spacing = (span / gaps as f64 - DOT_SEGMENT).max(0.);
                for i in 0..=gaps {
                    let center = dot_center(radius + i as f64 * spacing);
                    append_dot(&mut path, center, radius);
                }
            }
        }

        scene.fill(
            Fill::NonZero,
            self.transform,
            color,
            None,
            &path,
            AntiAliasing::Enabled,
        );
    }
}

impl ElementCx<'_, '_> {
    /// Krate patch: collapsed table borders are painted by the cells (see
    /// `draw_collapsed_cell_borders`), after their backgrounds. Upstream
    /// painted one uniform grid here with the first cell's border.
    pub(crate) fn draw_table_borders(&self, _scene: &mut impl PaintScene) {}

    /// Krate patch: whether this box is the table or a cell of a table with
    /// collapsed borders, whose own border is not painted as a box border.
    pub(crate) fn has_collapsed_borders(&self) -> bool {
        if let SpecialElementData::TableRoot(table) = &self.element.special_data {
            return table.border_collapse == BorderCollapse::Collapse;
        }
        self.collapsed_cell_borders().is_some()
    }

    fn collapsed_cell_borders(&self) -> Option<blitz_dom::node::CollapsedBorders> {
        let table = self.context.dom.get_node(self.node.layout_parent.get()?)?;
        let SpecialElementData::TableRoot(table) = &table.element_data()?.special_data else {
            return None;
        };
        if table.border_collapse != BorderCollapse::Collapse {
            return None;
        }
        table.collapsed_borders_of(self.node.id).copied()
    }

    /// Krate patch: paints the collapsed borders around a table cell. Each
    /// border is centred on the cell's edge at its full width, in the colour
    /// of the box whose border won there. Both cells that share an edge paint
    /// it, so the one painted last covers what the other's background hid.
    pub(crate) fn draw_collapsed_cell_borders(&self, scene: &mut impl PaintScene) {
        use blitz_dom::node::BorderSide;

        let Some(collapsed) = self.collapsed_cell_borders() else {
            return;
        };
        let color_of = |(owner, side): (blitz_dom::NodeId, BorderSide)| -> Option<Color> {
            let styles = self.context.dom.get_node(owner)?.primary_styles()?;
            let border = styles.get_border();
            let (color, style) = match side {
                BorderSide::Top => (&border.border_top_color, border.border_top_style),
                BorderSide::Right => (&border.border_right_color, border.border_right_style),
                BorderSide::Bottom => (&border.border_bottom_color, border.border_bottom_style),
                BorderSide::Left => (&border.border_left_color, border.border_left_style),
            };
            if style.none_or_hidden() {
                return None;
            }
            let color = color
                .resolve_to_absolute(&styles.clone_color())
                .as_srgb_color();
            (color.components[3] > 0.0).then_some(color)
        };
        let width = collapsed.width.map(|w| w as f64 * self.scale);
        // Krate patch: round the outside edges of the winning border.
        // The shared centre may be fractional even when the cell frame
        // has already been snapped. Both neighbours must use that centre.
        let offset = self.node.border_box_subpixel_offset();
        let size = self.node.unrounded_layout().size;
        let bb = Rect::from_origin_size(
            self.frame.border_box.origin() + Vec2::new(
                offset.x as f64 * self.scale, offset.y as f64 * self.scale,
            ),
            (size.width as f64 * self.scale, size.height as f64 * self.scale),
        );
        let (hl, hr) = (width.left / 2.0, width.right / 2.0);
        let (ht, hb) = (width.top / 2.0, width.bottom / 2.0);
        let edges = [
            (width.top, collapsed.owner.top, Rect::new(bb.x0 - hl, bb.y0 - ht, bb.x1 + hr, bb.y0 + ht)),
            (width.bottom, collapsed.owner.bottom, Rect::new(bb.x0 - hl, bb.y1 - hb, bb.x1 + hr, bb.y1 + hb)),
            (width.left, collapsed.owner.left, Rect::new(bb.x0 - hl, bb.y0 - ht, bb.x0 + hl, bb.y1 + hb)),
            (width.right, collapsed.owner.right, Rect::new(bb.x1 - hr, bb.y0 - ht, bb.x1 + hr, bb.y1 + hb)),
        ];
        for (width, owner, rect) in edges {
            if width <= 0.0 {
                continue;
            }
            let Some(color) = color_of(owner) else {
                continue;
            };
            // A border centred on a cell edge would straddle two device
            // pixels at odd widths: snap it to whole pixels.
            let snap = |start: f64, end: f64| {
                let start = (start + 0.5).floor();
                (start, (end + 0.5).floor().max(start + 1.0))
            };
            let (x0, x1) = snap(rect.x0, rect.x1);
            let (y0, y1) = snap(rect.y0, rect.y1);
            let rect = Rect::new(x0, y0, x1, y1);
            scene.fill(
                Fill::NonZero,
                self.transform,
                color,
                None,
                &rect,
                AntiAliasing::Enabled,
            );
        }
    }
}
