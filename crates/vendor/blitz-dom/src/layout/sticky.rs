//! Krate patch: `position: sticky`.
//!
//! Layout places a sticky box where it would be as `position: relative` with
//! no offset. This pass then moves it by what its scroll container's scroll
//! offset requires: each side with a non-auto inset keeps that distance from
//! the edge of the scrollport, as long as the box stays inside its containing
//! block (css-position-3 section 3.4). The offset is added to the location of
//! the box, so painting, hit testing and geometry queries see it, and the
//! content of the box moves with it.
//!
//! It runs after every layout and after every change of a scroll offset.
//! Upstream parses `sticky` and lays the box out, but never offsets it.

use blitz_traits::node_id::NodeId;
use style::computed_values::position::T as Position;
use stylo_taffy::CopyStyleGetters as _;
use taffy::{CoreStyle as _, MaybeResolve as _};

use crate::{BaseDocument, Node};
use crate::layout::resolve_calc_value;

/// What the pass did to a sticky box last time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickyState {
    /// The unrounded location it left the box at. If the box is elsewhere,
    /// layout has placed it again and nothing is applied to it.
    location: taffy::Point<f32>,
    /// The offset that is part of `location`.
    applied: taffy::Point<f32>,
    /// It keeps its place in the viewport while the viewport scrolls up and
    /// down a little.
    pub(crate) stuck: bool,
    /// Where it is in the viewport then. The page scrolls by pixels of the
    /// device, and what is rounded from here is the same at each of them.
    view_y: f32,
}

impl StickyState {
    /// The place in the viewport of a box that sticks to it and that layout
    /// left at `location`.
    pub(crate) fn view_y(&self, location: taffy::Point<f32>) -> Option<f32> {
        (self.stuck && self.location == location).then_some(self.view_y)
    }
}

fn is_sticky(node: &Node) -> bool {
    node.primary_styles()
        .is_some_and(|style| style.clone_position() == Position::Sticky)
}

impl BaseDocument {
    /// Moves every sticky box to where the current scroll offsets put it.
    pub(crate) fn update_sticky_positions(&mut self) {
        for id in self.sticky_boxes() {
            if self.update_sticky_position(id) {
                self.round_moved_box(id);
            }
            self.snap_sticky_box(id);
        }
    }

    /// Layout rounds to CSS pixels and the viewport scrolls by those of the
    /// device: a box that sticks to it would step to and fro between them.
    fn snap_sticky_box(&mut self, id: NodeId) {
        let node = &self.nodes[id];
        let sticky = node.element_data().and_then(|el| el.sticky.get());
        let location = node.unrounded_layout().location;
        let Some(view_y) = sticky.and_then(|sticky| sticky.view_y(location)) else {
            return;
        };
        let scale = self.viewport.scale();
        let scroll = (self.viewport_scroll().y * f64::from(scale)).round() as f32;
        let data = self.nodes[id].layout_data_mut();
        let snapped = (scroll + (view_y * scale).round()) / scale;
        data.final_layout.location.y = snapped - (data.rounding.parent().y + 0.5).floor();
    }

    /// The sticky boxes of the document, outer ones first: an inner one is
    /// measured where its ancestors now are.
    pub(crate) fn sticky_boxes(&self) -> Vec<NodeId> {
        let mut styled = self.nodes.sticky.lock().unwrap();
        self.nodes.work.sticky.add(styled.len() as u64);
        styled.sort_unstable();
        styled.dedup();
        // A node that is sticky again later is styled again before.
        styled.retain(|id| self.nodes.get(*id).is_some_and(is_sticky));
        let depth = |id: NodeId| {
            let parent = |id: &NodeId| self.nodes[*id].parent;
            std::iter::successors(Some(id), parent).count()
        };
        let in_document = |id: &NodeId| self.nodes[*id].flags.is_in_document();
        let mut boxes: Vec<NodeId> = styled.iter().copied().filter(in_document).collect();
        boxes.sort_by_cached_key(|id| depth(*id));
        if crate::resolve::verifying() {
            let all = self.nodes.iter().filter(|(_, n)| n.flags.is_in_document() && is_sticky(n));
            let missing = all.map(|(id, _)| id).find(|id| !boxes.contains(id));
            assert_eq!(missing, None, "KRATE_DOC_VERIFY_RESOLVE: a sticky box is not known");
        }
        boxes
    }

