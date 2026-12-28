use crate::Document;
use crate::layout::paint_tree::StackingContext;
use bitflags::bitflags;
use blitz_traits::events::{
    BlitzPointerEvent, BlitzPointerId, DomEventData, HitResult, PointerCoords,
};
use blitz_traits::node_id::NodeId;
use blitz_traits::shell::ShellProvider;
use euclid::{Point2D, Rect, Size2D};
use keyboard_types::Modifiers;
use crate::PlaneTransform;
use kurbo::Rect as KurboRect;
use markup5ever::{LocalName, local_name, ns};
use parley::{BreakReason, Cluster, ClusterSide};
use std::cell::{Cell, RefCell};
use std::fmt::Write;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use style::computed_values::flex_direction::T as FlexDirection;
use style::computed_values::isolation::T as Isolation;
use style::computed_values::overflow_x::T as Overflow;
use style::computed_values::white_space_collapse::T as WhiteSpaceCollapse;
use style::dom::OpaqueNode;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::ComputedValues;
use style::properties::generated::longhands::position::computed_value::T as Position;
use style::selector_parser::RestyleDamage;
use style::servo_arc::Arc as ServoArc;
use style::shared_lock::SharedRwLock;
use style::stylesheets::UrlExtraData;
use style::values::computed::CSSPixelLength;
use style::values::computed::Display as StyloDisplay;
use style::values::computed::Rotate;
use style::values::generics::transform::{Scale, Translate};
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use style_dom::ElementState;
use style_traits::values::ToCss;
use stylo_taffy::CopyStyleGetters;
use stylo_taffy::WritingModeExt;
use crate::layout::cache::Cache;
use taffy::prelude::Layout;
use thin_vec::ThinVec;

use super::stylo_data::{ComputedStyleRef, StyloData};
use super::{Attribute, DocumentData, ElementData, LayoutData, SelectorFlags};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayOuter {
    Block,
    Inline,
    None,
}

bitflags! {
    #[derive(Clone, Copy, PartialEq)]
    pub struct NodeFlags: u32 {
        /// Whether the node is the root node of an Inline Formatting Context
        const IS_INLINE_ROOT = 0b00000001;
        /// Whether the node is the root node of an Table formatting context
        const IS_TABLE_ROOT = 0b00000010;
        /// Whether the node is "in the document" (~= has a parent and isn't a template node)
        const IS_IN_DOCUMENT = 0b00000100;
        /// Whether the node is an inline box whose in-flow content is block-level only
        const IS_INLINE_WITH_ONLY_BLOCK_CHILDREN = 0b00001000;
        /// The preceding transform pass projected this node's children.
        const HAD_PERSPECTIVE = 0b00010000;
    }
}

impl NodeFlags {
    #[inline(always)]
    pub fn is_inline_root(&self) -> bool {
        self.contains(Self::IS_INLINE_ROOT)
    }

    #[inline(always)]
    pub fn is_table_root(&self) -> bool {
        self.contains(Self::IS_TABLE_ROOT)
    }

    #[inline(always)]
    pub fn is_in_document(&self) -> bool {
        self.contains(Self::IS_IN_DOCUMENT)
    }

    #[inline(always)]
    pub fn reset_construction_flags(&mut self) {
        self.remove(Self::IS_INLINE_ROOT);
        self.remove(Self::IS_TABLE_ROOT);
        self.remove(Self::IS_INLINE_WITH_ONLY_BLOCK_CHILDREN);
    }
}

pub struct Node {
    // The actual tree we belong to. This is unsafe!!
    tree: *mut crate::NodeTree,

    /// Our Id
    pub id: NodeId,
    /// Our parent's ID
    pub parent: Option<NodeId>,
    // What are our children?
    pub children: ThinVec<NodeId>,
    /// Our parent in the layout hierachy: a separate list that includes anonymous collections of inline elements
    pub layout_parent: Cell<Option<NodeId>>,
    /// A separate child list that includes anonymous collections of inline elements
    pub layout_children: RefCell<Option<ThinVec<NodeId>>>,
    /// Krate patch: what few nodes have.
    pub rare: super::rare::RareCell,
    /// Anonymous block boxes created for this node during layout construction.
    ///
    /// Anonymous blocks live only in the slab (they are not part of the DOM
    /// `children` list), so we track the ones we own here to be able to
    /// deallocate them when this node is reconstructed.
    pub anonymous_blocks: ThinVec<NodeId>,
    /// The same as layout_children, but sorted by z-index
    pub paint_children: RefCell<Option<ThinVec<NodeId>>>,
    pub stacking_context: Option<Box<StackingContext>>,

    // Flags
    pub flags: NodeFlags,
    /// Whether the node's box is out of flow (absolutely positioned and not `display: none`).
    /// Written by the style traversal from the node's new primary style, so that layout
    /// passes can test it without reading styles.
    pub out_of_flow: AtomicBool,
    /// Krate patch: where the node was last found among its siblings.
    place: AtomicU32,

    /// Node type (Element, TextNode, etc) specific data.
    ///
    /// For element nodes this holds the [`ElementData`], which stores most of
    /// the per-node style/layout state. For the document node it holds the
    /// [`DocumentData`]. Access the moved fields through the forwarding methods
    /// on [`Node`] (e.g. [`Node::primary_styles`], [`Node::final_layout`]).
    pub data: NodeData,
}

unsafe impl Send for Node {}
unsafe impl Sync for Node {}

/// Generates forwarding accessors for fields that live on both [`ElementData`]
/// (element / anonymous block nodes) and [`DocumentData`] (the document node).
macro_rules! universal_accessors {
    ($($(#[$meta:meta])* $field:ident / $field_mut:ident : $ty:ty),* $(,)?) => {
        impl Node {
            $(
                $(#[$meta])*
                #[inline]
                pub fn $field(&self) -> &$ty {
                    match &self.data {
                        NodeData::Element(data) | NodeData::AnonymousBlock(data) => &data.$field,
                        NodeData::Document(data) => &data.$field,
                        _ => panic!(concat!("`", stringify!($field), "` is not available on this node kind")),
                    }
                }

                $(#[$meta])*
                #[inline]
                pub fn $field_mut(&mut self) -> &mut $ty {
                    match &mut self.data {
                        NodeData::Element(data) | NodeData::AnonymousBlock(data) => &mut data.$field,
                        NodeData::Document(data) => &mut data.$field,
                        _ => panic!(concat!("`", stringify!($field), "` is not available on this node kind")),
                    }
                }
            )*
        }
    };
}

universal_accessors! {
    stylo_element_data / stylo_element_data_mut: StyloData,
    transform / transform_mut: Option<Box<PlaneTransform>>,
    display_constructed_as / display_constructed_as_mut: StyloDisplay,
    // The document node is styled/snapshotted like an element, so it also
    // carries these:
    element_state / element_state_mut: ElementState,
    snapshot_handled / snapshot_handled_mut: AtomicBool,
    // `apply_selector_flags` deposits `for_parent()` flags on the parent node,
    // and the parent of the root <html> element is the document -- so the
    // document has to be able to hold selector flags too.
    selector_flags / selector_flags_mut: SelectorFlags,
}

impl Node {
    /// This node's layout output state, or a shared default if layout has
    /// never written to this node.
    ///
    /// Panics for node kinds which do not participate in layout (text and
    /// comment nodes).
    #[inline]
    pub fn layout_data(&self) -> &LayoutData {
        match &self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => data.layout_data(),
            NodeData::Document(data) => data.layout_data(),
            _ => panic!("`layout_data` is not available on this node kind"),
        }
    }

    /// Mutable access to this node's layout output state, allocating it if it
    /// does not yet exist.
    ///
    /// Panics for node kinds which do not participate in layout (text and
    /// comment nodes).
    #[inline]
    pub fn layout_data_mut(&mut self) -> &mut LayoutData {
        match &mut self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => data.layout_data_mut(),
            NodeData::Document(data) => data.layout_data_mut(),
            _ => panic!("`layout_data` is not available on this node kind"),
        }
    }

    /// This node's layout output state, if it has been allocated. Returns
    /// `None` for node kinds which do not participate in layout.
    #[inline]
    pub fn try_layout_data(&self) -> Option<&LayoutData> {
        match &self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => data.layout_data.as_deref(),
            NodeData::Document(data) => data.layout_data.as_deref(),
            _ => None,
        }
    }

    /// Mutable access to this node's layout output state, if it has been
    /// allocated. Never allocates. Returns `None` for node kinds which do not
    /// participate in layout.
    #[inline]
    pub fn try_layout_data_mut(&mut self) -> Option<&mut LayoutData> {
        match &mut self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => {
                data.layout_data.as_deref_mut()
            }
            NodeData::Document(data) => data.layout_data.as_deref_mut(),
            _ => None,
        }
    }

    /// Krate patch: see `marks::TOUCHED`.
    #[inline]
    pub(crate) fn touch(&self) {
        self.tree().marks.set(self.id, crate::marks::TOUCHED);
    }

    /// Clear this node's taffy layout cache without allocating `LayoutData`
    /// for nodes that have never been laid out.
    #[inline]
    pub fn clear_layout_cache(&mut self) {
        self.tree().marks.set(self.id, crate::marks::RELAYOUT);
        if let Some(layout_data) = self.try_layout_data_mut() {
            layout_data.cache.clear();
        }
    }

    /// Clear this node's taffy layout cache and any cached inline
    /// `content_widths`, forcing a full relayout of it on the next pass.
    pub fn invalidate_layout_cache(&mut self) {
        self.clear_layout_cache();
        if let Some(inline_layout) = self
            .data
            .downcast_element_mut()
            .and_then(|el| el.inline_layout_data.as_mut())
        {
            inline_layout.content_widths = None;
        }
    }

    #[inline]
    pub fn cache(&self) -> &Cache {
        &self.layout_data().cache
    }

    #[inline]
    pub fn cache_mut(&mut self) -> &mut Cache {
        &mut self.layout_data_mut().cache
    }

    #[inline]
    pub fn unrounded_layout(&self) -> &Layout {
        &self.layout_data().unrounded_layout
    }

    #[inline]
    pub fn unrounded_layout_mut(&mut self) -> &mut Layout {
        &mut self.layout_data_mut().unrounded_layout
    }

    #[inline]
    pub fn final_layout(&self) -> &Layout {
        &self.layout_data().final_layout
    }

    #[inline]
    pub fn final_layout_mut(&mut self) -> &mut Layout {
        &mut self.layout_data_mut().final_layout
    }

    #[inline]
    pub fn scroll_offset(&self) -> &crate::Point<f64> {
        &self.layout_data().scroll_offset
    }

    #[inline]
    pub fn scroll_offset_mut(&mut self) -> &mut crate::Point<f64> {
        &mut self.layout_data_mut().scroll_offset
    }

    #[inline]
    pub fn scrollable_overflow(&self) -> &KurboRect {
        &self.layout_data().scrollable_overflow
    }

    #[inline]
    pub fn scrollable_overflow_mut(&mut self) -> &mut KurboRect {
        &mut self.layout_data_mut().scrollable_overflow
    }

    /// Style data from stylo, if this node kind carries it (element or document
    /// nodes). Returns `None` for text/comment nodes.
    #[inline]
    pub fn try_stylo_element_data(&self) -> Option<&StyloData> {
        match &self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => {
                Some(&data.stylo_element_data)
            }
            NodeData::Document(data) => Some(&data.stylo_element_data),
            _ => None,
        }
    }

    #[inline]
    pub fn try_stylo_element_data_mut(&mut self) -> Option<&mut StyloData> {
        self.touch();
        match &mut self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => {
                Some(&mut data.stylo_element_data)
            }
            NodeData::Document(data) => Some(&mut data.stylo_element_data),
            _ => None,
        }
    }

    /// The `dirty_descendants` flag, if this node kind carries it (element or
    /// document nodes). Returns `None` for text/comment nodes.
    #[inline]
    pub(crate) fn dirty_descendants_flag(&self) -> Option<&AtomicBool> {
        match &self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => {
                Some(&data.dirty_descendants)
            }
            NodeData::Document(data) => Some(&data.dirty_descendants),
            _ => None,
        }
    }

    /// The `damaged_descendants` flag, if this node kind carries it (element or
    /// document nodes). Returns `None` for text/comment nodes.
    #[inline]
    fn damaged_descendants_flag(&self) -> Option<&AtomicBool> {
        match &self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => {
                Some(&data.damaged_descendants)
            }
            NodeData::Document(data) => Some(&data.damaged_descendants),
            _ => None,
        }
    }

    /// The document's shared style lock. Only available on element and
    /// document nodes.
    #[inline]
    pub fn guard(&self) -> &SharedRwLock {
        let guard = match &self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => data.guard.as_ref(),
            NodeData::Document(data) => data.guard.as_ref(),
            _ => None,
        };
        guard.expect("`guard` is not available on this node kind")
    }

    #[inline]
    pub fn has_snapshot(&self) -> bool {
        match &self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => data.has_snapshot,
            NodeData::Document(data) => data.has_snapshot,
            _ => false,
        }
    }

    #[inline]
    pub fn set_has_snapshot(&mut self, value: bool) {
        self.touch();
        match &mut self.data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => data.has_snapshot = value,
            NodeData::Document(data) => data.has_snapshot = value,
            _ => {}
        }
    }

    #[inline]
    pub fn before(&self) -> Option<NodeId> {
        self.element_data().and_then(|data| data.before)
    }

    #[inline]
    pub fn after(&self) -> Option<NodeId> {
        self.element_data().and_then(|data| data.after)
    }
}

