use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use parley::{
    FontContext, InlineBox, InlineBoxKind, LayoutContext, TreeBuilder, WhiteSpaceCollapse,
};
use style::{
    computed_values::position::T as PositionProperty,
    values::{
        computed::{Display, Float},
        specified::box_::{DisplayInside, DisplayOutside},
    },
};
use stylo_taffy::CopyStyleGetters;

use crate::{
    NodeData,
    layout::list::BULLET_FONT_FAMILY,
    layout::replaced::is_inline_box_element,
    layout::text_transform::{CaseTransform, TextTransformer},
    node::{ListItemLayout, ListItemLayoutPosition, Marker, TextBrush, TextLayout},
    stylo_to_parley,
};

use super::strut::{self, StrutEdge};

pub(crate) fn build_inline_layout_into(
    nodes: &crate::NodeTree,
    layout_ctx: &mut LayoutContext<TextBrush>,
    font_ctx: &mut FontContext,
    text_layout: &mut TextLayout,
    scale: f32,
    inline_context_root_node_id: NodeId,
    shaping_boundaries: &[usize],
) {
    // Get the inline context's root node's text styles
    let root_node = &nodes[inline_context_root_node_id];
    let root_node_style = root_node.primary_styles().or_else(|| {
        root_node
            .parent
            .and_then(|parent_id| nodes[parent_id].primary_styles())
    });

    let parley_style = root_node_style
        .as_ref()
        .map(|s| stylo_to_parley::style(inline_context_root_node_id, s))
        .unwrap_or_else(|| parley::TextStyle {
            white_space_collapse: WhiteSpaceCollapse::Collapse,
            ..Default::default()
        });

    // Create a parley tree builder
    let mut builder = layout_ctx.tree_builder(font_ctx, scale, true, &parley_style);
    // Krate patch: Chromium's break preferences, and no break at a strut joiner.
    builder.set_line_break_override(Some(strut::LINE_BREAK_OVERRIDE));
    text_layout.unbroken = None;
    builder.set_shaping_boundaries(shaping_boundaries);
    if let Some(style) = root_node_style.as_deref() {
        builder.set_base_direction(stylo_to_parley::base_direction(
            style.clone_direction(),
            style.clone_unicode_bidi(),
        ));
    }

    let text_transform = root_node_style
        .as_deref()
        .map(|s| CaseTransform::from_style(s))
        .unwrap_or(CaseTransform::NONE);

    // Krate patch: see `TextLayout::sources`.
    let mut sources = std::mem::take(&mut text_layout.sources);
    sources.clear();

    // Render position-inside list items
    if let Some(ListItemLayout {
        marker,
        position: ListItemLayoutPosition::Inside,
        ..
    }) = root_node
        .element_data()
        .and_then(|el| el.list_item_data.as_deref())
    {
        match marker {
            // Bullet glyphs live in the bundled bullet font. The position-outside
            // path already asks for it; without the same span here a marker like
            // disclosure-closed (U+25B8) falls back to the element's own font and
            // renders as a missing glyph.
            Marker::Char(char) => {
                let mut marker_style = parley_style.clone();
                marker_style.font_family = BULLET_FONT_FAMILY.into();
                if matches!(char, '▸' | '▾') {
                    // A disclosure marker takes 0.66em and a 0.4em gap.
                    // Do not let the bullet font change the line's ascent.
                    let em = marker_style.font_size;
                    let width = |fraction: f32| (fraction * em * 64.0).floor() / 64.0;
                    marker_style.line_height = parley::LineHeight::Absolute(0.0);
                    marker_style.letter_spacing = 0.0;
                    // Both disclosure glyphs and the following space in
                    // the bundled font together advance 902 units per 1024.
                    marker_style.word_spacing = width(0.66) + width(0.4) - em * (902.0 / 1024.0);
                }
                builder.push_style_span(marker_style);
                builder.push_text(&format!("{char} "));
                builder.pop_style_span();
            }
            Marker::String(str) => builder.push_text(str),
        }
    };
    // The marker is a separate box, so words in the content don't continue from it.
    let mut text_transformer = TextTransformer::default();
    text_transformer.word_break(&builder);

    if let Some(before_id) = root_node.before() {
        build_inline_layout_recursive(
            &mut builder,
            &mut text_transformer,
            &mut sources,
            nodes,
            before_id,
            &text_transform,
        );
    }
    for child_id in root_node.flat_children().iter().copied() {
        build_inline_layout_recursive(
            &mut builder,
            &mut text_transformer,
            &mut sources,
            nodes,
            child_id,
            &text_transform,
        );
    }
    if let Some(after_id) = root_node.after() {
        build_inline_layout_recursive(
            &mut builder,
            &mut text_transformer,
            &mut sources,
            nodes,
            after_id,
            &text_transform,
        );
    }

    text_layout.text = builder.build_into(&mut text_layout.layout);
    if let Some(root) = root_node_style.as_ref()
        && root.writing_mode.is_vertical()
    {
        let text = &text_layout.text;
        text_layout.layout.set_vertical_orientation(|brush, byte| {
            use unicode_vo::{Orientation, char_orientation};
            let mode = nodes[brush.id].primary_styles()
                .map_or(root.writing_mode, |s| s.writing_mode);
            mode.is_upright() || (!mode.is_sideways()
                && text.get(byte..).and_then(|t| t.chars().next()).is_some_and(|ch| {
                    matches!(char_orientation(ch), Orientation::Upright | Orientation::TransformedOrUpright)
                }))
        });
    }
    // Krate patch: a preserved tab advances to a stop measured in the
    // block's font, even when its inline span uses a different font.
    if text_layout.text.contains('\t') {
        use style::values::computed::NonNegativeLengthOrNumber;
        let mut space_style = parley_style;
        space_style.white_space_collapse = WhiteSpaceCollapse::Preserve;
        // Measure both through the normal shaper. Numeric intervals include
        // spacing on the space, while the minimum advance uses bare 0.5ch.
        let spacing = (space_style.letter_spacing + space_style.word_spacing) * scale;
        space_style.letter_spacing = 0.0;
        space_style.word_spacing = 0.0;
        let mut builder = layout_ctx.tree_builder(font_ctx, scale, true, &space_style);
        builder.push_text("0\n ");
        let (mut sample, _) = builder.build();
        sample.break_all_lines(None);
        let advance = |i| {
            let width = sample.get(i).map_or(0.0, |line| line.metrics().advance);
            #[cfg(target_os = "macos")]
            {
                let em = space_style.font_size * scale;
                if em > 0.0 {
                    return crate::font_metrics::css_advance(width / em, em);
                }
            }
            width
        };
        let minimum = 0.5 * advance(0);
        let space = advance(1) + spacing;
        text_layout.layout.set_tab_stops(minimum, |brush| {
            let tab_size = nodes[brush.id]
                .primary_styles()
                .map(|s| s.get_inherited_text().tab_size)
                .or_else(|| root_node_style.as_ref().map(|s| s.get_inherited_text().tab_size));
            match tab_size {
                Some(NonNegativeLengthOrNumber::Number(n)) => n.0 * space,
                Some(NonNegativeLengthOrNumber::Length(l)) => l.0.px() * scale,
                None => space * 8.0,
            }
        });
    }
    text_layout.sources = sources;
    return;

    fn build_inline_layout_recursive(
        builder: &mut TreeBuilder<TextBrush>,
        text_transformer: &mut TextTransformer,
        sources: &mut Vec<(u32, NodeId)>,
        nodes: &crate::NodeTree,
        node_id: NodeId,
        parent_text_transform: &CaseTransform,
    ) {
        let node = &nodes[node_id];

        let style = node.primary_styles();
        let style = style.as_ref();

        let text_transform = style
            .map(|s| CaseTransform::from_style(s))
            .unwrap_or(CaseTransform::NONE);

        match &node.data {
            NodeData::Element(element_data) | NodeData::AnonymousBlock(element_data) => {
                // if the input type is hidden, hide it
                if *element_data.name.local == *"input" {
                    if let Some("hidden") = element_data.attr(local_name!("type")) {
                        return;
                    }
                }

                let display = node.display_style().unwrap_or(Display::inline());
                let position = style
                    .map(|s| s.clone_position())
                    .unwrap_or(PositionProperty::Static);
                let float = style.map(|s| s.clone_float()).unwrap_or(Float::None);
                let box_kind = if position.is_absolutely_positioned() {
                    InlineBoxKind::OutOfFlow
                } else if float.is_floating() {
                    InlineBoxKind::CustomOutOfFlow
                } else {
                    InlineBoxKind::InFlow
                };

                match (display.outside(), display.inside()) {
                    (DisplayOutside::None, DisplayInside::None) => {
                        // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
                    }
                    (DisplayOutside::None, DisplayInside::Contents) => {
                        let whitespace = style.map(|s| {
                            [
                                parley::StyleProperty::WhiteSpaceCollapse(
                                    stylo_to_parley::white_space_collapse(
                                        s.clone_white_space_collapse(),
                                    ),
                                ),
                                parley::StyleProperty::TextWrapMode(
                                    stylo_to_parley::text_wrap_mode(s.clone_text_wrap_mode()),
                                ),
                            ]
                        });
                        builder.push_style_modification_span(
                            whitespace
                                .as_ref()
                                .map_or(&[][..], |styles| styles.as_slice()),
                        );
                        if let Some(before_id) = node.before() {
                            build_inline_layout_recursive(
                                builder,
                                text_transformer,
                                sources,
                                nodes,
                                before_id,
                                &text_transform,
                            );
                        }
                        for child_id in node.flat_children().iter().copied() {
                            // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
                            build_inline_layout_recursive(
                                builder,
                                text_transformer,
                                sources,
                                nodes,
                                child_id,
                                &text_transform,
                            );
                        }
                        if let Some(after_id) = node.after() {
                            build_inline_layout_recursive(
                                builder,
                                text_transformer,
                                sources,
                                nodes,
                                after_id,
                                &text_transform,
                            );
                        }
                        builder.pop_style_span();
                    }
                    (DisplayOutside::Inline, DisplayInside::Flow) => {
                        let tag_name = &element_data.name.local;

                        if is_inline_box_element(tag_name) {
                            if box_kind == InlineBoxKind::InFlow {
                                text_transformer.word_break(builder);
                            text_transformer.drop_leading_space = false;
                            }
                            builder.push_inline_box(InlineBox {
                                id: node_id.as_u64(),
                                kind: box_kind,
                                // Overridden by push_inline_box method
                                index: 0,
                                // Width and height are set during layout
                                width: 0.0,
                                height: 0.0,
                                baseline: None,
                                vertical_align: node
                                    .primary_styles()
                                    .map(|s| stylo_to_parley::vertical_align(&s))
                                    .unwrap_or_default(),
                            });
                        } else if *tag_name == local_name!("br") {
                            // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
                            // TODO: update span id for br spans
                            builder.push_style_modification_span(&[
                                parley::StyleProperty::WhiteSpaceCollapse(
                                    WhiteSpaceCollapse::Preserve,
                                ),
                            ]);
                            // White space before it is dropped.
                            sources.push((builder.text().len() as u32, node_id));
                            builder.push_text("\n");
                            builder.pop_style_span();
                            text_transformer.word_break(builder);
                            text_transformer.drop_leading_space = false;
                        } else {
                            // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
                            let style = node
                                .primary_styles()
                                .map(|s| stylo_to_parley::style(node.id, &s))
                                .unwrap_or_else(|| parley::TextStyle {
                                    white_space_collapse: WhiteSpaceCollapse::Collapse,
                                    ..Default::default()
                                });

                            // Krate patch: reserve the box's inline-axis margin,
                            // border and padding (see `strut`). A joiner that
                            // glues a strut to the text outside the box belongs
                            // to the parent's span, so that the box's own
                            // fragments end at its struts.
                            let sides = node.inline_box_sides(1.0).unwrap_or_default();
                            if sides.start > 0.0 {
                                let prev = prev_char(builder);
                                let next = strut::first_char_within(nodes, node_id)
                                    .or_else(|| strut::next_char_after(nodes, node_id));
                                if !strut::break_allowed_between(prev, next) {
                                    builder.push_text(strut::JOINER_STR);
                                }
                                // White space after the edge collapses with white
                                // space before it, or with the start of the line.
                                text_transformer.drop_leading_space =
                                    matches!(prev, None | Some(' '));
                            }

                            builder.push_style_span(style);

                            if sides.start > 0.0 {
                                push_strut(builder, node_id, StrutEdge::Start);
                                builder.push_text(strut::JOINER_STR);
                            }

                            if let Some(before_id) = node.before() {
                                build_inline_layout_recursive(
                                    builder,
                                    text_transformer,
                                    sources,
                                    nodes,
                                    before_id,
                                    &text_transform,
                                );
                            }

                            for child_id in node.flat_children().iter().copied() {
                                build_inline_layout_recursive(
                                    builder,
                                    text_transformer,
                                    sources,
                                    nodes,
                                    child_id,
                                    &text_transform,
                                );
                            }
                            if let Some(after_id) = node.after() {
                                build_inline_layout_recursive(
                                    builder,
                                    text_transformer,
                                    sources,
                                    nodes,
                                    after_id,
                                    &text_transform,
                                );
                            }

                            let mut glue_end = false;
                            if sides.end > 0.0 {
                                let prev = prev_char(builder);
                                let next = strut::next_char_after(nodes, node_id);
                                glue_end = !strut::break_allowed_between(prev, next);
                                builder.push_text(strut::JOINER_STR);
                                push_strut(builder, node_id, StrutEdge::End);
                                text_transformer.drop_leading_space = prev == Some(' ');
                            }

                            builder.pop_style_span();

                            if glue_end {
                                builder.push_text(strut::JOINER_STR);
                            }
                        }
                    }
                    // Inline box
                    (_, _) => {
                        if box_kind == InlineBoxKind::InFlow {
                            text_transformer.word_break(builder);
                            text_transformer.drop_leading_space = false;
                        }
                        builder.push_inline_box(InlineBox {
                            id: node_id.as_u64(),
                            kind: box_kind,
                            // Overridden by push_inline_box method
                            index: 0,
                            // Width and height are set during layout
                            width: 0.0,
                            height: 0.0,
                            baseline: None,
                            vertical_align: node
                                .primary_styles()
                                .map(|s| stylo_to_parley::vertical_align(&s))
                                .unwrap_or_default(),
                        });
                    }
                };
            }
            NodeData::Text(data) => {
                // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
                // dbg!(&data.content);

                // Krate patch: see `drop_leading_space`
                let mut content: &str = &data.content;
                if text_transformer.drop_leading_space {
                    let collapses = node
                        .parent
                        .and_then(|id| nodes[id].primary_styles())
                        .is_none_or(|s| {
                            use style::computed_values::white_space_collapse::T as Collapse;
                            matches!(
                                s.clone_white_space_collapse(),
                                Collapse::Collapse | Collapse::PreserveBreaks
                            )
                        });
                    if collapses {
                        content = content.trim_start_matches([' ', '\t', '\n', '\r', '\u{c}']);
                    }
                    if !content.is_empty() {
                        text_transformer.drop_leading_space = false;
                    }
                }
                // White space that waits becomes a space of the text before, unless
                // it is at the start of a line and dropped.
                let done = builder.text();
                let at_start = done.is_empty()
                    || done.ends_with(['\n', '\r', '\u{2028}', '\u{2029}']);
                let waits = builder.has_pending_whitespace() && !at_start;
                sources.push(((done.len() + usize::from(waits)) as u32, node_id));
                let text = text_transformer.transform(content, parent_text_transform, builder);
                builder.push_text(text);
            }
            NodeData::Comment { .. } => {
                // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
            }
            NodeData::Document(_) => unreachable!(),
        }
    }
}

/// The character the next pushed text follows, a space when collapsible white
/// space is pending.
fn prev_char(builder: &TreeBuilder<TextBrush>) -> Option<char> {
    if builder.has_pending_whitespace() {
        return Some(' ');
    }
    builder.text().chars().next_back()
}

fn push_strut(builder: &mut TreeBuilder<TextBrush>, node_id: NodeId, edge: StrutEdge) {
    builder.push_inline_box(InlineBox {
        id: strut::strut_id(node_id, edge),
        kind: InlineBoxKind::InFlow,
        // Overridden by push_inline_box method
        index: 0,
        // The width is set during layout; a strut has no height
        width: 0.0,
        height: 0.0,
        baseline: Some(0.0),
        vertical_align: Default::default(),
    });
}
