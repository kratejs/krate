//! Krate patch: where the children of a node are, for nodes with many.
//!
//! The painter and the hit test go through all children of every box they are
//! in and turn most of them away because they are elsewhere. For a list of ten
//! thousand rows that was most of the cost of a scroll step. A node with many
//! children keeps the area of each run of `RUN` of them, and only the children
//! of the runs that are near are looked at.

use std::ops::Range;

use blitz_traits::node_id::NodeId;
use smallvec::SmallVec;
use taffy::Rect;

use crate::{BaseDocument, Node};

/// Children in a run.
const RUN: usize = 32;
/// Fewer children are looked at one by one.
const MIN: usize = 2 * RUN;
/// Coordinates are compared with this much room, for what 32-bit floats lose.
const ROOM: f32 = 2.0;

/// The areas of the runs of `Node::paint_children`, in CSS pixels from the
/// border box of the node, without its scroll offset. Dropped when a child gets
/// another place, size, overflow or transform, or there are other children.
#[derive(Debug)]
pub(crate) struct PaintIndex {
    runs: Vec<Rect<f32>>,
}

const EVERYWHERE: Rect<f32> = Rect {
    left: f32::NEG_INFINITY,
    top: f32::NEG_INFINITY,
    right: f32::INFINITY,
    bottom: f32::INFINITY,
};

fn union(a: Rect<f32>, b: Rect<f32>) -> Rect<f32> {
    Rect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

/// All a child of `parent` can show in or be hit in. A box whose place changes
/// without a layout is everywhere.
fn reach(parent: &Node, child: &Node, scale: f64) -> Rect<f32> {
    use style::computed_values::position::T as Position;
    use stylo_taffy::CopyStyleGetters as _;

    let Some(style) = child.primary_styles() else {
        return EVERYWHERE;
    };
    let moves = match style.clone_position() {
        Position::Static | Position::Relative => false,
        Position::Absolute | Position::Fixed | Position::Sticky => true,
    };
    let hoists = child
        .stacking_context
        .as_ref()
        .is_some_and(|sc| !sc.children.is_empty());
    if moves || hoists || child.is_scroll_container() || child.containing_block() != Some(parent.id)
    {
        return EVERYWHERE;
    }
    let layout = child.final_layout();
    let overflow = layout.scrollable_overflow_rect.rect();
    let visual = *child.scrollable_overflow();
    // The overflow of the layout starts at the padding box, or after a scrollbar.
    let (dx, dy) = (
        layout.border.left + layout.scrollbar_size.width,
        layout.border.top + layout.scrollbar_size.height,
    );
    let mut area = kurbo::Rect::new(
        f64::from(overflow.left.min(0.0)),
        f64::from(overflow.top.min(0.0)),
        f64::from((overflow.right + dx).max(layout.size.width)),
        f64::from((overflow.bottom + dy).max(layout.size.height)),
    )
    .union(visual.scale_from_origin(1.0 / scale));
    if let Some(transform) = child.transform().as_deref() {
        // It is in pixels of the device.
        area = transform
            .transform_rect_bbox(area.scale_from_origin(scale))
            .scale_from_origin(1.0 / scale);
    }
    if !area.is_finite() {
        return EVERYWHERE;
    }
    Rect {
        left: layout.location.x + area.x0 as f32,
        top: layout.location.y + area.y0 as f32,
        right: layout.location.x + area.x1 as f32,
        bottom: layout.location.y + area.y1 as f32,
    }
}

impl Node {
    /// The places in `paint_children` of those that can touch `area` (in CSS
    /// pixels from the border box of this node, without its scroll offset), in
    /// order. Children that do not touch it may be among them.
    pub fn paint_children_near(
        &self,
        children: &[NodeId],
        area: Rect<f32>,
        scale: f64,
    ) -> SmallVec<[Range<usize>; 2]> {
        let known = [area.left, area.top, area.right, area.bottom]
            .iter()
            .all(|v| !v.is_nan());
        if children.len() < MIN || !known {
            return SmallVec::from_iter([0..children.len()]);
        }
        let mut index = self.rare.make().paint_index.borrow_mut();
        let tree = self.tree();
        let index = index.get_or_insert_with(|| {
            tree.work.indexed.add(children.len() as u64);
            let area = |run: &[NodeId]| {
                let nodes = run.iter().map(|id| match tree.get(*id) {
                    Some(child) => reach(self, child, scale),
                    None => EVERYWHERE,
                });
                nodes.reduce(union).unwrap_or(EVERYWHERE)
            };
            let runs = children.chunks(RUN).map(area).collect();
            Box::new(PaintIndex { runs })
        });
        let mut near: SmallVec<[Range<usize>; 2]> = SmallVec::new();
        for (n, run) in index.runs.iter().enumerate() {
            let apart = run.left > area.right + ROOM
                || run.right < area.left - ROOM
                || run.top > area.bottom + ROOM
                || run.bottom < area.top - ROOM;
            if apart {
                continue;
            }
            let (start, end) = (n * RUN, ((n + 1) * RUN).min(children.len()));
            match near.last_mut() {
                Some(last) if last.end == start => last.end = end,
                _ => near.push(start..end),
            }
        }
        near
    }

    /// The children are other ones now, or elsewhere.
    pub(crate) fn forget_paint_index(&mut self) {
        if let Some(rare) = self.rare.get() {
            rare.paint_index.replace(None);
        }
    }
}

impl BaseDocument {
    /// A box is elsewhere in the one it is placed in, or reaches further.
    pub(crate) fn forget_place_in_parent(&mut self, id: NodeId) {
        if let Some(parent) = self.nodes[id].containing_block() {
            self.nodes[parent].forget_paint_index();
        }
    }
}
