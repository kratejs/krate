use anyrender::filters::{Filter, FilterEffect};
use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::CopyStyleGetters;
use blitz_dom::{BaseDocument, NodeId, node::TextBrush, util::ToColorColor};
use kurbo::{Affine, BezPath, Circle, Rect, Shape, Stroke, Vec2};
use parley::Line;
use peniko::{Fill, Mix};
use std::collections::HashMap;
use std::sync::Arc;
use style::properties::generated::longhands::text_decoration_style::computed_value::T as TextDecorationStyle;
use style::values::computed::{
    Length, LengthPercentage, TextDecorationLength, TextDecorationLine, TextDecorationSkipInk, TextUnderlinePosition,
};
use style::values::generics::text::{GenericTextDecorationInset, GenericTextDecorationLength};

use crate::color::{Color, ToColorColor as _};
use crate::text::{RunRecord, TextPaintOptions, glyph_run_rect, glyph_runs, paint_glyph_run};

/// Per-font-face cache of the OS/2 `usWinAscent / unitsPerEm` ratio, keyed by the font
/// blob's unique id and face index. `None` is cached for fonts without a usable OS/2 or
/// head table so they aren't re-parsed either.
pub(crate) type WinAscentCache = HashMap<(u64, u32), Option<f32>>;

/// The font's OS/2 `usWinAscent`, in the same (device) pixels as `font_size`.
///
/// This is the ascent browsers use as the top of the "em box" when positioning overlines. It
/// is typically taller than the hhea ascent Parley exposes via [`parley::layout::run::RunMetrics`].
/// Returns `None` when the font has no OS/2 table.
fn win_ascent(cache: &mut WinAscentCache, font: &parley::FontData, font_size: f32) -> Option<f32> {
    let ratio = *cache
        .entry((font.data.id(), font.index))
        .or_insert_with(|| win_ascent_ratio(font));
    Some(ratio? * font_size)
}

/// The unitless `usWinAscent / unitsPerEm` ratio for a font face, or `None` when the font
/// has no usable head/OS/2 table.
fn win_ascent_ratio(font: &parley::FontData) -> Option<f32> {
    use skrifa::raw::{FontRef, TableProvider as _};
    let font_ref = FontRef::from_index(font.data.as_ref(), font.index).ok()?;
    let units_per_em = font_ref.head().ok()?.units_per_em();
    let win_ascent = font_ref.os2().ok()?.us_win_ascent();
    Some(win_ascent as f32 / units_per_em as f32)
}

/// Mirrors Blink's `SelectBestDashGap`: choose the gap length (as close as possible to
/// `gap_length`) that fits a whole number of `dash_length` dashes across `stroke_length`,
/// so dashes are evenly distributed and a dash lands at each end of the line.
fn select_best_dash_gap(stroke_length: f64, dash_length: f64, gap_length: f64) -> f64 {
    let available_length = stroke_length + gap_length;
    let min_num_dashes = (available_length / (dash_length + gap_length)).floor();
    let max_num_dashes = min_num_dashes + 1.0;
    let min_num_gaps = min_num_dashes - 1.0;
    let max_num_gaps = max_num_dashes - 1.0;
    if min_num_gaps < 1.0 {
        return gap_length;
    }
    let min_gap = (stroke_length - min_num_dashes * dash_length) / min_num_gaps;
    let max_gap = (stroke_length - max_num_dashes * dash_length) / max_num_gaps;
    if max_gap <= 0.0 || (min_gap - gap_length).abs() < (max_gap - gap_length).abs() {
        min_gap
    } else {
        max_gap
    }
}

/// A text decoration resolved from a single "decorating box" (an element that
/// sets `text-decoration-line`), ready to be drawn over a glyph run. Because the
/// `text-decoration-*` properties do not inherit, decorations are propagated from
/// ancestors rather than inherited, so a run may be covered by several of these.
///
/// Only the run-independent (style-derived) values are stored here so an instance
/// can be cached on the ancestor stack and reused across every run within the same
/// decorating box. The `text-decoration-inset` and `text-underline-offset` values
/// depend on the run's advance/font-size and are resolved lazily when drawing.
#[derive(Clone)]
pub(crate) struct ResolvedDecoration {
    line: TextDecorationLine,
    style: TextDecorationStyle,
    color: Color,
    thickness: TextDecorationLength,
    /// `text-underline-offset`; `None` for `auto`. Resolved per run.
    underline_offset: Option<LengthPercentage>,
    /// Whether `text-underline-position: under` is in effect.
    underline_under: bool,
    /// Whether `text-underline-position: from-font` is in effect.
    underline_from_font: bool,
    /// `text-decoration-inset`. Resolved per run.
    inset: GenericTextDecorationInset<LengthPercentage>,
}

