//! Krate patch: what few nodes have, so that the others take no room for it.

use std::cell::{Cell, OnceCell, RefCell};

use blitz_traits::node_id::NodeId;
use thin_vec::ThinVec;

use super::Node;
use crate::layout::{paint_index::PaintIndex, paint_tree::HoistedPaintChild};
use crate::scrollbars::BarState;

#[derive(Default)]
pub struct Rare {
    /// Out-of-flow (absolutely/fixed positioned) boxes for which this node is the
    /// containing block. Recorded by Taffy's out-of-flow positioning pass. The
    /// `Layout.location` of these boxes is relative to this node's border box.
    pub hoisted_children: RefCell<ThinVec<NodeId>>,
    /// See `Node::oof_containing_block`.
    oof_containing_block: Cell<Option<NodeId>>,
    /// See `crate::scrollbars`.
    scrollbar_state: Cell<BarState>,
    /// See `Node::paint_children_near`.
    pub(crate) paint_index: RefCell<Option<Box<PaintIndex>>>,
    /// The hoisted entries this node's subtree pushed into the enclosing
    /// stacking context on its last (non-skipped) paint-tree build. Replayed
    /// when the subtree is skipped as clean. Empty for stacking-context roots.
    pub sc_contribution_cache: RefCell<ThinVec<HoistedPaintChild>>,
}

#[derive(Default)]
pub struct RareCell(OnceCell<Box<Rare>>);

impl RareCell {
    #[inline]
    pub fn get(&self) -> Option<&Rare> {
        self.0.get().map(|rare| &**rare)
    }

    pub fn make(&self) -> &Rare {
        self.0.get_or_init(Default::default)
    }
}

impl Node {
    /// For an out-of-flow box that was hoisted by Taffy's out-of-flow positioning
    /// pass, the node whose `hoisted_children` list contains it (its containing
    /// block). The box's `Layout.location` is relative to this node rather than
    /// to its `layout_parent`. `None` for in-flow boxes.
    #[inline]
    pub fn oof_containing_block(&self) -> Option<NodeId> {
        self.rare.get()?.oof_containing_block.get()
    }

    pub(crate) fn set_oof_containing_block(&self, block: Option<NodeId>) {
        if self.oof_containing_block() != block {
            self.rare.make().oof_containing_block.set(block);
        }
    }

    #[inline]
    pub(crate) fn scrollbar_state(&self) -> BarState {
        let rare = self.rare.get();
        rare.map_or_else(BarState::default, |rare| rare.scrollbar_state.get())
    }

    pub(crate) fn set_scrollbar_state(&self, state: BarState) {
        if self.scrollbar_state() != state {
            self.rare.make().scrollbar_state.set(state);
        }
    }

    pub(crate) fn hoisted_child_count(&self) -> usize {
        let rare = self.rare.get();
        rare.map_or(0, |rare| rare.hoisted_children.borrow().len())
    }

    /// Takes what the last paint-tree build hoisted out of this node.
    pub(crate) fn take_contribution(&self) -> ThinVec<HoistedPaintChild> {
        let rare = self.rare.get();
        rare.map_or_else(ThinVec::new, |rare| rare.sc_contribution_cache.take())
    }

    pub(crate) fn set_contribution(&self, entries: ThinVec<HoistedPaintChild>) {
        if !entries.is_empty() || self.rare.get().is_some() {
            self.rare.make().sc_contribution_cache.replace(entries);
        }
    }
}