impl Node {
    pub(crate) fn new(
        tree: *mut crate::NodeTree,
        id: NodeId,
        guard: SharedRwLock,
        mut data: NodeData,
    ) -> Self {
        // Store a handle to the document's shared style lock on the node data.
        // Both element and document nodes are styled by stylo and so need it.
        match &mut data {
            NodeData::Element(data) | NodeData::AnonymousBlock(data) => {
                data.guard = Some(guard);
            }
            NodeData::Document(data) => data.guard = Some(guard),
            _ => {}
        }

        Self {
            tree,

            id,
            parent: None,
            children: ThinVec::new(),
            layout_parent: Cell::new(None),
            rare: Default::default(),
            layout_children: RefCell::new(None),
            anonymous_blocks: ThinVec::new(),
            paint_children: RefCell::new(None),
            stacking_context: None,

            flags: NodeFlags::empty(),
            out_of_flow: AtomicBool::new(false),
            place: AtomicU32::new(0),
            data,
        }
    }

    pub fn set_transform(&mut self, scale: f32) -> Option<PlaneTransform> {
        let mut projects = false;
        let transform = self.primary_styles().and_then(|s| {
            let own = s.get_box();
            projects = matches!(own.perspective, style::values::computed::Perspective::Length(_));
            let size = self.final_layout().size;
            let reference_box = Rect::new(
                Point2D::new(CSSPixelLength::new(0.0), CSSPixelLength::new(0.0)),
                Size2D::new(
                    CSSPixelLength::new(size.width),
                    CSSPixelLength::new(size.height),
                ),
            );
            if own.transform.0.is_empty()
                && matches!(own.rotate, Rotate::None)
                && matches!(own.scale, Scale::None)
                && matches!(own.translate, Translate::None)
            {
                return None;
            }
            // A parent's perspective is measured from its own border
            // box. Translate the vanishing point into this child's plane.
            let perspective = self.layout_parent.get().and_then(|id| {
                let parent = &self.tree()[id];
                let styles = parent.primary_styles()?;
                let style = styles.get_box();
                let style::values::computed::Perspective::Length(distance) = style.perspective else {
                    return None;
                };
                let origin = &style.perspective_origin;
                let size = parent.final_layout().size;
                let at = self.final_layout().location;
                let x = origin.horizontal.resolve(CSSPixelLength::new(size.width)).px() - at.x;
                let y = origin.vertical.resolve(CSSPixelLength::new(size.height)).px() - at.y;
                Some((distance.0.px() as f64, kurbo::Vec2::new(x as f64, y as f64)))
            });
            crate::stylo_to_kurbo::resolve_plane_transform(s.get_box(), reference_box, perspective)
                .map(|t| t.at_scale(scale as f64))
        });

        self.flags.set(NodeFlags::HAD_PERSPECTIVE, projects);
        let slot = self.transform_mut();
        match (slot.as_deref_mut(), transform) {
            (Some(existing), Some(new)) => *existing = new,
            (None, Some(new)) => *slot = Some(Box::new(new)),
            (_, None) => *slot = None,
        }
        transform
    }

    /// A back face hidden by CSS takes its entire flat subtree with it.
    pub fn hides_backface(&self) -> bool {
        self.transform().as_deref().is_some_and(|t| t.back_facing)
            && self.primary_styles().is_some_and(|style| {
                style.get_box().backface_visibility
                    == style::values::computed::BackfaceVisibility::Hidden
            })
    }

    pub fn pe_by_index(&self, index: usize) -> Option<NodeId> {
        match index {
            0 => self.after(),
            1 => self.before(),
            _ => panic!("Invalid pseudo element index"),
        }
    }

    pub fn set_pe_by_index(&mut self, index: usize, value: Option<NodeId>) {
        let Some(data) = self.element_data_mut() else {
            return;
        };
        match index {
            0 => data.after = value,
            1 => data.before = value,
            _ => panic!("Invalid pseudo element index"),
        }
    }

    pub(crate) fn display_style(&self) -> Option<StyloDisplay> {
        let display = self.primary_styles().as_ref()?.clone_display();
        Some(
            if self.element_data().is_some_and(|el| el.is_button_input()) {
                stylo_taffy::convert::button_input_display(display)
            } else {
                display
            },
        )
    }

    /// Krate patch: whether what is in this box, however it changes, makes no
    /// difference to how the box of its parent is put together: an inline box and
    /// one with `display: contents` are part of the text or the list of their
    /// parent, rows are of their table, options of their select and the elements
    /// of a picture of the picture.
    pub(crate) fn contains_construction(&self) -> bool {
        let Some(element) = self.element_data() else {
            return false;
        };
        let name = &element.name;
        let is_part = (name.ns == ns!(svg) && name.local != local_name!("svg"))
            || name.local == local_name!("option")
            || name.local == local_name!("optgroup");
        let Some(display) = self.display_style().filter(|_| !is_part) else {
            return false;
        };
        match display.inside() {
            DisplayInside::Flow => display.outside() == DisplayOutside::Block,
            DisplayInside::FlowRoot
            | DisplayInside::Flex
            | DisplayInside::Grid
            | DisplayInside::Table
            | DisplayInside::TableCell => true,
            _ => false,
        }
    }

    /// Krate patch: a node with no box has no place and no size.
    pub(crate) fn forget_place(&mut self) {
        if self.try_layout_data().is_some() {
            self.clear_layout_cache();
        }
        if let Some(data) = self.try_layout_data_mut() {
            data.unrounded_layout = taffy::Layout::new();
            data.final_layout = taffy::Layout::new();
        }
    }

    /// Krate patch: whether this node, or one in it that it does not list, may
    /// still be listed or placed.
    pub(crate) fn may_have_boxes(&self) -> bool {
        let contents = self.display_style();
        self.layout_parent.get().is_some()
            || self.layout_children.borrow().is_some()
            || self.paint_children.borrow().is_some()
            || contents.is_some_and(|display| display.inside() == DisplayInside::Contents)
            || self
                .try_layout_data()
                .is_some_and(|data| data.final_layout != taffy::Layout::new())
    }

    // Krate patch: skip descendants of a hidden formatting context. A
    // non-atomic inline and display:contents cannot contain their contents.
    pub(crate) fn skips_contents(&self) -> bool {
        self.primary_styles().is_some_and(|style| {
            if style.get_box().content_visibility != style::values::computed::ContentVisibility::Hidden {
                return false;
            }
            let display = style.clone_display();
            match display.inside() {
                DisplayInside::Flow => display.outside() == DisplayOutside::Block,
                DisplayInside::FlowRoot | DisplayInside::Flex | DisplayInside::Grid => true,
                _ => false,
            }
        })
    }

    /// Krate patch: what is in this element gets no box: it is drawn as one
    /// thing.
    pub(crate) fn holds_no_boxes(&self) -> bool {
        if self.skips_contents() {
            return true;
        }
        // One with `display: contents` hands what is in it to the box it is in.
        let contents = self.display_style();
        if contents.is_some_and(|display| display.inside() == DisplayInside::Contents) {
            return false;
        }
        // Nor does a select that a table takes apart: its options are cells.
        let taken_apart = contents.is_some_and(|display| {
            matches!(
                display.inside(),
                DisplayInside::TableRow
                    | DisplayInside::TableRowGroup
                    | DisplayInside::TableHeaderGroup
                    | DisplayInside::TableFooterGroup
            )
        });
        self.element_data().is_some_and(|element| {
            if taken_apart && &*element.name.local == "select" {
                return false;
            }
            matches!(element.name.local.as_ref(), "img" | "svg" | "textarea" | "canvas")
                || matches!(
                    element.special_data,
                    crate::node::SpecialElementData::TextInput(_)
                        | crate::node::SpecialElementData::CheckboxInput(_)
                )
        })
    }

    /// Krate patch: the node has no box of its own (it is part of a line, of a
    /// table's grid, hoisted by `display: contents`, or nothing lists it). What it
    /// listed when it had one would be taken for its contents if it got one again.
    pub(crate) fn forget_own_box(&mut self) {
        // A script that asks where a `display: contents` element is gets nothing,
        // also if it had a box before.
        let display = self.display_style();
        if display.is_some_and(|display| display.inside() == DisplayInside::Contents) {
            self.layout_parent.set(None);
            if let Some(data) = self.try_layout_data_mut() {
                data.unrounded_layout = taffy::Layout::new();
                data.final_layout = taffy::Layout::new();
            }
        }
        let listed = self.layout_children.get_mut().take().is_some();
        if self.paint_children.get_mut().take().is_none() && !listed {
            return;
        }
        self.forget_paint_index();
        self.flags.reset_construction_flags();
        if let Some(element) = self.element_data_mut() {
            element.take_inline_layout();
        }
    }

    pub fn is_or_contains_block(&self) -> bool {
        let display = self.display_style().unwrap_or(StyloDisplay::inline());

        // display: contents generates no box (so its own position and float don't apply):
        // its children participate in the parent's formatting context in its place
        if display.inside() == DisplayInside::Contents {
            return self.any_child_is_or_contains_block();
        }

        let style = self.primary_styles();
        let style = style.as_ref();

        // Ignore out-of-flow items
        let position = style
            .map(|s| s.clone_position())
            .unwrap_or(Position::Relative);
        let is_in_flow = matches!(
            position,
            Position::Static | Position::Relative | Position::Sticky
        );
        if !is_in_flow {
            return false;
        }
        // Floated boxes do not break up the inline flow: they participate in the
        // inline formatting context as out-of-flow inline boxes
        let is_floating = style
            .map(|s| s.clone_float().is_floating())
            .unwrap_or(false);
        if is_floating {
            return false;
        }
        match display.outside() {
            DisplayOutside::None => false,
            DisplayOutside::Block => true,
            _ => display.inside() == DisplayInside::Flow && self.any_child_is_or_contains_block(),
        }
    }

    fn any_child_is_or_contains_block(&self) -> bool {
        self.children
            .iter()
            .any(|&child_id| self.tree()[child_id].is_or_contains_block())
    }

    /// Whether box-tree construction found this to be an inline box with block-level in-flow content only.
    /// It is laid out as a block box, so its own background and borders must not be painted
    /// over that content. Inline text or inline children keep the painting.
    pub fn is_inline_with_only_block_children(&self) -> bool {
        self.flags
            .contains(NodeFlags::IS_INLINE_WITH_ONLY_BLOCK_CHILDREN)
    }

    pub fn is_whitespace_node(&self) -> bool {
        match &self.data {
            NodeData::Text(data) => data.content.chars().all(|c| c.is_ascii_whitespace()),
            _ => false,
        }
    }

    /// Whether this is an empty or whitespace-only text node whose whitespace may be collapsed
    /// away under the `white-space-collapse` it inherits from its parent.
    pub fn is_collapsible_whitespace_node(&self) -> bool {
        let NodeData::Text(data) = &self.data else {
            return false;
        };
        if data.content.is_empty() {
            return true;
        }
        if !data.content.chars().all(|c| c.is_ascii_whitespace()) {
            return false;
        }
        let white_space_collapse = self
            .flat_tree_parent()
            .and_then(|parent| parent.primary_styles())
            .map(|style| style.clone_white_space_collapse());
        match white_space_collapse {
            Some(
                WhiteSpaceCollapse::Preserve
                | WhiteSpaceCollapse::BreakSpaces
                | WhiteSpaceCollapse::PreserveSpaces,
            ) => false,
            Some(WhiteSpaceCollapse::PreserveBreaks) => !data.content.contains('\n'),
            Some(WhiteSpaceCollapse::Collapse) | None => true,
        }
    }

    pub fn is_focussable(&self) -> bool {
        self.data
            .downcast_element()
            .map(|el| el.is_focussable)
            .unwrap_or(false)
    }

    pub fn set_restyle_hint(&mut self, hint: RestyleHint) {
        if let Some(stylo_element_data) = self.try_stylo_element_data_mut() {
            if let Some(mut element_data) = stylo_element_data.get_mut() {
                element_data.hint.insert(hint);
            }
        }
        // Mark all ancestors as having dirty descendants so the style traversal
        // will visit this node's subtree
        self.mark_ancestors_dirty();
    }