impl ResolvedDecoration {
    /// The underline under the text an input method is composing: solid, `auto` thick, and in
    /// the text's colour.
    pub(crate) fn composition_underline(color: Color) -> Self {
        Self {
            line: TextDecorationLine::UNDERLINE,
            style: TextDecorationStyle::Solid,
            color,
            thickness: GenericTextDecorationLength::Auto,
            underline_offset: None,
            underline_under: false,
            underline_from_font: false,
            inset: GenericTextDecorationInset::Auto,
        }
    }
}

/// CSS `-webkit-text-stroke`, resolved to the run's device pixels.
#[derive(Clone, Copy)]
pub(crate) struct TextStroke {
    pub(crate) width: f64,
    pub(crate) color: Color,
    pub(crate) first: bool,
}

/// An element on the current ancestor path (inline root -> run node), caching the
/// values resolved from its computed style so descending into the same node across
/// consecutive runs doesn't re-resolve them.
pub(crate) struct DecorationStackEntry {
    pub(crate) stroke: Option<TextStroke>,
    skip_ink: TextDecorationSkipInk,
    pub(crate) node_id: NodeId,
    /// This node's (inherited) text fill colour, used for the glyphs of runs whose
    /// innermost node is this one.
    pub(crate) fill_color: Color,
    /// The decoration this node introduces as a decorating box, if any.
    pub(crate) decoration: Option<ResolvedDecoration>,
    /// This node's (inherited) `text-shadow` list, or `None` for `text-shadow: none`.
    /// Shared (via `Arc`) with the per-run records and decorating boxes so that
    /// consecutive runs with the same shadow can be batched by pointer equality.
    pub(crate) text_shadows: Option<Arc<[ResolvedTextShadow]>>,
}

impl DecorationStackEntry {
    /// With `auto`, Chromium leaves lines continuous under East Asian
    /// ideographs, kana and Hangul. `all` still clips to the glyphs.
    pub(crate) fn skips_ink(&self, run_text: &str) -> bool {
        match self.skip_ink {
            TextDecorationSkipInk::None => false,
            TextDecorationSkipInk::All => true,
            TextDecorationSkipInk::Auto => !run_text.chars().any(|c| matches!(c as u32,
                0x1100..=0x11ff | 0x2e80..=0x2fff | 0x3000..=0x31ff |
                0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af |
                0xf900..=0xfaff | 0xff01..=0xffef | 0x20000..=0x323af
            )),
        }
    }
}

/// One `text-shadow` layer with all lengths resolved to device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedTextShadow {
    offset: Vec2,
    /// Gaussian standard deviation (half the CSS blur radius); `0.0` for a sharp shadow.
    std_dev: f64,
    color: Color,
}

impl ResolvedTextShadow {
    fn is_blurred(&self) -> bool {
        self.std_dev > 0.0
    }
}

