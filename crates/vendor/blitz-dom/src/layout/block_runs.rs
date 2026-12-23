//! Krate patch: block containers with many children, a few of which changed.
//!
//! Taffy's block layout asks every child for its styles and its layout, also when
//! it has them all, and writes each one's place. For a row put into a list of ten
//! thousand that is all the work of the list again.
//!
//! What a child contributes to the layout of the container was noted when it was
//! placed: how far it is from its neighbours and what margins it has. A run of
//! children of which none changed is handed to Taffy as one box that is as high
//! as the run was, so that the algorithm stays Taffy's, with its margins that
//! collapse. The first and the last child of the run stay children of their own:
//! only their margins meet those of a box outside of the run. Afterwards the run is
//! moved by as much as its first child was, or left alone.
//!
//! A child is only taken into a run if it is plain: a block in the flow that is not
//! positioned, with a height, without floats, boxes out of the flow or contents
//! that reach out of it.

use blitz_traits::node_id::NodeId as DomNodeId;
use style::Atom;
use style::properties::ComputedValues;
use style::servo_arc::Arc as ServoArc;
use stylo_taffy::TaffyStyloStyle;
use taffy::prelude::*;
use taffy::{
    Baselines, BlockContainerStyle as _, BlockContext, BlockItemStyle, BoxGenerationMode, BoxSizing, CalcHandle, Clear,
    CollapsibleMarginSet, Contain, ContainingBlockClaims, CoreStyle, Direction, Float,
    LayoutBlockContainer, LayoutInput, LayoutOutput, LayoutPartialTree, Overflow, Point,
    ResolveOrZero as _, RunMode, ScrollableOverflow, SizingMode, TextAlign, TraversePartialTree,
    compute_block_layout,
};

use super::LayoutPassState;
use crate::marks::{PLAIN, RELAYOUT, UNROUNDED};
use crate::node::ComputedStyleRef;
use crate::{dom_node_id, taffy_node_id};

/// Containers with fewer children are laid out as a whole.
const MANY: usize = 128;
/// Children that did not change, and fewer next to each other, are not worth a run.
const RUN: usize = 8;

/// A child as it was placed.
#[derive(Clone, Copy)]
struct Child {
    id: DomNodeId,
    top: f32,
    height: f32,
    /// Its right edge.
    right: f32,
    /// Its margins, with those that collapse through its edges.
    margin_top: CollapsibleMarginSet,
    margin_bottom: CollapsibleMarginSet,
    kind: Kind,
    has_baseline: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Only its place, its height and its margins matter to the container.
    Plain,
    /// It has no box.
    Hidden,
    Other,
}

/// The children of a container as they were placed, and what for.
pub(crate) struct Placed {
    inputs: LayoutInput,
    /// The styles of the container.
    style: ServoArc<ComputedValues>,
    scale: f32,
    children: Vec<Child>,
}

/// A part of the children of a container, by their places in its list.
#[derive(Clone, Copy, Debug)]
enum Part {
    One(usize),
    /// As many children as `len`, which are those of `Placed::children` from
    /// `was_from` on, go in as one box of this size.
    Run {
        len: usize,
        was_from: usize,
        size: Size<f32>,
    },
}

/// No node has such an id: the versions of slots that are in use are odd.
const RUN_ID: u64 = 0xffff_fffe_0000_0000;

fn run_of(id: NodeId) -> Option<usize> {
    let id = u64::from(id);
    (id >= RUN_ID && id < RUN_ID + (1 << 32)).then(|| (id - RUN_ID) as usize)
}

/// The container for Taffy, with runs for children.
struct Runs<'a, 'doc> {
    doc: &'a mut LayoutPassState<'doc>,
    container: NodeId,
    ids: Vec<DomNodeId>,
    parts: Vec<Part>,
    /// The next part to be laid out, and then to be placed. They come in order.
    next: usize,
    /// Notes of the children, by their places. Only of those that were laid out.
    noted: Vec<Option<Child>>,
    /// The padding box of the container, from its left border edge.
    inside: (f32, f32),
}

