//! Enable the dom to lay itself out using taffy
//!
//! In servo, style and layout happen together during traversal
//! However, in Blitz, we do a style pass then a layout pass.
//! This is slower, yes, but happens fast enough that it's not a huge issue.

use crate::marks::{FLOATS_OUT, LIFTS};
use crate::node::{ComputedStyleRef, ImageData, NodeData, SpecialElementData};
use crate::{document::BaseDocument, dom_node_id, marks, node::Node, taffy_node_id};
use blitz_traits::node_id::NodeId as DomNodeId;
use markup5ever::{LocalName, local_name};
use std::cell::Ref;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use style::Atom;
use style::values::computed::CSSPixelLength;
use style::values::computed::length_percentage::CalcLengthPercentage;
use stylo_taffy::CopyStyleGetters;
use stylo_taffy::TaffyStyloStyle;
use taffy::{
    AxisStaticEdge, AxisStaticPosition, BlockContext, CalcHandle, Clear, CoreStyle as _,
    DetailedLayoutInfo, FlexDirection, LayoutContainingBlock, LayoutPartialTree, MaybeMath as _,
    NodeId, OofCandidate, ResolveOrZero, RoundTree, RunMode, TraversePartialTree, TraverseTree,
    compute_block_layout, compute_cached_layout, compute_flexbox_layout, compute_grid_layout,
    compute_leaf_layout, compute_oof_layout, prelude::*,
};

pub(crate) mod block_runs;
pub(crate) mod cache;
pub(crate) mod construct;
pub(crate) mod damage;
pub(crate) mod inline;
pub(crate) mod list;
pub(crate) mod paint_index;
pub(crate) mod paint_tree;
pub(crate) mod replaced;
pub(crate) mod round;
pub(crate) mod sticky;
pub(crate) mod table;
pub(crate) mod text_transform;
#[cfg(feature = "writing-mode")]
pub(crate) mod writing_mode;

use self::replaced::{
    IntrinsicSizes, ReplacedContext, compute_replaced_layout, is_replaced_element,
};
use self::table::TableTreeWrapper;

// Krate patch: HTML uses the text state for a missing or invalid type.
// Keep construction, font measurement and leaf layout on the same path.
fn uses_text_editor(kind: Option<&str>) -> bool {
    let Some(kind) = kind else { return true };
    ![
        "hidden", "date", "month", "week", "time", "datetime-local", "range",
        "color", "checkbox", "radio", "file", "submit", "image", "reset", "button",
    ].iter().any(|name| kind.eq_ignore_ascii_case(name))
}

/// The default object size for replaced elements
/// (https://drafts.csswg.org/css-images/#default-object-size).
const DEFAULT_OBJECT_SIZE: taffy::Size<f32> = taffy::Size {
    width: 300.0,
    height: 150.0,
};

/// The intrinsic dimensions and default object size for a replaced element
/// whose intrinsic dimensions are determined by its tag: an image with no
/// loaded resource has no intrinsic dimensions and a zero default object size;
/// a canvas has an intrinsic size and aspect ratio given by its width/height
/// attributes (defaulting to 300x150); other replaced elements (video, iframe,
/// embed) have no intrinsic dimensions and the 300x150 default object size.
fn tag_intrinsic_sizes(
    tag_name: &LocalName,
    attr_size: taffy::Size<Option<f32>>,
) -> (IntrinsicSizes, taffy::Size<f32>) {
    if *tag_name == local_name!("img") || *tag_name == local_name!("svg") {
        return (IntrinsicSizes::default(), taffy::Size::ZERO);
    }
    if *tag_name == local_name!("canvas") {
        let width = attr_size.width.unwrap_or(300.0);
        let height = attr_size.height.unwrap_or(150.0);
        return (
            IntrinsicSizes {
                width: Some(width),
                height: Some(height),
                ratio: Some(width / height),
            },
            DEFAULT_OBJECT_SIZE,
        );
    }
    (IntrinsicSizes::default(), DEFAULT_OBJECT_SIZE)
}

pub(crate) fn resolve_calc_value(calc: CalcHandle, parent_size: f32) -> f32 {
    let calc = unsafe { &*(calc.ptr() as *const CalcLengthPercentage) };
    let result = calc.resolve(CSSPixelLength::new(parent_size));
    result.px()
}

/// Per-pass layout state: wraps the document for the duration of a layout pass and carries
/// the Taffy tree trait implementations. Derefs to [`BaseDocument`].
///
/// Public so that embedders can drive Taffy over a Blitz document themselves (e.g. a
/// custom `LayoutPartialTree` wrapper which intercepts some nodes — multi-column or
/// paginated layout — and delegates everything else to Blitz).
pub struct LayoutPassState<'doc> {
    doc: &'doc mut BaseDocument,
    /// A block fieldset shares its top border with its legend.
    legend: Option<LegendPlacement>,
    /// The writing mode of the box whose layout algorithm is currently running (see
    /// `layout::writing_mode`). Child styles read during that algorithm are expressed in its axes.
    #[cfg(feature = "writing-mode")]
    pub(crate) layout_wm: stylo_taffy::WritingMode,
    /// The root element and the writing mode its algorithm runs in (see `BaseDocument::root_layout_wm`).
    #[cfg(feature = "writing-mode")]
    root_id: Option<crate::NodeId>,
    #[cfg(feature = "writing-mode")]
    root_wm: stylo_taffy::WritingMode,
    /// Whether the node whose layout algorithm is running aligns its children's `align-self` in its
    /// inline axis (a column flex container).
    #[cfg(feature = "writing-mode")]
    pub(crate) current_align_axis_is_inline: bool,
    /// The box currently being laid out in an orthogonal flow and its containing block's inline
    /// size, against which its percentage padding resolves (see `layout::writing_mode`).
    #[cfg(feature = "writing-mode")]
    pub(crate) orthogonal_percent_basis: Option<(crate::NodeId, f32)>,
}

struct LegendPlacement {
    id: NodeId,
    border: f32,
    padding: f32,
    height: f32,
}

impl<'doc> LayoutPassState<'doc> {
    /// The containing block's inline size when `dom_id` is the box currently laid out in an orthogonal
    /// flow: its percentage padding resolves against it (see `layout::writing_mode`).
    #[inline]
    fn orthogonal_percent_basis_of(&self, dom_id: crate::NodeId) -> Option<f32> {
        #[cfg(feature = "writing-mode")]
        {
            self.orthogonal_percent_basis
                .filter(|(node, _)| *node == dom_id)
                .map(|(_, basis)| basis)
        }
        #[cfg(not(feature = "writing-mode"))]
        {
            let _ = dom_id;
            None
        }
    }

