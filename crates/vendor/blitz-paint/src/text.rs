use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::CopyStyleGetters;
use blitz_dom::{BaseDocument, NodeId, node::TextBrush};
use kurbo::{Affine, Rect};
use parley::{Affinity, Cursor, GlyphRun, Layout, Line, PositionedLayoutItem, Selection};
use peniko::Fill;
use std::sync::Arc;

use crate::color::{Color, ToColorColor as _};
use crate::text_decorations::{
    DecorationRunGeometry, DecorationStackEntry, InkPath, LineDecoration, ResolvedDecoration, TextStroke,
    ResolvedTextShadow, WinAscentCache, draw_line_text_shadows, flush_line_decorations,
    resolve_decoration_entry,
};
use crate::{FONT_EMBOLDEN_ENABLED, SELECTION_COLOR};

/// Parley measures along the inline axis. A sideways-lr line starts at the
/// bottom. In vertical-lr the columns progress to the right, but Latin text
/// still runs downwards, so turn each line within its own block extent.
#[derive(Clone, Copy)]
struct Columns {
    mode: style::logical_geometry::WritingMode,
    width: f64,
    height: f64,
    block_offset: f64,
}

impl Columns {
    fn for_root(doc: &BaseDocument, id: NodeId, scale: f64) -> Option<Self> {
        let node = doc.get_node(id)?;
        let mode = node.primary_styles()?.writing_mode;
        if !mode.is_vertical() {
            return None;
        }
        let layout = node.final_layout();
        let inline = node.element_data()?.inline_layout_data.as_ref()?;
        Some(Self {
            mode,
            width: f64::from(layout.content_box_width()) * scale,
            height: f64::from(layout.content_box_height()) * scale,
            block_offset: f64::from(inline.block_offset) * scale,
        })
    }

    fn transform(self, line: &Line<'_, TextBrush>) -> Affine {
        use style::logical_geometry::WritingMode;
        let offset = self.block_offset;
        // The supplied transform already accounts for the block offset in Y.
        if self.mode.contains(WritingMode::WRITING_MODE_SIDEWAYS_LR) {
            Affine::new([0.0, -1.0, 1.0, 0.0, offset, self.height - offset])
        } else {
            let right = if self.mode.is_vertical_lr() {
                f64::from(line.metrics().block_min_coord + line.metrics().block_max_coord) + offset
            } else {
                self.width - offset
            };
            Affine::new([0.0, 1.0, -1.0, 0.0, right, -offset])
        }
    }
}

/// One inline box's part of a line: what the box covers there and the font
/// its content area is measured with.
struct InlineFragment {
    node_id: NodeId,
    depth: usize,
    x0: f64,
    x1: f64,
    baseline: f64,
    ascent: f64,
    descent: f64,
    /// Whether the metrics come from the box's own text (and not a descendant's).
    own_metrics: bool,
    has_start: bool,
    has_end: bool,
}