impl crate::BaseDocument {
    /// The children of the box were placed in another way, or will be.
    pub(crate) fn forget_block_runs(&mut self, id: DomNodeId) {
        if !self.nodes.block_runs.is_empty() {
            self.nodes.block_runs.remove(&id);
        }
    }
}

impl LayoutPassState<'_> {
    pub(super) fn layout_block(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        let count = self.child_count(node_id);
        let is_eligible = count >= MANY
            && inputs.known_dimensions.width.is_some()
            && inputs.sizing_mode == SizingMode::InherentSize
            && inputs.run_mode != RunMode::PerformHiddenLayout
            && block_ctx.as_ref().is_none_or(|context| !context.has_floats());
        let id = dom_node_id(node_id);
        if !is_eligible {
            if inputs.run_mode != RunMode::ComputeSize {
                self.forget_block_runs(id);
            }
            return compute_block_layout(self, node_id, inputs, block_ctx);
        }

        let node = &self.nodes[id];
        let Some(style) = node.primary_styles().map(|style| (*style).clone()) else {
            return compute_block_layout(self, node_id, inputs, block_ctx);
        };
        let ids: Vec<DomNodeId> = {
            let children = node.layout_children.borrow();
            children.as_ref().map(|c| c.to_vec()).unwrap_or_default()
        };
        let edges = {
            let style = node.layout_style();
            // A run is as wide as its children reach from the left.
            let is_from_the_left = style.direction() == Direction::Ltr
                && style.text_align() == TextAlign::Auto
                && style.justify_items() == AlignItems::NORMAL;
            let basis = inputs.parent_size.width;
            let border = style.border().resolve_or_zero(basis, super::resolve_calc_value);
            let padding = style.padding().resolve_or_zero(basis, super::resolve_calc_value);
            let scrollbar = match style.overflow().y {
                Overflow::Scroll => style.scrollbar_width(),
                _ => 0.0,
            };
            let width = inputs.known_dimensions.width.unwrap_or(0.0);
            let inside = (border.left, width - border.right - scrollbar);
            is_from_the_left.then_some((inside, border.left + padding.left))
        };
        let Some((inside, start)) = edges else {
            self.forget_block_runs(id);
            return compute_block_layout(self, node_id, inputs, block_ctx);
        };
        let scale = self.viewport.scale();
        let placing = inputs.run_mode == RunMode::PerformLayout;
        let before = self.nodes.block_runs.remove(&id);
        let is_as_before = before.as_deref().is_some_and(|placed| {
            // A height only matters to children with a height in percent.
            let height = |inputs: &LayoutInput| {
                let known = inputs.known_dimensions.height;
                known.filter(|_| inputs.known_dimensions_are_definite.height)
            };
            let was = &placed.inputs;
            was.known_dimensions.width == inputs.known_dimensions.width
                && was.parent_size == inputs.parent_size
                && height(was) == height(&inputs)
                && ServoArc::ptr_eq(&placed.style, &style)
                && placed.scale == scale
        });
        let parts = match before.as_deref() {
            Some(before) if is_as_before => self.runs(&ids, &before.children, start),
            _ => (0..ids.len()).map(Part::One).collect(),
        };

        let mut runs = Runs {
            noted: vec![None; if placing { ids.len() } else { 0 }],
            doc: self,
            container: node_id,
            ids,
            parts,
            next: 0,
            inside,
        };
        let output = compute_block_layout(&mut runs, node_id, inputs, block_ctx);
        if !placing {
            // Only to be measured: what was noted still holds.
            if let Some(before) = before {
                self.nodes.block_runs.insert(id, before);
            }
            return output;
        }

        let Runs {
            ids, parts, noted, ..
        } = runs;
        let was = before.map(|before| before.children).unwrap_or_default();
        let mut children: Vec<Child> = Vec::with_capacity(ids.len());
        for part in &parts {
            match *part {
                Part::One(at) => {
                    let child = noted[at].unwrap_or(Child::other(ids[at]));
                    self.nodes.marks.unset(child.id, RELAYOUT);
                    children.push(child);
                }
                Part::Run { len, was_from, .. } => {
                    let ahead = was[was_from - 1].top;
                    let moved = children.last().map_or(0.0, |child| child.top - ahead);
                    let run = &was[was_from..was_from + len];
                    self.move_run(run, moved, &mut children);
                }
            }
        }
        let placed = Placed {
            inputs,
            style,
            scale,
            children,
        };
        self.nodes.block_runs.insert(id, Box::new(placed));
        output
    }

    /// The children as they are handed to Taffy. `start` is where the content of the
    /// container begins.
    fn runs(&self, ids: &[DomNodeId], was: &[Child], start: f32) -> Vec<Part> {
        /// How far to look for the place a child had before.
        const NEAR: usize = 32;

        let mut parts = Vec::new();
        let (mut at, mut place) = (0, 0);
        // Children that were put in a new order are searched for a few times only.
        let mut searches = 16;
        // The first child with a baseline is asked for it. After these there is none.
        let baselines = was.iter().rposition(|child| child.has_baseline).map_or(0, |at| at + 1);
        while at < ids.len() {
            let is_at = |place: usize| was.get(place).is_some_and(|child| child.id == ids[at]);
            if !is_at(place) {
                let near = (place + 1..place + NEAR).find(|place| is_at(*place));
                let is_new = self.nodes.marks.of(ids[at]) & RELAYOUT != 0;
                if let Some(near) = near {
                    place = near;
                } else if !is_new && searches > 0 {
                    searches -= 1;
                    place = was.iter().position(|child| child.id == ids[at]).unwrap_or(place);
                }
            }
            let is_kept = |n: &usize| {
                was.get(place + n).is_some_and(|child| {
                    ids.get(at + n) == Some(&child.id)
                        && child.kind != Kind::Other
                        && self.nodes.marks.of(child.id) & RELAYOUT == 0
                })
            };
            let len = (0..).take_while(is_kept).count();
            if len == 0 {
                place += usize::from(is_at(place));
                parts.push(Part::One(at));
                at += 1;
                continue;
            }
            let kept = &was[place..place + len];
            // The ends of a run have boxes, and the first a baseline.
            let is_first = |child: &Child| {
                child.kind == Kind::Plain && (child.has_baseline || place >= baselines)
            };
            let first = kept.iter().position(is_first).unwrap_or(len);
            let last = kept.iter().rposition(|child| child.kind == Kind::Plain).unwrap_or(0);
            let height = (last >= first + RUN).then(|| {
                let (a, b) = (&kept[first], &kept[last]);
                let apart = b.top - (a.top + a.height);
                apart - a.margin_bottom.resolve() - b.margin_top.resolve()
            });
            if let Some(height) = height.filter(|height| *height > 0.0) {
                let edges = kept[first + 1..last].iter().map(|child| child.right);
                let width = edges.fold(start, f32::max) - start;
                parts.extend((at..=at + first).map(Part::One));
                parts.push(Part::Run {
                    len: last - first - 1,
                    was_from: place + first + 1,
                    size: Size { width, height },
                });
                parts.extend((at + last..at + len).map(Part::One));
            } else {
                parts.extend((at..at + len).map(Part::One));
            }
            at += len;
            place += len;
        }
        parts
    }

    /// Moves the children of a run, and notes where they are now.
    fn move_run(&mut self, run: &[Child], moved: f32, into: &mut Vec<Child>) {
        if moved == 0.0 {
            into.extend_from_slice(run);
            return;
        }
        for child in run {
            let mut child = *child;
            if child.kind != Kind::Hidden {
                child.top += moved;
                self.nodes[child.id].unrounded_layout_mut().location.y = child.top;
                self.nodes.marks.set(child.id, UNROUNDED);
            }
            into.push(child);
        }
    }
}