    /// Start a layout pass over `doc`.
    pub fn new(doc: &'doc mut BaseDocument) -> Self {
        #[cfg(feature = "writing-mode")]
        let root_id = doc.try_root_element().map(|root| root.id);
        Self {
            legend: None,
            #[cfg(feature = "writing-mode")]
            root_wm: root_id.map_or(stylo_taffy::WritingMode::empty(), |id| {
                doc.root_layout_wm(id)
            }),
            doc,
            #[cfg(feature = "writing-mode")]
            root_id,
            #[cfg(feature = "writing-mode")]
            layout_wm: stylo_taffy::WritingMode::empty(),
            #[cfg(feature = "writing-mode")]
            current_align_axis_is_inline: false,
            #[cfg(feature = "writing-mode")]
            orthogonal_percent_basis: None,
        }
    }
}

impl Deref for LayoutPassState<'_> {
    type Target = BaseDocument;
    fn deref(&self) -> &BaseDocument {
        self.doc
    }
}

impl DerefMut for LayoutPassState<'_> {
    fn deref_mut(&mut self) -> &mut BaseDocument {
        self.doc
    }
}

impl Node {
    pub(crate) fn is_legend_for(&self, fieldset: DomNodeId) -> bool {
        self.data.is_element_with_tag_name(&local_name!("legend"))
            && self.parent == Some(fieldset)
            && self.taffy_display() != Display::None
            && !self.is_out_of_flow()
            && self.primary_styles().is_some_and(|s| !s.clone_float().is_floating())
    }
}

impl BaseDocument {
    /// The in-flow legend ordered first by layout construction. Use the
    /// same box to reserve room for the legend and to paint the border.
    pub fn fieldset_legend(&self, fieldset: &Node) -> Option<&Node> {
        if !fieldset.data.is_element_with_tag_name(&local_name!("fieldset"))
            || !matches!(fieldset.taffy_display(), Display::Block | Display::FlowRoot)
        {
            return None;
        }
        let id = *fieldset.layout_children.borrow().as_ref()?.first()?;
        let child = self.get_node(id)?;
        child.is_legend_for(fieldset.id).then_some(child)
    }

    /// Recursively clear hoisted child lists for this node and its subtree,
    /// including anonymous blocks and pseudo-elements.
    pub(crate) fn clear_subtree_hoisted_children(&self, node_id: DomNodeId) {
        let Some(node) = self.nodes.get(node_id) else {
            return;
        };
        self.clear_hoisted_children(node);
        for &child in &node.anonymous_blocks {
            self.clear_subtree_hoisted_children(child);
        }
        // Anonymous blocks borrow their children from the DOM tree.
        if !node.is_anonymous() {
            for child in node
                .flat_children()
                .iter()
                .copied()
                .chain(node.before())
                .chain(node.after())
            {
                self.clear_subtree_hoisted_children(child);
            }
        }
    }

    fn clear_hoisted_children(&self, containing_block: &Node) {
        let Some(rare) = containing_block.rare.get() else {
            return;
        };
        let mut hoisted = rare.hoisted_children.borrow_mut();
        for &hoisted_id in hoisted.iter() {
            // A box which has since been claimed by another containing block
            // must keep pointing at that one.
            if let Some(node) = self.nodes.get(hoisted_id) {
                if node.oof_containing_block() == Some(containing_block.id) {
                    node.set_oof_containing_block(None);
                }
            }
        }
        hoisted.clear();
    }
}

