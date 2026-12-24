//! Krate patch: the inline-axis margin, border and padding of a non-atomic
//! inline box (`<code>`, `<a>`, `<span>`).
//!
//! Parley has no notion of a box that wraps text, so each side of such a box
//! that reserves space is a zero-height in-flow inline box (a "strut") placed
//! where the box starts or ends. A strut takes the width of that side's margin,
//! border and padding, moves with the first or last fragment when the box
//! wraps, and adds nothing to the line's height, as CSS 2 section 10.8 asks.
//!
//! An in-flow inline box is a U+FFFC in the text and Parley allows a line
//! break on both sides of it. A box edge is not a break opportunity in CSS, so
//! a strut is joined to its text with U+2060 WORD JOINER and the override in
//! this module suppresses the break between the two characters. Whether the
//! line may break on the outer side is decided from the characters around the
//! edge, as if the edge was not there.

use blitz_traits::node_id::NodeId;
use icu_segmenter::LineSegmenter;
use parley::{LineBreakContext, LineBreakOverrideFn};
use stylo_taffy::CopyStyleGetters;

use crate::node::INLINE_BOX_CHAR;

const START_BIT: u64 = 1 << 63;
const END_BIT: u64 = 1 << 62;

/// U+2060 WORD JOINER: no width, no break on either side.
pub const JOINER: char = '\u{2060}';
pub(crate) const JOINER_STR: &str = "\u{2060}";

/// Which edge of an inline box a strut stands for, in the inline direction of
/// its inline formatting context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrutEdge {
    Start,
    End,
}

/// The Parley inline box id of the strut for `edge` of `node`.
pub fn strut_id(node: NodeId, edge: StrutEdge) -> u64 {
    node.as_u64()
        | match edge {
            StrutEdge::Start => START_BIT,
            StrutEdge::End => END_BIT,
        }
}

/// Splits a Parley inline box id into the node and, for a strut, its edge.
pub fn decode_box_id(id: u64) -> (NodeId, Option<StrutEdge>) {
    let node = NodeId::from_u64(id & !(START_BIT | END_BIT));
    let edge = if id & START_BIT != 0 {
        Some(StrutEdge::Start)
    } else if id & END_BIT != 0 {
        Some(StrutEdge::End)
    } else {
        None
    };
    (node, edge)
}

/// Chromium's min-content width of text in inline boxes: a word that is
/// neither first nor last in a box still counts the box's end side. A table
/// column of inline code is that much wider than its longest word.
pub(crate) fn min_content_in_boxes<B: parley::Brush>(
    layout: &mut parley::Layout<B>,
    min: f32,
) -> f32 {
    let ends: Vec<(NodeId, f32)> = layout
        .inline_boxes()
        .filter_map(|ibox| match decode_box_id(ibox.id) {
            (node, Some(StrutEdge::End)) if ibox.width > 0.0 => Some((node, ibox.width)),
            _ => None,
        })
        .collect();
    if ends.is_empty() {
        return min;
    }
    layout.break_all_lines(Some(0.0));
    let mut open: Vec<(NodeId, f32)> = Vec::new();
    let mut widest = min;
    // `overflow-wrap: break-word` splits a word here, and not in a
    // min-content width: the pieces are one word.
    let (mut word, mut has_edge) = (0.0, false);
    for line in layout.lines() {
        for item in line.items() {
            let parley::PositionedLayoutItem::InlineBox(ibox) = item else {
                continue;
            };
            match decode_box_id(ibox.id) {
                (node, Some(StrutEdge::Start)) => {
                    has_edge = true;
                    if let Some(end) = ends.iter().find(|end| end.0 == node) {
                        open.push(*end);
                    }
                }
                (node, Some(StrutEdge::End)) => {
                    has_edge = true;
                    open.retain(|end| end.0 != node);
                }
                _ => {}
            }
        }
        let metrics = line.metrics();
        word += metrics.advance - metrics.hanging_advance;
        if line.break_reason() == parley::BreakReason::Emergency {
            continue;
        }
        // Where `anywhere` breaks count for the width, a whole word is wider
        // than it and stays out.
        if let Some(&(_, end)) = open.last()
            && !has_edge
            && word <= min + 0.01
        {
            widest = widest.max(word + end);
        }
        (word, has_edge) = (0.0, false);
    }
    widest
}

/// The margin, border and padding of the inline box sides, in CSS pixels:
/// what a strut reserves and how much of that is margin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InlineBoxSides {
    pub start: f32,
    pub end: f32,
    pub start_margin: f32,
    pub end_margin: f32,
}