/// Resolve the cached style values for a single node into a [`DecorationStackEntry`].
pub(crate) fn resolve_decoration_entry(
    doc: &BaseDocument,
    node_id: NodeId,
    parent: Option<&DecorationStackEntry>,
    scale: f64,
) -> DecorationStackEntry {
    let Some(styles) = doc.get_node(node_id).and_then(|node| node.primary_styles()) else {
        return DecorationStackEntry {
            stroke: None,
            skip_ink: TextDecorationSkipInk::Auto,
            node_id,
            fill_color: Color::BLACK,
            decoration: None,
            text_shadows: None,
        };
    };

    let itext = styles.get_inherited_text();
    let text = styles.get_text();
    let fill_color = itext
        ._webkit_text_fill_color
        .resolve_to_absolute(&itext.color)
        .as_srgb_color();

    // `text-shadow` inherits, so the run's innermost node carries the effective list.
    // Lengths are in CSS pixels; glyph runs are laid out in device pixels, so scale here.
    let text_shadows = (!itext.text_shadow.0.is_empty()).then(|| {
        itext
            .text_shadow
            .0
            .iter()
            .map(|shadow| ResolvedTextShadow {
                offset: Vec2::new(
                    shadow.horizontal.px() as f64 * scale,
                    shadow.vertical.px() as f64 * scale,
                ),
                // CSS specifies the blur as a radius approximating a Gaussian with a
                // standard deviation of half that radius.
                std_dev: shadow.blur.px() as f64 * scale / 2.0,
                color: shadow
                    .color
                    .resolve_to_absolute(&itext.color)
                    .as_srgb_color(),
            })
            .collect::<Arc<[_]>>()
    });
    // `text-shadow` is usually inherited unchanged, so share the parent's list: the shadow
    // painter batches runs by `Arc` identity, and this keeps e.g. `<b>`/`<i>` children of
    // a shadowed span in the same batch as their parent's text.
    let text_shadows = match (text_shadows, parent.and_then(|p| p.text_shadows.as_ref())) {
        (Some(own), Some(inherited)) if *own == **inherited => Some(inherited.clone()),
        (own, _) => own,
    };

    let drawn_lines = TextDecorationLine::UNDERLINE
        | TextDecorationLine::OVERLINE
        | TextDecorationLine::LINE_THROUGH;
    let line = text.text_decoration_line;
    // Decorations propagate through the box tree, and a `display: contents` element
    // generates no box, so its decorations have no effect on descendants.
    let is_contents = styles.clone_display().is_contents();
    let decoration = (!is_contents && line.intersects(drawn_lines)).then(|| {
        // `text-decoration-color: currentColor` (the initial value) resolves against
        // the decorating box's own colour, not the descendant run's.
        // A colour made of it, as `color-mix` with `currentColor`, too.
        let color = text
            .text_decoration_color
            .resolve_to_absolute(&styles.get_inherited_text().color)
            .as_color_color();

        ResolvedDecoration {
            line,
            style: text.text_decoration_style,
            color,
            thickness: text.text_decoration_thickness.clone(),
            underline_offset: itext.text_underline_offset.non_auto(),
            underline_under: itext
                .text_underline_position
                .contains(TextUnderlinePosition::UNDER),
            underline_from_font: itext
                .text_underline_position
                .contains(TextUnderlinePosition::FROM_FONT),
            inset: text.text_decoration_inset.clone(),
        }
    });

    let width = itext._webkit_text_stroke_width.to_f64_px() * scale;
    let stroke = (width > 0.0).then(|| {
        use style::values::specified::svg::PaintOrder;
        // Ignore the SVG markers component for text. Omitted components
        // are already appended in their default order by Stylo.
        let order = styles.get_inherited_svg().paint_order;
        let first = (0..3).map(|i| order.order_at(i)).find(|&v| v != PaintOrder::Markers);
        TextStroke {
            width,
            color: itext._webkit_text_stroke_color.resolve_to_absolute(&itext.color).as_srgb_color(),
            first: first == Some(PaintOrder::Stroke),
        }
    });

    DecorationStackEntry {
        stroke,
        skip_ink: itext.text_decoration_skip_ink,
        node_id,
        fill_color,
        decoration,
        text_shadows,
    }
}

/// The run-dependent geometry used to position and size a decoration, captured from a
/// single glyph run. Firefox draws a decoration once for the whole decorating box using
/// the box's own font, so we prefer the values from a run whose innermost node *is* the
/// decorating box (its own text), falling back to the first run it covers.
#[derive(Clone)]
pub(crate) struct DecorationRunGeometry {
    /// The baseline the decoration is positioned from (the run's own, `vertical-align`
    /// shifted, baseline).
    pub(crate) baseline: f32,
    pub(crate) ascent: f32,
    pub(crate) descent: f32,
    pub(crate) underline_offset: f32,
    pub(crate) underline_size: f32,
    pub(crate) strikethrough_size: f32,
    pub(crate) font: parley::FontData,
    pub(crate) font_size: f32,
    pub(crate) css_font_size: f64,
}

/// A decoration accumulated across the runs of a single line for one decorating box.
///
/// The `text-decoration-*` properties describe the whole box, so we gather the horizontal
/// extent it covers on the line (`min_x`/`max_x`) and the font geometry to draw with, then
/// paint a single line spanning the box rather than one segment per run.
pub(crate) struct LineDecoration {
    pub(crate) node_id: NodeId,
    pub(crate) deco: ResolvedDecoration,
    pub(crate) min_x: f64,
    pub(crate) max_x: f64,
    /// Geometry from a run whose innermost node is the decorating box itself.
    pub(crate) own: Option<DecorationRunGeometry>,
    /// Geometry from the first run the box covers (fallback when it has no own text on
    /// this line, e.g. it only wraps differently-sized descendants).
    pub(crate) first: Option<DecorationRunGeometry>,
}