impl LayoutPassState<'_> {
    fn node_from_id(&self, node_id: taffy::prelude::NodeId) -> &Node {
        &self.nodes[dom_node_id(node_id)]
    }
    fn node_from_id_mut(&mut self, node_id: taffy::prelude::NodeId) -> &mut Node {
        &mut self.nodes[dom_node_id(node_id)]
    }

    /// Run the node's layout algorithm, then lay out the out-of-flow (absolute/fixed)
    /// boxes for which it is the containing block. Must be called inside the layout
    /// cache wrapper so that cache hits do not re-run the out-of-flow pass.
    fn compute_child_layout_internal(
        &mut self,
        node_id: NodeId,
        inputs: taffy::tree::LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> taffy::tree::LayoutOutput {
        // Krate patch: this run may place the children of the node anew.
        self.mark_unrounded(dom_node_id(node_id));
        self.nodes.work.laid_out.add(1);
        // Krate patch: see `crate::scrollbars`.
        if self.nodes[dom_node_id(node_id)].has_scrollbars() {
            self.nodes
                .scrollbars
                .laid_out
                .lock()
                .unwrap()
                .push(dom_node_id(node_id));
        }
        #[cfg(feature = "writing-mode")]
        {
            self.compute_child_layout_in_own_wm(node_id, inputs, block_ctx)
        }
        #[cfg(not(feature = "writing-mode"))]
        {
            self.compute_child_layout_in_current_wm(node_id, inputs, block_ctx)
        }
    }

    /// Lay out `node_id` in the writing mode of the currently running algorithm (its parent's)
    pub(crate) fn compute_child_layout_in_current_wm(
        &mut self,
        node_id: NodeId,
        inputs: taffy::tree::LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> taffy::tree::LayoutOutput {
        let mut output = self.dispatch_child_layout(node_id, inputs, block_ctx);
        if inputs.run_mode == RunMode::PerformLayout {
            compute_oof_layout(self, node_id, &mut output);
        }
        output
    }

    /// The style of a node being laid out *by* the node whose algorithm is currently running,
    /// expressed in that node's writing mode (see `layout::writing_mode`).
    #[inline]
    pub(crate) fn child_layout_style<'a>(
        &self,
        node: &'a Node,
    ) -> stylo_taffy::TaffyStyloStyle<ComputedStyleRef<'a>> {
        #[cfg(feature = "writing-mode")]
        {
            let mut style = node.layout_style_in(self.layout_wm);
            style.align_axis_is_inline = self.current_align_axis_is_inline;
            style
        }
        #[cfg(not(feature = "writing-mode"))]
        {
            node.layout_style()
        }
    }

    fn dispatch_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: taffy::tree::LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> taffy::tree::LayoutOutput {
        let orthogonal_percent_basis = self.orthogonal_percent_basis_of(dom_node_id(node_id));

        // Krate patch: the font metrics a text field, a text area or a select
        // is sized with
        let control_metrics = {
            let node = &self.nodes[dom_node_id(node_id)];
            let el = node.data.downcast_element();
            let is_select =
                el.is_some_and(|el| *el.name.local == *"select" && !el.is_list_box());
            let is_text_control = el.is_some_and(|el| {
                *el.name.local == *"textarea"
                    || (*el.name.local == *"input"
                        && uses_text_editor(el.attr(local_name!("type"))))
            });
            let labels = if is_select {
                node.select_options().0
            } else {
                Vec::new()
            };
            (is_text_control || is_select)
                .then(|| node.primary_styles())
                .flatten()
                .and_then(|style| {
                    let font_size = style.get_font().font_size.used_size.0.px();
                    crate::font_metrics::control_font_metrics(
                        &mut self.font_ctx.lock().unwrap(),
                        style.get_font(),
                        font_size,
                        &labels,
                    )
                })
        };

        let node = &mut self.nodes[dom_node_id(node_id)];

        let font_styles = node.primary_styles().map(|style| {
            use style::values::computed::font::LineHeight;

            let font_size = style.slow_clone_font_size().used_size().px();
            let line_height = match style.clone_line_height() {
                LineHeight::Normal => font_size * 1.2,
                LineHeight::Number(num) => font_size * num.0,
                LineHeight::Length(value) => value.0.px(),
            };

            (font_size, line_height)
        });
        let font_size = font_styles.map(|s| s.0);
        let resolved_line_height = font_styles.map(|s| s.1);
        let has_line_height = node.primary_styles().is_some_and(|style| {
            !matches!(
                style.clone_line_height(),
                style::values::computed::font::LineHeight::Normal
            )
        });

        match &mut node.data {
            NodeData::Text(data) => {
                // With the new "inline context" architecture all text nodes should be wrapped in an "inline layout context"
                // and should therefore never be measured individually.
                #[cfg(feature = "tracing")]
                tracing::error!(
                    node_id = ?dom_node_id(node_id),
                    data = ?data,
                    "Tried to lay out text node individually",
                );

                #[cfg(not(feature = "tracing"))]
                let _ = data;

                taffy::LayoutOutput::HIDDEN
                // unreachable!();

                // compute_leaf_layout(inputs, &node.style, |known_dimensions, available_space| {
                //     let context = TextContext {
                //         text_content: &data.content.trim(),
                //         writing_mode: WritingMode::Horizontal,
                //     };
                //     let font_metrics = FontMetrics {
                //         char_width: 8.0,
                //         char_height: 16.0,
                //     };
                //     text_measure_function(
                //         known_dimensions,
                //         available_space,
                //         &context,
                //         &font_metrics,
                //     )
                // })
            }
            NodeData::Element(element_data) | NodeData::AnonymousBlock(element_data) => {
                // TODO: deduplicate with single-line text input
                if *element_data.name.local == *"textarea" {
                    let rows = element_data
                        .attr(local_name!("rows"))
                        .and_then(|val| val.parse::<f32>().ok())
                        .unwrap_or(2.0);

                    let cols = element_data
                        .attr(local_name!("cols"))
                        .and_then(|val| val.parse::<f32>().ok());

                    // Krate patch: Blink's intrinsic size, `cols` (20 by
                    // default) average characters plus a scrollbar wide and
                    // `rows` lines tall. Upstream used 300px, or 0.6em a column.
                    let line_height = match control_metrics {
                        Some(metrics) if !has_line_height => metrics.line_spacing,
                        _ => resolved_line_height.unwrap_or(16.0),
                    };
                    let bar_room = node
                        .layout_style()
                        .used_box
                        .scrollbars
                        .map_or(0.0, |room| {
                            let width = if room.vertical { room.width } else { 0.0 };
                            width + room.extra.left + room.extra.right
                        });
                    let output = compute_leaf_layout(
                        inputs,
                        &node.layout_style(),
                        resolve_calc_value,
                        |_known_size, _available_space| taffy::Size {
                            width: match control_metrics {
                                // The metric has room for a bar; Taffy adds
                                // that of the bar there is.
                                Some(metrics) => {
                                    metrics.text_area_width(cols.filter(|c| *c >= 1.0).unwrap_or(20.0))
                                        - bar_room
                                }
                                None => cols
                                    .map(|cols| cols * font_size.unwrap_or(16.0) * 0.6)
                                    .unwrap_or(300.0),
                            },
                            height: line_height * rows,
                        },
                    );
                    if inputs.run_mode == RunMode::PerformLayout {
                        let pb = {
                            let style = node.layout_style();
                            style
                                .padding()
                                .resolve_or_zero(inputs.parent_size.width, resolve_calc_value)
                                + style
                                    .border()
                                    .resolve_or_zero(inputs.parent_size.width, resolve_calc_value)
                        };
                        let content_width =
                            (output.size.width - pb.horizontal_axis_sum() - bar_room).max(0.0);
                        let doc = &mut *self.doc;
                        let scale = doc.viewport.scale();
                        let node = &mut doc.nodes[dom_node_id(node_id)];
                        if let Some(input) = node
                            .data
                            .downcast_element_mut()
                            .and_then(|el| el.text_input_data_mut())
                        {
                            input.editor.set_width(Some(content_width * scale));
                            input.editor.refresh_layout(
                                &mut doc.font_ctx.lock().unwrap(),
                                &mut doc.layout_ctx,
                            );
                        }
                    }
                    return output;
                }

                // Krate patch: a select in its closed state is as wide as its
                // widest option plus, with a native appearance, the inset of
                // the label and the arrow; it is one line tall whatever the
                // line height. Upstream gave it no size.
                if *element_data.name.local == *"select" && !element_data.is_list_box() {
                    if let Some(metrics) = control_metrics {
                        let native = node.primary_styles().is_some_and(|style| {
                            style.get_box().appearance != style::values::computed::Appearance::None
                        });
                        let (inset_x, inset_y) = if native { (20.0, 1.0) } else { (0.0, 0.0) };
                        let text_height = metrics.ascent + metrics.descent;
                        let line_height = if !native && has_line_height {
                            resolved_line_height.unwrap_or(text_height)
                        } else {
                            text_height
                        };
                        let intrinsic = taffy::Size {
                            width: metrics.widest_label.ceil() + inset_x,
                            height: line_height + 2.0 * inset_y,
                        };
                        let mut output = compute_leaf_layout(
                            inputs,
                            &node.layout_style(),
                            resolve_calc_value,
                            |_known_size, _available_space| intrinsic,
                        );
                        let style = node.layout_style();
                        let basis = inputs.parent_size.width;
                        let padding = style.padding().resolve_or_zero(basis, resolve_calc_value);
                        let border = style.border().resolve_or_zero(basis, resolve_calc_value);
                        let top = padding.top + border.top;
                        let content_height =
                            output.size.height - top - padding.bottom - border.bottom;
                        output.baselines.first = Some(
                            top + ((content_height - text_height) / 2.0).max(0.0) + metrics.ascent,
                        );
                        return output;
                    }
                }

                if *element_data.name.local == *"input" {
                    let kind = element_data.attr(local_name!("type"));
                    let range = kind.is_some_and(|t| t.eq_ignore_ascii_case("range"));
                    match kind {
                        // if the input type is hidden, hide it
                        Some("hidden") => {
                            return taffy::LayoutOutput::HIDDEN;
                        }
                        // Krate patch: the color swatch has a 1px border
                        // and a wrapper with 4px block and 2px inline padding.
                        // Its bottom edge, not the button's, is the baseline.
                        Some(kind) if kind.eq_ignore_ascii_case("color") => {
                            let style = node.layout_style();
                            let mut output = compute_leaf_layout(
                                inputs,
                                &style,
                                resolve_calc_value,
                                |_, _| taffy::Size { width: 6.0, height: 10.0 },
                            );
                            let basis = inputs.parent_size.width;
                            let padding = style.padding().resolve_or_zero(basis, resolve_calc_value);
                            let border = style.border().resolve_or_zero(basis, resolve_calc_value);
                            let top = padding.top + border.top;
                            let height = (output.size.height - top - padding.bottom - border.bottom).max(0.0);
                            output.baselines.first = Some(
                                top + (height / 2.0).min(4.0) + (height - 8.0).max(2.0),
                            );
                            return output;
                        }
                        // Krate patch: the border box of a checkable input or
                        // slider sits on the baseline whatever the bottom margin.
                        _ if range || matches!(kind, Some("checkbox" | "radio")) => {
                            let native = node.primary_styles().is_some_and(|style| {
                                style.get_box().appearance != style::values::computed::Appearance::None
                            });
                            let intrinsic = if range {
                                taffy::Size { width: 129.0, height: 16.0 }
                            } else if native {
                                taffy::Size { width: 13.0, height: 13.0 }
                            } else {
                                taffy::Size::ZERO
                            };
                            let mut output = compute_leaf_layout(
                                inputs,
                                &node.layout_style(),
                                resolve_calc_value,
                                |_, _| intrinsic,
                            );
                            output.baselines.first = Some(output.size.height);
                            return output;
                        }
                        kind if uses_text_editor(kind) => {
                            // Krate patch: Blink's intrinsic size. A text field
                            // is `size` (20 by default) average characters wide
                            // whatever space there is, and as tall as a normal
                            // line of its font or its line height if that is
                            // more. Upstream used 300px shrunk to the space
                            // available and 1.2em.
                            let size = element_data
                                .attr(local_name!("size"))
                                .and_then(|val| val.parse::<f32>().ok())
                                .filter(|size| *size >= 1.0)
                                .unwrap_or(20.0);
                            let intrinsic = match control_metrics {
                                Some(metrics) => taffy::Size {
                                    width: metrics.text_field_width(size),
                                    height: if has_line_height {
                                        metrics
                                            .line_spacing
                                            .max(resolved_line_height.unwrap_or(0.0))
                                    } else {
                                        metrics.line_spacing
                                    },
                                },
                                None => taffy::Size {
                                    width: match inputs.available_space.width {
                                        AvailableSpace::Definite(limit) => limit.min(300.0),
                                        AvailableSpace::MinContent => 0.0,
                                        AvailableSpace::MaxContent => 300.0,
                                    },
                                    height: resolved_line_height.unwrap_or(16.0),
                                },
                            };
                            // A control whose width or max-width is a percentage
                            // contributes nothing to a min-content size
                            // (css-sizing-3, compressible replaced elements):
                            // `input { width: 100% }` does not widen its column.
                            let compressible = {
                                let style = node.layout_style();
                                let is_percent = |tag| tag == taffy::CompactLength::PERCENT_TAG;
                                is_percent(style.size().width.tag())
                                    || is_percent(style.max_size().width.into_raw().tag())
                            };
                            let mut output = compute_leaf_layout(
                                inputs,
                                &node.layout_style(),
                                resolve_calc_value,
                                |_known_size, available_space| {
                                    if compressible
                                        && available_space.width == AvailableSpace::MinContent
                                    {
                                        taffy::Size {
                                            width: 0.0,
                                            ..intrinsic
                                        }
                                    } else {
                                        intrinsic
                                    }
                                },
                            );
                            // The baseline of a text field is that of its text,
                            // which is centred in the content box. Upstream
                            // exported none, which put the bottom edge on the
                            // line's baseline.
                            if let Some(metrics) = control_metrics {
                                let style = node.layout_style();
                                let basis = inputs.parent_size.width;
                                let padding =
                                    style.padding().resolve_or_zero(basis, resolve_calc_value);
                                let border =
                                    style.border().resolve_or_zero(basis, resolve_calc_value);
                                let top = padding.top + border.top;
                                let content_height =
                                    output.size.height - top - padding.bottom - border.bottom;
                                let line_top = ((content_height - metrics.line_spacing) / 2.0).max(0.0);
                                output.baselines.first = Some(top + line_top + metrics.ascent);
                            }
                            return output;
                        }
                        _ => {}
                    }
                }

                if is_replaced_element(&element_data.name.local) {
                    // Width/height attributes are presentational hints mapped to the CSS
                    // width/height properties by
                    // `synthesize_presentational_hints_for_legacy_attributes`, so they
                    // are already part of the style. They are only read here for the
                    // elements whose attributes determine their *intrinsic* size
                    // (canvas, and custom widgets on canvas tags).
                    let attr_size = taffy::Size {
                        width: element_data
                            .attr(local_name!("width"))
                            .and_then(|val| val.parse::<f32>().ok()),
                        height: element_data
                            .attr(local_name!("height"))
                            .and_then(|val| val.parse::<f32>().ok()),
                    };

                    // Get the element's intrinsic dimensions and default object size
                    let (intrinsic_sizes, default_object_size) = match &element_data.special_data {
                        SpecialElementData::Image(image_data) => match &**image_data {
                            ImageData::Raster(image) => {
                                let (width, height) = (image.width as f32, image.height as f32);
                                (
                                    IntrinsicSizes {
                                        width: Some(width),
                                        height: Some(height),
                                        ratio: Some(width / height),
                                    },
                                    DEFAULT_OBJECT_SIZE,
                                )
                            }
                            #[cfg(feature = "svg")]
                            ImageData::Svg(svg) => {
                                let width = svg.intrinsic_width();
                                let height = svg.intrinsic_height();
                                // Krate patch: an SVG with no declared dimensions and no
                                // viewBox has no intrinsic size and no ratio, so it takes
                                // the default object size (300 by 150) as in browsers.
                                // Upstream used the size usvg resolves (100 by 100).
                                let no_intrinsic = width.is_none()
                                    && height.is_none()
                                    && svg.viewbox_aspect_ratio().is_none();
                                (
                                    IntrinsicSizes {
                                        width,
                                        height,
                                        ratio: (!no_intrinsic).then(|| svg.aspect_ratio()),
                                    },
                                    DEFAULT_OBJECT_SIZE,
                                )
                            }
                            ImageData::None => (IntrinsicSizes::default(), taffy::Size::ZERO),
                        },
                        SpecialElementData::Canvas(_)
                        | SpecialElementData::SubDocument(_)
                        | SpecialElementData::None => {
                            tag_intrinsic_sizes(&element_data.name.local, attr_size)
                        }
                        #[cfg(feature = "custom-widget")]
                        SpecialElementData::CustomWidget(widget_data) => {
                            let (fallback, default_object_size) =
                                tag_intrinsic_sizes(&element_data.name.local, attr_size);
                            // A canvas's content attributes determine its intrinsic size,
                            // overriding the widget-reported one; the widget-reported size
                            // in turn overrides the tag's fallback.
                            let attr_intrinsic =
                                if *element_data.name.local == local_name!("canvas") {
                                    attr_size
                                } else {
                                    taffy::Size::NONE
                                };
                            let attr_ratio = match (attr_intrinsic.width, attr_intrinsic.height) {
                                (Some(w), Some(h)) => Some(w / h),
                                _ => None,
                            };
                            let widget_sizes = widget_data.widget.intrinsic_sizes();
                            (
                                IntrinsicSizes {
                                    width: attr_intrinsic
                                        .width
                                        .or(widget_sizes.width)
                                        .or(fallback.width),
                                    height: attr_intrinsic
                                        .height
                                        .or(widget_sizes.height)
                                        .or(fallback.height),
                                    ratio: attr_ratio.or(widget_sizes.ratio).or(fallback.ratio),
                                },
                                default_object_size,
                            )
                        }
                        _ => unreachable!(),
                    };

                    #[cfg(feature = "writing-mode")]
                    let (intrinsic_sizes, default_object_size) =
                        if node.writing_mode().is_vertical() {
                            // Intrinsic sizes are physical; the element's algorithm runs in its own writing mode
                            (
                                crate::layout::replaced::IntrinsicSizes {
                                    width: intrinsic_sizes.height,
                                    height: intrinsic_sizes.width,
                                    ratio: intrinsic_sizes.ratio.map(|ratio| 1.0 / ratio),
                                },
                                default_object_size.transpose(),
                            )
                        } else {
                            (intrinsic_sizes, default_object_size)
                        };

                    let replaced_context = ReplacedContext {
                        intrinsic_sizes,
                        default_object_size,
                    };

                    let mut style = node.layout_style();
                    style.set_percent_basis(orthogonal_percent_basis);
                    return compute_replaced_layout(
                        inputs,
                        &style,
                        resolve_calc_value,
                        &replaced_context,
                    );
                }

                // Krate patch: a node with `display: none` is not constructed
                // and keeps the table or the text it had, which names nodes
                // that may be gone.
                if node
                    .primary_styles()
                    .is_some_and(|style| style.get_box().display.is_none())
                {
                    return taffy::LayoutOutput::HIDDEN;
                }

                if node.flags.is_table_root() {
                    // The space available to an absolutely positioned table never exceeds
                    // the size of its containing block (less the table's margins), even
                    // when negative insets would otherwise add to it
                    // (https://drafts.csswg.org/css-tables-3/#abspos).
                    let mut inputs = inputs;
                    if self.nodes[dom_node_id(node_id)].is_out_of_flow() {
                        let margin = self.nodes[dom_node_id(node_id)]
                            .layout_style()
                            .margin()
                            .resolve_or_zero(inputs.parent_size.width, resolve_calc_value);
                        let max_available_space = inputs
                            .parent_size
                            .maybe_sub(margin.sum_axes())
                            .maybe_max(taffy::Size::ZERO);
                        inputs.available_space =
                            inputs.available_space.maybe_min(max_available_space);
                    }

                    let SpecialElementData::TableRoot(context) = &self.nodes[dom_node_id(node_id)]
                        .data
                        .downcast_element()
                        .unwrap()
                        .special_data
                    else {
                        panic!("Node marked as table root but doesn't have TableContext");
                    };
                    let context = Arc::clone(context);

                    // Krate patch: column widths of the auto table layout
                    let style_override = context.auto_layout_style(self, inputs);
                    let mut table_wrapper = TableTreeWrapper {
                        doc: self,
                        ctx: context,
                        style_override,
                    };
                    let mut output = compute_grid_layout(&mut table_wrapper, node_id, inputs);
                    if inputs.run_mode == RunMode::PerformLayout {
                        table_wrapper.ctx.set_row_boxes(table_wrapper.doc);
                    }

                    // Absolutely positioned children take no part in the table grid. Their
                    // static position is the top-left of the table's content box.
                    let context = table_wrapper.ctx;
                    if inputs.run_mode == RunMode::PerformLayout && !context.oof_children.is_empty()
                    {
                        let static_position = context
                            .static_position(self, inputs.parent_size.width)
                            .map(|pos| AxisStaticPosition::from_edge(pos, AxisStaticEdge::Start));
                        let in_flow_count = context.cells.len();
                        for (idx, (child_id, position)) in context.oof_children.iter().enumerate() {
                            output.oof_candidates.push(OofCandidate {
                                node: taffy_node_id(*child_id),
                                order: (in_flow_count + idx) as u32,
                                position: *position,
                                static_position,
                            });
                        }
                    }

                    // HACK: Cap scrollable overflow at node size to prevent scrolling
                    let overflow = output.scrollable_overflow_rect;
                    output.scrollable_overflow_rect = taffy::ScrollableOverflow::new(
                        taffy::Rect {
                            left: 0.0,
                            top: 0.0,
                            right: overflow.right().min(output.size.width),
                            bottom: overflow.bottom().min(output.size.height),
                        },
                        output.scrollable_overflow_rect.is_reversed(),
                    );

                    return output;
                }

                if node.flags.is_inline_root() {
                    self.forget_block_runs(dom_node_id(node_id));
                    return self.compute_inline_layout(dom_node_id(node_id), inputs, block_ctx);
                }

                // The default CSS file will set
                match node.taffy_display() {
                    Display::Block | Display::FlowRoot => {
                        let is_scroll_container = node.is_scroll_container();
                        let is_flow_root = node.taffy_display() == Display::FlowRoot;
                        let block_ctx = if is_flow_root { None } else { block_ctx };
                        let mut output = if let Some(legend) = self.fieldset_legend(self.node_from_id(node_id)) {
                            let placement = {
                                let style = self.node_from_id(node_id).layout_style();
                                let basis = inputs.parent_size.width;
                                LegendPlacement {
                                    id: taffy_node_id(legend.id),
                                    border: style.border().top.resolve_or_zero(basis, resolve_calc_value),
                                    padding: style.padding().top.resolve_or_zero(basis, resolve_calc_value),
                                    height: 0.0,
                                }
                            };
                            let outer = self.legend.replace(placement);
                            let output = compute_block_layout(self, node_id, inputs, None);
                            self.legend = outer;
                            output
                        } else {
                            self.layout_block(node_id, inputs, block_ctx)
                        };
                        // Krate patch: the scrollable overflow of a scroll
                        // container reaches the end margin of its last
                        // in-flow child plus its own end padding
                        // (css-overflow-3 section 2.2), as `scrollHeight`
                        // shows in browsers. Upstream stopped at the child's
                        // border box.
                        if is_scroll_container && inputs.run_mode == RunMode::PerformLayout {
                            self.extend_overflow_by_end_margin(node_id, &mut output);
                        }
                        output
                    }
                    Display::Flex => {
                        let parent = node.parent;
                        let is_row = node.display_style().is_some_and(|d| {
                            d.inside() == style::values::specified::box_::DisplayInside::TableRow
                        });
                        #[cfg(feature = "writing-mode")]
                        {
                            self.current_align_axis_is_inline = node.is_column_flex_container();
                        }
                        let inputs = if is_row {
                            table::fit_row(self, node_id, inputs)
                        } else {
                            inputs
                        };
                        // Blink reserves a whole CSS pixel for the end of
                        // the date editor, independently of the picker.
                        let mut output = compute_flexbox_layout(self, node_id, inputs);
                        if inputs.known_dimensions.width.is_none()
                            && let Some(root) = parent.and_then(|id| self.get_node(id))
                            && root.is_shadow_root()
                            && let Some(button) = root.parent.and_then(|id| self.date_button(id))
                            && button != dom_node_id(node_id)
                        {
                            output.size.width = output.size.width.ceil();
                        }
                        output
                    }
                    Display::Grid => compute_grid_layout(self, node_id, inputs),
                    Display::None => taffy::LayoutOutput::HIDDEN,
                }
            }
            NodeData::Document(_) => compute_block_layout(self, node_id, inputs, None),

            _ => taffy::LayoutOutput::HIDDEN,
        }
    }
}

