//! Krate patch: what the passes of a resolve have to know of a node to leave it
//! out, two bytes for each node, side by side.
//!
//! A node, its element data, its styles and its layout are four places in memory.
//! Looking at the ten thousand children of a list to find the one that changed was
//! most of the cost of changing it, in every pass anew. The marks of them are twenty
//! kilobytes.

use std::sync::atomic::{AtomicU16, Ordering};

use blitz_traits::node_id::NodeId;

/// The node or something below it may have a restyle hint, a snapshot or damage.
/// Without this mark it has none, and it has styles if it is an element.
/// Anonymous boxes always have it.
pub(crate) const TOUCHED: u16 = 1;
/// An element with a block-level box in the flow that is where the flow puts it and no
/// part of a table. Follows its style.
pub(crate) const PLAIN: u16 = 1 << 1;
/// The layout of the box was forgotten since `layout::block_runs` noted it.
pub(crate) const RELAYOUT: u16 = 1 << 2;
/// The box has another unrounded layout than when it was rounded, or its layout
/// algorithm ran.
pub(crate) const UNROUNDED: u16 = 1 << 3;
/// A plain child of a block container that paints its contents itself, in tree
/// order.
pub(crate) const PAINTS_IN_ORDER: u16 = 1 << 4;
/// Nothing of the contents reaches out of the box, which has no transform.
pub(crate) const INSIDE: u16 = 1 << 5;
/// The element has a list marker.
pub(crate) const MARKER: u16 = 1 << 6;
/// An element that is a list item.
pub(crate) const LIST_ITEM: u16 = 1 << 7;
/// The list marker depends on the items before.
pub(crate) const NUMBERED: u16 = 1 << 8;
/// The node is a comment. The runtime of Krate has one before every row of a list.
pub(crate) const COMMENT: u16 = 1 << 9;

/// Floats came out of the box into the block formatting context it is in.
pub(crate) const FLOATS_OUT: u16 = 1 << 10;

/// The box, or one in it, can reach above its own top, by a negative margin.
pub(crate) const LIFTS: u16 = 1 << 11;

const NEW: u16 = TOUCHED | RELAYOUT | UNROUNDED;

#[derive(Default)]
pub(crate) struct Marks(Vec<AtomicU16>);

/// The slot of a node, which is what a [`NodeId`] has in its lower half.
fn slot(id: NodeId) -> usize {
    id.as_u64() as u32 as usize
}

impl Marks {
    /// A node came into a slot.
    pub(crate) fn begin(&mut self, id: NodeId, is_comment: bool) {
        let slot = slot(id);
        if slot >= self.0.len() {
            self.0.resize_with(slot + 1, || AtomicU16::new(NEW));
        }
        *self.0[slot].get_mut() = if is_comment { NEW | COMMENT } else { NEW };
    }

    pub(crate) fn of(&self, id: NodeId) -> u16 {
        self.0.get(slot(id)).map_or(NEW, |mark| mark.load(Ordering::Relaxed))
    }

    pub(crate) fn set(&self, id: NodeId, bits: u16) {
        if let Some(mark) = self.0.get(slot(id)) {
            if mark.load(Ordering::Relaxed) & bits != bits {
                mark.fetch_or(bits, Ordering::Relaxed);
            }
        }
    }

    pub(crate) fn unset(&self, id: NodeId, bits: u16) {
        if let Some(mark) = self.0.get(slot(id)) {
            if mark.load(Ordering::Relaxed) & bits != 0 {
                mark.fetch_and(!bits, Ordering::Relaxed);
            }
        }
    }

    pub(crate) fn put(&self, id: NodeId, bits: u16, on: bool) {
        if on {
            self.set(id, bits);
        } else {
            self.unset(id, bits);
        }
    }

    /// Whether nothing in the subtree of the node waits for a resolve.
    pub(crate) fn is_clean(&self, id: NodeId) -> bool {
        self.of(id) & TOUCHED == 0
    }
}