    /// Returns whether the box moved. Its place is not rounded yet then.
    fn update_sticky_position(&mut self, id: NodeId) -> bool {
        // Take back what was applied, unless layout has placed the box anew.
        let (previous, location) = {
            let node = &self.nodes[id];
            let state = node.element_data().and_then(|el| el.sticky.get());
            (state, node.unrounded_layout().location)
        };
        let applied = match previous {
            Some(state) if state.location == location => state.applied,
            _ => taffy::Point::ZERO,
        };
        let static_location = taffy::Point {
            x: location.x - applied.x,
            y: location.y - applied.y,
        };

        let node = &self.nodes[id];
        let layout = *node.unrounded_layout();
        let Some(parent_id) = node.containing_block() else {
            return false;
        };

        // The position of the box in its scroll container, measured from the
        // container's border box and without any scrolling; or in the page
        // when the viewport is the scroll container.
        let mut position = static_location;
        let mut parent_position = taffy::Point::ZERO;
        let mut scroller = None;
        let mut current = Some(parent_id);
        let mut at_parent = true;
        // Krate patch: inside a viewport-fixed box the viewport's scroll
        // does not move the sticky box, so it never has to stick.
        let mut in_fixed = false;
        while let Some(ancestor_id) = current {
            let ancestor = &self.nodes[ancestor_id];
            in_fixed |= ancestor.is_viewport_fixed();
            if ancestor.is_scroll_container() && !self.is_viewport_scroller(ancestor_id) {
                scroller = Some(ancestor_id);
                break;
            }
            let ancestor_location = ancestor.unrounded_layout().location;
            position.x += ancestor_location.x;
            position.y += ancestor_location.y;
            if !at_parent {
                parent_position.x += ancestor_location.x;
                parent_position.y += ancestor_location.y;
            } else {
                parent_position = ancestor_location;
            }
            at_parent = false;
            current = ancestor.containing_block();
        }
        if scroller == Some(parent_id) {
            parent_position = taffy::Point::ZERO;
        }

        // The scrollport: the padding box of the scroll container, or the viewport.
        let (port_start, port_size, scroll) = match scroller {
            Some(scroller_id) => {
                let s = &self.nodes[scroller_id];
                let l = s.unrounded_layout();
                (
                    taffy::Point {
                        x: l.border.left,
                        y: l.border.top,
                    },
                    taffy::Size {
                        width: l.size.width
                            - l.border.left
                            - l.border.right
                            - l.scrollbar_size.width,
                        height: l.size.height
                            - l.border.top
                            - l.border.bottom
                            - l.scrollbar_size.height,
                    },
                    *s.scroll_offset(),
                )
            }
            None => {
                let (width, height) = self.viewport_client_size();
                (
                    taffy::Point::ZERO,
                    taffy::Size {
                        width: width as f32,
                        height: height as f32,
                    },
                    if in_fixed {
                        crate::Point::ZERO
                    } else {
                        self.viewport_scroll()
                    },
                )
            }
        };
        let scroll = taffy::Point {
            x: scroll.x as f32,
            y: scroll.y as f32,
        };

        let inset = node.layout_style().inset();
        let resolve = |value: taffy::LengthPercentageAuto, basis: f32| {
            value.maybe_resolve(Some(basis), resolve_calc_value)
        };
        let (top, bottom) = (
            resolve(inset.top, port_size.height),
            resolve(inset.bottom, port_size.height),
        );
        let (left, right) = (
            resolve(inset.left, port_size.width),
            resolve(inset.right, port_size.width),
        );

        // The room the box has in its containing block (its content box).
        let parent = &self.nodes[parent_id];
        let parent_layout = parent.unrounded_layout();
        let content_start = taffy::Point {
            x: parent_position.x + parent_layout.border.left + parent_layout.padding.left,
            y: parent_position.y + parent_layout.border.top + parent_layout.padding.top,
        };
        let mut content_end = taffy::Point {
            x: parent_position.x + parent_layout.size.width
                - parent_layout.border.right
                - parent_layout.padding.right,
            y: parent_position.y + parent_layout.size.height
                - parent_layout.border.bottom
                - parent_layout.padding.bottom,
        };
        // A scroll container's content box is as large as what it scrolls.
        if parent.is_scroll_container() {
            content_end.x = content_end.x.max(
                parent_position.x + parent_layout.border.left + parent.scroll_width()
                    - parent_layout.padding.right,
            );
            content_end.y = content_end.y.max(
                parent_position.y + parent_layout.border.top + parent.scroll_height()
                    - parent_layout.padding.bottom,
            );
        }

        // One axis: `start` and `end` are the box's edges where it scrolls to.
        let axis = |start: f32,
                    size: f32,
                    margin_start: f32,
                    margin_end: f32,
                    near: Option<f32>,
                    far: Option<f32>,
                    port_start: f32,
                    port_size: f32,
                    scroll: f32,
                    room_start: f32,
                    room_end: f32| {
            let mut offset = 0.0f32;
            if let Some(far) = far {
                // Not past the far edge of the scrollport less the inset
                let limit = port_start + port_size - far + scroll;
                offset = offset.min(limit - (start + size));
            }
            if let Some(near) = near {
                // Not before the near edge plus the inset (which wins)
                let limit = port_start + near + scroll;
                offset = offset.max(limit - start);
            }
            // Inside the containing block
            let max = (room_end - (start + size + margin_end)).max(0.0);
            let min = (room_start - (start - margin_start)).min(0.0);
            (offset.clamp(min, max), offset != 0.0 && min < offset && offset < max)
        };
        let (offset_x, _) = axis(
                position.x,
                layout.size.width,
                layout.margin.left,
                layout.margin.right,
                left,
                right,
                port_start.x,
                port_size.width,
                scroll.x,
                content_start.x,
                content_end.x,
        );
        let (offset_y, sticks) = axis(
                position.y,
                layout.size.height,
                layout.margin.top,
                layout.margin.bottom,
                top,
                bottom,
                port_start.y,
                port_size.height,
                scroll.y,
                content_start.y,
                content_end.y,
        );
        let offset = taffy::Point {
            x: offset_x,
            y: offset_y,
        };
        let stuck = sticks && scroller.is_none() && !in_fixed;

        let new_location = taffy::Point {
            x: static_location.x + offset.x,
            y: static_location.y + offset.y,
        };
        let node = &mut self.nodes[id];
        // Less than a pixel of any device, and more than the sums above lose.
        let view_y = position.y + offset.y - scroll.y;
        let view_y = (view_y * 64.0).round() / 64.0;
        let changed = previous.is_none_or(|was| was.stuck != stuck || stuck && was.view_y != view_y);
        let moved = new_location != location || changed && (stuck || previous.is_some());
        node.unrounded_layout_mut().location = new_location;
        if let Some(element) = node.element_data() {
            element.sticky.set(Some(StickyState {
                location: new_location,
                applied: offset,
                stuck,
                view_y,
            }));
        }
        moved
    }

    /// Whether scrolling this node scrolls the viewport (the root element).
    fn is_viewport_scroller(&self, id: NodeId) -> bool {
        self.try_root_element().is_some_and(|root| root.id == id)
    }
}