impl LayoutPassState<'_> {
    /// Krate patch: see the call site.
    fn extend_overflow_by_end_margin(&self, node_id: NodeId, output: &mut taffy::LayoutOutput) {
        let node = self.node_from_id(node_id);
        let layout_children = node.layout_children.borrow();
        let Some(last) = layout_children
            .as_ref()
            .and_then(|children| {
                children
                    .iter()
                    .rev()
                    .map(|id| &self.nodes[*id])
                    .find(|child| !child.is_out_of_flow())
            })
        else {
            return;
        };
        let style = node.layout_style();
        let padding = style.padding().resolve_or_zero(None, resolve_calc_value);
        let border = style.border().resolve_or_zero(None, resolve_calc_value);
        let child = last.unrounded_layout();
        // In the coordinates of the overflow rectangle: from the padding edge
        let bottom = child.location.y - border.top
            + child.size.height
            + child.margin.bottom.max(0.0)
            + padding.bottom;
        let overflow = output.scrollable_overflow_rect;
        let mut rect = overflow.rect();
        if bottom > rect.bottom {
            rect.bottom = bottom;
            output.scrollable_overflow_rect =
                taffy::ScrollableOverflow::new(rect, overflow.is_reversed());
        }
    }
}

impl TraversePartialTree for LayoutPassState<'_> {
    type ChildIter<'a>
        = RefCellChildIter<'a>
    where
        Self: 'a;

    fn child_ids(&self, node_id: NodeId) -> Self::ChildIter<'_> {
        let layout_children = self.node_from_id(node_id).layout_children.borrow(); //.unwrap().as_ref();
        RefCellChildIter::new(Ref::map(layout_children, |children| {
            children.as_ref().map(|c| c.as_slice()).unwrap_or(&[])
        }))
    }

    fn child_count(&self, node_id: NodeId) -> usize {
        self.node_from_id(node_id)
            .layout_children
            .borrow()
            .as_ref()
            .map(|c| c.len())
            .unwrap_or(0)
    }

    fn get_child_id(&self, node_id: NodeId, index: usize) -> NodeId {
        taffy_node_id(
            self.node_from_id(node_id)
                .layout_children
                .borrow()
                .as_ref()
                .unwrap()[index],
        )
    }
}
impl TraverseTree for LayoutPassState<'_> {}