impl Child {
    fn other(id: DomNodeId) -> Self {
        Self {
            id,
            top: 0.0,
            height: 0.0,
            right: 0.0,
            margin_top: CollapsibleMarginSet::ZERO,
            margin_bottom: CollapsibleMarginSet::ZERO,
            kind: Kind::Other,
            has_baseline: false,
        }
    }
}

impl Runs<'_, '_> {
    /// The size of a run, if the node is one.
    fn size_of_run(&self, id: NodeId) -> Option<Size<f32>> {
        match self.parts[run_of(id)?] {
            Part::Run { size, .. } => Some(size),
            Part::One(_) => None,
        }
    }

    /// The place of a child, which is most often the one after the last.
    fn place_of(&mut self, id: DomNodeId) -> Option<usize> {
        let is_it = |part: &Part| matches!(part, Part::One(at) if self.ids[*at] == id);
        let (before, rest) = self.parts.split_at(self.next.min(self.parts.len()));
        let part = match rest.iter().position(is_it) {
            Some(ahead) => before.len() + ahead,
            None => before.iter().position(is_it)?,
        };
        self.next = part + 1;
        match self.parts[part] {
            Part::One(at) => Some(at),
            Part::Run { .. } => None,
        }
    }

    /// Notes what a child told when it was laid out.
    fn note(&mut self, id: NodeId, inputs: &LayoutInput, output: &LayoutOutput, floats: bool) {
        if self.noted.is_empty() || inputs.run_mode != RunMode::PerformLayout {
            return;
        }
        let id = dom_node_id(id);
        let Some(at) = self.place_of(id) else { return };
        if self.noted[at].is_some_and(|child| child.kind == Kind::Hidden) {
            return;
        }
        let overflow = output.scrollable_overflow_rect.rect();
        let is_plain = self.doc.nodes.marks.of(id) & PLAIN != 0
            && !floats
            && !output.margins_can_collapse_through
            && output.size.height > 0.0
            && output.oof_candidates.is_empty()
            && overflow.left >= 0.0
            && overflow.top >= 0.0
            && overflow.right <= output.size.width
            && overflow.bottom <= output.size.height;
        self.noted[at] = Some(Child {
            height: output.size.height,
            margin_top: output.top_margin,
            margin_bottom: output.bottom_margin,
            kind: if is_plain { Kind::Plain } else { Kind::Other },
            has_baseline: output.baselines.first.is_some(),
            ..Child::other(id)
        });
    }
}