/// Draw the backgrounds and borders of inline boxes (e.g. `<code>`, or
/// `<span style="background: ...">`).
///
/// Krate patch. Upstream filled one rectangle per glyph run with the background
/// of the innermost element only. This paints each inline box once per line:
/// its fragment spans the box's text, nested boxes and the struts that reserve
/// its inline padding and border (see `blitz_dom::strut`); the block extent is
/// the font's content area plus vertical padding and border, which paint
/// without changing the line height. The start and end borders and radii are
/// drawn only on the fragment that holds that edge.
///
/// The inline root's own background is painted separately (as a normal block box).
pub(crate) fn draw_inline_backgrounds<'a>(
    scene: &mut impl PaintScene,
    lines: impl Iterator<Item = Line<'a, TextBrush>>,
    doc: &BaseDocument,
    transform: Affine,
    scale: f64,
    inline_root_id: NodeId,
) {
    use crate::kurbo_css::{CssBox, Edge, NonUniformRoundedRectRadii};
    use blitz_dom::strut::{StrutEdge, decode_box_id};
    use kurbo::{Insets, Vec2};
    use style::values::computed::CSSPixelLength;

    let percent_basis = inline_basis(doc, inline_root_id);

    let mut fragments: Vec<InlineFragment> = Vec::new();
    // Adds `[x0, x1]` to the fragments of `start` and of its inline box ancestors.
    let cover = |fragments: &mut Vec<InlineFragment>,
                     start: Option<NodeId>,
                     x0: f64,
                     x1: f64,
                     metrics: Option<(f64, f64, f64)>,
                     edge: Option<StrutEdge>| {
        let mut current = start;
        let mut is_first = true;
        while let Some(node_id) = current {
            if node_id == inline_root_id {
                break;
            }
            let Some(node) = doc.get_node(node_id) else {
                break;
            };
            if !node.is_non_atomic_inline() {
                break;
            }
            let index = match fragments.iter().position(|f| f.node_id == node_id) {
                Some(index) => index,
                None => {
                    fragments.push(InlineFragment {
                        node_id,
                        depth: 0,
                        x0: f64::INFINITY,
                        x1: f64::NEG_INFINITY,
                        baseline: 0.0,
                        ascent: 0.0,
                        descent: 0.0,
                        own_metrics: false,
                        has_start: false,
                        has_end: false,
                    });
                    fragments.len() - 1
                }
            };
            let fragment = &mut fragments[index];
            let (mut x0, mut x1) = (x0, x1);
            if is_first {
                // The margin part of a strut is outside the border box.
                if let Some(edge) = edge {
                    let sides = node.inline_box_sides(percent_basis).unwrap_or_default();
                    match edge {
                        StrutEdge::Start => {
                            x0 += sides.start_margin as f64 * scale;
                            fragment.has_start = true;
                        }
                        StrutEdge::End => {
                            x1 -= sides.end_margin as f64 * scale;
                            fragment.has_end = true;
                        }
                    }
                }
            }
            fragment.x0 = fragment.x0.min(x0);
            fragment.x1 = fragment.x1.max(x1);
            if let Some((baseline, ascent, descent)) = metrics {
                let own = is_first && edge.is_none();
                if own && !fragment.own_metrics || fragment.ascent + fragment.descent == 0.0 {
                    fragment.baseline = baseline;
                    fragment.ascent = ascent;
                    fragment.descent = descent;
                    fragment.own_metrics |= own;
                }
            }
            is_first = false;
            current = node.parent;
        }
    };

    let columns = Columns::for_root(doc, inline_root_id, scale);
    for line in lines {
        let transform = columns.map_or(transform, |c| transform * c.transform(&line));
        fragments.clear();
        let line_metrics = *line.metrics();
        let line_baseline = line_metrics.baseline as f64;
        for item in line.items() {
            match item {
                PositionedLayoutItem::GlyphRun(glyph_run) => {
                    let node_id = glyph_run.style().brush.id;
                    if node_id == inline_root_id {
                        continue;
                    }
                    let metrics = glyph_run.run().font_metrics();
                    let x0 = glyph_run.offset() as f64;
                    // White space hanging at the end of the line is not painted.
                    let content_end = (line_metrics.offset + line_metrics.advance
                        - line_metrics.hanging_advance) as f64;
                    cover(
                        &mut fragments,
                        Some(node_id),
                        x0,
                        (x0 + glyph_run.advance() as f64).min(content_end.max(x0)),
                        Some((
                            glyph_run.baseline() as f64,
                            metrics.ascent as f64,
                            metrics.descent as f64,
                        )),
                        None,
                    );
                }
                PositionedLayoutItem::InlineBox(inline_box) => {
                    let (node_id, edge) = decode_box_id(inline_box.id);
                    let x0 = inline_box.x as f64;
                    let x1 = x0 + inline_box.width as f64;
                    let start = match edge {
                        Some(_) => Some(node_id),
                        // An atomic inline widens the boxes it is inside of.
                        None => doc.get_node(node_id).and_then(|node| node.parent),
                    };
                    cover(&mut fragments, start, x0, x1, None, edge);
                }
            }
        }

        // Ancestors first, so a nested box paints over the box around it.
        for fragment in fragments.iter_mut() {
            let mut depth = 0;
            let mut current = doc.get_node(fragment.node_id).and_then(|node| node.parent);
            while let Some(node) = current.and_then(|id| doc.get_node(id)) {
                if node.id == inline_root_id || depth > 64 {
                    break;
                }
                depth += 1;
                current = node.parent;
            }
            fragment.depth = depth;
        }
        fragments.sort_by_key(|fragment| fragment.depth);

        for fragment in fragments.iter() {
            let Some(node) = doc.get_node(fragment.node_id) else {
                continue;
            };
            let Some(styles) = node.primary_styles() else {
                continue;
            };
            if fragment.x1 < fragment.x0 {
                continue;
            }

            let current_color = styles.clone_color();
            let bg_color = styles
                .get_background()
                .background_color
                .resolve_to_absolute(&current_color)
                .as_srgb_color();
            let border = styles.get_border();
            // Krate patch: Stylo stores the specified width (medium by
            // default) even on sides with no visible border. Use the same
            // zero widths as layout for the fragment's painted extent.
            let px = |au: style::values::computed::Au, style: style::values::computed::BorderStyle| {
                if style.none_or_hidden() { 0.0 } else { au.to_f64_px() * scale }
            };
            let mut border_width = Insets {
                x0: px(border.border_left_width.0, border.border_left_style),
                y0: px(border.border_top_width.0, border.border_top_style),
                x1: px(border.border_right_width.0, border.border_right_style),
                y1: px(border.border_bottom_width.0, border.border_bottom_style),
            };
            let has_border = border_width != Insets::ZERO;
            if bg_color == Color::TRANSPARENT && !has_border {
                continue;
            }

            let padding = styles.get_padding();
            let basis = CSSPixelLength::new(percent_basis);
            let pad_top = padding.padding_top.0.resolve(basis).px() as f64 * scale;
            let pad_bottom = padding.padding_bottom.0.resolve(basis).px() as f64 * scale;

            // A box without text of its own on the line sits on the line's baseline.
            let (baseline, ascent, descent) = if fragment.ascent + fragment.descent > 0.0 {
                // As in Node::inline_fragment_boxes, the font's ascent
                // and descent are whole CSS pixels.
                (
                    fragment.baseline,
                    (fragment.ascent / scale).round() * scale,
                    (fragment.descent / scale).round() * scale,
                )
            } else {
                (line_baseline, 0.0, 0.0)
            };
            let sides = node.inline_box_sides(percent_basis).unwrap_or_default();
            // A side that reserves nothing has no strut to mark where it is, so it
            // is taken to be on this line.
            let open_start = sides.start > 0.0 && !fragment.has_start;
            let open_end = sides.end > 0.0 && !fragment.has_end;
            if open_start {
                border_width.x0 = 0.0;
            }
            if open_end {
                border_width.x1 = 0.0;
            }
            let rect = Rect::new(
                fragment.x0,
                baseline - ascent - pad_top - border_width.y0,
                fragment.x1,
                baseline + descent + pad_bottom + border_width.y1,
            );

            // Snap the fragment after adding the fractional origin. A
            // rotated or scaled layer is painted in its local space.
            let rect = match transform.as_coeffs() {
                [1.0, 0.0, 0.0, 1.0, x, y] => {
                    let offset = Vec2::new(x, y);
                    (rect + offset).round() - offset
                }
                _ => rect,
            };
            let resolve_w = CSSPixelLength::new((rect.width() / scale) as f32);
            let resolve_h = CSSPixelLength::new((rect.height() / scale) as f32);
            let radius = |radius: &style::values::computed::BorderCornerRadius, open: bool| {
                if open {
                    return Vec2::ZERO;
                }
                Vec2 {
                    x: scale * radius.0.width.0.resolve(resolve_w).px() as f64,
                    y: scale * radius.0.height.0.resolve(resolve_h).px() as f64,
                }
            };
            let radii = NonUniformRoundedRectRadii {
                top_left: radius(&border.border_top_left_radius, open_start),
                top_right: radius(&border.border_top_right_radius, open_end),
                bottom_right: radius(&border.border_bottom_right_radius, open_end),
                bottom_left: radius(&border.border_bottom_left_radius, open_start),
            };
            let frame = CssBox::new(rect, border_width, Insets::ZERO, 0.0, radii);

            if bg_color != Color::TRANSPARENT {
                scene.fill(
                    Fill::NonZero,
                    transform,
                    bg_color,
                    None,
                    &frame.border_box_path(),
                    AntiAliasing::Enabled,
                );
            }
            if has_border {
                use style::values::specified::BorderStyle;
                let edges = [
                    (Edge::Top, border_width.y0, &border.border_top_color, border.border_top_style),
                    (Edge::Right, border_width.x1, &border.border_right_color, border.border_right_style),
                    (Edge::Bottom, border_width.y1, &border.border_bottom_color, border.border_bottom_style),
                    (Edge::Left, border_width.x0, &border.border_left_color, border.border_left_style),
                ];
                for (edge, width, color, edge_style) in edges {
                    if width <= 0.0 || matches!(edge_style, BorderStyle::None | BorderStyle::Hidden) {
                        continue;
                    }
                    let color = color.resolve_to_absolute(&current_color).as_srgb_color();
                    if color.components[3] <= 0.0 {
                        continue;
                    }
                    scene.fill(
                        Fill::NonZero,
                        transform,
                        color,
                        None,
                        &frame.border_edge_shape(edge),
                        AntiAliasing::Enabled,
                    );
                }
            }
        }
    }
}