impl LayoutPartialTree for LayoutPassState<'_> {
    type CoreContainerStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    type CustomIdent = Atom;

    fn get_core_container_style(&self, node_id: NodeId) -> Self::CoreContainerStyle<'_> {
        #[cfg(feature = "writing-mode")]
        {
            // Container styles are read by the node's own algorithm (or, for the containing block
            // of an out-of-flow box, by that box's algorithm) and are expressed in the node's writing mode.
            let dom_id = dom_node_id(node_id);
            let mut style = self.nodes[dom_id].layout_style_in(self.layout_wm_of(dom_id));
            style.set_percent_basis(self.orthogonal_percent_basis_of(dom_id));
            style
        }
        #[cfg(not(feature = "writing-mode"))]
        {
            self.node_from_id(node_id).layout_style()
        }
    }

    fn set_unrounded_layout(&mut self, node_id: NodeId, layout: &Layout) {
        // Krate patch: nothing reads the place among the siblings, and with it all
        // that come after a new one would have another layout.
        let mut layout = Layout { order: 0, ..*layout };
        if let Some(legend) = self.legend.as_ref().filter(|l| l.id == node_id) {
            // Restore the whole box, centered over a taller border.
            layout.size.height = legend.height;
            layout.location.y += (legend.border - legend.height).max(0.0) / 2.0
                - legend.border - legend.padding - layout.margin.top;
        }
        let unrounded = self.node_from_id_mut(node_id).unrounded_layout_mut();
        if *unrounded != layout {
            *unrounded = layout;
            self.nodes.marks.set(dom_node_id(node_id), marks::UNROUNDED);
        }
    }

    fn resolve_calc_value(&self, calc: CalcHandle, parent_size: f32) -> f32 {
        resolve_calc_value(calc, parent_size)
    }

    #[inline(always)]
    fn compute_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: taffy::LayoutInput,
    ) -> taffy::LayoutOutput {
        // Krate patch: nothing made beside floats serves a box that has none now.
        if !self.nodes.float_keys.is_empty() {
            let id = crate::dom_node_id(node_id);
            if self.nodes.float_keys.remove(&id).is_some() {
                self.nodes[id].clear_layout_cache();
            }
        }
        let mut output = compute_cached_layout(self, node_id, inputs, |tree, node_id, inputs| {
            tree.compute_child_layout_internal(node_id, inputs, None)
        });
        // The block algorithm only needs the part beyond the top border.
        // The cached measurement retains the legend's full height.
        if let Some(legend) = self.legend.as_mut().filter(|l| l.id == node_id) {
            legend.height = output.size.height;
            let top = self.doc.nodes[dom_node_id(node_id)].layout_style().margin().top
                .resolve_or_zero(inputs.parent_size.width, resolve_calc_value);
            output.size.height = (legend.height - legend.border).max(0.0) - top;
        }
        output
    }
}