impl TraversePartialTree for Runs<'_, '_> {
    type ChildIter<'a>
        = std::vec::IntoIter<NodeId>
    where
        Self: 'a;

    fn child_ids(&self, node_id: NodeId) -> Self::ChildIter<'_> {
        debug_assert_eq!(node_id, self.container);
        let ids = self.parts.iter().enumerate().map(|(n, part)| match part {
            Part::One(at) => taffy_node_id(self.ids[*at]),
            Part::Run { .. } => NodeId::from(RUN_ID + n as u64),
        });
        ids.collect::<Vec<_>>().into_iter()
    }

    fn child_count(&self, _: NodeId) -> usize {
        self.parts.len()
    }

    fn get_child_id(&self, _: NodeId, index: usize) -> NodeId {
        match self.parts[index] {
            Part::One(at) => taffy_node_id(self.ids[at]),
            Part::Run { .. } => NodeId::from(RUN_ID + index as u64),
        }
    }
}

impl LayoutPartialTree for Runs<'_, '_> {
    type CoreContainerStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    type CustomIdent = Atom;

    fn get_core_container_style(&self, node_id: NodeId) -> Self::CoreContainerStyle<'_> {
        self.doc.get_core_container_style(node_id)
    }

    fn resolve_calc_value(&self, calc: CalcHandle, basis: f32) -> f32 {
        super::resolve_calc_value(calc, basis)
    }

    fn set_unrounded_layout(&mut self, node_id: NodeId, layout: &Layout) {
        if run_of(node_id).is_some() {
            return;
        }
        self.doc.set_unrounded_layout(node_id, layout);
        if self.noted.is_empty() {
            return;
        }
        let id = dom_node_id(node_id);
        let Some(at) = self.place_of(id) else { return };
        let Some(child) = &mut self.noted[at] else {
            self.noted[at] = Some(Child {
                kind: Kind::Hidden,
                ..Child::other(id)
            });
            return;
        };
        child.top = layout.location.y;
        child.margin_top = child.margin_top.collapse_with_margin(layout.margin.top);
        child.margin_bottom = child.margin_bottom.collapse_with_margin(layout.margin.bottom);
        let (left, right) = (layout.location.x, layout.location.x + layout.size.width);
        child.right = right;
        if left < self.inside.0 || right > self.inside.1 {
            child.kind = Kind::Other;
        }
    }

    fn compute_child_layout(&mut self, node_id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        if let Some(size) = self.size_of_run(node_id) {
            return run_output(size);
        }
        let output = self.doc.compute_child_layout(node_id, inputs);
        self.note(node_id, &inputs, &output, false);
        output
    }
}