/// Chromium's line breaking preferences, with the breaks around a strut
/// joiner suppressed.
pub static LINE_BREAK_OVERRIDE: &LineBreakOverrideFn =
    &(line_break_override as fn(LineBreakContext) -> Option<bool>);

fn line_break_override(cx: LineBreakContext) -> Option<bool> {
    if cx.before == JOINER || cx.after == JOINER {
        return Some(false);
    }
    // Both sides of an inline object are decided by the object, not the table.
    if cx.before == INLINE_BOX_CHAR || cx.after == INLINE_BOX_CHAR {
        return None;
    }
    parley::CHROMIUM_LINE_BREAK_OVERRIDE(cx)
}

/// Whether a line may break between `before` and `after` when they are
/// adjacent in the text.
pub(crate) fn break_allowed_between(before: Option<char>, after: Option<char>) -> bool {
    let (Some(before), Some(after)) = (before, after) else {
        return true;
    };
    if before == INLINE_BOX_CHAR || after == INLINE_BOX_CHAR || before == '\n' || after == '\n' {
        return true;
    }
    if before == JOINER || after == JOINER {
        return false;
    }
    // The same preferences as Chromium's table for the common ASCII cases
    // (`LineBreakContext` cannot be built outside Parley to ask the table).
    if before == ' ' {
        return after != ' ';
    }
    if before.is_ascii() && after.is_ascii() {
        return match before {
            '-' => after.is_ascii_alphabetic(),
            '?' => after.is_ascii_alphanumeric(),
            _ => false,
        };
    }
    let segmenter = LineSegmenter::new_for_non_complex_scripts(Default::default());
    let mut pair = String::with_capacity(8);
    pair.push(before);
    pair.push(after);
    segmenter
        .segment_str(&pair)
        .any(|at| at == before.len_utf8())
}

/// The children of `node` in inline layout order: `::before`, the DOM
/// children, `::after`.
fn inline_children(node: &crate::Node) -> impl Iterator<Item = NodeId> + '_ {
    node.before()
        .into_iter()
        .chain(node.flat_children().iter().copied())
        .chain(node.after())
}

/// The first character the inline content of `id` puts in the text, U+FFFC
/// for an atomic inline. `None` when it puts nothing there.
pub(crate) fn first_char_within(nodes: &crate::NodeTree, id: NodeId) -> Option<char> {
    inline_children(&nodes[id]).find_map(|child| first_char_of(nodes, child))
}

fn first_char_of(nodes: &crate::NodeTree, id: NodeId) -> Option<char> {
    use style::values::specified::box_::{DisplayInside, DisplayOutside};

    let node = &nodes[id];
    match &node.data {
        crate::NodeData::Text(text) => text
            .content
            .chars()
            .next()
            .map(|c| if c.is_whitespace() { ' ' } else { c }),
        crate::NodeData::Element(el) | crate::NodeData::AnonymousBlock(el) => {
            let style = node.primary_styles()?;
            let display = style.clone_display();
            if display.outside() == DisplayOutside::None && display.inside() == DisplayInside::None
            {
                return None;
            }
            if style.clone_position().is_absolutely_positioned() || style.clone_float().is_floating()
            {
                return None;
            }
            let is_span = display.inside() == DisplayInside::Contents
                || (display.outside() == DisplayOutside::Inline
                    && display.inside() == DisplayInside::Flow
                    && !crate::layout::replaced::is_inline_box_element(&el.name.local));
            if !is_span {
                return Some(INLINE_BOX_CHAR);
            }
            if el.name.local == markup5ever::local_name!("br") {
                return Some('\n');
            }
            drop(style);
            first_char_within(nodes, id)
        }
        _ => None,
    }
}

/// The first character that follows the inline box `id` in its inline
/// formatting context. `None` at the end of the context.
pub(crate) fn next_char_after(nodes: &crate::NodeTree, id: NodeId) -> Option<char> {
    let mut current = id;
    loop {
        let node = &nodes[current];
        let parent_id = node.parent?;
        let parent = &nodes[parent_id];
        let mut passed = false;
        for sibling in inline_children(parent) {
            if passed {
                if let Some(c) = first_char_of(nodes, sibling) {
                    return Some(c);
                }
            } else if sibling == current {
                passed = true;
            }
        }
        // Only an inline box continues into what follows its parent.
        if parent.flags.is_inline_root() || !parent.is_non_atomic_inline() {
            return None;
        }
        current = parent_id;
    }
}