impl LayoutContainingBlock for LayoutPassState<'_> {
    type OofItemStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    fn get_oof_item_style(&self, node_id: NodeId) -> Self::OofItemStyle<'_> {
        self.child_layout_style(self.node_from_id(node_id))
    }

    fn clear_hoisted_children(&mut self, node_id: NodeId) {
        self.doc.clear_hoisted_children(self.node_from_id(node_id));
    }

    fn add_hoisted_children(&mut self, node_id: NodeId, hoisted: &[NodeId]) {
        let containing_block = dom_node_id(node_id);
        let node = self.node_from_id(node_id);
        if !hoisted.is_empty() {
            let mut children = node.rare.make().hoisted_children.borrow_mut();
            children.extend(hoisted.iter().copied().map(dom_node_id));
        }
        for &hoisted_id in hoisted {
            self.node_from_id(hoisted_id)
                .set_oof_containing_block(Some(containing_block));
        }
    }

    fn get_detailed_layout_info(&self, node_id: NodeId) -> &DetailedLayoutInfo<Atom> {
        self.node_from_id(node_id)
            .element_data()
            .map(|element| &element.detailed_layout_info)
            .unwrap_or(&DetailedLayoutInfo::None)
    }
}

impl taffy::CacheTree for LayoutPassState<'_> {
    #[inline]
    fn cache_get(
        &self,
        node_id: NodeId,
        inputs: &taffy::LayoutInput,
    ) -> Option<taffy::LayoutOutput> {
        self.node_from_id(node_id)
            .try_layout_data()?
            .cache
            .get(inputs)
    }

    #[inline]
    fn cache_store(
        &mut self,
        node_id: NodeId,
        inputs: &taffy::LayoutInput,
        layout_output: taffy::LayoutOutput,
    ) {
        self.node_from_id_mut(node_id)
            .cache_mut()
            .store(inputs, layout_output);
    }

    #[inline]
    fn cache_clear(&mut self, node_id: NodeId) {
        self.node_from_id_mut(node_id).clear_layout_cache();
    }
}