/// The layout of a run is that of an empty box of its size.
fn run_output(size: Size<f32>) -> LayoutOutput {
    LayoutOutput::from_sizes_and_baselines(
        size,
        ScrollableOverflow::new(
            taffy::Rect {
                left: 0.0,
                top: 0.0,
                right: size.width,
                bottom: size.height,
            },
            Point { x: false, y: false },
        ),
        Baselines::NONE,
    )
}

impl LayoutBlockContainer for Runs<'_, '_> {
    type BlockContainerStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    type BlockItemStyle<'a>
        = ItemStyle<'a>
    where
        Self: 'a;

    fn get_block_container_style(&self, node_id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.doc.get_block_container_style(node_id)
    }

    fn get_block_child_style(&self, child: NodeId) -> Self::BlockItemStyle<'_> {
        match run_of(child) {
            Some(_) => ItemStyle::Run,
            None => ItemStyle::Child(self.doc.get_block_child_style(child)),
        }
    }

    fn compute_block_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        mut block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        if let Some(size) = self.size_of_run(node_id) {
            return run_output(size);
        }
        let context = block_ctx.as_deref_mut();
        let output = self.doc.compute_block_child_layout(node_id, inputs, context);
        let floats = block_ctx.is_some_and(|context| context.has_floats());
        self.note(node_id, &inputs, &output, floats);
        output
    }
}

/// The style of a child, or that of a run: a block without any.
pub(super) enum ItemStyle<'a> {
    Child(TaffyStyloStyle<ComputedStyleRef<'a>>),
    Run,
}

const PLAIN_STYLE: taffy::Style<Atom> = taffy::Style::DEFAULT;

macro_rules! item_style {
    ($($name:ident: $type:ty = $run:expr;)*) => {
        $(
            #[inline]
            fn $name(&self) -> $type {
                match self {
                    Self::Child(style) => style.$name(),
                    Self::Run => $run,
                }
            }
        )*
    };
}

impl CoreStyle for ItemStyle<'_> {
    type CustomIdent = Atom;

    item_style! {
        box_generation_mode: BoxGenerationMode = BoxGenerationMode::Normal;
        is_block: bool = true;
        is_compressible_replaced: bool = false;
        is_replaced: bool = false;
        box_sizing: BoxSizing = BoxSizing::BorderBox;
        direction: Direction = Direction::Ltr;
        overflow: Point<Overflow> = PLAIN_STYLE.overflow;
        scrollbar_width: f32 = 0.0;
        position: Position = PLAIN_STYLE.position;
        inset: Rect<LengthPercentageAuto> = PLAIN_STYLE.inset;
        is_containing_block: ContainingBlockClaims = ContainingBlockClaims { absolute: false, fixed: false };
        size: Size<Dimension> = PLAIN_STYLE.size;
        min_size: Size<LengthPercentageAuto> = PLAIN_STYLE.min_size;
        max_size: Size<LengthPercentageAuto> = PLAIN_STYLE.max_size;
        aspect_ratio: Option<f32> = None;
        margin: Rect<LengthPercentageAuto> = PLAIN_STYLE.margin;
        padding: Rect<LengthPercentage> = PLAIN_STYLE.padding;
        border: Rect<LengthPercentage> = PLAIN_STYLE.border;
        contain: Contain = Contain::NONE;
    }
}

impl BlockItemStyle for ItemStyle<'_> {
    item_style! {
        is_table: bool = false;
        align_self: Option<AlignSelf> = None;
        justify_self: Option<AlignSelf> = None;
        float: Float = Float::None;
        clear: Clear = Clear::None;
    }

    fn align_content(&self) -> AlignContent {
        match self {
            Self::Child(style) => BlockItemStyle::align_content(style),
            Self::Run => AlignContent::NORMAL,
        }
    }
}