    /// Returns whether this node has any descendants that need restyling.
    pub fn has_dirty_descendants(&self) -> bool {
        self.dirty_descendants_flag()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    /// Sets the dirty_descendants flag on this node.
    pub fn set_dirty_descendants(&self) {
        self.touch();
        if let Some(flag) = self.dirty_descendants_flag() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// Clears the dirty_descendants flag on this node.
    pub fn unset_dirty_descendants(&self) {
        if let Some(flag) = self.dirty_descendants_flag() {
            flag.store(false, Ordering::Relaxed);
        }
    }

    /// Marks all ancestors of this node as having dirty descendants.
    /// This propagates the dirty flag up the tree so that the style traversal
    /// knows to visit the subtree containing this node.
    pub fn mark_ancestors_dirty(&self) {
        let mut current_id = self.flat_parent_id();
        while let Some(parent_id) = current_id {
            let parent = &self.tree()[parent_id];
            // Krate patch: no traversal visits a shadow root, so a flag on it
            // would never be cleared and would end later walks there.
            if parent.is_shadow_root() {
                current_id = parent.parent;
                continue;
            }
            parent.touch();
            // If this ancestor already has dirty_descendants set, we can stop
            // because all further ancestors must also have it set
            if let Some(flag) = parent.dirty_descendants_flag() {
                if flag.swap(true, Ordering::Relaxed) {
                    break;
                }
            }
            current_id = parent.flat_parent_id();
        }
    }

    /// Returns whether this node or any of its descendants may carry damage.
    pub fn has_damaged_descendants(&self) -> bool {
        self.damaged_descendants_flag()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    /// Clears the damaged_descendants flag on this node.
    pub fn unset_damaged_descendants(&self) {
        if let Some(flag) = self.damaged_descendants_flag() {
            flag.store(false, Ordering::Relaxed);
        }
    }

    /// Marks this node and all of its ancestors as (potentially) carrying
    /// damage, so that the damage propagation pass visits this node's subtree.
    ///
    /// The invariant is: if a node carries damage (or needs damage-phase
    /// processing such as pseudo-element style syncing), then it and all of
    /// its ancestors have `damaged_descendants` set.
    pub fn mark_damaged(&self) {
        self.touch();
        if let Some(flag) = self.damaged_descendants_flag() {
            if flag.swap(true, Ordering::Relaxed) {
                return;
            }
        }
        let mut current_id = self.flat_parent_id();
        while let Some(parent_id) = current_id {
            let parent = &self.tree()[parent_id];
            // Krate patch: as in `mark_ancestors_dirty`.
            if parent.is_shadow_root() {
                current_id = parent.parent;
                continue;
            }
            parent.touch();
            // If this ancestor already has damaged_descendants set, we can stop
            // because all further ancestors must also have it set
            if let Some(flag) = parent.damaged_descendants_flag() {
                if flag.swap(true, Ordering::Relaxed) {
                    break;
                }
            }
            current_id = parent.flat_parent_id();
        }
    }

    // pub fn damage_mut(&mut self) -> Option<&mut RestyleDamage> {
    //     self.stylo_element_data
    //         .get_mut()
    //         .map(|mut data: ElementDataMut<'a>| &'a mut data.damage)
    // }

    pub fn damage(&self) -> Option<RestyleDamage> {
        self.try_stylo_element_data()
            .and_then(|stylo| stylo.get().map(|data| data.damage))
    }

    pub fn set_damage(&mut self, damage: RestyleDamage) {
        if let Some(stylo) = self.try_stylo_element_data_mut() {
            if let Some(mut data) = stylo.get_mut() {
                data.damage = damage;
            }
        }
    }

    pub fn insert_damage(&mut self, damage: RestyleDamage) {
        if let Some(stylo) = self.try_stylo_element_data_mut() {
            if let Some(mut data) = stylo.get_mut() {
                data.damage |= damage;
            }
        }
        if !damage.is_empty() {
            self.mark_damaged();
        }
    }

    pub fn remove_damage(&mut self, damage: RestyleDamage) {
        if let Some(stylo) = self.try_stylo_element_data_mut() {
            if let Some(mut data) = stylo.get_mut() {
                data.damage.remove(damage);
            }
        }
    }

    pub fn clear_damage_mut(&mut self) {
        if let Some(stylo) = self.try_stylo_element_data_mut() {
            if let Some(mut data) = stylo.get_mut() {
                data.damage = RestyleDamage::empty();
            }
        }
    }

    // State changes (hover/focus/active/disabled) do not set a restyle hint.
    // Invalidation is driven by element snapshots: the style traversal diffs the
    // snapshotted (pre-change) state against the current state and invalidates
    // only the elements matched by selectors that depend on the changed state
    // bits. Ancestors are marked dirty so the traversal reaches this node.
    pub fn hover(&mut self) {
        if let Some(data) = self.element_data_mut() {
            data.element_state.insert(ElementState::HOVER);
        }
        self.mark_ancestors_dirty();
    }

    pub fn unhover(&mut self) {
        if let Some(data) = self.element_data_mut() {
            data.element_state.remove(ElementState::HOVER);
        }
        self.mark_ancestors_dirty();
    }

    pub fn is_hovered(&self) -> bool {
        self.element_data()
            .is_some_and(|data| data.element_state.contains(ElementState::HOVER))
    }

    /// Mark this node as containing focus (`:focus-within`). Set on the
    /// focused element and all of its DOM ancestors.
    pub fn add_focus_within(&mut self) {
        if let Some(data) = self.element_data_mut() {
            data.element_state.insert(ElementState::FOCUS_WITHIN);
        }
        self.mark_ancestors_dirty();
    }

    /// Mark this node as no longer containing focus (`:focus-within`).
    pub fn remove_focus_within(&mut self) {
        if let Some(data) = self.element_data_mut() {
            data.element_state.remove(ElementState::FOCUS_WITHIN);
        }
        self.mark_ancestors_dirty();
    }

    /// Whether this node is the focused node or one of its DOM ancestors (`:focus-within`).
    pub fn contains_focus(&self) -> bool {
        self.element_data()
            .is_some_and(|data| data.element_state.contains(ElementState::FOCUS_WITHIN))
    }

    pub fn focus(&mut self, shell_provider: Arc<dyn ShellProvider>) {
        if let Some(data) = self.element_data_mut() {
            data.element_state
                .insert(ElementState::FOCUS | ElementState::FOCUSRING);
        }
        self.mark_ancestors_dirty();

        // If focussing a text input, enable IME and set IME area
        if self
            .element_data()
            .and_then(|elem| elem.text_input_data())
            .is_some()
        {
            shell_provider.set_ime_enabled(true);
            let mut pos = self.absolute_position(0.0, 0.0);
            pos.x += self.final_layout().content_box_x();
            pos.y += self.final_layout().content_box_y();
            let width = self.final_layout().content_box_width();
            let height = self.final_layout().content_box_height();
            shell_provider.set_ime_cursor_area(pos.x, pos.y, width, height);
        }
    }

    pub fn blur(&mut self, shell_provider: Arc<dyn ShellProvider>) {
        if let Some(data) = self.element_data_mut() {
            data.element_state
                .remove(ElementState::FOCUS | ElementState::FOCUSRING);
        }
        self.mark_ancestors_dirty();

        // If blurring a text input, disable IME
        if self
            .element_data()
            .and_then(|elem| elem.text_input_data())
            .is_some()
        {
            shell_provider.set_ime_enabled(false);
        }
    }

    pub fn is_focussed(&self) -> bool {
        self.element_data()
            .is_some_and(|data| data.element_state.contains(ElementState::FOCUS))
    }

    pub fn active(&mut self) {
        if let Some(data) = self.element_data_mut() {
            data.element_state.insert(ElementState::ACTIVE);
        }
        self.mark_ancestors_dirty();
    }

    pub fn unactive(&mut self) {
        if let Some(data) = self.element_data_mut() {
            data.element_state.remove(ElementState::ACTIVE);
        }
        self.mark_ancestors_dirty();
    }

    pub fn is_active(&self) -> bool {
        self.element_data()
            .is_some_and(|data| data.element_state.contains(ElementState::ACTIVE))
    }

    // Marks the node as disabled if it can be.
    // It does not disable any children which should be disabled as well (relevant for the `select` element).
    pub fn disable(&mut self) {
        if let Some(data) = self.element_data_mut() {
            if data.can_be_disabled() {
                data.element_state.insert(ElementState::DISABLED);
                data.element_state.remove(ElementState::ENABLED);
            }
        }
        self.mark_ancestors_dirty();
    }

    // Marks the node as enabled if it can be.
    // It does not enable any children which should be enabled as well (relevant for the `select` element).
    pub fn enable(&mut self) {
        if let Some(data) = self.element_data_mut() {
            if data.can_be_disabled() {
                data.element_state.insert(ElementState::ENABLED);
                data.element_state.remove(ElementState::DISABLED);
            }
        }
        self.mark_ancestors_dirty();
    }

    pub fn subdoc(&self) -> Option<&dyn Document> {
        self.element_data().and_then(|el| el.sub_doc_data())
    }

    pub fn subdoc_mut(&mut self) -> Option<&mut dyn Document> {
        self.element_data_mut().and_then(|el| el.sub_doc_data_mut())
    }

    pub fn text_input_v_centering_offset(&self, scale: f64) -> f64 {
        // For single-line inputs, add an offset to vertically center the text input layout
        // within the content box of it's node.
        if let Some(input_data) = self
            .data
            .downcast_element()
            .and_then(|el| el.text_input_data())
        {
            if !input_data.is_multiline {
                let content_box_height = self.final_layout().content_box_height();
                let input_height = input_data
                    .editor
                    .try_layout()
                    .map_or(0.0, |l| l.height() / scale as f32);
                let y_offset = ((content_box_height - input_height) / 2.0).max(0.0);

                return y_offset as f64;
            }
        }

        0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NodeKind {
    Document,
    Element,
    AnonymousBlock,
    Text,
    Comment,
}

/// The different kinds of nodes in the DOM.
#[derive(Debug, Clone)]
pub enum NodeData {
    /// The `Document` itself - the root node of a HTML document.
    Document(Box<DocumentData>),

    /// An element with attributes.
    Element(Box<ElementData>),

    /// An anonymous block box
    AnonymousBlock(Box<ElementData>),

    /// A text node.
    Text(TextNodeData),

    /// A comment.
    Comment {
        /// The textual content of the comment
        contents: String,
    },
    // /// A `DOCTYPE` with name, public id, and system id. See
    // /// [document type declaration on wikipedia][https://en.wikipedia.org/wiki/Document_type_declaration]
    // Doctype { name: String, public_id: String, system_id: String },

    // /// A Processing instruction.
    // ProcessingInstruction { target: String, contents: String },
}

impl NodeData {
    pub fn downcast_element(&self) -> Option<&ElementData> {
        match self {
            Self::Element(data) => Some(data),
            Self::AnonymousBlock(data) => Some(data),
            _ => None,
        }
    }

    pub fn downcast_element_mut(&mut self) -> Option<&mut ElementData> {
        match self {
            Self::Element(data) => Some(data),
            Self::AnonymousBlock(data) => Some(data),
            _ => None,
        }
    }

    pub fn is_element_with_tag_name(&self, name: &impl PartialEq<LocalName>) -> bool {
        let Some(elem) = self.downcast_element() else {
            return false;
        };
        *name == elem.name.local
    }

    pub fn attrs(&self) -> Option<&[Attribute]> {
        Some(&self.downcast_element()?.attrs)
    }

    pub fn attr(&self, name: impl PartialEq<LocalName>) -> Option<&str> {
        self.downcast_element()?.attr(name)
    }

    pub fn has_attr(&self, name: impl PartialEq<LocalName>) -> bool {
        self.downcast_element()
            .is_some_and(|elem| elem.has_attr(name))
    }

    pub fn kind(&self) -> NodeKind {
        match self {
            NodeData::Document(_) => NodeKind::Document,
            NodeData::Element(_) => NodeKind::Element,
            NodeData::AnonymousBlock(_) => NodeKind::AnonymousBlock,
            NodeData::Text(_) => NodeKind::Text,
            NodeData::Comment { .. } => NodeKind::Comment,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TextNodeData {
    /// The textual content of the text node
    pub content: String,
}

impl TextNodeData {
    pub fn new(content: String) -> Self {
        Self { content }
    }
}

/*
-> Computed styles
-> Layout
-----> Needs to happen only when styles are computed
*/

// type DomRefCell<T> = RefCell<T>;

// pub struct DomData {
//     // ... we can probs just get away with using the html5ever types directly. basically just using the servo dom, but without the bindings
//     local_name: html5ever::LocalName,
//     tag_name: html5ever::QualName,
//     namespace: html5ever::Namespace,
//     prefix: DomRefCell<Option<html5ever::Prefix>>,
//     attrs: DomRefCell<Vec<Attr>>,
//     // attrs: DomRefCell<Vec<Dom<Attr>>>,
//     id_attribute: DomRefCell<Option<Atom>>,
//     is: DomRefCell<Option<LocalName>>,
//     // style_attribute: DomRefCell<Option<Arc<Locked<PropertyDeclarationBlock>>>>,
//     // attr_list: MutNullableDom<NamedNodeMap>,
//     // class_list: MutNullableDom<DOMTokenList>,
//     state: Cell<ElementState>,
// }

impl Node {
    pub fn tree(&self) -> &crate::NodeTree {
        unsafe { &*self.tree }
    }

    #[track_caller]
    pub fn with(&self, id: NodeId) -> &Node {
        self.tree().get(id).unwrap()
    }

    /// The node's DOM parent.
    pub fn parent_node(&self) -> Option<&Node> {
        self.parent.map(|id| self.with(id))
    }

    /// The node's first DOM child that is an element.
    pub fn first_element_child(&self) -> Option<&Node> {
        self.children
            .iter()
            .map(|id| self.with(*id))
            .find(|child| child.is_element())
    }

    /// The root of the tree containing the node: the document node, for a node in the document.
    pub fn owner_doc(&self) -> &Node {
        // Walk up the (layout-)parent chain to the root Document node.
        let mut node = self;
        while let Some(parent) = node.parent_node() {
            node = parent;
        }
        node
    }

    /// The node's identity in Stylo (the key of its snapshot).
    pub(crate) fn opaque(&self) -> OpaqueNode {
        OpaqueNode(self.id.as_u64() as usize)
    }

    pub fn print_tree(&self, level: usize) {
        println!(
            "{} {} {:?} {} {:?}",
            "  ".repeat(level),
            self.id,
            self.parent,
            self.node_debug_str().replace('\n', ""),
            self.children
        );
        // println!("{} {:?}", "  ".repeat(level), self.children);
        for child_id in self.children.iter() {
            let child = self.with(*child_id);
            child.print_tree(level + 1)
        }
    }

    // Get the index of the current node in the parents child list
    pub fn index_of_child(&self, child_id: NodeId) -> Option<usize> {
        self.children.iter().position(|id| *id == child_id)
    }

    /// Krate patch: where the node is among its siblings, as far as is known.
    pub(crate) fn set_place(&self, index: usize) {
        self.place.store(index as u32, Ordering::Relaxed);
    }

    // Get the index of the current node in the parents child list
    ///
    /// Krate patch: a walk from sibling to sibling asks this at every step, and
    /// a search each time would make it quadratic. The node remembers its place,
    /// and a search corrects that of all its siblings.
    pub fn child_index(&self) -> Option<usize> {
        let tree = self.tree();
        let siblings = &tree[self.parent?].children;
        let known = self.place.load(Ordering::Relaxed) as usize;
        if siblings.get(known) == Some(&self.id) {
            return Some(known);
        }
        // Those that were put in or taken out before it moved it a little. Whoever
        // empties a list takes the first one out each time.
        const NEAR: usize = 64;
        let from = known.saturating_sub(NEAR).min(siblings.len());
        let near = &siblings[from..(known.saturating_add(NEAR)).min(siblings.len()).max(from)];
        let found = match siblings.first() == Some(&self.id) {
            true => Some(0),
            false => near.iter().position(|id| *id == self.id).map(|at| from + at),
        };
        if let Some(index) = found {
            self.set_place(index);
            return Some(index);
        }
        tree.work.siblings.add(siblings.len() as u64);
        let mut found = None;
        for (index, id) in siblings.iter().enumerate() {
            if let Some(node) = tree.get(*id) {
                node.place.store(index as u32, Ordering::Relaxed);
            }
            if *id == self.id {
                found = Some(index);
            }
        }
        found
    }

    // Get the nth node in the parents child list
    pub fn forward(&self, n: usize) -> Option<&Node> {
        if self.is_shadow_root() {
            return None;
        }
        let child_idx = self.child_index().unwrap_or(0);
        self.tree()[self.parent?]
            .children
            .get(child_idx + n)
            .map(|id| self.with(*id))
    }

    pub fn backward(&self, n: usize) -> Option<&Node> {
        if self.is_shadow_root() {
            return None;
        }
        let child_idx = self.child_index().unwrap_or(0);
        if child_idx < n {
            return None;
        }

        self.tree()[self.parent?]
            .children
            .get(child_idx - n)
            .map(|id| self.with(*id))
    }

    pub fn is_element(&self) -> bool {
        matches!(self.data, NodeData::Element { .. })
    }

    pub fn is_anonymous(&self) -> bool {
        matches!(self.data, NodeData::AnonymousBlock { .. })
    }

    pub fn is_text_node(&self) -> bool {
        matches!(self.data, NodeData::Text { .. })
    }

    pub fn element_data(&self) -> Option<&ElementData> {
        match self.data {
            NodeData::Element(ref data) => Some(data),
            NodeData::AnonymousBlock(ref data) => Some(data),
            _ => None,
        }
    }

    pub fn element_data_mut(&mut self) -> Option<&mut ElementData> {
        match self.data {
            NodeData::Element(ref mut data) => Some(data),
            NodeData::AnonymousBlock(ref mut data) => Some(data),
            _ => None,
        }
    }

    pub fn text_data(&self) -> Option<&TextNodeData> {
        match self.data {
            NodeData::Text(ref data) => Some(data),
            _ => None,
        }
    }

    pub fn text_data_mut(&mut self) -> Option<&mut TextNodeData> {
        match self.data {
            NodeData::Text(ref mut data) => Some(data),
            _ => None,
        }
    }

    pub fn node_debug_str(&self) -> String {
        let mut s = String::new();

        match &self.data {
            NodeData::Document(_) => write!(s, "DOCUMENT"),
            // NodeData::Doctype { name, .. } => write!(s, "DOCTYPE {name}"),
            NodeData::Text(data) => {
                let bytes = data.content.as_bytes();
                write!(
                    s,
                    "TEXT {}",
                    std::str::from_utf8(bytes.split_at(10.min(bytes.len())).0)
                        .unwrap_or("INVALID UTF8")
                )
            }
            NodeData::Comment { .. } => write!(s, "COMMENT"),
            NodeData::AnonymousBlock(_) => write!(s, "AnonymousBlock"),
            NodeData::Element(data) => {
                let name = &data.name;
                let class = self.attr(local_name!("class")).unwrap_or("");
                let id = self.attr(local_name!("id")).unwrap_or("");
                let display = self.display_constructed_as().to_css_string();
                write!(s, "<{}", name.local).unwrap();
                if !id.is_empty() {
                    write!(s, " #{id}").unwrap();
                }
                if !class.is_empty() {
                    if class.contains(' ') {
                        write!(s, " class=\"{class}\"").unwrap()
                    } else {
                        write!(s, " .{class}").unwrap()
                    }
                }
                write!(s, "> ({display})")
            } // NodeData::ProcessingInstruction { .. } => write!(s, "ProcessingInstruction"),
        }
        .unwrap();
        s
    }

    pub fn attrs(&self) -> Option<&[Attribute]> {
        Some(&self.element_data()?.attrs)
    }

    pub fn attr(&self, name: LocalName) -> Option<&str> {
        let attr = self.attrs()?.iter().find(|id| id.name.local == name)?;
        Some(&attr.value)
    }

    pub fn primary_styles(&self) -> Option<impl Deref<Target = ServoArc<ComputedValues>>> {
        self.try_stylo_element_data()
            .and_then(|stylo| stylo.primary_styles())
    }

    /// A lazy Taffy style backed by this node's primary stylo style.
    ///
    /// Panics if the node has no computed styles: layout always runs after
    /// styling, and the only unstyled nodes (text, comments, descendants of
    /// `display: none`) are never queried by Taffy.
    pub fn layout_style(&self) -> stylo_taffy::TaffyStyloStyle<ComputedStyleRef<'_>> {
        let styles = self
            .try_stylo_element_data()
            .and_then(|stylo| stylo.computed_styles())
            .expect("layout_style() called on a node without computed styles");

        let mut flags = stylo_taffy::StyleFlags::empty();
        if let Some(el) = self.data.downcast_element() {
            // Form controls keep their intrinsic width in block layout, but
            // grid's default alignment stretches auto-sized controls.
            if crate::layout::replaced::is_replaced_element(&el.name.local)
                || (matches!(el.name.local, local_name!("input") | local_name!("textarea") | local_name!("select"))
                    && !self.layout_parent.get().is_some_and(|id| {
                        self.tree()[id].primary_styles().is_some_and(|parent| {
                            parent.clone_display().inside() == DisplayInside::Grid
                        })
                    }))
            {
                flags |= stylo_taffy::StyleFlags::IS_REPLACED;
            }
            if el.name.local == local_name!("button") {
                flags |= stylo_taffy::StyleFlags::IS_BUTTON;
            }
            if el.is_button_input() {
                flags |= stylo_taffy::StyleFlags::IS_BUTTON_INPUT;
            }
            if let Some(inline_layout) = el.inline_layout_data.as_deref() {
                flags |= inline_layout.span_cb_flags;
            }
        }

        let mut used_box = self
            .data
            .downcast_element()
            .map(|el| el.used_box)
            .unwrap_or_default();
        // Krate patch: a checkbox or radio button drawn by the engine
        // (`appearance` other than `none`) has no padding and no border,
        // whatever the author styles say, as in browsers.
        if let Some(el) = self.data.downcast_element() {
            if el.name.local == local_name!("input")
                && matches!(el.attr(local_name!("type")), Some("checkbox" | "radio"))
                && styles.get_box().appearance != style::values::computed::Appearance::None
            {
                used_box.padding = Some(taffy::Rect::ZERO);
                used_box.border = Some(taffy::Rect::ZERO);
            }
        }

        #[cfg(feature = "writing-mode")]
        let mut style = {
            // Own-layout_wm by default: the node's own algorithm reads its style in its own axes
            let layout_wm = styles.writing_mode;
            stylo_taffy::TaffyStyloStyle::new_in(styles, flags, layout_wm)
        };
        #[cfg(not(feature = "writing-mode"))]
        let mut style = stylo_taffy::TaffyStyloStyle::new(styles, flags);
        used_box.scrollbars = self.scrollbar_room(&style.style);
        style.used_box = used_box;
        style
    }

    /// The node's style for Taffy, expressed in the axes of the writing mode `layout_wm` (the writing
    /// mode of the box laying this node out). Used for the child-style getters.
    #[cfg(feature = "writing-mode")]
    pub fn layout_style_in(
        &self,
        layout_wm: stylo_taffy::WritingMode,
    ) -> stylo_taffy::TaffyStyloStyle<ComputedStyleRef<'_>> {
        let mut style = self.layout_style();
        style.layout_wm = layout_wm;
        style
    }

    /// Whether the node has any `contain` value, which blocks `writing-mode` propagation from
    /// `<body>` to the root (css-writing-modes-3 §8).
    #[cfg(feature = "writing-mode")]
    pub(crate) fn has_containment(&self) -> bool {
        self.primary_styles()
            .is_some_and(|style| !style.clone_contain().is_empty())
    }

    /// Whether the node is a flex container with a column `flex-direction`, i.e. aligns its
    /// children's `align-self` in its inline axis.
    #[cfg(feature = "writing-mode")]
    pub(crate) fn is_column_flex_container(&self) -> bool {
        self.primary_styles().is_some_and(|s| {
            s.clone_display().inside() == DisplayInside::Flex
                && !self.element_data().is_some_and(|el| el.is_button_input())
                && matches!(
                    s.get_position().flex_direction,
                    FlexDirection::Column | FlexDirection::ColumnReverse
                )
        })
    }

    /// The node's computed `writing-mode` (horizontal-tb for nodes without styles)
    #[cfg(feature = "writing-mode")]
    pub fn writing_mode(&self) -> stylo_taffy::WritingMode {
        self.primary_styles()
            .map(|s| s.writing_mode)
            .unwrap_or(stylo_taffy::WritingMode::empty())
    }

    /// The node's `display` as a [`taffy::Display`]. Returns [`taffy::Display::Block`]
    /// for nodes without computed styles (e.g. text nodes).
    pub fn taffy_display(&self) -> taffy::Display {
        self.primary_styles()
            .map(|style| {
                let display = style.clone_display();
                if self.element_data().is_some_and(|el| el.is_button_input())
                    && !matches!(
                        display.inside(),
                        DisplayInside::None | DisplayInside::Contents
                    )
                {
                    taffy::Display::FlowRoot
                } else {
                    stylo_taffy::convert::display(display)
                }
            })
            .unwrap_or(taffy::Display::Block)
    }

    /// The node's `position` as a [`taffy::Position`]. Returns [`taffy::Position::Static`]
    /// for nodes without computed styles (e.g. text nodes).
    pub fn taffy_position(&self) -> taffy::Position {
        self.primary_styles()
            .map(|s| stylo_taffy::convert::position(s.get_box().position))
            .unwrap_or(taffy::Position::Static)
    }

    /// Whether the node is an out-of-flow box that Taffy positions from its containing
    /// block's hoisted child list rather than from its parent (`display: none` boxes
    /// generate no box and are never hoisted).
    pub fn is_out_of_flow(&self) -> bool {
        self.primary_styles()
            .is_some_and(|s| style_is_out_of_flow(&s))
    }

    /// Record in [`Node::out_of_flow`] whether `style` (the node's new primary style)
    /// makes its box out of flow.
    /// Krate patch: and in `NodeTree::sticky` a box that is sticky with it.
    pub(crate) fn record_out_of_flow(&self, style: &ComputedValues) {
        if style.clone_position() == style::computed_values::position::T::Sticky {
            self.tree().sticky.lock().unwrap().push(self.id);
        }
        self.out_of_flow
            .store(style_is_out_of_flow(style), Ordering::Relaxed);

        // See `marks::PLAIN`.
        let display = style.clone_display();
        let is_plain = self.is_element()
            && display.outside() == DisplayOutside::Block
            && matches!(
                display.inside(),
                DisplayInside::Flow
                    | DisplayInside::FlowRoot
                    | DisplayInside::Flex
                    | DisplayInside::Grid
                    | DisplayInside::Table
            )
            && match style.clone_position() {
                Position::Static => true,
                Position::Relative => {
                    let place = style.get_position();
                    place.top.is_auto()
                        && place.right.is_auto()
                        && place.bottom.is_auto()
                        && place.left.is_auto()
                }
                _ => false,
            }
            && !style.clone_float().is_floating();
        let marks = &self.tree().marks;
        marks.put(self.id, crate::marks::PLAIN, is_plain);
        marks.put(self.id, crate::marks::LIST_ITEM, display.is_list_item());
    }

    /// Krate patch: whether the node itself has a restyle hint, a snapshot or damage,
    /// is marked for something below it or was never styled.
    pub(crate) fn waits_for_resolve(&self) -> bool {
        if !self.is_element() {
            return self.is_anonymous();
        }
        let styled = self.try_stylo_element_data().and_then(|data| data.get());
        self.has_snapshot()
            || self.has_dirty_descendants()
            || self.has_damaged_descendants()
            || styled.is_none_or(|data| {
                !data.has_styles() || !data.hint.is_empty() || !data.damage.is_empty()
            })
    }

    /// Krate patch: the labels of the options of a `<select>` and the index
    /// of the one it shows. An option a script or the user chose carries
    /// its selectedness as state (`SpecialElementData::CheckboxInput`);
    /// until then the `selected` attribute says it. The last selected
    /// option shows, else the first that is not disabled.
    pub fn select_options(&self) -> (Vec<String>, usize) {
        struct Found {
            labels: Vec<String>,
            selected: Option<usize>,
            enabled: Option<usize>,
        }
        fn collect(node: &Node, group_disabled: bool, found: &mut Found) {
            for child_id in node.children.iter() {
                let child = node.with(*child_id);
                let Some(el) = child.element_data() else {
                    continue;
                };
                if el.name.local == local_name!("optgroup") {
                    let disabled = group_disabled || el.has_attr(local_name!("disabled"));
                    collect(child, disabled, found);
                } else if el.name.local == local_name!("option") {
                    let chosen = el
                        .checkbox_input_checked()
                        .unwrap_or_else(|| el.has_attr(local_name!("selected")));
                    if chosen {
                        found.selected = Some(found.labels.len());
                    }
                    if found.enabled.is_none()
                        && !group_disabled
                        && !el.has_attr(local_name!("disabled"))
                    {
                        found.enabled = Some(found.labels.len());
                    }
                    let label = match el.attr(local_name!("label")) {
                        Some(label) if !label.is_empty() => label.to_string(),
                        _ => child.text_content(),
                    };
                    // White space collapses in a label
                    found
                        .labels
                        .push(label.split_whitespace().collect::<Vec<_>>().join(" "));
                }
            }
        }
        let mut found = Found {
            labels: Vec::new(),
            selected: None,
            enabled: None,
        };
        collect(self, false, &mut found);
        let shown = found.selected.or(found.enabled).unwrap_or(0);
        (found.labels, shown)
    }

    pub fn text_content(&self) -> String {
        let mut out = String::new();
        self.write_text_content(&mut out);
        out
    }

    fn write_text_content(&self, out: &mut String) {
        match &self.data {
            NodeData::Text(data) => {
                out.push_str(&data.content);
            }
            NodeData::Element(..) | NodeData::AnonymousBlock(..) => {
                for child_id in self.children.iter() {
                    self.with(*child_id).write_text_content(out);
                }
            }
            _ => {}
        }
    }

    pub fn flush_style_attribute(&mut self, url_extra_data: &UrlExtraData) {
        if let NodeData::Element(ref mut elem_data) = self.data {
            if let Some(guard) = elem_data.guard.clone() {
                elem_data.flush_style_attribute(&guard, url_extra_data);
            }
        }
    }

    /// The `order` sort key of this node within a flex/grid container's
    /// `layout_children`. The list is stable-sorted by this key when the
    /// container's children are constructed (`collect_layout_children`) and
    /// re-collected when a child's `order` changes (`REORDER_CHILDREN` damage).
    ///
    /// ::before/::after pseudos are flex/grid items and honor `order`. They
    /// sit first/last in the constructed list, and the sort is stable, so
    /// ties keep ::before first and ::after last. Out-of-flow children are
    /// not flex/grid items, so they key as 0 and keep source order.
    pub fn order(&self) -> i32 {
        self.primary_styles()
            .filter(|s| !matches!(s.get_box().position, Position::Absolute | Position::Fixed))
            .map(|s| s.clone_order())
            .unwrap_or(0)
    }

    pub fn z_index(&self) -> i32 {
        self.primary_styles()
            .map(|s| s.clone_z_index().integer_or(0))
            .unwrap_or(0)
    }

    // https://developer.mozilla.org/en-US/docs/Web/CSS/CSS_positioned_layout/Stacking_context#features_creating_stacking_contexts
    pub fn is_stacking_context_root(&self, is_flex_or_grid_item: bool) -> bool {
        let Some(style) = self.primary_styles() else {
            return false;
        };

        let position = style.clone_position();
        let has_z_index = !style.clone_z_index().is_auto();

        if style.clone_opacity() != 1.0 {
            return true;
        }

        let position_based = match position {
            Position::Fixed | Position::Sticky => true,
            Position::Relative | Position::Absolute => has_z_index,
            Position::Static => has_z_index && is_flex_or_grid_item,
        };
        if position_based {
            return true;
        }

        let box_style = style.get_box();
        if !box_style.transform.0.is_empty()
            || !matches!(box_style.perspective, style::values::computed::Perspective::None)
            || !matches!(box_style.rotate, Rotate::None)
            || !matches!(box_style.scale, Scale::None)
            || !matches!(box_style.translate, Translate::None)
        {
            return true;
        }

        if self.applies_atomic_paint_effect() {
            return true;
        }

        if style.get_box().isolation == Isolation::Isolate {
            return true;
        }

        if style.get_effects().mix_blend_mode != style::computed_values::mix_blend_mode::T::Normal {
            return true;
        }
        // TODO: contain

        false
    }

    /// Whether this node's styles apply an atomic paint effect (opacity, filter,
    /// clip-path, mask) to its subtree.
    pub(crate) fn applies_atomic_paint_effect(&self) -> bool {
        use style::values::computed::basic_shape::ClipPath;
        use style::values::generics::image::GenericImage;

        let Some(style) = self.primary_styles() else {
            return false;
        };

        if style.clone_opacity() != 1.0 {
            return true;
        }

        let effects = style.get_effects();
        if !effects.filter.0.is_empty() {
            return true;
        }

        if !matches!(style.get_clip_path(), ClipPath::None) {
            return true;
        }

        style
            .get_svg()
            .mask_image
            .0
            .iter()
            .any(|image| !matches!(image, GenericImage::None))
    }

    /// Takes an (x, y) position (relative to the *parent's* top-left corner) and returns:
    ///    - None if the position is outside of this node's bounds
    ///    - Some(HitResult) if the position is within the node but doesn't match any children
    ///    - The result of recursively calling child.hit() on the the child element that is
    ///      positioned at that position if there is one.
    ///
    /// Hit testing may run between a DOM mutation and the next `resolve`, so the
    /// paint lists and inline layouts it walks can still name nodes the mutation
    /// dropped; those are skipped.
    ///
    /// TODO: z-index
    /// (If multiple children are positioned at the position then a random one will be recursed into)
    pub fn hit(&self, x: f32, y: f32, scale: f64) -> Option<HitResult> {
        self.hit_inner(x, y, scale, &mut None)
    }

    // A collapsed trailing space remains available for caret placement, but
    // does not extend a link beyond the painted end of the line.
    fn hits_collapsed_space(
        &self,
        text: &super::TextLayout,
        cluster: Cluster<'_, super::TextBrush>,
        x: f32,
    ) -> bool {
        if !cluster.is_space_or_nbsp() || cluster.is_rtl() || text.layout.is_rtl() {
            return false;
        }
        let line = cluster.line();
        let m = line.metrics();
        m.hanging_advance > 0.0
            && x >= m.inline_min_coord + m.offset + m.advance - m.hanging_advance
            && text.text.get(cluster.text_range()) == Some(" ")
            && self
                .tree()
                .get(cluster.style().brush.id)
                .and_then(|node| node.primary_styles())
                .is_some_and(|style| {
                    matches!(
                        style.clone_white_space_collapse(),
                        WhiteSpaceCollapse::Collapse | WhiteSpaceCollapse::PreserveBreaks
                    )
                })
    }

    // Krate patch: hit testing adjacent inline fragments differs from caret placement.
    // A CSS pixel starting at x can overlap the next fragment even when the
    // point itself is in the previous cluster. The later fragment wins.
    fn across_inline_space(
        &self,
        text: &super::TextLayout,
        left: Cluster<'_, super::TextBrush>,
        x: f32,
        y: f32,
    ) -> Option<NodeId> {
        use crate::layout::inline::strut::JOINER_STR;
        use style::computed_values::pointer_events::T as PointerEvents;
        use style::computed_values::visibility::T as Visibility;

        let before = left.style().brush.id;
        if before == self.id && !left.is_space_or_nbsp() {
            return None;
        }
        let mut right = left.next_visual()?;
        // A padding strut ends with a zero-width word joiner.
        if right.advance() == 0.0 && text.text.get(right.text_range())? == JOINER_STR {
            right = right.next_visual()?;
        }
        let after = right.style().brush.id;
        if before == after
            || left.path().line_index() != right.path().line_index()
            || left.is_rtl()
            || right.is_rtl()
            || left.advance() <= 0.0
            || right.advance() <= 0.0
        {
            return None;
        }
        // Only a standalone space between inlines is a separate fragment.
        // Leave spaces inside a longer run and hanging spaces to Parley.
        let (space, inline, other) = if before == self.id {
            (left, after, left.previous_visual()?)
        } else if after == self.id && right.is_space_or_nbsp() {
            (right, before, right.next_visual()?)
        } else {
            return None;
        };
        if text.text.get(space.text_range())? != " "
            || other.style().brush.id == self.id
            || other.is_rtl()
            || text.layout.is_rtl()
            || space.path().line_index() != other.path().line_index()
            || space.is_end_of_line()
        {
            return None;
        }
        let scale = text.layout.scale();
        let root = self.primary_styles()?;
        if root.writing_mode.is_vertical()
            || root.clone_white_space_collapse() != WhiteSpaceCollapse::Collapse
            || root.clone_pointer_events() == PointerEvents::None
            || root.clone_visibility() != Visibility::Visible
        {
            return None;
        }
        // Neither the box nor a wrapper may be positioned independently.
        // A strut can also contain a margin, outside the hittable box.
        let mut item = self.tree().get(inline)?;
        while item.id != self.id {
            let style = item.primary_styles()?;
            if !item.is_non_atomic_inline()
                || style.clone_position() != Position::Static
                || style.clone_pointer_events() == PointerEvents::None
                || style.clone_visibility() != Visibility::Visible
                || item
                    .inline_box_sides(self.unrounded_layout().content_box_width())
                    .is_some_and(|s| s.start_margin != 0.0 || s.end_margin != 0.0)
            {
                return None;
            }
            item = self.tree().get(item.parent?)?;
        }
        // Require a shared baseline and a hit inside both text fragments.
        // Use the same CSS-pixel font metrics as inline_fragment_boxes.
        let line = right.line();
        for c in [left, right] {
            let (baseline, font) = line.span_geometry(c.style_index())?;
            let dy = y - baseline / scale;
            if baseline != line.metrics().baseline
                || dy < -(font.ascent / scale).round()
                || dy >= (font.descent / scale).round()
            {
                return None;
            }
        }
        // Reserve whole layout units for completed spans as we do in
        // inline/pretty.rs. Padding is a measured object with its own width.
        let unit = scale / 64.0;
        let mut style = None;
        let mut width = 0.0f32;
        for run in line.runs() {
            if run.is_rtl() {
                return None;
            }
            for c in run.visual_clusters() {
                let value = text.text.get(c.text_range())?;
                if value == JOINER_STR {
                    continue;
                }
                if style.is_some_and(|s| s != c.style_index()) || value == "\u{fffc}" {
                    width = (width / unit).next_down().ceil() * unit;
                }
                if c.text_range().start == right.text_range().start {
                    let origin = line.metrics().offset + line.metrics().inline_min_coord;
                    let edge = (origin + width) / scale + text.content_box_subpixel_offset.x;
                    return (x + 1.0 > edge.round()).then_some(after);
                }
                style = (value != "\u{fffc}").then_some(c.style_index());
                width += c.advance();
            }
        }
        None
    }

    /// Krate patch: whether a point of the border box is in what `overflow` hides.
    fn cuts_off(&self, outside_x: bool, outside_y: bool) -> bool {
        use style::values::computed::Overflow;
        // The overflow of the root and the body is that of the viewport.
        let tag = self.element_data().map(|e| &*e.name.local);
        if matches!(tag, None | Some("html" | "body")) {
            return false;
        }
        let Some(style) = self.primary_styles() else {
            return false;
        };
        (outside_x && style.clone_overflow_x() != Overflow::Visible)
            || (outside_y && style.clone_overflow_y() != Overflow::Visible)
    }

    /// [`hit`](Self::hit), also resolving the innermost overlay scrollbar
    /// thumb under the point into `scrollbar` during the same descent (so
    /// thumb hit-testing shares the exact coordinate handling — transforms
    /// included — of every other hit test).
    pub(crate) fn hit_inner(
        &self,
        x: f32,
        y: f32,
        scale: f64,
        scrollbar: &mut Option<crate::ScrollbarHit>,
    ) -> Option<HitResult> {
        self.hit_with_axes(x, y, scale, scrollbar, Some([false, false]))
    }

    fn hit_with_axes(
        &self,
        x: f32,
        y: f32,
        scale: f64,
        scrollbar: &mut Option<crate::ScrollbarHit>,
        mut reversed: Option<[bool; 2]>,
    ) -> Option<HitResult> {
        use style::computed_values::pointer_events::T as PointerEvents;
        use style::computed_values::visibility::T as Visibility;

        self.tree().work.hit_tested.add(1);

        // Don't hit on visbility:hidden elements
        if let Some(style) = self.primary_styles() {
            if matches!(
                style.clone_visibility(),
                Visibility::Hidden | Visibility::Collapse
            ) {
                return None;
            }
        }

        // pointer-events:none makes this element transparent to hits, but its
        // descendants are still tested (one may restore pointer-events:auto).
        let pointer_events_none = self
            .primary_styles()
            .is_some_and(|style| style.clone_pointer_events() == PointerEvents::None);

        let mut x = x - self.final_layout().location.x + self.scroll_offset().x as f32;
        let mut y = y - self.final_layout().location.y + self.scroll_offset().y as f32;

        if let Some(t) = self.transform().as_deref() {
            if self.hides_backface() {
                return None;
            }
            // Exclude the right and bottom edges in screen space. A reflection
            // exchanges the ends for this node and its descendants. Keep both
            // edges for projections or mixed axes where this rule would lose ink.
            reversed = reversed.and_then(|[rx, ry]| {
                let [a, b, c, d, ..] = t.affine()?.as_coeffs();
                (b == 0. && c == 0.).then_some([rx ^ (a < 0.), ry ^ (d < 0.)])
            });
            let p = t.inverse()?.project(kurbo::Point::new(x as f64 * scale, y as f64 * scale))?;
            x = (p.x / scale) as f32;
            y = (p.y / scale) as f32;
        }

        let size = self.final_layout().size;
        let outside = |axis: usize, value: f32, start: f32, end: f32| {
            value < start || value > end
                || reversed.is_some_and(|flip| value == if flip[axis] { start } else { end })
        };
        let scroll = self.scroll_offset();
        let outside_x = outside(0, x, scroll.x as f32, size.width + scroll.x as f32);
        let outside_y = outside(1, y, scroll.y as f32, size.height + scroll.y as f32);
        let matches_self = !outside_x && !outside_y;

        let layout = self.final_layout();
        let overflow_rect = layout.scrollable_overflow_rect;
        // Not `layout_style()`: hit testing also reaches elements that have no computed styles
        // yet (a pointer event before the first resolve). Those count as left-to-right.
        let is_rtl = self.primary_styles().is_some_and(|style| {
            style.clone_direction() == style::computed_values::direction::T::Rtl
        });
        let (gutter_left, gutter_top) = (is_rtl, false);
        #[cfg(feature = "writing-mode")]
        let (gutter_left, gutter_top) = {
            let wm = self.layout_data().writing_mode;
            if wm.swaps_axes() {
                (wm.block_left_is_end(), wm.direction().is_rtl())
            } else {
                (gutter_left, gutter_top)
            }
        };
        let client_x = layout.border.left
            + if gutter_left {
                layout.scrollbar_size.width
            } else {
                0.0
            };
        let client_y = layout.border.top
            + if gutter_top {
                layout.scrollbar_size.height
            } else {
                0.0
            };
        let matches_content = !(x < overflow_rect.left() + client_x
            || x > overflow_rect.right() + client_x
            || y < overflow_rect.top() + client_y
            || y > overflow_rect.bottom() + client_y);

        let matches_hoisted_content = match &self.stacking_context {
            Some(sc) => {
                // Both the point (after the scroll adjustment above) and the
                // bbox are in this node's unscrolled content coordinates.
                let bbox = sc.hoisted_content_bbox(self.tree(), self.id, scale);
                x >= bbox.left && x <= bbox.right && y >= bbox.top && y <= bbox.bottom
            }
            None => false,
        };

        // `scrollable_overflow` is stored in device (scaled) pixels, whereas the
        // coordinates here are in CSS pixels, so unscale it before comparing.
        let overflow = *self.scrollable_overflow();

        let matches_overflow = x >= (overflow.x0 / scale) as f32
            && x <= (overflow.x1 / scale) as f32
            && y >= (overflow.y0 / scale) as f32
            && y <= (overflow.y1 / scale) as f32;

        if !matches_self && !matches_content && !matches_hoisted_content && !matches_overflow {
            return None;
        }

        // Krate patch: what a box cuts off is not there for the pointer either.
        if !matches_hoisted_content && !matches_self && self.cuts_off(outside_x, outside_y) {
            return None;
        }

        // Descendants overwrite, so the innermost scroll container's thumb
        // wins. Thumb coords are border-box relative (unscrolled).
        if matches_self
            && let Some(sb) = self.scrollbar_at_local(
                (x - self.scroll_offset().x as f32) as f64,
                (y - self.scroll_offset().y as f32) as f64,
            )
        {
            *scrollbar = Some(sb);
            // A classic bar covers no content: what is under it is its box.
            if sb.classic && !pointer_events_none {
                return Some(HitResult {
                    node_id: self.id,
                    x,
                    y,
                    is_text: false,
                });
            }
        }

        // Text clusters and callers of the returned coordinates work in the
        // inline root's content box, but embedded boxes store border-box
        // relative locations like every other child; apply the offset only
        // where content-box coordinates are wanted, or atomic inlines in a
        // padded inline root are hit one padding down and right of where
        // they are painted.
        let content_box_offset = if self.flags.is_inline_root() {
            taffy::Point {
                x: self.final_layout().padding.left + self.final_layout().border.left,
                y: self.final_layout().padding.top + self.final_layout().border.top,
            }
        } else {
            taffy::Point { x: 0.0, y: 0.0 }
        };

        // Positive z_index hoisted children
        if matches_hoisted_content {
            if let Some(hoisted) = &self.stacking_context {
                for hoisted_child in hoisted.pos_z_hoisted_children().rev() {
                    let Some(child) = self.tree().get(hoisted_child.node_id) else {
                        continue;
                    };
                    let pos = hoisted_child.position(self.tree(), self.id);
                    let x = x - pos.x;
                    let y = y - pos.y;
                    if let Some(hit) = child.hit_with_axes(x, y, scale, scrollbar, reversed) {
                        return Some(hit);
                    }
                }
            }
        }

        // Call `.hit()` on each child in turn. If any return `Some` then return that value. Else return `Some(self.id).
        // Krate patch: only the children that can be here
        let paint_children = self.paint_children.borrow();
        let paint_children = paint_children.as_deref().unwrap_or_default();
        let here = taffy::Rect {
            left: x,
            top: y,
            right: x,
            bottom: y,
        };
        let near = self.paint_children_near(paint_children, here, scale);
        for child_id in near
            .into_iter()
            .rev()
            .flat_map(|run| paint_children[run].iter().rev())
        {
            let Some(child) = self.tree().get(*child_id) else {
                continue;
            };
            let child_position = child.taffy_position();
            let mut child_x = x;
            let mut child_y = y;
            if child_position.is_out_of_flow() {
                // Fixed-position children of the root element are positioned
                // against the viewport and do not scroll with it. (A fixed box
                // whose containing block is a transformed ancestor scrolls with
                // that ancestor like any other out-of-flow box.)
                // Krate patch: the root element's layout parent is the
                // document node, so the test is the child's own.
                if child.is_viewport_fixed() {
                    child_x -= self.scroll_offset().x as f32;
                    child_y -= self.scroll_offset().y as f32;
                    let viewport_scroll = self.tree().viewport_scroll();
                    child_x -= viewport_scroll.x as f32;
                    child_y -= viewport_scroll.y as f32;
                }
            } else if let Some(offset) = child.lifted_paint_offset(self.id) {
                child_x -= offset.x;
                child_y -= offset.y;
            }
            if let Some(hit) = child.hit_with_axes(child_x, child_y, scale, scrollbar, reversed) {
                return Some(hit);
            }
        }

        // Negative z_index hoisted children
        if matches_hoisted_content {
            if let Some(hoisted) = &self.stacking_context {
                for hoisted_child in hoisted.neg_z_hoisted_children().rev() {
                    let Some(child) = self.tree().get(hoisted_child.node_id) else {
                        continue;
                    };
                    let pos = hoisted_child.position(self.tree(), self.id);
                    let x = x - pos.x;
                    let y = y - pos.y;
                    if let Some(hit) = child.hit_with_axes(x, y, scale, scrollbar, reversed) {
                        return Some(hit);
                    }
                }
            }
        }

        // Line boxes are clipped to the padding box on axes where overflow is not visible.
        let clips_point = self.primary_styles().is_some_and(|style| {
            let x = x - self.scroll_offset().x as f32;
            let y = y - self.scroll_offset().y as f32;
            (style.clone_overflow_x() != Overflow::Visible
                && outside(0, x, layout.border.left, size.width - layout.border.right))
                || (style.clone_overflow_y() != Overflow::Visible
                    && outside(1, y, layout.border.top, size.height - layout.border.bottom))
        });

        // Inline children
        if self.flags.is_inline_root() {
            let x = x - content_box_offset.x;
            let y = y - content_box_offset.y;
            let element_data = &self.element_data().unwrap();
            if let Some(ild) = element_data.inline_layout_data.as_ref() {
                let layout = &ild.layout;
                let scale = layout.scale();
                let (advance, block) = self.text_point(x, y, ild);

                if !clips_point
                    && let Some((cluster, _side)) =
                        Cluster::from_point_exact(layout, advance * scale, block * scale)
                    && !self.hits_collapsed_space(ild, cluster, advance * scale)
                {
                    let node_id = self
                        .across_inline_space(ild, cluster, advance, block)
                        .unwrap_or(cluster.style().brush.id);
                    if let Some(text_node) = self.tree().get(node_id)
                        && !text_node.primary_styles().is_some_and(|style| {
                            style.clone_pointer_events() == PointerEvents::None
                        })
                    {
                        return Some(HitResult {
                            node_id,
                            x,
                            y,
                            is_text: true,
                        });
                    }
                }
            }
        }

        // Self (this node)
        if matches_self && !pointer_events_none {
            return Some(HitResult {
                node_id: self.id,
                x: x - content_box_offset.x,
                y: y - content_box_offset.y,
                is_text: false,
            });
        }

        None
    }

    /// Find the inline root ancestor of this node (or self if this is an inline root).
    /// Returns None if no inline root ancestor exists.
    pub fn inline_root_ancestor(&self) -> Option<&Node> {
        let mut node = self;
        loop {
            if node.flags.is_inline_root() {
                return Some(node);
            }
            // Krate patch: what is not rendered any more may name an anonymous box that is
            // gone.
            let id = node.layout_parent.get()?;
            node = self.tree().get(id)?;
        }
    }

    fn text_point(&self, x: f32, y: f32, inline: &super::TextLayout) -> (f32, f32) {
        let y = y - inline.block_offset;
        let Some(columns) = super::Columns::for_node(self, 1.0) else {
            return (x, y);
        };
        let (advance, block) = columns.logical_point(f64::from(x), f64::from(y));
        (advance as f32, block as f32)
    }

    /// Get the text byte offset at a given point, using coordinates already transformed
    /// to be relative to this inline root's content box.
    /// Returns Some(byte_offset) if the point hits text, None otherwise.
    pub fn text_offset_at_point(&self, x: f32, y: f32) -> Option<usize> {
        if !self.flags.is_inline_root() {
            return None;
        }

        let element_data = self.element_data()?;
        let inline_layout = element_data.inline_layout_data.as_ref()?;
        let layout = &inline_layout.layout;
        let scale = layout.scale();
        let (x, y) = self.text_point(x, y, inline_layout);

        // Use Parley's cluster hit testing (from_point is more forgiving than from_point_exact)
        let (cluster, side) = Cluster::from_point(layout, x * scale, y * scale)?;

        // Determine byte offset based on which side of the cluster was clicked
        // For LTR text: left side = start of cluster, right side = end of cluster
        // For RTL text: left side = end of cluster, right side = start of cluster
        // Also, explicit line breaks should always use start to avoid cursor appearing on next line
        let is_leading = side == ClusterSide::Left;
        let offset = if cluster.is_rtl() {
            if is_leading {
                cluster.text_range().end
            } else {
                cluster.text_range().start
            }
        } else {
            // LTR text
            if is_leading || cluster.is_line_break() == Some(BreakReason::Explicit) {
                cluster.text_range().start
            } else {
                cluster.text_range().end
            }
        };

        Some(offset)
    }

    /// Whether this node is a non-atomic inline element: one that has no layout box of its
    /// own because it is flattened into the containing inline root's text layout as a style
    /// span.
    pub fn is_non_atomic_inline(&self) -> bool {
        let Some(element) = self.element_data() else {
            return false;
        };
        if self.flags.is_inline_root()
            || crate::layout::replaced::is_inline_box_element(&element.name.local)
        {
            return false;
        }
        self.primary_styles().is_some_and(|styles| {
            let display = styles.clone_display();
            display.outside() == DisplayOutside::Inline && display.inside() == DisplayInside::Flow
        })
    }

    /// Krate patch: the inline-axis margin, border and padding of a non-atomic
    /// inline box, with percentages resolved against `percent_basis` (the width
    /// of the containing block). `None` when no side reserves space.
    pub fn inline_box_sides(
        &self,
        percent_basis: f32,
    ) -> Option<crate::layout::inline::strut::InlineBoxSides> {
        use taffy::{CoreStyle as _, ResolveOrZero as _};

        self.try_stylo_element_data()?.computed_styles()?;
        let style = self.layout_style();
        let basis = Some(percent_basis);
        let resolve = crate::layout::resolve_calc_value;
        let padding = style.padding().resolve_or_zero(basis, resolve);
        let border = style.border().resolve_or_zero(basis, resolve);
        let margin = style.margin().resolve_or_zero(basis, resolve);
        let rtl = self
            .parent
            .and_then(|id| self.with(id).primary_styles())
            .is_some_and(|s| s.writing_mode.direction().is_rtl());
        let left = (margin.left + border.left + padding.left).max(0.0);
        let right = (margin.right + border.right + padding.right).max(0.0);
        if left == 0.0 && right == 0.0 {
            return None;
        }
        let (start, end, start_margin, end_margin) = if rtl {
            (right, left, margin.right, margin.left)
        } else {
            (left, right, margin.left, margin.right)
        };
        Some(crate::layout::inline::strut::InlineBoxSides {
            start,
            end,
            start_margin: start_margin.clamp(0.0, start),
            end_margin: end_margin.clamp(0.0, end),
        })
    }

    /// The node whose box this node's `Layout.location` is relative to: the
    /// `oof_containing_block` for a hoisted out-of-flow box, otherwise the
    /// `layout_parent`.
    pub fn containing_block(&self) -> Option<NodeId> {
        // Krate patch: the containing block an out-of-flow box was hoisted
        // to may have been dropped since (an anonymous block rebuilt while
        // the box was not displayed, as a closed popover's): such a link is
        // not followed.
        self.oof_containing_block()
            .filter(|id| self.tree().get(*id).is_some())
            .or_else(|| self.layout_parent.get())
            .filter(|id| self.tree().get(*id).is_some())
    }

    /// Krate patch: whether this is a `position: fixed` box whose containing
    /// block is the viewport, so that it stays where it is while the
    /// viewport scrolls. A fixed box inside an ancestor that establishes a
    /// containing block for fixed descendants (a transform, a filter,
    /// containment) is hoisted to that ancestor by layout and scrolls with it.
    pub fn is_viewport_fixed(&self) -> bool {
        self.taffy_position() == taffy::Position::Fixed
            && self
                .containing_block()
                .and_then(|id| self.tree().get(id))
                .is_some_and(|cb| cb.is_root_box())
    }

    /// Krate patch: whether this is a sticky box that sticks to the viewport
    /// now.
    pub fn is_stuck_to_viewport(&self) -> bool {
        let sticky = self.element_data().and_then(|el| el.sticky.get());
        sticky.is_some_and(|sticky| sticky.stuck)
            && self.taffy_position() == taffy::Position::Sticky
    }

    /// Krate patch: whether this is the box of the root element: its layout
    /// parent is the document node, or it has none.
    pub fn is_root_box(&self) -> bool {
        match self.containing_block().and_then(|id| self.tree().get(id)) {
            None => true,
            Some(parent) => matches!(parent.data, NodeData::Document(_)),
        }
    }

    /// Krate patch: the offset that keeps a viewport-fixed box in place: the
    /// scroll of the viewport and of the root element, which the walk up the
    /// containing blocks subtracts. Zero for any other box.
    pub fn viewport_fixed_offset(&self) -> crate::util::Point<f32> {
        if !self.is_viewport_fixed() {
            return crate::util::Point { x: 0.0, y: 0.0 };
        }
        let root_scroll = self
            .containing_block()
            .and_then(|id| self.tree().get(id))
            .map(|cb| *cb.scroll_offset())
            .unwrap_or(crate::Point::ZERO);
        let viewport_scroll = self.tree().viewport_scroll();
        crate::util::Point {
            x: (root_scroll.x + viewport_scroll.x) as f32,
            y: (root_scroll.y + viewport_scroll.y) as f32,
        }
    }

    /// Computes the Document-relative coordinates of the `Node`
    pub fn absolute_position(&self, x: f32, y: f32) -> crate::util::Point<f32> {
        // Krate patch: a viewport-fixed box does not move with the scroll.
        let fixed = self.viewport_fixed_offset();
        let x = x + self.final_layout().location.x - self.scroll_offset().x as f32 + fixed.x;
        let y = y + self.final_layout().location.y - self.scroll_offset().y as f32 + fixed.y;

        // Recurse up the positioning hierarchy
        self.containing_block()
            .map(|i| self.with(i).absolute_position(x, y))
            .unwrap_or(crate::util::Point { x, y })
    }

    /// Whether this node can act as an [`offset_parent`](Self::offset_parent): a positioned
    /// element, or one of the elements that always qualify (`body`, `td`, `th`).
    pub(crate) fn is_offset_parent(&self) -> bool {
        let Some(styles) = self.primary_styles() else {
            return false;
        };
        if styles.get_box().position != Position::Static {
            return true;
        }
        self.data.is_element_with_tag_name(&local_name!("body"))
            || self.data.is_element_with_tag_name(&local_name!("td"))
            || self.data.is_element_with_tag_name(&local_name!("th"))
    }

    /// Whether this node is a non-positioned `body` element. When such an element is the
    /// `offsetParent`, `offsetLeft`/`offsetTop` are measured from the initial containing
    /// block origin rather than from the `body`'s padding edge.
    pub(crate) fn is_static_body(&self) -> bool {
        self.data.is_element_with_tag_name(&local_name!("body"))
            && self
                .primary_styles()
                .is_some_and(|styles| styles.get_box().position == Position::Static)
    }

    /// The nearest layout ancestor that is an offset parent, as in CSSOM View's
    /// `offsetParent`.
    pub fn offset_parent(&self) -> Option<&Node> {
        let mut node = self;
        loop {
            node = self.with(node.containing_block()?);
            if node.is_offset_parent() {
                return Some(node);
            }
        }
    }

    /// The per-line-box fragment boxes of a non-atomic inline element, in CSS pixels relative
    /// to the border box of its inline root.
    ///
    /// Returns `None` for nodes that have their own layout box.
    pub fn inline_fragment_boxes(&self) -> Option<impl Iterator<Item = taffy::Rect<f32>> + '_> {
        use parley::PositionedLayoutItem;

        if !self.is_non_atomic_inline() {
            return None;
        }

        let inline_root = self.inline_root_ancestor()?;
        let inline_layout = inline_root.element_data()?.inline_layout_data.as_ref()?;
        let layout = &inline_layout.layout;
        let scale = layout.scale();

        // Walk up the DOM parent chain from `id` to check whether it is (or is
        // inside) the target node, stopping at the inline root.
        let inline_root_id = inline_root.id;
        let is_in_target = move |mut id: NodeId| -> bool {
            loop {
                if id == self.id {
                    return true;
                }
                if id == inline_root_id {
                    return false;
                }
                match self.with(id).parent {
                    Some(parent) => id = parent,
                    None => return false,
                }
            }
        };

        let mode = inline_root.primary_styles()?.writing_mode;
        let root_layout = if mode.is_vertical() {
            inline_root.final_layout()
        } else {
            inline_root.unrounded_layout()
        };
        let content_box_inset = root_layout.padding + root_layout.border;
        let origin_x = content_box_inset.left;
        let origin_y = content_box_inset.top + inline_layout.block_offset;
        let inline_size = if mode.is_vertical() {
            root_layout.content_box_height()
        } else {
            root_layout.size.width - content_box_inset.left - content_box_inset.right
        };

        fn union(acc: &mut Option<taffy::Rect<f32>>, left: f32, top: f32, right: f32, bottom: f32) {
            *acc = Some(match *acc {
                Some(rect) => taffy::Rect {
                    left: rect.left.min(left),
                    top: rect.top.min(top),
                    right: rect.right.max(right),
                    bottom: rect.bottom.max(bottom),
                },
                None => taffy::Rect {
                    left,
                    top,
                    right,
                    bottom,
                },
            });
        }

        // Krate patch: the block extent of a fragment is the content area of
        // the box's font plus its vertical padding and border, as in a
        // browser (CSS 2 section 10.6.1), not the line box. Upstream used the
        // line box, which is taller and is centred elsewhere when the box's
        // font differs from the line's.
        let (block_start_pb, block_end_pb) = {
            use taffy::{CoreStyle as _, ResolveOrZero as _};
            let basis = Some(inline_size);
            let style = self.layout_style();
            let resolve = crate::layout::resolve_calc_value;
            let padding = style.padding().resolve_or_zero(basis, resolve);
            let border = style.border().resolve_or_zero(basis, resolve);
            (padding.top + border.top, padding.bottom + border.bottom)
        };

        // A forced break contributes a newline to the layout but has no
        // painted glyph. Its fragment is the end of the line it terminated.
        let break_byte = if self.data.is_element_with_tag_name(&local_name!("br")) {
            inline_layout
                .sources
                .iter()
                .find(|(_, id)| *id == self.id)
                .map(|(byte, _)| *byte as usize)
        } else {
            None
        };

        // One rect per line box: the union of all of the target's fragments on that line
        Some(layout.lines().filter_map(move |line| {
            let line_metrics = line.metrics();
            let mut line_rect: Option<taffy::Rect<f32>> = None;
            if let Some(byte) = break_byte {
                if !line.text_range().contains(&byte) {
                    return None;
                }
                let start = line_metrics.inline_min_coord + line_metrics.offset;
                let x = start
                    + if layout.is_rtl() {
                        line_metrics.hanging_advance
                    } else {
                        line_metrics.advance - line_metrics.hanging_advance
                    };
                line_rect = Some(taffy::Rect {
                    left: x,
                    right: x,
                    top: line_metrics.content_block_min_coord,
                    bottom: line_metrics.content_block_max_coord,
                });
            }
            // Baseline, ascent and descent of the box's text on this line, and
            // whether they come from its own text (not a descendant's).
            let mut content_area: Option<(f32, f32, f32, bool)> = None;

            for item in line.items() {
                match item {
                    PositionedLayoutItem::GlyphRun(glyph_run) => {
                        if !is_in_target(glyph_run.style().brush.id) {
                            continue;
                        }
                        let x0 = glyph_run.offset();
                        // Krate patch: white space that hangs at the end of
                        // the line is not part of the fragment.
                        let content_end =
                            line_metrics.offset + line_metrics.advance - line_metrics.hanging_advance;
                        // Preserved white space does not hang: it is content.
                        let preserved = self
                            .with(glyph_run.style().brush.id)
                            .primary_styles()
                            .is_some_and(|style| {
                                use style::computed_values::white_space_collapse::T as Collapse;
                                !matches!(
                                    style.clone_white_space_collapse(),
                                    Collapse::Collapse | Collapse::PreserveBreaks
                                )
                            });
                        let x1 = if preserved {
                            x0 + glyph_run.advance()
                        } else {
                            (x0 + glyph_run.advance()).min(content_end.max(x0))
                        };
                        // Use the line box's block extent rather than the
                        // run's font ascent/descent: fonts with small
                        // typographic metrics would otherwise produce rects
                        // that clip the rendered glyphs. This matches the
                        // geometry used for text selection highlights.
                        let y0 = line_metrics.block_min_coord;
                        let y1 = line_metrics.block_max_coord;
                        union(&mut line_rect, x0, y0, x1, y1);
                        let own = glyph_run.style().brush.id == self.id;
                        if content_area.is_none_or(|area| own && !area.3) {
                            let metrics = glyph_run.run().font_metrics();
                            content_area =
                                Some((glyph_run.baseline(), metrics.ascent, metrics.descent, own));
                        }
                    }
                    PositionedLayoutItem::InlineBox(inline_box) => {
                        // Krate patch: a strut is part of its box's border box,
                        // less the margin it also reserves.
                        let (box_node, edge) =
                            crate::layout::inline::strut::decode_box_id(inline_box.id);
                        if let Some(edge) = edge {
                            if !is_in_target(box_node) {
                                continue;
                            }
                            let mut x0 = inline_box.x;
                            let mut x1 = x0 + inline_box.width;
                            if box_node == self.id {
                                use crate::layout::inline::strut::StrutEdge;
                                let sides = self.inline_box_sides(inline_size).unwrap_or_default();
                                match edge {
                                    StrutEdge::Start => x0 += sides.start_margin * scale,
                                    StrutEdge::End => x1 -= sides.end_margin * scale,
                                }
                            }
                            union(
                                &mut line_rect,
                                x0,
                                line_metrics.block_min_coord,
                                x1,
                                line_metrics.block_max_coord,
                            );
                            continue;
                        }
                        if !is_in_target(NodeId::from_u64(inline_box.id)) {
                            continue;
                        }
                        let x0 = inline_box.x;
                        let y0 = inline_box.y;
                        union(
                            &mut line_rect,
                            x0,
                            y0,
                            x0 + inline_box.width,
                            y0 + inline_box.height,
                        );
                    }
                }
            }

            line_rect.map(|mut rect| {
                // Krate patch: an inline with only descendants on this line
                // still uses its own font metrics and vertical alignment. A
                // smaller child or an inline-block cannot shrink the box.
                if content_area.is_none_or(|area| !area.3)
                    && let Some(index) = layout.styles().iter().position(|s| s.brush.id == self.id)
                    && let Ok(index) = u16::try_from(index)
                    && let Some((baseline, metrics)) = line.span_geometry(index)
                {
                    content_area = Some((baseline, metrics.ascent, metrics.descent, true));
                }
                if let Some((baseline, ascent, descent, _)) = content_area {
                    // Blink rounds a font's ascent and descent to whole CSS
                    // pixels for this box.
                    let ascent = (ascent / scale).round() * scale;
                    let descent = (descent / scale).round() * scale;
                    rect.top = baseline - ascent - block_start_pb * scale;
                    rect.bottom = baseline + descent + block_end_pb * scale;
                }
                // Use the same per-column origins as the painter. A vertical-lr
                // column progresses to the right without mirroring its text.
                if mode.is_vertical() {
                    use style::logical_geometry::WritingMode;
                    let offset = inline_layout.block_offset;
                    let y = content_box_inset.top;
                    if mode.contains(WritingMode::WRITING_MODE_SIDEWAYS_LR) {
                        return taffy::Rect {
                            left: origin_x + offset + rect.top / scale,
                            right: origin_x + offset + rect.bottom / scale,
                            top: y + inline_size - rect.right / scale,
                            bottom: y + inline_size - rect.left / scale,
                        };
                    }
                    let right = origin_x + if mode.is_vertical_lr() {
                        (line_metrics.block_min_coord + line_metrics.block_max_coord) / scale + offset
                    } else {
                        root_layout.content_box_width() - offset
                    };
                    return taffy::Rect {
                        left: right - rect.bottom / scale,
                        right: right - rect.top / scale,
                        top: y + rect.left / scale,
                        bottom: y + rect.right / scale,
                    };
                }
                taffy::Rect {
                    left: origin_x + rect.left / scale,
                    top: origin_y + rect.top / scale,
                    right: origin_x + rect.right / scale,
                    bottom: origin_y + rect.bottom / scale,
                }
            })
        }))
    }

    /// CSSOM View's `offsetLeft`/`offsetTop`: the offset of this node's border box from the
    /// padding edge of its [`offset_parent`](Self::offset_parent).
    pub fn offset_top_left(&self) -> crate::util::Point<f32> {
        let mut x = 0.0;
        let mut y = 0.0;
        let mut current = self;

        // Non-atomic inlines have no layout box of their own: start from the first
        // fragment box (relative to the inline root's border box) and continue the
        // walk from the inline root.
        if let Some(mut fragments) = self.inline_fragment_boxes() {
            if let Some(first) = fragments.next() {
                x += first.left;
                y += first.top;
            }
            let Some(inline_root) = self.inline_root_ancestor() else {
                return crate::util::Point { x, y };
            };
            if inline_root.is_offset_parent() && !inline_root.is_static_body() {
                let border = inline_root.final_layout().border;
                return crate::util::Point {
                    x: x - border.left,
                    y: y - border.top,
                };
            }
            current = inline_root;
        }

        loop {
            let layout = current.final_layout();
            x += layout.location.x;
            y += layout.location.y;

            let Some(parent_id) = current.containing_block() else {
                break;
            };
            let parent = self.with(parent_id);
            if parent.is_offset_parent() && !parent.is_static_body() {
                let border = parent.final_layout().border;
                x -= border.left;
                y -= border.top;
                break;
            }
            current = parent;
        }
        crate::util::Point { x, y }
    }

    /// CSSOM View's `clientWidth`: the width of the padding box (border box minus
    /// borders and scrollbar)
    pub fn client_width(&self) -> f32 {
        let layout = self.final_layout();
        layout.size.width
            - layout.border.left
            - layout.border.right
            - layout.scrollbar_size.width
            - self.extra_scrollbar_room().0
    }

    /// CSSOM View's `clientHeight`: the height of the padding box (border box minus
    /// borders and scrollbar)
    pub fn client_height(&self) -> f32 {
        let layout = self.final_layout();
        layout.size.height
            - layout.border.top
            - layout.border.bottom
            - layout.scrollbar_size.height
            - self.extra_scrollbar_room().1
    }

    /// CSSOM View's `scrollWidth`: the width of the node's content, including
    /// content not visible due to overflow
    pub fn scroll_width(&self) -> f32 {
        self.cssom_scroll_size().width
    }

    /// CSSOM View's `scrollHeight`: the height of the node's content, including
    /// content not visible due to overflow
    pub fn scroll_height(&self) -> f32 {
        self.cssom_scroll_size().height
    }

    fn cssom_scroll_size(&self) -> taffy::Size<f32> {
        let layout = self.final_layout();
        if self.primary_styles().is_none() {
            return taffy::Size {
                width: self.client_width() + layout.scroll_width(),
                height: self.client_height() + layout.scroll_height(),
            };
        }
        let overflow = taffy::CoreStyle::overflow(&self.layout_style());
        if overflow.x.is_scroll_container() || overflow.y.is_scroll_container() {
            return taffy::Size {
                width: self.client_width() + layout.scroll_width(),
                height: self.client_height() + layout.scroll_height(),
            };
        }

        // Non-scroll containers retain both sides for propagation and hit testing, but do not
        // carry scroll-origin flags. CSSOM still measures their scrolling area from its origin.
        let mut inline = false;
        let mut block = false;
        let mut vertical = false;
        if let Some(style) = self.primary_styles() {
            let wm = style.writing_mode;
            inline = wm.direction().is_rtl();
            block = wm.block_left_is_end();
            vertical = wm.swaps_axes();
            if self.taffy_display() == taffy::Display::Flex {
                let position = style.get_position();
                let row = matches!(
                    position.flex_direction,
                    FlexDirection::Row | FlexDirection::RowReverse
                );
                let reverse = matches!(
                    position.flex_direction,
                    FlexDirection::RowReverse | FlexDirection::ColumnReverse
                );
                let wrap_reverse = position
                    .flex_wrap
                    .contains(style::values::computed::FlexWrap::WRAP_REVERSE);
                inline ^= if row { reverse } else { wrap_reverse };
                block ^= if row { wrap_reverse } else { reverse };
            }
        }
        let (reverse_x, reverse_y) = if vertical {
            (block, inline)
        } else {
            (inline, block)
        };
        let overflow = layout.scrollable_overflow_rect;
        taffy::Size {
            width: if reverse_x {
                self.client_width() - overflow.left()
            } else {
                self.client_width().max(overflow.right())
            },
            height: if reverse_y {
                self.client_height() - overflow.top()
            } else {
                self.client_height().max(overflow.bottom())
            },
        }
    }

    /// Signed CSSOM scroll offsets, with zero at the initial scroll position.
    pub(crate) fn scroll_range(&self) -> (crate::Point<f64>, crate::Point<f64>) {
        let layout = self.final_layout();
        let reversed = layout.scrollable_overflow_rect.is_reversed();
        let width = layout.scroll_width() as f64;
        let height = layout.scroll_height() as f64;
        (
            crate::Point {
                x: if reversed.x { -width } else { 0.0 },
                y: if reversed.y { -height } else { 0.0 },
            },
            crate::Point {
                x: if reversed.x { 0.0 } else { width },
                y: if reversed.y { 0.0 } else { height },
            },
        )
    }

    /// Whether the node is a scroll container: its `overflow` is not `visible` or `clip` on
    /// at least one axis.
    pub fn is_scroll_container(&self) -> bool {
        self.primary_styles().is_some_and(|styles| {
            let box_style = styles.get_box();
            box_style.overflow_x.is_scrollable() || box_style.overflow_y.is_scrollable()
        })
    }

    /// Whether the node's `overscroll-behavior` stops scroll chaining on each axis.
    /// `contain` and `none` both do, as Blitz draws no overscroll effect.
    pub(crate) fn contains_overscroll(&self) -> crate::Point<bool> {
        use style::values::computed::OverscrollBehavior;
        let contains = |behavior| {
            matches!(
                behavior,
                OverscrollBehavior::Contain | OverscrollBehavior::None
            )
        };
        match self.primary_styles() {
            Some(styles) => crate::Point {
                x: contains(styles.get_box().overscroll_behavior_x),
                y: contains(styles.get_box().overscroll_behavior_y),
            },
            None => crate::Point { x: false, y: false },
        }
    }

    /// Does the node generate any boxes? (e.g. `getClientRects()` returns an empty
    /// list for boxless nodes, such as `display: none`, `display: contents`, or
    /// detached elements)
    pub fn has_boxes(&self) -> bool {
        self.flags.is_in_document()
            && !self.display_style().is_some_and(|display| {
                matches!(
                    display.inside(),
                    style::values::specified::box_::DisplayInside::None
                        | style::values::specified::box_::DisplayInside::Contents
                )
            })
    }

    /// Creates a synthetic click event
    pub fn synthetic_click_event(&self, mods: Modifiers) -> DomEventData {
        DomEventData::Click(self.synthetic_click_event_data(mods))
    }

    pub fn synthetic_click_event_data(&self, mods: Modifiers) -> BlitzPointerEvent {
        let absolute_position = self.absolute_position(0.0, 0.0);
        let x = absolute_position.x + (self.final_layout().size.width / 2.0);
        let y = absolute_position.y + (self.final_layout().size.height / 2.0);

        BlitzPointerEvent {
            id: BlitzPointerId::MOUSE,
            is_primary: true,
            coords: PointerCoords {
                page_x: x,
                page_y: y,

                // TODO: should these be different?
                screen_x: x,
                screen_y: y,
                client_x: x,
                client_y: y,
            },
            mods,
            button: Default::default(),
            buttons: Default::default(),
            details: Default::default(),
            element: Default::default(),
            active_pointers: Default::default(),
        }
    }
}

/// It might be wrong to expose this since what does *equality* mean outside the dom?
impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Node {}

impl std::fmt::Debug for Node {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // FIXME: update to reflect changes to fields
        f.debug_struct("NodeData")
            .field("parent", &self.parent)
            .field("id", &self.id)
            .field("is_inline_root", &self.flags.is_inline_root())
            .field("children", &self.children)
            .field("layout_children", &self.layout_children.borrow())
            // .field("style", &self.style)
            .field("node", &self.data)
            .field("stylo_element_data", &self.try_stylo_element_data())
            // .field("unrounded_layout", &self.unrounded_layout)
            // .field("final_layout", &self.final_layout)
            .finish()
    }
}

/// Whether a box with `style` is out of flow: Taffy positions it from its containing
/// block's hoisted child list rather than from its parent (`display: none` boxes generate
/// no box and are never hoisted).
pub(crate) fn style_is_out_of_flow(style: &ComputedValues) -> bool {
    let box_style = style.get_box();
    matches!(box_style.position, Position::Absolute | Position::Fixed)
        && !box_style.display.is_none()
}

#[cfg(test)]
mod test {
    use style_dom::ElementState;

    use crate::{Attribute, BaseDocument, DocumentConfig, ElementData, NodeData, qual_name};

    #[test]
    fn create_node_with_disabled_attr() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let node = document.create_node(NodeData::Element(Box::new(ElementData::new(
            qual_name!("button"),
            vec![Attribute {
                name: qual_name!("disabled"),
                value: "".into(),
            }],
        ))));
        let node = document.get_node(node).unwrap();

        assert!(
            node.element_state().contains(ElementState::DISABLED),
            "form node is disabled"
        );
        assert!(
            !node.element_state().contains(ElementState::ENABLED),
            "form node is not enabled"
        );
    }

    #[test]
    fn ignore_disabled_attr_content() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let node = document.create_node(NodeData::Element(Box::new(ElementData::new(
            qual_name!("button"),
            vec![Attribute {
                name: qual_name!("disabled"),
                value: "false".into(),
            }],
        ))));
        let node = document.get_node(node).unwrap();

        assert!(
            node.element_state().contains(ElementState::DISABLED),
            "form node is disabled"
        );
        assert!(
            !node.element_state().contains(ElementState::ENABLED),
            "form node is not enabled"
        );
    }

    #[test]
    fn create_node_with_ignored_disable() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let node = document.create_node(NodeData::Element(Box::new(ElementData::new(
            qual_name!("a"),
            vec![Attribute {
                name: qual_name!("disabled"),
                value: "".into(),
            }],
        ))));
        let node = document.get_node(node).unwrap();

        assert!(
            !node.element_state().contains(ElementState::DISABLED),
            "Non form node cannot be disabled"
        );
        assert!(
            !node.element_state().contains(ElementState::ENABLED),
            "Non form node cannot be enabled"
        );
    }

    #[test]
    fn create_empty_enabled_node() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let node = document.create_node(NodeData::Element(Box::new(ElementData::new(
            qual_name!("button"),
            vec![],
        ))));
        let node = document.get_node(node).unwrap();

        assert!(
            node.element_state().contains(ElementState::ENABLED),
            "Button should be enabled by default"
        );
    }
}