impl taffy::LayoutBlockContainer for LayoutPassState<'_> {
    type BlockContainerStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    type BlockItemStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    fn get_block_container_style(&self, node_id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_block_child_style(&self, child_node_id: NodeId) -> Self::BlockItemStyle<'_> {
        self.child_layout_style(self.node_from_id(child_node_id))
    }

    #[inline(always)]
    fn compute_block_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: taffy::LayoutInput,
        mut block_ctx: Option<&mut BlockContext<'_>>,
    ) -> taffy::LayoutOutput {
        if self.legend.as_ref().is_some_and(|l| l.id == node_id) {
            return self.compute_child_layout(node_id, inputs);
        }
        // Krate patch: floats are no part of what taffy keeps a layout for. What is
        // kept for a box is dropped when the floats around it are not those it was
        // made beside, and nothing is kept for a box whose floats the boxes after it
        // flow around.
        let id = crate::dom_node_id(node_id);
        let Some(context) = block_ctx.as_deref_mut() else {
            return self.compute_child_layout(node_id, inputs);
        };
        let marks = self.nodes.marks.of(id);
        let margin = self
            .child_layout_style(self.node_from_id(node_id))
            .margin()
            .top;
        let negative = margin.resolve_or_zero(Some(100.0), |ptr, basis| {
            self.resolve_calc_value(ptr, basis)
        }) < 0.0;
        if marks & FLOATS_OUT == 0 {
            let key = float_key(context, negative || marks & LIFTS != 0);
            let kept = match key {
                0 => self.nodes.float_keys.remove(&id).unwrap_or(0),
                key => self.nodes.float_keys.insert(id, key).unwrap_or(0),
            };
            if kept != key {
                self.nodes[id].clear_layout_cache();
            }
        }
        let mark = context.float_mark();
        let lifted = self.nodes.lifted;
        let mut ran = false;
        let output = if marks & FLOATS_OUT != 0 {
            ran = true;
            self.nodes[id].clear_layout_cache();
            self.compute_child_layout_internal(node_id, inputs, Some(&mut *context))
        } else {
            compute_cached_layout(self, node_id, inputs, |tree, node_id, inputs| {
                ran = true;
                tree.compute_child_layout_internal(node_id, inputs, Some(&mut *context))
            })
        };
        if ran {
            let out = context.floats_placed_since(mark).next().is_some();
            self.nodes.marks.put(id, FLOATS_OUT, out);
            let lifts = self.nodes.lifted != lifted;
            self.nodes.marks.put(id, LIFTS, lifts);
            if out {
                // What it kept in this run goes with the floats it was made with.
                self.nodes[id].clear_layout_cache();
            }
        }
        if negative || self.nodes.marks.of(id) & LIFTS != 0 {
            self.nodes.lifted += 1;
        }
        output
    }
}