fn inline_basis(doc: &BaseDocument, inline_root_id: NodeId) -> f32 {
    doc
        .get_node(inline_root_id)
        .map(|root| {
            let layout = root.final_layout();
            if root.primary_styles().is_some_and(|s| s.writing_mode.is_vertical()) {
                return layout.content_box_height();
            }
            layout.size.width
                - layout.padding.left
                - layout.padding.right
                - layout.border.left
                - layout.border.right
        })
        .unwrap_or(0.0)
}

/// Per glyph run values recorded while walking a line, so the line can be painted in
/// passes (shadows beneath, then glyphs) without re-resolving styles.
pub(crate) struct RunRecord {
    padding_shift: f64,
    pub(crate) stroke: Option<TextStroke>,
    pub(crate) skip_ink: bool,
    pub(crate) hint: bool,
    pub(crate) fill_color: Color,
    pub(crate) shadows: Option<Arc<[ResolvedTextShadow]>>,
}

/// Reusable scratch storage for drawing text across all inline formatting contexts in a
/// document. The vectors are cleared between uses without releasing their allocations.
#[derive(Default)]
pub(crate) struct DrawTextContext {
    stack: Vec<DecorationStackEntry>,
    path_scratch: Vec<NodeId>,
    deco_boxes: Vec<LineDecoration>,
    run_records: Vec<RunRecord>,
    win_ascent_ratios: WinAscentCache,
}

