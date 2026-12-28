//! Krate patch: rounding of what changed.
//!
//! `taffy::round_layout` visits every box of the document after every layout
//! pass, also when the whole layout came out of the caches. How a box and its
//! descendants are rounded depends on nothing but where the box is in the page
//! and the unrounded layouts below it. The layout of a child is written while
//! the layout algorithm of its parent runs, so below a box that is where it was
//! and whose algorithm did not run since the last rounding, nothing changed.
//!
//! With `KRATE_DOC_VERIFY_RESOLVE` the rounding of the whole document follows
//! each of these and must change nothing.

use blitz_traits::node_id::NodeId;
use taffy::{Layout, Point, RoundTree, ScrollableOverflow, TraversePartialTree as _};

use super::LayoutPassState;
use crate::marks::{PLAIN, UNROUNDED};
use crate::{BaseDocument, dom_node_id, taffy_node_id};

/// What the last rounding of a box started from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rounding {
    /// The unrounded position of the parent in the page.
    parent: Point<f32>,
    /// The same of the box, which its children were rounded with. In a box that
    /// sticks to the viewport both are positions in the viewport.
    own: Point<f32>,
    /// Physical width before rounding, used to reflect vertical-rl children.
    #[cfg(feature = "writing-mode")]
    pub(super) width: f32,
    /// The layout algorithm of the box did not run since.
    current: bool,
}

impl Rounding {
    /// It was nowhere, which is another place than any.
    pub(crate) const NEVER: Self = Self {
        parent: Point { x: 0.0, y: 0.0 },
        own: Point {
            x: f32::NAN,
            y: f32::NAN,
        },
        #[cfg(feature = "writing-mode")]
        width: 0.0,
        current: false,
    };

    /// The unrounded place of the parent, as the box was rounded with it.
    pub(crate) fn parent(&self) -> Point<f32> {
        self.parent
    }
}

impl crate::node::Node {
    /// Krate patch: offset of the unsnapped border-box origin. A shared
    /// table border must be centred before rounding its own outer edges.
    pub fn border_box_subpixel_offset(&self) -> Point<f32> {
        let own = self.layout_data().rounding.own;
        if !own.x.is_finite() || !own.y.is_finite() {
            return Point::ZERO;
        }
        Point { x: own.x - round(own.x), y: own.y - round(own.y) }
    }
}

fn round(value: f32) -> f32 {
    (value + 0.5).floor()
}

/// The layout of a box at `at` in the page, rounded as `taffy::round_layout`
/// does it, with the same operations in the same order.
fn rounded(unrounded: &Layout, parent: Point<f32>, at: Point<f32>) -> Layout {
    let mut layout = *unrounded;
    let u = unrounded;
    layout.location.x = round(at.x) - round(parent.x);
    layout.location.y = round(at.y) - round(parent.y);
    layout.size.width = round(at.x + u.size.width) - round(at.x);
    layout.size.height = round(at.y + u.size.height) - round(at.y);
    layout.scrollbar_size.width = round(u.scrollbar_size.width);
    layout.scrollbar_size.height = round(u.scrollbar_size.height);
    layout.border.left = round(at.x + u.border.left) - round(at.x);
    layout.border.right =
        round(at.x + u.size.width) - round(at.x + u.size.width - u.border.right);
    layout.border.top = round(at.y + u.border.top) - round(at.y);
    layout.border.bottom =
        round(at.y + u.size.height) - round(at.y + u.size.height - u.border.bottom);
    layout.padding.left = round(at.x + u.padding.left) - round(at.x);
    layout.padding.right =
        round(at.x + u.size.width) - round(at.x + u.size.width - u.padding.right);
    layout.padding.top = round(at.y + u.padding.top) - round(at.y);
    layout.padding.bottom =
        round(at.y + u.size.height) - round(at.y + u.size.height - u.padding.bottom);

    let rect = u.scrollable_overflow_rect.rect();
    let edge = |offset: f32, edge: f32| {
        let rounded = round(offset + edge) - round(offset);
        if rounded == 0.0 { rounded.copysign(edge) } else { rounded }
    };
    layout.scrollable_overflow_rect = ScrollableOverflow::new(
        taffy::Rect {
            left: edge(at.x, rect.left),
            right: edge(at.x, rect.right),
            top: edge(at.y, rect.top),
            bottom: edge(at.y, rect.bottom),
        },
        u.scrollable_overflow_rect.is_reversed(),
    );
    layout
}

impl BaseDocument {
    /// The layout algorithm of the box runs, or what it wrote is of boxes
    /// further down: the boxes below have to be rounded again.
    pub(crate) fn mark_unrounded(&mut self, id: NodeId) {
        self.nodes[id].layout_data_mut().rounding.current = false;
        self.nodes.marks.set(id, UNROUNDED);
    }

    /// Rounds a box that moved in its parent, and what is below it.
    pub(crate) fn round_moved_box(&mut self, id: NodeId) {
        let parent = self.nodes[id].layout_data().rounding.parent;
        LayoutPassState::new(self).round_box(id, parent, true);
        self.verify_rounding();
    }

    /// It or a box around it is sticky.
    fn is_in_sticky(&self, id: NodeId) -> bool {
        let up = |id: &NodeId| self.nodes[*id].parent;
        std::iter::successors(Some(id), up).any(|id| {
            let element = self.nodes[id].element_data();
            element.is_some_and(|el| el.sticky.get().is_some())
        })
    }