/// The floats that a box's layout can depend on, as they lie from its top: the
/// room they leave and where they end. Nothing for a box below them all.
fn float_key(context: &BlockContext<'_>, lifts: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let adjoining = [Clear::Left, Clear::Right].map(|side| context.has_adjoining_float(side));
    let reached = context.has_active_floats(if lifts { f32::MIN } else { 0.0 });
    if !reached && adjoining == [false; 2] {
        return 0;
    }
    let mut key = std::hash::DefaultHasher::new();
    adjoining.hash(&mut key);
    for side in [Clear::Left, Clear::Right] {
        context
            .cleared_threshold(side)
            .map(f32::to_bits)
            .hash(&mut key);
    }
    let mut after = None;
    loop {
        let slot = context.find_content_slot(-1e9, 0.0, Clear::None, after);
        for part in [slot.x, slot.y, slot.width] {
            part.to_bits().hash(&mut key);
        }
        after = slot.segment_id;
        if after.is_none() {
            return key.finish().max(1);
        }
    }
}

impl taffy::LayoutFlexboxContainer for LayoutPassState<'_> {
    type FlexboxContainerStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    type FlexboxItemStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node_id: NodeId) -> Self::FlexboxContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_flexbox_child_style(&self, child_node_id: NodeId) -> Self::FlexboxItemStyle<'_> {
        self.child_layout_style(self.node_from_id(child_node_id))
    }
}

impl taffy::LayoutGridContainer for LayoutPassState<'_> {
    type GridContainerStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    type GridItemStyle<'a>
        = TaffyStyloStyle<ComputedStyleRef<'a>>
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: NodeId) -> Self::GridContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_grid_child_style(&self, child_node_id: NodeId) -> Self::GridItemStyle<'_> {
        self.child_layout_style(self.node_from_id(child_node_id))
    }

    fn set_detailed_grid_info(
        &mut self,
        node_id: NodeId,
        detailed_grid_info: taffy::DetailedGridInfo<Atom>,
    ) {
        let node = self.node_from_id_mut(node_id);
        if let Some(element) = node.element_data_mut() {
            element.detailed_layout_info = DetailedLayoutInfo::Grid(Box::new(detailed_grid_info));
        }
    }
}

impl RoundTree for LayoutPassState<'_> {
    fn get_unrounded_layout(&self, node_id: NodeId) -> Layout {
        #[cfg(feature = "writing-mode")]
        {
            self.physical_box(dom_node_id(node_id))
        }
        #[cfg(not(feature = "writing-mode"))]
        {
            *self.node_from_id(node_id).unrounded_layout()
        }
    }

    fn set_final_layout(&mut self, node_id: NodeId, layout: &Layout) {
        *self.node_from_id_mut(node_id).final_layout_mut() = *layout;
        self.clamp_node_scroll_offset(dom_node_id(node_id));
    }

    fn is_out_of_flow(&self, node_id: NodeId) -> bool {
        self.node_from_id(node_id)
            .out_of_flow
            .load(core::sync::atomic::Ordering::Relaxed)
    }

    fn hoisted_child_count(&self, node_id: NodeId) -> usize {
        self.node_from_id(node_id).hoisted_child_count()
    }

    fn get_hoisted_child_id(&self, node_id: NodeId, index: usize) -> NodeId {
        let rare = self.node_from_id(node_id).rare.make();
        taffy_node_id(rare.hoisted_children.borrow()[index])
    }
}

pub(crate) struct TaffyDebugTree<'doc>(pub(crate) &'doc BaseDocument);

impl TaffyDebugTree<'_> {
    fn node_from_id(&self, node_id: NodeId) -> &Node {
        &self.0.nodes[dom_node_id(node_id)]
    }
}

impl TraversePartialTree for TaffyDebugTree<'_> {
    type ChildIter<'a>
        = RefCellChildIter<'a>
    where
        Self: 'a;

    fn child_ids(&self, node_id: NodeId) -> Self::ChildIter<'_> {
        let layout_children = self.node_from_id(node_id).layout_children.borrow();
        RefCellChildIter::new(Ref::map(layout_children, |children| {
            children.as_ref().map(|c| c.as_slice()).unwrap_or(&[])
        }))
    }

    fn child_count(&self, node_id: NodeId) -> usize {
        self.node_from_id(node_id)
            .layout_children
            .borrow()
            .as_ref()
            .map(|c| c.len())
            .unwrap_or(0)
    }

    fn get_child_id(&self, node_id: NodeId, index: usize) -> NodeId {
        taffy_node_id(
            self.node_from_id(node_id)
                .layout_children
                .borrow()
                .as_ref()
                .unwrap()[index],
        )
    }
}

impl TraverseTree for TaffyDebugTree<'_> {}

impl PrintTree for TaffyDebugTree<'_> {
    fn get_debug_label(&self, node_id: NodeId) -> &'static str {
        let node = &self.node_from_id(node_id);

        match node.data {
            NodeData::Document(_) => "DOCUMENT",
            // NodeData::Doctype { .. } => return "DOCTYPE",
            NodeData::Text { .. } => node.node_debug_str().leak(),
            NodeData::Comment { .. } => "COMMENT",
            NodeData::AnonymousBlock(_) => "ANONYMOUS BLOCK",
            NodeData::Element(_) => {
                let style = node.layout_style();
                let display = match node.taffy_display() {
                    Display::Flex => match taffy::FlexboxContainerStyle::flex_direction(&style) {
                        FlexDirection::Row | FlexDirection::RowReverse => "FLEX ROW",
                        FlexDirection::Column | FlexDirection::ColumnReverse => "FLEX COL",
                    },
                    Display::Grid => "GRID",
                    Display::Block => "BLOCK",
                    Display::FlowRoot => "FLOW ROOT",
                    Display::None => "NONE",
                };
                format!("{} ({})", node.node_debug_str(), display).leak()
            } // NodeData::ProcessingInstruction { .. } => return "PROCESSING INSTRUCTION",
        }
    }

    fn get_final_layout(&self, node_id: NodeId) -> Layout {
        *self.node_from_id(node_id).final_layout()
    }
}

// pub struct ChildIter<'a>(std::slice::Iter<'a, usize>);
// impl<'a> Iterator for ChildIter<'a> {
//     type Item = NodeId;
//     fn next(&mut self) -> Option<Self::Item> {
//         self.0.next().copied().map(NodeId::from)
//     }
// }

pub struct RefCellChildIter<'a> {
    items: Ref<'a, [crate::NodeId]>,
    idx: usize,
}
impl<'a> RefCellChildIter<'a> {
    fn new(items: Ref<'a, [crate::NodeId]>) -> RefCellChildIter<'a> {
        RefCellChildIter { items, idx: 0 }
    }
}

impl Iterator for RefCellChildIter<'_> {
    type Item = NodeId;
    fn next(&mut self) -> Option<Self::Item> {
        self.items.get(self.idx).map(|id| {
            self.idx += 1;
            taffy_node_id(*id)
        })
    }
}