#[derive(Clone, Copy)]
pub(crate) struct TextPaintOptions {
    pub scale: f64,
    pub brush_override: Option<Color>,
    /// Krate patch: all of the text is that of the inline root, whatever its
    /// brushes say. Markers of list items share their layout.
    pub is_of_root: bool,
}

pub(crate) fn stroke_text<'a>(
    scene: &mut impl PaintScene,
    lines: impl Iterator<Item = Line<'a, TextBrush>>,
    doc: &BaseDocument,
    transform: Affine,
    options: TextPaintOptions,
    inline_root_id: NodeId,
    context: &mut DrawTextContext,
) {
    let TextPaintOptions {
        scale,
        brush_override,
        is_of_root,
    } = options;
    let DrawTextContext {
        stack,
        path_scratch,
        deco_boxes,
        run_records,
        win_ascent_ratios,
    } = context;
    stack.clear();
    path_scratch.clear();
    deco_boxes.clear();
    run_records.clear();

    let percent_basis = inline_basis(doc, inline_root_id);
    let inline = doc.get_node(inline_root_id)
        .and_then(|node| node.element_data())
        .and_then(|element| element.inline_layout_data.as_ref());
    let source = inline.map(|layout| layout.text.as_str());
    let rtl = inline.is_some_and(|layout| layout.layout.is_rtl());

    // Persistent stack mirroring the ancestor path (inline root -> current run's
    // node) as we walk the runs. The `text-decoration-*` properties are *not*
    // inherited; instead a decoration set on an ancestor is propagated to the
    // descendant text it wraps. Rather than re-resolving styles for the whole
    // ancestor chain on every run, we cache each node's resolved values here and,
    // for each run, only resolve styles for the nodes newly descended into (popping
    // as we ascend). `path_scratch` is a reusable buffer for the run's node path.
    let columns = Columns::for_root(doc, inline_root_id, scale);
    for line in lines {
        let transform = columns.map_or(transform, |c| transform * c.transform(&line));
        // Decorations accumulated for this line, keyed by decorating box, so each box is
        // painted once (spanning all its runs) using its own font — matching Firefox, which
        // draws one decoration per box rather than one stepped segment per differently-sized
        // run. Clearing preserves the allocation for the next line and inline context.
        deco_boxes.clear();
        run_records.clear();
        let mut line_has_shadows = false;
        // The underline of the text an input method is composing on this line, spanning its runs.
        let mut composing: Option<LineDecoration> = None;

        // Pass 1: resolve styles for every glyph run on the line (recording the values
        // needed to paint it) and accumulate decorations. Painting is deferred so text
        // shadows can be drawn beneath *all* of the line's text and decorations.
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let font = run.font();
            let font_size = run.font_size();
            let metrics = run.font_metrics();
            let style = glyph_run.style();

            let css_font_size = font_size as f64 / scale;

            // Reconcile the stack with this run's ancestor path. Build the path
            // (inline root -> run node), keep the shared prefix already on the stack,
            // pop the rest, and resolve styles only for the newly-descended nodes.
            path_scratch.clear();
            let brush_id = if is_of_root { inline_root_id } else { style.brush.id };
            let mut walk_id = Some(brush_id);
            while let Some(node_id) = walk_id {
                path_scratch.push(node_id);
                if node_id == inline_root_id {
                    break;
                }
                walk_id = doc.get_node(node_id).and_then(|node| node.parent);
            }
            path_scratch.reverse();

            let shared = stack
                .iter()
                .zip(path_scratch.iter())
                .take_while(|(entry, node_id)| entry.node_id == **node_id)
                .count();
            stack.truncate(shared);
            for &node_id in &path_scratch[shared..] {
                let entry = resolve_decoration_entry(doc, node_id, stack.last(), scale);
                stack.push(entry);
            }

            // The glyph colour and `text-shadow` come from the run's own node (the stack
            // top): both inherit, so the innermost inline element already carries the
            // right values. Shadows are not part of a `background-clip: text` mask, so
            // they are dropped when the brush is overridden.
            let (fill_color, shadows) = stack
                .last()
                .map(|e| (e.fill_color, e.text_shadows.clone()))
                .unwrap_or((Color::BLACK, None));
            let fill_color = brush_override.unwrap_or(fill_color);
            let shadows = shadows.filter(|_| brush_override.is_none());
            line_has_shadows |= shadows.is_some();
            // Krate patch: on macOS the native glyph mask can use Core Text
            // smoothing. Antialiased requests grayscale coverage without it.
            let mut hint = !FONT_EMBOLDEN_ENABLED;
            if cfg!(target_os = "macos") && doc.get_node(brush_id)
                .and_then(|node| node.primary_styles())
                .is_some_and(|s| s.get_inherited_text()._webkit_font_smoothing
                    == style::values::computed::FontSmoothing::Grayscale)
            {
                hint = false;
            }
            // Krate patch: an inline paints its text relative to the
            // snapped top of the fragment. At a fractional top padding,
            // snapping the absolute baseline alone can be a pixel off.
            let mut padding_shift = 0.0;
            if brush_id != inline_root_id && !is_of_root
                && let Some(styles) = doc.get_node(brush_id).and_then(|n| n.primary_styles())
            {
                let basis = style::values::computed::CSSPixelLength::new(percent_basis);
                let padding = styles.get_padding().padding_top.0.resolve(basis).px() as f64;
                let inset = (padding * 64.0).trunc() / 64.0 * scale;
                padding_shift = inset.round() - inset;
            }
            let mut decorated = false;

            // Accumulate this run's contribution to each decorating box on its ancestor
            // path. The decoration is drawn once per box after the whole line has been
            // walked (see `flush_line_decorations`), so mixed font sizes within a box
            // produce a single straight line rather than one stepped segment per run.
            let geometry = DecorationRunGeometry {
                baseline: glyph_run.baseline(),
                ascent: metrics.ascent,
                descent: metrics.descent,
                underline_offset: metrics.underline_offset,
                underline_size: metrics.underline_size,
                strikethrough_size: metrics.strikethrough_size,
                font: font.clone(),
                font_size,
                css_font_size,
            };
            let run_node_id = brush_id;
            let run_x0 = glyph_run.offset() as f64;
            // White space hanging at the end of the line is not decorated.
            let line_metrics = line.metrics();
            let run_x1 = run_x0 + glyph_run.advance() as f64;
            let (run_x0, run_x1) = if rtl {
                let start = (line_metrics.offset + line_metrics.hanging_advance) as f64;
                (run_x0.max(start.min(run_x1)), run_x1)
            } else {
                let end = (line_metrics.offset + line_metrics.advance
                    - line_metrics.hanging_advance) as f64;
                (run_x0, run_x1.min(end.max(run_x0)))
            };

            for entry in stack.iter() {
                if entry.decoration.is_none() {
                    continue;
                }
                decorated = true;
                let idx = match deco_boxes.iter().position(|d| d.node_id == entry.node_id) {
                    Some(idx) => idx,
                    None => {
                        deco_boxes.push(LineDecoration {
                            node_id: entry.node_id,
                            deco: entry.decoration.clone().unwrap(),
                            min_x: f64::INFINITY,
                            max_x: f64::NEG_INFINITY,
                            own: None,
                            first: None,
                        });
                        deco_boxes.len() - 1
                    }
                };
                let acc = &mut deco_boxes[idx];
                acc.min_x = acc.min_x.min(run_x0);
                acc.max_x = acc.max_x.max(run_x1);
                if acc.first.is_none() {
                    acc.first = Some(geometry.clone());
                }
                // A run whose innermost node is the box itself is the box's own text, so
                // its font is the one Firefox positions and sizes the decoration with.
                if entry.node_id == run_node_id {
                    acc.own = Some(geometry.clone());
                }
            }

            let skip_ink = decorated && stack.last().is_some_and(|entry| {
                let text = source.and_then(|s| s.get(run.text_range())).unwrap_or("");
                entry.skips_ink(text)
            });
            let stroke = stack.last().and_then(|entry| entry.stroke).map(|mut stroke| {
                stroke.color = brush_override.unwrap_or(stroke.color);
                stroke
            });
            run_records.push(RunRecord { hint, fill_color, shadows, skip_ink, stroke, padding_shift });

            // A text input's editor underlines the text an input method is composing.
            if style.underline.is_some() {
                let acc = composing.get_or_insert_with(|| LineDecoration {
                    node_id: run_node_id,
                    deco: ResolvedDecoration::composition_underline(fill_color),
                    min_x: f64::INFINITY,
                    max_x: f64::NEG_INFINITY,
                    own: None,
                    first: None,
                });
                acc.min_x = acc.min_x.min(run_x0);
                acc.max_x = acc.max_x.max(run_x1);
                acc.first.get_or_insert(geometry);
            }
        }

        // Pass 2: text shadows, beneath all of the line's text and decorations.
        if line_has_shadows {
            draw_line_text_shadows(
                scene,
                &line,
                run_records,
                deco_boxes,
                win_ascent_ratios,
                transform,
                options,
                inline_root_id,
            );
        }

        // Pass 3: the glyphs themselves.
        for (glyph_run, record) in glyph_runs(&line).zip(run_records.iter()) {
            paint_glyph_run(scene, &glyph_run, record, transform, None);
        }

        // Pass 4: decorations, on top of the glyphs.
        flush_line_decorations(
            scene,
            transform,
            options,
            deco_boxes,
            win_ascent_ratios,
            inline_root_id,
            &line,
            run_records,
            None,
        );
        if let Some(composing) = composing {
            flush_line_decorations(
                scene,
                transform,
                options,
                std::slice::from_ref(&composing),
                win_ascent_ratios,
                inline_root_id,
                &line,
                &[],
                None,
            );
        }
    }
}