/// Blink rounds explicit lengths in CSS pixels, before device scaling.
/// Keep fractional automatic thicknesses for the dash and wave geometry.
fn decoration_size(
    thickness: &TextDecorationLength,
    metric_size: f32,
    css_font_size: f64,
    scale: f64,
) -> f64 {
    (match thickness {
        GenericTextDecorationLength::LengthPercentage(lp) => {
            lp.resolve(Length::new(css_font_size as f32)).px().round() as f64
        }
        GenericTextDecorationLength::FromFont => f64::from(metric_size) / scale,
        GenericTextDecorationLength::Auto => css_font_size / 10.0,
    })
    .max(1.0)
}

/// A glyph's outline in font coordinates (positive y points up).
#[derive(Default)]
pub(crate) struct InkPath(pub(crate) BezPath);

impl skrifa::outline::OutlinePen for InkPath {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to((f64::from(cx), f64::from(cy)), (f64::from(x), f64::from(y)));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.curve_to(
            (f64::from(ax), f64::from(ay)),
            (f64::from(bx), f64::from(by)),
            (f64::from(x), f64::from(y)),
        );
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

impl InkPath {
    /// Project only the portion of the outline inside the decoration
    /// stripe. The bowl of a "p" shouldn't widen the gap at its stem.
    fn intercept(&self, low: f64, high: f64, skew: f64) -> Option<(f64, f64)> {
        use kurbo::{ParamCurve, ParamCurveExtrema};
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut include = |point: kurbo::Point| {
            let x = point.x + point.y * skew;
            left = left.min(x);
            right = right.max(x);
        };
        for segment in self.0.segments() {
            let rect = ParamCurveExtrema::bounding_box(&segment);
            if rect.y0 > high || rect.y1 < low {
                continue;
            }
            for t in [0.0, 1.0].into_iter().chain(segment.extrema()) {
                let pt = segment.eval(t);
                if (low..=high).contains(&pt.y) {
                    include(pt);
                }
            }
            for y in [low, high] {
                let edge = kurbo::Line::new((rect.x0 - 1.0, y), (rect.x1 + 1.0, y));
                for hit in segment.intersect_line(edge) {
                    include(segment.eval(hit.segment_t));
                }
            }
        }
        (left < right).then_some((left, right))
    }
}

/// Build a single clip from the surviving parts of the decoration, so
/// dashes and waves keep their phase across descenders and inline spans.
fn ink_clip(
    line: &Line<'_, TextBrush>,
    records: &[RunRecord],
    scale: f64,
    stripe: Rect,
    thickness: f64,
) -> Option<BezPath> {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::DrawSettings;
    use skrifa::{FontRef, GlyphId, MetadataProvider};

    let mut gaps = Vec::new();
    let mut path = InkPath::default();
    let padding = thickness.min(13.0);
    for (glyphs, record) in glyph_runs(line).zip(records) {
        if !record.skip_ink
            || f64::from(glyphs.offset()) / scale >= stripe.x1
            || f64::from(glyphs.offset() + glyphs.advance()) / scale <= stripe.x0
        {
            continue;
        }
        let run = glyphs.run();
        let face = run.font();
        let Ok(font) = FontRef::from_index(face.data.as_ref(), face.index) else {
            continue;
        };
        let size = Size::new((f64::from(run.font_size()) / scale) as f32);
        let location = LocationRef::new(bytemuck::cast_slice(run.normalized_coords()));
        let metrics = font.glyph_metrics(size, location);
        let outlines = font.outline_glyphs();
        let skew = f64::from(run.synthesis().skew().unwrap_or_default().to_radians().tan());
        // Reuse intercepts for repeated glyphs on the same baseline.
        // A run shares its font, size, variations and synthesis.
        let mut intercepts = HashMap::new();
        for glyph in glyphs.positioned_glyphs() {
            let id = GlyphId::new(glyph.id as u32);
            let span = intercepts.entry((id, glyph.y.to_bits())).or_insert_with(|| {
                let baseline = f64::from(glyph.y) / scale;
                // A one-pixel stroke samples the centre of its pixel row.
                let low = baseline - stripe.y1 + 0.5;
                let high = baseline - stripe.y0 - 0.5;
                if metrics.bounds(id).is_some_and(|r| {
                    f64::from(r.y_min) > high || f64::from(r.y_max) < low
                }) {
                    return None;
                }
                path.0.truncate(0);
                let settings = DrawSettings::unhinted(size, location);
                outlines.get(id)?.draw(settings, &mut path).ok()?;
                path.intercept(low, high, skew)
            });
            if let Some((left, right)) = *span {
                let x = f64::from(glyph.x) / scale;
                gaps.push(((x + left - padding).round(), (x + right + padding).round()));
            }
        }
    }
    if gaps.is_empty() {
        return None;
    }
    gaps.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut clip = BezPath::new();
    let mut start = stripe.x0.floor();
    let end = stripe.x1.ceil();
    for (a, b) in gaps.into_iter().chain([(end, end)]) {
        if a > start {
            let rect = Rect::new(start, stripe.y0 - 2.0, a.min(end), stripe.y1 + 2.0);
            clip.extend(rect.path_elements(0.1));
        }
        start = start.max(b);
        if start >= end {
            break;
        }
    }
    Some(clip)
}

/// Paint one decoration in CSS pixels. Construct the lines explicitly so
/// all backends use the same dashes, dots and wave phase.
#[allow(clippy::too_many_arguments)]
fn draw_decoration_line(
    scene: &mut impl PaintScene,
    transform: Affine,
    x: f64,
    w: f64,
    top: f64,
    baseline: f64,
    size: f64,
    brush: &anyrender::Paint,
    line: TextDecorationLine,
    deco_style: TextDecorationStyle,
    text_line: &Line<'_, TextBrush>,
    records: &[RunRecord],
    scale: f64,
) {
    if !w.is_finite() || w <= 0.0 || !size.is_finite() {
        return;
    }
    // Krate patch: a fractional text origin must not spread a thin
    // decoration over two rows. Snap the baseline and the decoration
    // offset independently, keeping local geometry for glyph intercepts.
    let local_baseline = (baseline + 0.5).floor();
    let snapped_top = local_baseline + (top - baseline + 0.5).floor();
    let (transform, phase) = match transform.as_coeffs() {
        [a, 0., 0., d, tx, ty] if a == scale && d == scale => {
            let target = (ty + scale * baseline + 0.5).floor();
            (Affine::new([a, 0., 0., d, tx, target - scale * local_baseline]), tx / scale)
        }
        _ => (transform, 0.0),
    };
    // A double line extends away from the text by its thickness plus
    // one CSS pixel. Strike-through rounds the distance down.
    let distance = match line {
        TextDecorationLine::OVERLINE => (-size - 1.0 + 0.5).floor(),
        TextDecorationLine::LINE_THROUGH => (size + 1.0).floor(),
        _ => (size + 1.0 + 0.5).floor(),
    };
    let clip = if line != TextDecorationLine::LINE_THROUGH && !records.is_empty() {
        let (y0, y1) = match deco_style {
            TextDecorationStyle::Double => (
                snapped_top + distance.min(0.0),
                snapped_top + distance.max(0.0) + size,
            ),
            TextDecorationStyle::Wavy => {
                let centre = snapped_top + distance + 0.5;
                let radius = ((3.0 * size).floor() + 1.5) / 12.0_f64.sqrt() + size / 2.0;
                (centre - radius, centre + radius)
            }
            _ => (snapped_top, snapped_top + size),
        };
        ink_clip(text_line, records, scale, Rect::new(x, y0, x + w, y1), size)
    } else {
        None
    };
    if let Some(clip) = &clip {
        if clip.elements().is_empty() {
            return;
        }
        scene.push_clip_layer(Fill::NonZero, transform, clip);
    }
    let fill = |scene: &mut _, rect: Rect| {
        PaintScene::fill(scene, Fill::NonZero, transform, brush, None, &rect, AntiAliasing::Enabled);
    };

    match deco_style {
        TextDecorationStyle::None => {}
        TextDecorationStyle::Solid | TextDecorationStyle::Double => {
            // Solid underlines stay snapped to whole columns. The two
            // strokes of a double line can end on a fractional advance.
            let (left, right) = if deco_style == TextDecorationStyle::Solid {
                ((x + phase + 0.5).floor() - phase, (x + phase + w + 0.5).floor() - phase)
            } else {
                (x, x + w)
            };
            let rect = Rect::new(left, snapped_top, right, snapped_top + size.floor());
            fill(scene, rect);
            if deco_style == TextDecorationStyle::Double {
                fill(scene, rect + Vec2::new(0.0, distance));
            }
        }
        TextDecorationStyle::Dotted | TextDecorationStyle::Dashed => {
            // The stroke retains its thickness, but the dash pattern and
            // length are in whole pixels. Only thick dots have round caps.
            let dotted = deco_style == TextDecorationStyle::Dotted;
            let unit = size.round();
            // Chromium rasterizes dashed strokes on a quarter-pixel
            // coverage grid about their centre.
            let thickness = if dotted {
                size
            } else {
                (size * 2.0 * scale).round() / (2.0 * scale)
            };
            let y = (top + size / 2.0).floor() + (unit % 2.0) * 0.5;
            let x = if size <= 3.0 { (x + phase + 0.5).floor() - phase } else { x };
            let w = w.floor();
            let (dash, gap) = if dotted {
                (unit, unit)
            } else if unit >= 3.0 {
                (2.0 * unit, unit)
            } else {
                (3.0 * unit, 2.0 * unit)
            };
            // If there isn't room for two dashes, Blink draws a
            // continuous stroke, or a single dot for a round pattern.
            // A short pair scales to fit. Dots retain their diameter.
            let round = dotted && unit > 3.0;
            let pair = 2.0 * dash + gap;
            let (dash, gap) = if !round && w <= 2.0 * dash {
                (w, gap)
            } else if w < pair {
                if dotted {
                    (dash, (w - 2.0 * dash).max(0.0))
                } else {
                    (dash * w / pair, gap * w / pair)
                }
            } else if dotted && !round {
                (dash, gap)
            } else {
                (dash, select_best_dash_gap(w, dash, gap))
            };
            let count = if round && w < 2.0 * dash {
                1
            } else {
                (w / (dash + gap)).ceil() as usize
            };
            for i in 0..count {
                let dx = x + i as f64 * (dash + gap);
                if round {
                    let dot = Circle::new((dx + unit / 2.0, y), size / 2.0);
                    scene.fill(Fill::NonZero, transform, brush, None, &dot, AntiAliasing::Enabled);
                } else {
                    let end = (dx + dash).min(x + w);
                    fill(scene, Rect::new(dx, y - thickness / 2.0, end, y + thickness / 2.0));
                }
            }
        }
        TextDecorationStyle::Wavy => {
            // One cubic per period, centred on the second stroke of a
            // double decoration except for strike-through. Paint beyond
            // the ends and clip, so partial waves keep their wavelength.
            let y = if line == TextDecorationLine::LINE_THROUGH {
                snapped_top + 0.5
            } else {
                snapped_top + 0.5 + distance
            };
            let period = 2.0 * (2.0 * size).floor() + 3.0;
            let control = (3.0 * size).floor() + 1.5;
            let mut path = BezPath::new();
            path.move_to((x - period, y));
            for i in 0..=(w / period + 1.0).ceil() as usize {
                let right = x + i as f64 * period;
                let mid = right - period / 2.0;
                path.curve_to((mid, y + control), (mid, y - control), (right, y));
            }
            let clip = Rect::new(x, y - control, x + w, y + control);
            scene.push_clip_layer(Fill::NonZero, transform, &clip);
            // A one-device-pixel Skia hairline has roughly one pixel
            // of coverage per column. A geometric stroke on the wave's
            // diagonals would otherwise gain a factor of sqrt(2).
            let stroke_width = if size * scale <= 1.0 {
                size * std::f64::consts::FRAC_1_SQRT_2
            } else {
                size
            };
            scene.stroke(
                &Stroke::new(stroke_width),
                transform,
                brush,
                None,
                &path,
                AntiAliasing::Enabled,
            );
            scene.pop_layer();
        }
    }
    if clip.is_some() {
        scene.pop_layer();
    }
}

/// Paint the decorations accumulated for one line, one line per decorating box.
///
/// When `shadow` is set, the decorations are drawn as that text shadow: offset, in the
/// shadow colour and clipped to the given rect (the extent of the shadowed runs), since a
/// decoration takes the `text-shadow` of the text it is drawn under, as in Blink and Gecko.
#[allow(clippy::too_many_arguments)]
pub(crate) fn flush_line_decorations(
    scene: &mut impl PaintScene,
    transform: Affine,
    options: TextPaintOptions,
    deco_boxes: &[LineDecoration],
    win_ascent_ratios: &mut WinAscentCache,
    inline_root_id: NodeId,
    text_line: &Line<'_, TextBrush>,
    run_records: &[RunRecord],
    shadow: Option<(&ResolvedTextShadow, Rect)>,
) {
    let TextPaintOptions {
        scale,
        brush_override,
        ..
    } = options;
    let (transform, brush_override) = match shadow {
        Some((shadow, _)) => (
            transform * Affine::translate(shadow.offset),
            Some(shadow.color),
        ),
        None => (transform, brush_override),
    };
    // Draw innermost boxes first so ancestors' decorations paint on top, matching the
    // per-run drawing order this replaced (`stack.iter().rev()`).
    for acc in deco_boxes.iter().rev() {
        let shadow_clip = shadow.map(|(_, clip)| clip);
        if let Some(clip) = shadow_clip
            && (acc.max_x <= clip.x0 || acc.min_x >= clip.x1)
        {
            continue;
        }

        let deco = &acc.deco;
        // Prefer the decorating box's own font; fall back to the first run it covers.
        let geom = match (&acc.own, &acc.first) {
            (Some(own), _) => own.clone(),
            (None, Some(first)) => {
                let mut geom = first.clone();
                // A descendant run's baseline may be shifted by `vertical-align`, but the
                // decoration is positioned from the decorating box's own baseline. For the
                // inline root that is the line's baseline.
                if acc.node_id == inline_root_id {
                    geom.baseline = text_line.metrics().baseline;
                }
                geom
            }
            (None, None) => continue,
        };
        let geom = &geom;
        let width = acc.max_x - acc.min_x;
        if width <= 0.0 {
            continue;
        }
        let clip = shadow_clip.filter(|clip| acc.min_x < clip.x0 || acc.max_x > clip.x1);
        if let Some(clip) = &clip {
            scene.push_clip_layer(Fill::NonZero, transform, clip);
        }
        let brush = anyrender::Paint::from(brush_override.unwrap_or(deco.color));

        // Resolve the inset, offsets and stroke patterns in CSS pixels,
        // then scale the entire decoration into the line's device space.
        let width = width / scale;
        let (inset_start, inset_end) = match &deco.inset {
            GenericTextDecorationInset::LengthPercentage { start, end } => {
                let line_length = Length::new(width as f32);
                (
                    start.resolve(line_length).px() as f64,
                    end.resolve(line_length).px() as f64,
                )
            }
            GenericTextDecorationInset::Auto => (0.0, 0.0),
        };
        let mut draw_line = |line, offset: f64, size| {
            draw_decoration_line(
                scene,
                transform * Affine::scale(scale),
                acc.min_x / scale + inset_start,
                width - inset_start - inset_end,
                f64::from(geom.baseline) / scale - offset,
                f64::from(geom.baseline) / scale,
                size,
                &brush,
                line,
                deco.style,
                text_line,
                run_records,
                scale,
            );
        };

        if deco.line.contains(TextDecorationLine::UNDERLINE) {
            let size = decoration_size(
                &deco.thickness,
                geom.underline_size,
                geom.css_font_size,
                scale,
            );

            // `text-underline-offset` moves the underline away from the text. `auto` keeps
            // the font's suggested position; otherwise it resolves against the font size
            // (percentages relative to 1em).
            let extra_underline_offset = deco
                .underline_offset
                .as_ref()
                .map(|lp| lp.resolve(Length::new(geom.css_font_size as f32)).px() as f64)
                .unwrap_or(0.0);

            // `text-underline-position: under` places the underline below the glyph box
            // (below descenders) rather than at the font's suggested position near the
            // alphabetic baseline. We anchor the top of the line at the descent so it clears
            // descending glyphs like "gqy".
            // An explicit offset under `auto` is taken from the alphabetic
            // baseline, as CSS and Chrome have it, not from the auto gap. Without
            // one Chrome leaves a gap of half the thickness, at least a pixel.
            let mut extra_underline_offset = extra_underline_offset;
            let base_offset = if deco.underline_under {
                -f64::from(geom.descent) / scale
            } else if deco.underline_from_font {
                f64::from(geom.underline_offset) / scale
            } else if deco.underline_offset.is_some() {
                extra_underline_offset = extra_underline_offset.round();
                0.0
            } else {
                -(size / 2.0).ceil().max(1.0)
            };
            let offset = base_offset - extra_underline_offset;

            // A `double` underline extends downward, away from the text.
            draw_line(TextDecorationLine::UNDERLINE, offset, size);
        }
        // Core Text uses the face ascent. Elsewhere keep the Windows
        // metric, falling back to the run ascent for fonts without OS/2.
        let mut ascent = || {
            let height = if cfg!(target_os = "macos") {
                geom.ascent
            } else {
                win_ascent(win_ascent_ratios, &geom.font, geom.font_size).unwrap_or(geom.ascent)
            };
            (f64::from(height) / scale).round()
        };
        if deco.line.contains(TextDecorationLine::OVERLINE) {
            // Fonts don't provide a dedicated overline metric, so reuse the underline
            // thickness. The line sits at the top of the "em box": its lower edge rests on
            // the ascent so it clears the glyphs, and it extends upward from there.
            let size = decoration_size(
                &deco.thickness,
                geom.underline_size,
                geom.css_font_size,
                scale,
            );
            let offset = ascent() + size.floor();

            // A `double` overline extends upward, away from the text.
            draw_line(TextDecorationLine::OVERLINE, offset, size);
        }
        if deco.line.contains(TextDecorationLine::LINE_THROUGH) {
            let size = decoration_size(
                &deco.thickness,
                geom.strikethrough_size,
                geom.css_font_size,
                scale,
            );

            // Centre the line-through a third of the ascent above the baseline, matching
            // Chrome (which places it `2/3 * ascent` below the text-top). Parley's
            // `strikethrough_offset` (the font's `yStrikeoutPosition`) sits lower and would
            // draw the line too close to the baseline.
            let offset = ascent() / 3.0 + size / 2.0;

            draw_line(TextDecorationLine::LINE_THROUGH, offset, size);
        }
        if clip.is_some() {
            scene.pop_layer();
        }
    }
}

/// Paint the `text-shadow`s of one line.
///
/// Like Blink and Gecko, a shadow is painted by drawing the text again, offset and in the
/// shadow colour, beneath the real text; the shadows in a list are drawn last-to-first so
/// the first one ends up on top. An unblurred shadow is just an extra glyph draw. A
/// blurred one needs a blur filter layer, which is the expensive part, so consecutive runs
/// that share the same `text-shadow` list (by `Arc` identity: a paragraph's runs normally
/// all inherit one list) are batched into a single layer per shadow.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_line_text_shadows(
    scene: &mut impl PaintScene,
    line: &Line<'_, TextBrush>,
    run_records: &[RunRecord],
    deco_boxes: &[LineDecoration],
    win_ascent_ratios: &mut WinAscentCache,
    transform: Affine,
    options: TextPaintOptions,
    inline_root_id: NodeId,
) {
    let line_metrics = line.metrics();
    let line_height = (line_metrics.block_max_coord - line_metrics.block_min_coord) as f64;

    let mut start = 0;
    while start < run_records.len() {
        let Some(shadow_list) = &run_records[start].shadows else {
            start += 1;
            continue;
        };

        // The batch: this run plus following runs with the same shadow list.
        let end = start
            + run_records[start..]
                .iter()
                .take_while(|record| {
                    record
                        .shadows
                        .as_ref()
                        .is_some_and(|list| Arc::ptr_eq(list, shadow_list))
                })
                .count();
        let batch = || glyph_runs(line).skip(start).take(end - start);

        let glyph_bounds = batch()
            .map(|run| glyph_run_rect(&run))
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::ZERO);
        // Decorations drawn under these runs are shadowed with them, clipped to the runs'
        // horizontal extent. The vertical extent is generous to cover any decoration style.
        let has_decorations = deco_boxes
            .iter()
            .any(|acc| acc.max_x > glyph_bounds.x0 && acc.min_x < glyph_bounds.x1);
        let deco_clip = Rect::new(
            glyph_bounds.x0,
            line_metrics.block_min_coord as f64 - line_height,
            glyph_bounds.x1,
            line_metrics.block_max_coord as f64 + line_height,
        );
        let batch_bounds = if has_decorations {
            glyph_bounds.union(deco_clip)
        } else {
            glyph_bounds
        };

        for shadow in shadow_list.iter().rev() {
            if shadow.color.components[3] <= 0.0 {
                continue;
            }
            if shadow.is_blurred() {
                let filter = Arc::new(Filter::single(
                    FilterEffect::blur(shadow.std_dev as f32),
                    batch_bounds + shadow.offset,
                ));
                // Layer clip: the shadowed content's bounds, offset, plus room for the blur.
                let margin = 3.0 * shadow.std_dev;
                let clip = (batch_bounds + shadow.offset).inflate(margin, margin);
                scene.push_layer(
                    Fill::NonZero,
                    Mix::Normal,
                    1.0,
                    transform,
                    &clip,
                    Some(filter),
                    None,
                );
            }

            let shadow_transform = transform * Affine::translate(shadow.offset);
            // Krate patch: use the same text mask for the shadow.
            for (run, record) in batch().zip(&run_records[start..end]) {
                paint_glyph_run(scene, &run, record, shadow_transform, Some(shadow.color));
            }
            if has_decorations {
                flush_line_decorations(
                    scene,
                    transform,
                    options,
                    deco_boxes,
                    win_ascent_ratios,
                    inline_root_id,
                    line,
                    run_records,
                    Some((shadow, deco_clip)),
                );
            }

            if shadow.is_blurred() {
                scene.pop_layer();
            }
        }

        start = end;
    }
}