    fn verify_rounding(&mut self) {
        if !crate::resolve::verifying() {
            return;
        }
        let all = |doc: &Self| -> Vec<(NodeId, Layout)> {
            let boxes = doc.nodes.iter().filter(|(_, n)| n.try_layout_data().is_some());
            boxes.map(|(id, n)| (id, *n.final_layout())).collect()
        };
        let before = all(self);
        let root = taffy_node_id(self.root_element().id);
        taffy::round_layout(&mut LayoutPassState::new(self), root);
        // By node: rounding gives a box that was never laid out a layout of
        // zeros, which is one more than there were.
        let after: Vec<(NodeId, Layout)> = before
            .iter()
            .map(|(id, _)| (*id, *self.nodes[*id].final_layout()))
            .collect();
        // Sticky boxes are not left where rounding puts them.
        for (id, layout) in &before {
            *self.nodes[*id].final_layout_mut() = *layout;
        }
        for ((id, a), (_, b)) in before.iter().zip(&after) {
            if self.is_in_sticky(*id) {
                continue;
            }
            assert!(
                a == b,
                "KRATE_DOC_VERIFY_RESOLVE: rounding left out {id:?} {}:\n  {a:?}\n  {b:?}",
                self.nodes[*id].node_debug_str()
            );
        }
    }
}

impl LayoutPassState<'_> {
    /// `taffy::round_layout` for the boxes whose rounding can have changed.
    pub(crate) fn round_changed_layout(&mut self, root: taffy::NodeId) {
        self.round_box(dom_node_id(root), Point::ZERO, false);
        self.doc.verify_rounding();
    }

    /// `is_sticky`: the box moved with a scroll offset, which nothing that is
    /// kept until the next layout depends on.
    fn round_box(&mut self, id: NodeId, parent: Point<f32>, is_sticky: bool) {
        let unrounded = self.get_unrounded_layout(taffy_node_id(id));
        #[cfg(feature = "writing-mode")]
        let mode = self.layout_wm_of(id);
        let node = &mut self.doc.nodes[id];
        let sticky = node.element_data().and_then(|el| el.sticky.get());
        let mut at = Point {
            x: parent.x + unrounded.location.x,
            y: parent.y + unrounded.location.y,
        };
        let top = round(at.y) - round(parent.y);
        if let Some(y) = sticky.and_then(|sticky| sticky.view_y(unrounded.location)) {
            at.y = y;
        }
        let mut layout = rounded(&unrounded, parent, at);
        layout.location.y = top;
        let data = node.layout_data_mut();
        let changed = data.final_layout != layout;
        data.final_layout = layout;
        let last = data.rounding;
        #[cfg(feature = "writing-mode")]
        let axes_changed = {
            let changed = data.writing_mode != mode
                || (mode.is_vertical_rl() && last.width != unrounded.size.width);
            data.writing_mode = mode;
            changed
        };
        #[cfg(not(feature = "writing-mode"))]
        let axes_changed = false;
        data.rounding = Rounding {
            parent,
            own: at,
            #[cfg(feature = "writing-mode")]
            width: unrounded.size.width,
            current: true,
        };
        // Krate patch: the ordinary (horizontal) rounding pass must also
        // preserve the fractional origin of text, as writing_mode.rs does.
        let offset = Point {
            x: at.x + unrounded.border.left + unrounded.padding.left
                - (round(at.x) + layout.border.left + layout.padding.left),
            y: at.y + unrounded.border.top + unrounded.padding.top
                - (round(at.y) + layout.border.top + layout.padding.top),
        };
        if let Some(element) = node.element_data_mut() {
            if let Some(inline) = element.inline_layout_data.as_mut() {
                inline.content_box_subpixel_offset = offset;
            }
            if let Some(marker) = element.list_item_data.as_mut() {
                marker.content_box_subpixel_offset = offset;
            }
            if let Some(editor) = element.text_input_data_mut() {
                editor.content_box_subpixel_offset = offset;
            }
        }
        // usvg resolves percentage coordinates at parse time. Without a
        // viewBox they depend on the CSS content box, known only after layout.
        #[cfg(feature = "svg")]
        if let Some(crate::node::ImageData::Svg(svg)) = node.element_data().and_then(|e| e.image_data()) {
            let size = (layout.content_box_width(), layout.content_box_height());
            if svg.needs_viewport(size) {
                let source = node.svg_source_at(Some(size));
                let images = Some((&self.doc.url, &self.doc.image_cache));
                if let Ok(image) = crate::util::parse_svg(source.as_bytes(), images)
                    && let Some(crate::node::ImageData::Svg(svg)) =
                        node.element_data_mut().and_then(|e| e.image_data_mut())
                {
                    svg.set_viewport(size, image);
                }
            }
        }
        self.doc.nodes.work.rounded.add(1);
        if changed && !is_sticky {
            self.doc.forget_place_in_parent(id);
        }
        self.doc.nodes.marks.unset(id, UNROUNDED);
        self.doc.clamp_node_scroll_offset(id);
        if !axes_changed && last.current && last.own == at {
            return;
        }

        // Where the box is no longer where it was, everything in it moved.
        let moved = axes_changed || last.own != at;
        let tree_id = taffy_node_id(id);
        for index in 0..self.child_count(tree_id) {
            let child = self.get_child_id(tree_id, index);
            let mark = self.doc.nodes.marks.of(dom_node_id(child));
            if !moved && mark & (PLAIN | UNROUNDED) == PLAIN {
                continue;
            }
            if !self.is_out_of_flow(child) {
                self.round_box(dom_node_id(child), at, false);
            }
        }
        for index in 0..self.hoisted_child_count(tree_id) {
            let child = self.get_hoisted_child_id(tree_id, index);
            self.round_box(dom_node_id(child), at, false);
        }
    }
}