/// The glyph runs of a line, in order (matching the order of the recorded `RunRecord`s).
pub(crate) fn glyph_runs<'a, 'b>(
    line: &'b Line<'a, TextBrush>,
) -> impl Iterator<Item = GlyphRun<'a, TextBrush>> + 'b {
    line.items().filter_map(|item| match item {
        PositionedLayoutItem::GlyphRun(glyph_run) => Some(glyph_run),
        PositionedLayoutItem::InlineBox(_) => None,
    })
}

/// Paint the outline separately, allowing a transparent glyph fill and
/// either order of the two layers. Runs without a stroke use only the
/// existing glyph mask path.
pub(crate) fn paint_glyph_run(
    scene: &mut impl PaintScene,
    glyphs: &GlyphRun<'_, TextBrush>,
    record: &RunRecord,
    transform: Affine,
    shadow: Option<Color>,
) {
    let transform = match transform.as_coeffs() {
        [1.0, 0.0, 0.0, 1.0, _, _] => transform.then_translate((0.0, record.padding_shift).into()),
        _ => transform,
    };
    // Text shadows use the glyph mask, even with a stroked foreground.
    let fill = shadow.unwrap_or(record.fill_color);
    let Some(stroke) = record.stroke.filter(|_| shadow.is_none()) else {
        draw_glyph_run(scene, glyphs, fill, transform, record.hint);
        return;
    };
    if !stroke.first {
        draw_glyph_run(scene, glyphs, fill, transform, record.hint);
    }
    draw_outline(scene, glyphs, transform, stroke.width, stroke.color);
    if stroke.first {
        draw_glyph_run(scene, glyphs, fill, transform, record.hint);
    }
}

/// A vertical run has already been rotated with its column. For upright
/// text move each origin onto the column centre and undo the quarter turn
/// for the outlines. Fill, shadow and stroke share the same origins.
fn glyph_positions<'a>(
    glyphs: &GlyphRun<'a, TextBrush>,
    transform: Affine,
) -> (Affine, impl Iterator<Item = parley::Glyph> + 'a + use<'a>) {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::{FontRef, GlyphId, MetadataProvider};
    let run = *glyphs.run();
    let upright = glyphs.is_upright();
    let face = run.font();
    let metrics = upright.then(|| {
        let font = FontRef::from_index(face.data.as_ref(), face.index).ok()?;
        let location = LocationRef::new(bytemuck::cast_slice(run.normalized_coords()));
        Some(font.glyph_metrics(Size::new(run.font_size()), location))
    }).flatten();
    let transform = if upright {
        transform * Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, 0.0])
    } else {
        transform
    };
    let glyphs = glyphs.positioned_glyphs().map(move |mut glyph| {
        if upright {
            let m = run.font_metrics();
            let width = metrics.as_ref().and_then(|m| m.advance_width(GlyphId::new(glyph.id)))
                .unwrap_or(run.font_size());
            let ascent = m.ascent.round();
            let center = (ascent - m.descent.round()) * 0.5;
            (glyph.x, glyph.y) = (center - width * 0.5 - glyph.y, glyph.x + ascent);
        }
        glyph
    });
    (transform, glyphs)
}

fn draw_outline(
    scene: &mut impl PaintScene,
    glyphs: &GlyphRun<'_, TextBrush>,
    transform: Affine,
    width: f64,
    color: Color,
) {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::DrawSettings;
    use skrifa::{FontRef, GlyphId, MetadataProvider};

    let run = glyphs.run();
    let face = run.font();
    if run.font_size() <= 0.0 || color.components[3] <= 0.0 {
        return;
    }
    let Ok(font) = FontRef::from_index(face.data.as_ref(), face.index) else {
        return;
    };
    let outlines = font.outline_glyphs();
    let size = Size::new(run.font_size());
    let location = LocationRef::new(bytemuck::cast_slice(run.normalized_coords()));
    let skew = f64::from(run.synthesis().skew().unwrap_or_default().to_radians().tan());
    // Font coordinates have positive Y upwards. Apply synthetic slant
    // about each glyph's own baseline before positioning the glyph.
    let font_to_run = Affine::new([1.0, 0.0, skew, -1.0, 0.0, 0.0]);
    let mut path = InkPath::default();
    let (transform, positioned) = glyph_positions(glyphs, transform);
    for glyph in positioned {
        let Some(outline) = outlines.get(GlyphId::new(glyph.id as u32)) else {
            continue;
        };
        let start = path.0.elements().len();
        let settings = DrawSettings::unhinted(size, location);
        if outline.draw(settings, &mut path).is_err() {
            path.0.truncate(start);
            continue;
        }
        let offset = Affine::translate((f64::from(glyph.x), f64::from(glyph.y)));
        let position = offset * font_to_run;
        for el in &mut path.0.elements_mut()[start..] {
            *el = position * *el;
        }
    }
    if !path.0.elements().is_empty() {
        scene.stroke(
            &kurbo::Stroke::new(width).with_join(kurbo::Join::Miter),
            transform,
            &anyrender::Paint::from(color),
            None,
            &path.0,
            AntiAliasing::Enabled,
        );
    }
}

/// Draw a glyph run's glyphs in a single colour.
pub(crate) fn draw_glyph_run(
    scene: &mut impl PaintScene,
    glyph_run: &GlyphRun<'_, TextBrush>,
    color: Color,
    transform: Affine,
    hint: bool,
) {
    let run = glyph_run.run();
    let font_size = run.font_size();
    // Zero-size text is invisible, but hinting can give its glyphs ink. Fully
    // transparent text is skipped too: backends draw color (emoji) glyphs opaque.
    if font_size <= 0.0 || color.components[3] <= 0.0 {
        return;
    }
    let glyph_xform = run
        .synthesis()
        .skew()
        .map(|angle| Affine::skew(-angle.to_radians().tan() as f64, 0.0));

    let mut embolden = if run.synthesis().embolden() {
        synthetic_bold(font_size as f64)
    } else {
        kurbo::Vec2::default()
    };
    if FONT_EMBOLDEN_ENABLED {
        embolden += font_embolden(font_size as f64, color, transform);
    }

    let normalized_coords: &[i16] = bytemuck::cast_slice(run.normalized_coords());
    // Krate patch: a recording keeps the glyphs in a list, which grows step by step from
    // an iterator that cannot say how many there are.
    GLYPHS.with_borrow_mut(|glyphs| {
        glyphs.clear();
        let (transform, positioned) = glyph_positions(glyph_run, transform);
        glyphs.extend(positioned.map(|glyph| anyrender::Glyph {
            id: glyph.id as _,
            x: glyph.x,
            y: glyph.y,
        }));
        scene.draw_glyphs(
            run.font(),
            font_size,
            hint,
            normalized_coords,
            embolden,
            Fill::NonZero,
            &anyrender::Paint::from(color),
            1.0,
            transform,
            glyph_xform,
            glyphs.iter().copied(),
            AntiAliasing::Enabled,
        );
    });
}

thread_local! {
    static GLYPHS: std::cell::RefCell<Vec<anyrender::Glyph>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The layout-space box covered by a glyph run: its advance horizontally and the font's
/// ascent/descent vertically.
pub(crate) fn glyph_run_rect(glyph_run: &GlyphRun<'_, TextBrush>) -> Rect {
    let metrics = glyph_run.run().font_metrics();
    let x0 = glyph_run.offset() as f64;
    let x1 = x0 + glyph_run.advance() as f64;
    let baseline = glyph_run.baseline() as f64;
    let y0 = baseline - metrics.ascent as f64;
    let y1 = baseline + metrics.descent as f64;
    Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
}

/// Draw selection highlight rectangles for the given byte range in a layout.
/// Uses Parley's Selection type for accurate geometry calculation.
pub(crate) fn draw_text_selection(
    scene: &mut impl PaintScene,
    layout: &Layout<TextBrush>,
    transform: Affine,
    selection_start: usize,
    selection_end: usize,
    doc: &BaseDocument,
    inline_root_id: NodeId,
    scale: f64,
) {
    let anchor = Cursor::from_byte_index(layout, selection_start, Affinity::Downstream);
    let focus = Cursor::from_byte_index(layout, selection_end, Affinity::Downstream);
    let selection = Selection::new(anchor, focus);

    let columns = Columns::for_root(doc, inline_root_id, scale);
    selection.geometry_with(layout, |rect, line_idx| {
        let transform = columns
            .and_then(|c| layout.get(line_idx).map(|line| transform * c.transform(&line)))
            .unwrap_or(transform);
        let rect = kurbo::Rect::new(rect.x0, rect.y0, rect.x1, rect.y1);
        scene.fill(
            Fill::NonZero,
            transform,
            SELECTION_COLOR,
            None,
            &rect,
            AntiAliasing::Enabled,
        );
    });
}

/// How far Skia moves each side of an outline out to make a bold face of a
/// regular one: its fake bold is 1/24 of the size at 9px down to 1/32 at 36px,
/// in total.
fn synthetic_bold(font_size: f64) -> kurbo::Vec2 {
    let t = ((font_size - 9.0) / (36.0 - 9.0)).clamp(0.0, 1.0);
    let extra = font_size * (1.0 / 24.0 + t * (1.0 / 32.0 - 1.0 / 24.0));
    kurbo::Vec2::new(extra / 2.0, extra / 2.0)
}

/// Approximates macOS font smoothing (stem dilation). CoreGraphics dilates each side by an amount
/// in device pixels that grows with the device ppem up to 0.3px (fitted to Safari's ink at 9-72px
/// and 1x-3x scale), and keeps dilating at large sizes, so there is no ppem cutoff. glifo applies
/// the embolden in user units, so the device amounts are divided by the transform's scale.
fn font_embolden(font_size: f64, color: Color, transform: Affine) -> kurbo::Vec2 {
    const MAX_DEVICE_EMBOLDEN: f64 = 0.3;
    let [a, b, c, d, _, _] = transform.as_coeffs();
    let (scale_x, scale_y) = (a.hypot(b), c.hypot(d));
    let device_ppem = font_size * (a * d - b * c).abs().sqrt();
    if scale_x == 0.0 || scale_y == 0.0 || !device_ppem.is_finite() {
        return kurbo::Vec2::default();
    }
    let fs = device_ppem * embolden_scale(color);
    kurbo::Vec2::new(
        (0.0121 * fs).min(MAX_DEVICE_EMBOLDEN) / scale_x,
        (0.015125 * fs).min(MAX_DEVICE_EMBOLDEN) / scale_y,
    )
}

/// Scales Pathfinder's stem-darkening factors by the text's relative luminance. CoreText
/// dilates light text more than dark text; the points are fitted to Safari's ink for text
/// colours from black to white on black and white backgrounds.
fn embolden_scale(color: Color) -> f64 {
    const POINTS: [(f64, f64); 4] = [(0.1, 0.5), (0.125, 0.72), (0.35, 0.72), (1.0, 1.3)];
    let lum = color.discard_alpha().relative_luminance() as f64;
    let mut prev = POINTS[0];
    if lum <= prev.0 {
        return prev.1;
    }
    for point in &POINTS[1..] {
        if lum <= point.0 {
            return prev.1 + (point.1 - prev.1) * (lum - prev.0) / (point.0 - prev.0);
        }
        prev = *point;
    }
    prev.1
}
