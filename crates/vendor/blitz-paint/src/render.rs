#[cfg(all(feature = "svg", target_os = "macos"))]
mod svg_labels;
mod background;
mod border;
mod border_image;
mod box_shadow;
mod clip_path;
mod form_controls;
mod mask;
mod perspective;
#[cfg(feature = "scrollbars")]
mod scrollbars;

use blitz_dom::CopyStyleGetters;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use super::kurbo_css::CssBox;
use crate::blend::convert_blend_mode;
use crate::color::{Color, ToColorColor};
use crate::debug_overlay::render_debug_overlay;
use crate::filters::convert_filters;
use crate::kurbo_css::NonUniformRoundedRectRadii;
use crate::layers::LayerManager;
use crate::sizing::compute_object_fit;
use crate::text::{DrawTextContext, TextPaintOptions};
use crate::{CustomWidgetSceneMap, SELECTION_COLOR};
use anyrender::{AntiAliasing, PaintScene, Scene};
use blitz_dom::node::{
    ListItemLayout, ListItemLayoutPosition, Marker, NodeData, RasterImageData, TextInputData,
    TextNodeData,
};
use blitz_dom::{BaseDocument, ElementData, Node, NodeId, local_name};
use blitz_traits::devtools::DevtoolSettings;
use blitz_traits::events::Point as BlitzPoint;

use style::values::computed::{BorderCornerRadius, ColorOrAuto};
use style::{
    properties::{
        ComputedValues, generated::longhands::visibility::computed_value::T as StyloVisibility,
        style_structs::Font,
    },
    values::{
        computed::{CSSPixelLength, Contain, Overflow},
        specified::box_::{DisplayInside, DisplayOutside},
        specified::image::ImageRendering,
    },
};

use kurbo::{self, Affine, Insets, Point, Rect, Shape, Size, Stroke, Vec2};
use peniko::{self, BlendMode, Fill, ImageData, ImageSampler};
use style::computed_values::isolation::T as Isolation;
use style::values::generics::color::GenericColor;
use taffy::Layout;

/// An opacity just below 1.0, used to force the renderer to allocate an isolated
/// buffer for mask and text-clip isolation layers. Renderers (e.g. vello_cpu) may optimize
/// layers with `Mix::Normal`/`Compose::SrcOver` and an opacity of exactly 1.0 into
/// plain non-isolated clip layers, in which case the mask layer (or `Compose::DestIn`
/// text-clip layer) would erase the backdrop behind the element rather than just the
/// element's own content.
pub(super) const ALMOST_OPAQUE: f32 = 1.0 - f32::EPSILON;

/// A view of the track positions reported by taffy in physical (left-to-right /
/// top-to-bottom) order. Taffy reports tracks in logical order, which for RTL grid
/// containers is physically reversed.
#[derive(Clone, Copy)]
// Krate patch: unused since collapsed borders are painted by the cells
#[allow(dead_code)]
pub(crate) struct PhysicalTracks<'a> {
    positions: &'a [taffy::Line<f32>],
    reversed: bool,
}

#[allow(dead_code)]
impl<'a> PhysicalTracks<'a> {
    pub(crate) fn from_tracks<S: taffy::CheapCloneStr>(
        tracks: &'a taffy::DetailedGridTracksInfo<S>,
    ) -> Self {
        let positions = tracks.positions.as_slice();
        let reversed = positions
            .first()
            .zip(positions.last())
            .is_some_and(|(first, last)| first.start > last.start);
        Self {
            positions,
            reversed,
        }
    }

    fn get(self, index: usize) -> taffy::Line<f32> {
        if self.reversed {
            self.positions[self.positions.len() - 1 - index]
        } else {
            self.positions[index]
        }
    }

    /// Iterate track positions in physical order
    pub(crate) fn iter(self) -> impl ExactSizeIterator<Item = taffy::Line<f32>> + 'a {
        (0..self.positions.len()).map(move |index| self.get(index))
    }

    /// The physical start position of the first track
    pub(crate) fn origin(self) -> f32 {
        if self.positions.is_empty() {
            0.0
        } else {
            self.get(0).start
        }
    }

    /// Total distance from the start of the first track to the end of the last track
    pub(crate) fn span(self) -> f32 {
        if self.positions.is_empty() {
            0.0
        } else {
            self.get(self.positions.len() - 1).end - self.get(0).start
        }
    }
}

/// A short-lived struct which holds a bunch of parameters for rendering a scene so
/// that we don't have to pass them down as parameters
/// Krate patch: with `paint_scene_overscan`, everything a viewport-fixed box
/// draws is recorded between a clip layer of exactly this rectangle (under
/// the identity transform) and its pop. The clip is far larger than any
/// region and changes nothing; a tile cache finds the pair and keeps what is
/// between them apart from the content that scrolls.
/// Krate patch: how far outside the region of `paint_scene_overscan`
/// elements are still painted, in device pixels.
pub const OVERSCAN_CULL_MARGIN: f64 = 256.0;

pub const FIXED_MARK: Rect = Rect::new(-8388607.0, -8388605.0, 8388603.0, 8388601.0);
/// The same around each track and each thumb of the page's bars, which a
/// tile cache keeps as narrow pieces of their own.
pub const BAR_MARK: Rect = Rect::new(-8388607.0, -8388603.0, 8388601.0, 8388599.0);

pub struct BlitzDomPainter<'dom, 'a> {
    /// Input parameters (read only) for generating the Scene
    pub(crate) dom: &'dom BaseDocument,
    pub(crate) scale: f64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) initial_x: f64,
    pub(crate) initial_y: f64,
    /// Krate patch: the area left of and above the initial offset is part of
    /// the page too (a tile cache paints whole tiles around the viewport)
    pub(crate) overscan: bool,
    pub(crate) rasterizer: Option<crate::SurfaceRasterizer>,
    surface_pixels: std::cell::Cell<usize>,
    surface_depth: std::cell::Cell<u8>,
    /// The id of the document's root element (cached to avoid re-resolving it for every element)
    pub(crate) root_element_id: Option<NodeId>,
    pub(crate) canvas_background_node_id: Option<NodeId>,
    pub(crate) layer_manager: LayerManager,
    /// Reusable scratch allocations shared by all text layouts painted for this document.
    pub(crate) draw_text_context: RefCell<DrawTextContext>,
    /// Cached selection ranges for O(1) lookup: node_id -> (start_offset, end_offset)
    /// Krate patch: several, because parts of a paragraph can be left out.
    pub(crate) selection_ranges: HashMap<NodeId, Vec<(usize, usize)>>,

    // Pre-computed `Scene`s for each CustomWidget
    pub(crate) custom_widget_scenes: &'a CustomWidgetSceneMap,
}

impl<'dom, 'a> BlitzDomPainter<'dom, 'a> {
    /// Create a new BlitzDomPainter for the given document
    pub fn new(
        dom: &'dom BaseDocument,
        scale: f64,
        width: u32,
        height: u32,
        initial_x: f64,
        initial_y: f64,
        custom_widget_scenes: &'a CustomWidgetSceneMap,
    ) -> Self {
        let mut selection_ranges: HashMap<NodeId, Vec<(usize, usize)>> = HashMap::new();
        for (node_id, start, end) in dom.get_text_selection_ranges() {
            selection_ranges.entry(node_id).or_default().push((start, end));
        }

        let layer_manager = LayerManager::default();
        let root_element_id = dom.try_root_element().map(|el| el.id);
        let canvas_background_node_id = dom.try_root_element().and_then(|root| {
            let styles = root.primary_styles();
            let color = styles
                .as_ref()
                .map_or(&GenericColor::TRANSPARENT_BLACK, |s| {
                    s.get_background_color()
                });
            if *color == GenericColor::TRANSPARENT_BLACK {
                root.children.iter().find_map(|id| {
                    dom.get_node(*id)
                        .filter(|node| node.data.is_element_with_tag_name(&local_name!("body")))
                        .map(|body| body.id)
                })
            } else {
                Some(root.id)
            }
        });

        Self {
            dom,
            scale,
            width,
            height,
            initial_x,
            initial_y,
            overscan: false,
            rasterizer: None,
            surface_pixels: std::cell::Cell::new(0),
            surface_depth: std::cell::Cell::new(0),
            root_element_id,
            canvas_background_node_id,
            layer_manager,
            draw_text_context: RefCell::new(DrawTextContext::default()),
            selection_ranges,
            custom_widget_scenes,
        }
    }

    /// Draw the current tree to current render surface
    /// Eventually we'll want the surface itself to be passed into the render function, along with things like the viewport
    ///
    /// This assumes styles are resolved and layout is complete.
    /// Make sure you do those before trying to render
    pub fn paint_scene(&self, scene: &mut impl PaintScene) {
        if self.dom.has_pending_critical_resources() {
            return;
        }

        // Simply render the document (the root element (note that this is not the same as the root node)))
        // scene.reset();
        let viewport_scroll = self.dom.as_ref().viewport_scroll();

        // A document without a root element (e.g. an empty iframe sub-document) has
        // nothing to paint.
        let Some(root_element) = self.dom.as_ref().try_root_element() else {
            return;
        };
        let root_id = root_element.id;
        let bg_width = (self.width as f32).max(root_element.final_layout().size.width);
        let bg_height = (self.height as f32).max(root_element.final_layout().size.height);

        let background_color = self
            .canvas_background_node_id
            .and_then(|id| self.dom.get_node(id))
            .and_then(|node| node.primary_styles())
            .map(|style| {
                let current_color = style.clone_color();
                style
                    .get_background_color()
                    .resolve_to_absolute(&current_color)
            });

        if let Some(bg_color) = background_color {
            let bg_color = bg_color.as_srgb_color();
            let mut rect = Rect::from_origin_size(
                (self.initial_x, self.initial_y),
                (bg_width as f64, bg_height as f64),
            );
            // Krate patch: the canvas background has no origin
            if self.overscan {
                rect = Rect::new(0.0, 0.0, self.width as f64, self.height as f64);
            }
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                bg_color,
                None,
                &rect,
                AntiAliasing::Enabled,
            );
        }

        // The root clip rectangle is the viewport (in screen coordinates, with the
        // initial offset already subtracted). Elements outside of this are culled, and
        // scrollports narrow this rectangle further for their descendants.
        let mut viewport_clip_rect = Rect::new(0.0, 0.0, self.width as f64, self.height as f64);
        // Krate patch: with overscan, the region is the whole recorded area
        // (it starts `initial_x` and `initial_y` before the viewport), and
        // elements are culled only well outside it. A tile cache keys a tile
        // by the commands that can reach it, with generous bounds (a glyph
        // run reaches twice its font size); an element culled at one scroll
        // offset and not at the next would change the key of a tile it does
        // not draw into.
        if self.overscan {
            viewport_clip_rect = Rect::new(
                -self.initial_x,
                -self.initial_y,
                self.width as f64 - self.initial_x,
                self.height as f64 - self.initial_y,
            )
            .inflate(OVERSCAN_CULL_MARGIN, OVERSCAN_CULL_MARGIN);
        }

        self.render_element(
            scene,
            root_id,
            Affine::translate(Vec2 {
                x: self.initial_x - (viewport_scroll.x * self.scale),
                y: self.initial_y - (viewport_scroll.y * self.scale),
            }),
            viewport_clip_rect,
        );

        // Krate patch: the page's bars stay where they are over everything.
        #[cfg(feature = "scrollbars")]
        if self.dom.scrollbar_opacity(root_id) > 0.0
            && (self.dom.viewport_bar_room() != (0.0, 0.0)
                || self.dom.scrollbar_platform() == blitz_dom::ScrollbarPlatform::Overlay)
        {
            let at = Affine::translate(Vec2::new(self.initial_x, self.initial_y));
            scrollbars::draw(scene, self.dom, root_id, at, self.scale, self.overscan);
        }

        // Render debug overlay
        if self.dom.devtools().highlight_hover {
            if let Some(node_id) = self.dom.as_ref().get_hover_node_id() {
                render_debug_overlay(
                    scene,
                    self.dom,
                    node_id,
                    self.scale,
                    self.initial_x,
                    self.initial_y,
                );
            }
        }
        if let Some(node_id) = self.dom.devtools().highlight_node {
            // Only nodes with element data have a layout to visualise
            if self
                .dom
                .as_ref()
                .get_node(node_id)
                .is_some_and(|node| node.element_data().is_some())
            {
                render_debug_overlay(
                    scene,
                    self.dom,
                    node_id,
                    self.scale,
                    self.initial_x,
                    self.initial_y,
                );
            }
        }
    }

    fn node_transform(&self, node: &Node, parent: Affine) -> Affine {
        let location = node.final_layout().location;
        parent
            * Affine::translate(Vec2::new(location.x as f64, location.y as f64) * self.scale)
            * node.transform().as_deref().and_then(|t| t.affine()).unwrap_or_default()
    }

    fn scrolled_transform(&self, node: &Node, transform: Affine) -> Affine {
        transform.then_translate(Vec2 {
            x: -node.scroll_offset().x * self.scale,
            y: -node.scroll_offset().y * self.scale,
        })
    }

    /// Paint an SVG image as its own isolated group, so blend modes inside the image
    /// composite with the image's own content rather than the page behind it.
    #[cfg(feature = "svg")]
    pub(crate) fn draw_svg_image(
        &self,
        scene: &mut impl PaintScene,
        tree: &anyrender_svg::usvg::Tree,
        transform: Affine,
    ) {
        // `1.0 - EPSILON` stops the layer from being demoted to a non-isolating clip layer.
        self.layer_manager.maybe_with_layer(
            scene,
            true,
            BlendMode::default(),
            1.0 - f32::EPSILON,
            Affine::IDENTITY,
            &Rect::new(
                self.initial_x,
                self.initial_y,
                self.initial_x + self.width as f64,
                self.initial_y + self.height as f64,
            ),
            None,
            None,
            |scene| {
                #[cfg(target_os = "macos")]
                if let Some(labels) = svg_labels::record(tree, transform) {
                    scene.append_scene(labels, Affine::IDENTITY);
                    return;
                }
                anyrender_svg::render_svg_tree(scene, tree, transform);
            },
        );
    }

    /// The axes in which a node clips its overflow.
    fn clipped_axes(&self, node: &Node, styles: &ComputedValues) -> BlitzPoint<bool> {
        if self.root_element_id == Some(node.id) {
            return BlitzPoint { x: false, y: false };
        }
        let box_style = styles.get_box();
        let contain_paint = box_style.slow_clone_contain().contains(Contain::PAINT) && {
            let display = styles.clone_display();
            let is_internal_table_box_other_than_cell = display.outside()
                == DisplayOutside::InternalTable
                && display.inside() != DisplayInside::TableCell;
            !display.is_inline_flow() && !is_internal_table_box_other_than_cell
        };
        let element = node.element_data();
        let clips_both_axes = element.and_then(|e| e.raster_image_data()).is_some()
            || element.and_then(|e| e.sub_doc_data()).is_some()
            || element.and_then(|e| e.text_input_data()).is_some()
            || contain_paint;
        if clips_both_axes {
            return BlitzPoint { x: true, y: true };
        }
        // Any axis whose overflow is not `visible` clips, which covers scroll containers
        // (hidden, scroll, auto) as well as `clip`. Scroll containers always clip both axes,
        // because those values force a `visible` partner axis to compute to `auto`. So only
        // `overflow: clip` can leave one axis clipped and the other visible.
        BlitzPoint {
            x: !matches!(box_style.overflow_x, Overflow::Visible),
            y: !matches!(box_style.overflow_y, Overflow::Visible),
        }
    }

    fn draw_text_mask(
        &self,
        scene: &mut impl PaintScene,
        node_id: NodeId,
        transform: Affine,
        root: bool,
    ) {
        let node = &self.dom.as_ref().tree()[node_id];
        if matches!(node.taffy_display(), taffy::Display::None) || (!root && node.is_out_of_flow())
        {
            return;
        }
        let Some(styles) = node.primary_styles() else {
            return;
        };
        if styles.get_inherited_box().visibility != StyloVisibility::Visible
            || node.element_data().is_none()
        {
            return;
        }
        let cx = self.element_cx(node, *node.final_layout(), transform, None);
        let clipped_axes = self.clipped_axes(node, &styles);
        let clip = if cx.text_input.is_some() {
            cx.frame.text_input_clip_shape()
        } else {
            overflow_clip_shape(&cx.frame, clipped_axes)
        };
        let pushed = self.layer_manager.maybe_push_layer(
            scene,
            clipped_axes.x || clipped_axes.y,
            BlendMode::default(),
            1.0,
            transform,
            &clip,
            None,
            None,
        );
        let transform = self.scrolled_transform(node, transform);
        if node.flags.is_inline_root() {
            if let Some(layout) = &cx.element.inline_layout_data {
                let layout_box = node.final_layout();
                let x = (layout_box.padding.left + layout_box.border.left) as f64
                    - node.scroll_offset().x;
                let y = (layout_box.padding.top + layout_box.border.top) as f64
                    - node.scroll_offset().y
                    + layout.block_offset as f64;
                let text_transform =
                    transform * Affine::translate((x * self.scale, y * self.scale));
                crate::text::stroke_text(
                    scene,
                    layout.layout.lines(),
                    self.dom,
                    text_transform,
                    TextPaintOptions {
                        scale: self.scale,
                        brush_override: Some(Color::BLACK),
                        is_of_root: false,
                    },
                    node.id,
                    &mut self.draw_text_context.borrow_mut(),
                );
            }
        }
        if let Some(children) = &*node.layout_children.borrow() {
            for &child_id in children {
                let child = &self.dom.as_ref().tree()[child_id];
                self.draw_text_mask(
                    scene,
                    child_id,
                    self.node_transform(child, transform),
                    false,
                );
            }
        }
        self.layer_manager.maybe_pop_layer(scene, pushed);
    }

    /// Renders a node, but is guaranteed that the node is an element
    /// This is because the font_size is calculated from layout resolution and all text is rendered directly here, instead
    /// of a separate text stroking phase.
    ///
    /// In Blitz, text styling gets its attributes from its container element/resolved styles
    /// In other libraries, text gets its attributes from a `text` element - this is not how HTML works.
    ///
    /// Approaching rendering this way guarantees we have all the styles we need when rendering text with not having
    /// to traverse back to the parent for its styles, or needing to pass down styles
    fn render_element(
        &self,
        scene: &mut impl PaintScene,
        node_id: NodeId,
        parent_style_transform: Affine,
        clip_rect: Rect,
    ) {
        let node = &self.dom.as_ref().tree()[node_id];
        if node.hides_backface() {
            return;
        }
        if let Some(transform) = node.transform().as_deref()
            && transform.affine().is_none()
            && let Some(rasterizer) = self.rasterizer
        {
            self.draw_projected(scene, node, *transform, parent_style_transform, clip_rect, rasterizer);
            return;
        }
        self.render_flat_element(scene, node_id, parent_style_transform, clip_rect);
    }

    fn render_flat_element(
        &self,
        scene: &mut impl PaintScene,
        node_id: NodeId,
        parent_style_transform: Affine,
        clip_rect: Rect,
    ) {
        let node = &self.dom.as_ref().tree()[node_id];
        self.dom.as_ref().tree().work.count_painted();

        // Early return if the element is hidden
        if matches!(node.taffy_display(), taffy::Display::None) {
            return;
        }

        // Only draw elements with a style
        let Some(styles) = node.primary_styles() else {
            return;
        };

        // Hide inputs with type=hidden
        // Implemented here rather than using the style engine for performance reasons
        if node.data.is_element_with_tag_name(&local_name!("input"))
            && node.attr(local_name!("type")) == Some("hidden")
        {
            return;
        }

        // Hide elements with a visibility style other than visible
        if styles.get_inherited_box().visibility != StyloVisibility::Visible {
            return;
        }

        let effects = styles.get_effects();
        let opacity = effects.opacity;
        if opacity == 0.0 {
            return;
        }
        let has_opacity = opacity < 1.0;

        let clipped_axes = self.clipped_axes(node, &styles);
        let should_clip = clipped_axes.x || clipped_axes.y;
        let is_text_input = node
            .element_data()
            .and_then(|el| el.text_input_data())
            .is_some();

        // Apply padding/border offset to inline root
        let taffy::Layout {
            size,
            border,
            padding,
            ..
        } = *node.final_layout();
        let box_size = Size::new(
            size.width as f64 * self.scale,
            size.height as f64 * self.scale,
        );
        let border_box = Rect::from_origin_size(Point::ORIGIN, box_size);
        let scaled_pb = (padding + border).map(f64::from);
        let content_position = kurbo::Point {
            x: scaled_pb.left,
            y: scaled_pb.top,
        };
        let content_box_size = kurbo::Size {
            width: (size.width as f64 - scaled_pb.left - scaled_pb.right) * self.scale,
            height: (size.height as f64 - scaled_pb.top - scaled_pb.bottom) * self.scale,
        };

        // Don't render things that are out of view
        let overflow = *node.scrollable_overflow();
        let transform = self.node_transform(node, parent_style_transform);
        // Krate patch: singular transforms have no painted subtree. A
        // border image can intersect the viewport outside the border box.
        if transform.determinant() == 0.0 {
            return;
        }
        let paint_box = border_image::area(
            &styles, border_box,
            insets_from_taffy_rect(border.map(|v| v as f64 * self.scale)), self.scale,
        );
        let screen_transform = Affine::translate(Vec2 {
            x: -self.initial_x,
            y: -self.initial_y,
        }) * transform;
        let screen_bbox = screen_transform.transform_rect_bbox(overflow.union(paint_box));

        // Cull elements that fall entirely outside the current clip rectangle. In addition to
        // the viewport, `clip_rect` is narrowed by any ancestor scrollport (see below), so this
        // also culls elements scrolled out of view inside a clipping/scrolling container.
        if screen_bbox.x1 < clip_rect.x0
            || screen_bbox.x0 > clip_rect.x1
            || screen_bbox.y1 < clip_rect.y0
            || screen_bbox.y0 > clip_rect.y1
        {
            return;
        }

        // Cull elements whose transformed geometry is not representable in f32 (e.g.
        // `transform: scale(99e99)`): the renderer works in f32 and flattening such paths
        // can attempt to allocate an unbounded number of line segments.
        let f32_max = f64::from(f32::MAX);
        if !screen_bbox.is_finite()
            || [
                screen_bbox.x0,
                screen_bbox.y0,
                screen_bbox.x1,
                screen_bbox.y1,
            ]
            .iter()
            .any(|c| c.abs() > f32_max)
        {
            return;
        }

        // Optimise zero-area (/very small area) clips by not rendering at all
        let clip_area = content_box_size.width * content_box_size.height;
        let overflow_area =
            node.scrollable_overflow().width() * node.scrollable_overflow().height();
        if should_clip && clip_area < 0.01 && overflow_area < 0.01 {
            return;
        }

        #[cfg(feature = "custom-widget")]
        let custom_widget_scene = self.custom_widget_scenes.get(&(self.dom.id(), node_id));
        #[cfg(not(feature = "custom-widget"))]
        let custom_widget_scene = None;

        // Apply CSS transform property (where transforms are 2d)

        let mut cx = self.element_cx(node, *node.final_layout(), transform, custom_widget_scene);

        // If this element clips its overflow it establishes a scrollport: narrow the clip
        // rectangle passed to descendants to the visible (clipped) region so that content
        // scrolled out of view is culled rather than drawn and clipped away. The box used
        // here matches the clip applied to the content below.
        let child_clip_rect = if should_clip {
            let clip_box = if is_text_input {
                cx.frame.text_input_clip_shape()
            } else {
                overflow_clip_shape(&cx.frame, clipped_axes)
            };
            clip_rect.intersect(screen_transform.transform_rect_bbox(clip_box.bounding_box()))
        } else {
            clip_rect
        };

        // CSS 2 `clip` property (absolutely positioned elements only). Applies to the whole of
        // the element's rendering (including outlines and shadows), so it is the outermost layer.
        let css_clip_rect = cx.css_clip_rect();
        if css_clip_rect.is_some_and(|rect| rect.is_zero_area()) {
            return;
        }
        let css_clip_layer_pushed = self.layer_manager.maybe_push_layer(
            scene,
            css_clip_rect.is_some(),
            BlendMode::default(),
            1.0,
            cx.transform,
            &css_clip_rect.unwrap_or(Rect::ZERO),
            None,
            None,
        );

        // Use the viewport in scene coordinates so outlines, shadows and overflowing
        // descendants are not clipped to the element's border box.
        let blend = convert_blend_mode(effects.mix_blend_mode);
        let isolate = styles.get_box().isolation == Isolation::Isolate;
        let blend_layer_pushed = self.layer_manager.maybe_push_layer(
            scene,
            isolate || blend != BlendMode::default(),
            blend,
            if isolate { 1.0 - f32::EPSILON } else { 1.0 },
            Affine::IDENTITY,
            &Rect::new(
                self.initial_x,
                self.initial_y,
                self.initial_x + self.width as f64,
                self.initial_y + self.height as f64,
            ),
            None,
            None,
        );

        let paints_own_box = !node.is_inline_with_only_block_children();

        // Krate patch: clipping also applies to shadows and outlines.
        self.layer_manager.with_clip_path(
            scene,
            cx.transform,
            cx.clip_path_shape(),
            |scene| {
                // If the element has a CSS `mask`, then push an isolation layer for the
                // masked content. The mask is applied when the layer is popped below.
                let mask_layer_pushed = cx.maybe_push_css_mask_layer(scene);
                // `cx.transform` is mutated to apply scroll offsets while drawing content.
                // Save it so that the mask can be drawn untransformed by scroll offsets.
                let unscrolled_transform = cx.transform;

                let border_box = cx.frame.border_box;
                // Krate patch: an omitted drop-shadow color is currentColor.
                let color = styles.clone_color();
                let filter = convert_filters(&effects.filter.0, border_box, &color).map(Arc::new);
                let backdrop_filter =
                    convert_filters(&effects.backdrop_filter.0, border_box, &color).map(Arc::new);

                // Adjust effect layer clip by filter expansion area
                //
                // Returns a rectangle centered at the origin representing how much the filter
                // expands the processing region in each direction. The rect coordinates are:
                // - x0: negative left expansion
                // - y0: negative top expansion
                // - x1: positive right expansion
                // - y1: positive bottom expansion
                let filter_expansion_area = filter
                    .as_ref()
                    .map(|f| f.expansion_rect())
                    .unwrap_or(Rect::ZERO);

                // The opacity group must include visible overflow and decorations.
                // The backdrop filter itself samples only inside the border box.
                let mut effect_layer_clip = border_box;
                if (has_opacity || filter.is_some()) && backdrop_filter.is_none() {
                    effect_layer_clip = paint_box.union(overflow);
                    effect_layer_clip = effect_layer_clip.union(
                        decoration_bounds(&styles, &cx.frame, self.scale),
                    );
                }
                effect_layer_clip.x0 += filter_expansion_area.x0;
                effect_layer_clip.y0 += filter_expansion_area.y0;
                effect_layer_clip.x1 += filter_expansion_area.x1;
                effect_layer_clip.y1 += filter_expansion_area.y1;

                // A backdrop layer is bounded by the border box. Keep the
                // decorations that extend outside it in the enclosing clip.
                let backdrop = backdrop_filter.is_some();
                if backdrop && paints_own_box {
                    cx.draw_outset_box_shadow(scene);
                }
                self.layer_manager.maybe_with_layer(
                    scene,
                    has_opacity || filter.is_some() || backdrop_filter.is_some(),
                    BlendMode::default(),
                    opacity,
                    cx.transform,
                    &effect_layer_clip,
                    filter,
                    backdrop_filter,
                    |scene| {
                        let native = paints_own_box && cx.has_native_frame();
                        if paints_own_box {
                            if !backdrop {
                                cx.draw_outset_box_shadow(scene);
                            }
                            if native {
                                cx.draw_native_frame(scene);
                            } else {
                                cx.draw_background(scene);
                            }
                            cx.draw_inset_box_shadow(scene);
                        }
                        cx.draw_table_row_backgrounds(scene);
                        cx.draw_table_borders(scene);
                        if cx.has_collapsed_borders() {
                            cx.draw_collapsed_cell_borders(scene);
                        } else if paints_own_box && !native {
                            if let Some(legend) = self.dom.fieldset_legend(node) {
                                cx.draw_fieldset_border(scene, legend);
                            } else {
                                cx.draw_border(scene);
                            }
                        }
                        cx.stroke_devtools(scene);

                        let clip = if is_text_input {
                            &cx.frame.text_input_clip_shape()
                        } else {
                            &overflow_clip_shape(&cx.frame, clipped_axes)
                        };

                        // Clip layer if box requires clipping. Opacity set to 1.0
                        self.layer_manager.maybe_with_layer(
                            scene,
                            should_clip,
                            BlendMode::default(),
                            1.0, // opacity
                            cx.transform,
                            clip,
                            None,
                            None,
                            |scene| {
                                // Now that background has been drawn, offset pos and cx in order to draw our contents scrolled
                                let content_position = Point {
                                    x: content_position.x - node.scroll_offset().x,
                                    y: content_position.y - node.scroll_offset().y,
                                };

                                cx.transform = self.scrolled_transform(node, cx.transform);
                                cx.draw_image(scene);
                                #[cfg(feature = "svg")]
                                cx.draw_svg(scene);
                                #[cfg(feature = "custom-widget")]
                                cx.draw_custom_widget(scene);
                                cx.draw_sub_document(scene);
                                cx.draw_input(scene);
                                cx.draw_text_input_text(scene, content_position);
                                cx.draw_inline_layout(scene, content_position);
                                cx.draw_marker(scene, content_position);
                                cx.draw_children(scene, cx.transform, child_clip_rect);
                            },
                        );

                        // Overlay scrollbars, drawn unscrolled above the
                        // clipped content.
                        cx.transform = unscrolled_transform;
                        #[cfg(feature = "scrollbars")]
                        cx.draw_scrollbars(scene);
                        cx.draw_resize_grip(scene);
                        // Negative outline offsets overlap the element's own paint.
                        if !backdrop {
                            cx.draw_outline(scene);
                        }
                    },
                );
                if backdrop {
                    cx.draw_outline(scene);
                }

                // Apply the CSS `mask` (if any) to the content drawn above
                cx.transform = unscrolled_transform;
                cx.maybe_pop_css_mask_layer(scene, mask_layer_pushed);
            },
        );

        self.layer_manager
            .maybe_pop_layer(scene, blend_layer_pushed);
        self.layer_manager
            .maybe_pop_layer(scene, css_clip_layer_pushed);
    }

    fn render_node(
        &self,
        scene: &mut impl PaintScene,
        node_id: NodeId,
        parent_style_transform: Affine,
        clip_rect: Rect,
    ) {
        let node = &self.dom.as_ref().tree()[node_id];

        match &node.data {
            NodeData::Element(_) | NodeData::AnonymousBlock(_) => {
                // Krate patch: what a box draws that keeps its place in the
                // viewport is bracketed by a marker (see `FIXED_MARK`).
                let mark =
                    self.overscan && (node.is_viewport_fixed() || node.is_stuck_to_viewport());
                if mark {
                    scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &FIXED_MARK);
                }
                self.render_element(scene, node_id, parent_style_transform, clip_rect);
                if mark {
                    scene.pop_layer();
                }
            }
            NodeData::Text(TextNodeData { .. }) => {
                // Text nodes should never be rendered directly
                // (they should always be rendered as part of an inline layout)
                // unreachable!()
            }
            NodeData::Document(_) => {}
            // NodeData::Doctype => {}
            NodeData::Comment { .. } => {} // NodeData::ProcessingInstruction { .. } => {}
        }
    }

    fn element_cx(
        &'dom self,
        node: &'dom Node,
        layout: Layout,
        transform: Affine,
        custom_widget_scene: Option<&'a Scene>,
    ) -> ElementCx<'dom, 'a> {
        let style = node
            .stylo_element_data()
            .primary_styles()
            .as_ref()
            .map(|styles| (*styles).clone())
            .unwrap_or_else(|| {
                ComputedValues::initial_values_with_font_override(Font::initial_values()).to_arc()
            });

        let scale = self.scale;

        // todo: maybe cache this so we don't need to constantly be figuring it out
        // It is quite a bit of math to calculate during render/traverse
        // Also! we can cache the bezpaths themselves, saving us a bunch of work
        let mut frame = create_css_rect(&style, &layout, scale);
        if let Some(legend) = self.dom.fieldset_legend(node) {
            let height = f64::from(legend.final_layout().size.height) * scale;
            frame.border_box.y0 = ((height - frame.border_width.y0) / 2.0)
                .round().clamp(0.0, frame.border_box.y1.max(0.0));
        }

        let element = node.element_data().unwrap();

        ElementCx {
            context: self,
            frame,
            scale,
            style,
            node,
            element,
            transform,
            #[cfg(feature = "svg")]
            svg: match element.image_data() {
                Some(blitz_dom::node::ImageData::Svg(svg)) => Some(svg),
                _ => None,
            },
            text_input: element.text_input_data(),
            list_item: element.list_item_data.as_deref(),
            devtools: self.dom.devtools(),
            custom_widget_scene,
        }
    }
}

fn to_image_quality(image_rendering: ImageRendering) -> peniko::ImageQuality {
    match image_rendering {
        ImageRendering::Auto => peniko::ImageQuality::Medium,
        ImageRendering::CrispEdges => peniko::ImageQuality::Low,
        ImageRendering::Pixelated => peniko::ImageQuality::Low,
    }
}

/// The transform from an SVG's rendered tree to a viewport of the given size.
#[cfg(feature = "svg")]
fn svg_viewport_affine(svg: &blitz_dom::node::SvgImageData, width: f32, height: f32) -> Affine {
    let t = svg.viewport_transform(width, height);
    Affine::new([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from))
}

/// Ensure that the `resized_image` field has a correctly sized image
fn to_peniko_image(image: &RasterImageData, quality: peniko::ImageQuality) -> peniko::ImageBrush {
    peniko::ImageBrush {
        image: ImageData {
            data: image.data.clone(),
            format: peniko::ImageFormat::Rgba8,
            width: image.width,
            height: image.height,
            alpha_type: peniko::ImageAlphaType::Alpha,
        },
        sampler: ImageSampler {
            x_extend: peniko::Extend::Repeat,
            y_extend: peniko::Extend::Repeat,
            quality,
            alpha: 1.0,
        },
    }
}

/// A context of loaded and hot data to draw the element from
struct ElementCx<'dom, 'a> {
    context: &'dom BlitzDomPainter<'dom, 'a>,
    frame: CssBox,
    style: style::servo_arc::Arc<ComputedValues>,
    scale: f64,
    node: &'dom Node,
    element: &'dom ElementData,
    transform: Affine,
    #[cfg(feature = "svg")]
    svg: Option<&'dom blitz_dom::node::SvgImageData>,
    text_input: Option<&'dom TextInputData>,
    list_item: Option<&'dom ListItemLayout>,
    devtools: &'dom DevtoolSettings,
    #[cfg_attr(not(feature = "custom-widget"), expect(unused))]
    custom_widget_scene: Option<&'a Scene>,
}

/// Converts parley BoundingBox into peniko Rect
fn convert_rect(rect: &parley::BoundingBox) -> kurbo::Rect {
    peniko::kurbo::Rect::new(rect.x0, rect.y0, rect.x1, rect.y1)
}

impl ElementCx<'_, '_> {
    /// Krate patch: the bars of a scroll container, clipped to its padding
    /// box where that is rounded.
    #[cfg(feature = "scrollbars")]
    fn draw_scrollbars(&self, scene: &mut impl PaintScene) {
        // The page's bars are drawn last, by `paint_scene`.
        if !self.node.has_scrollbars()
            || self.context.root_element_id == Some(self.node.id)
        {
            return;
        }
        let node_id = self.node.id;
        let styles = self.node.primary_styles();
        let rounded = styles.is_some_and(|s| {
            let border = s.get_border();
            [
                &border.border_top_left_radius,
                &border.border_top_right_radius,
                &border.border_bottom_left_radius,
                &border.border_bottom_right_radius,
            ]
            .iter()
            .any(|r| r.0.width.0.to_length().is_none_or(|l| l.px() != 0.0))
        });
        let room = self.node.final_layout().scrollbar_size;
        let clip = rounded && (room.width > 0.0 || room.height > 0.0);
        if clip {
            scene.push_clip_layer(Fill::NonZero, self.transform, &self.frame.padding_box_path());
        }
        scrollbars::draw(
            scene,
            self.context.dom,
            node_id,
            self.transform,
            self.scale,
            false,
        );
        if clip {
            scene.pop_layer();
        }
    }

    /// Krate patch: the lines of a layout that can show in the area that is drawn,
    /// with room for glyphs, lines and shadows outside of their line.
    fn lines_near(
        &self,
        layout: &parley::Layout<blitz_dom::node::TextBrush>,
        transform: Affine,
    ) -> std::ops::Range<usize> {
        const ROOM: f64 = 256.0;
        let all = 0..layout.len();
        let [_, b, c, d, _, y] = transform.as_coeffs();
        if layout.len() < 8 || b != 0.0 || c != 0.0 || d <= 0.0 {
            return all;
        }
        let y = y - self.context.initial_y;
        let (from, to) = (-ROOM - y, self.context.height as f64 + ROOM - y);
        let below = |v: f64, at: usize, end: bool| {
            layout.get(at).is_some_and(|line| {
                let m = line.metrics();
                let edge = if end {
                    m.block_max_coord
                } else {
                    m.block_min_coord
                };
                f64::from(edge) * d < v
            })
        };
        // The first line that does not end before `v`, or does not begin before it.
        let find = |v: f64, end: bool| {
            let (mut low, mut high) = (0, layout.len());
            while low < high {
                let mid = low + (high - low) / 2;
                if below(v, mid, end) {
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
            low
        };
        let first = find(from, true);
        first..find(to, false).max(first)
    }

    fn draw_inline_layout(&self, scene: &mut impl PaintScene, pos: Point) {
        if self.node.flags.is_inline_root() {
            let text_layout = self.element
                .inline_layout_data
                .as_ref()
                .unwrap_or_else(|| {
                    panic!("Tried to render node marked as inline root that does not have an inline layout: {:?}", self.node);
                });

            // Text keeps its unrounded position; only box edges are snapped to whole pixels.
            let subpixel_offset = text_layout.content_box_subpixel_offset;
            let pos = Point {
                x: pos.x + subpixel_offset.x as f64,
                y: pos.y + subpixel_offset.y as f64 + text_layout.block_offset as f64,
            };
            let transform =
                self.transform * Affine::translate((pos.x * self.scale, pos.y * self.scale));

            // Render inline element backgrounds (e.g. `<span style="background: ...">`)
            // behind the text and selection highlight.
            // Krate patch: lines cut by `-webkit-line-clamp` are not painted, nor are
            // those that are nowhere near the area that is drawn.
            let mut visible = self.lines_near(&text_layout.layout, transform);
            visible.end = visible
                .end
                .min(text_layout.clamped_lines.unwrap_or(usize::MAX));
            let lines = || {
                let lines = text_layout.layout.lines().skip(visible.start);
                lines.take(visible.len())
            };
            let layout = &text_layout.layout;
            let has_boxes = layout.inline_boxes().len() > 0
                || layout.styles().iter().any(|s| s.brush.id != self.node.id);
            if has_boxes {
                crate::text::draw_inline_backgrounds(
                    scene,
                    lines(),
                    self.context.dom,
                    transform,
                    self.scale,
                    self.node.id,
                );
            }

            // Render text selection highlight (if any) using cached selection ranges
            for &(sel_start, sel_end) in self
                .context
                .selection_ranges
                .get(&self.node.id)
                .into_iter()
                .flatten()
            {
                crate::text::draw_text_selection(
                    scene,
                    &text_layout.layout,
                    transform,
                    sel_start,
                    sel_end,
                    self.context.dom,
                    self.node.id,
                    self.scale,
                );
            }

            // Render text
            let mut draw_text_context = self.context.draw_text_context.borrow_mut();
            crate::text::stroke_text(
                scene,
                lines(),
                self.context.dom,
                transform,
                TextPaintOptions {
                    scale: self.scale,
                    brush_override: None,
                    is_of_root: false,
                },
                self.node.id,
                &mut draw_text_context,
            );
            drop(draw_text_context);
            self.draw_page_caret(scene, transform);
        }
    }

    /// Krate patch: the caret of an element that is edited in place.
    fn draw_page_caret(&self, scene: &mut impl PaintScene, transform: Affine) {
        let painted = self.context.dom.living().and_then(|l| l.painted.as_ref());
        let Some((root, index, before)) = painted.and_then(|p| p.caret) else {
            return;
        };
        if root != self.node.id {
            return;
        }
        let Some(inline) = self.element.inline_layout_data.as_ref() else {
            return;
        };
        let affinity = if before {
            parley::Affinity::Upstream
        } else {
            parley::Affinity::Downstream
        };
        let cursor = parley::Cursor::from_byte_index(&inline.layout, index, affinity);
        let rect = cursor.geometry(&inline.layout, 1.5 * self.scale as f32);
        let transform = blitz_dom::node::Columns::for_root(self.context.dom, root, self.scale)
            .map_or(transform, |columns| {
                transform * columns.for_band(rect.y0, rect.y1)
            });
        let color = self.style.get_inherited_text().color;
        let caret_color = match &self.style.get_inherited_ui().caret_color.0 {
            ColorOrAuto::Auto => color,
            ColorOrAuto::Color(caret_color) => caret_color.resolve_to_absolute(&color),
        };
        scene.fill(
            Fill::NonZero,
            transform,
            caret_color.as_srgb_color(),
            None,
            &convert_rect(&rect),
            AntiAliasing::Enabled,
        );
    }

    fn draw_text_input_text(&self, scene: &mut impl PaintScene, pos: Point) {
        // Render the text in text inputs
        if let Some(input_data) = self.text_input {
            // For single-line inputs, add an offset to vertically center the text input layout
            // within the content box of it's node.
            let y_offset = self.node.text_input_v_centering_offset(self.scale);
            let subpixel_offset = input_data.content_box_subpixel_offset;
            // Krate patch: leave 4px by the label and 16px by the arrow.
            let native_select = self.is_native_select();
            let ltr = self.style.writing_mode.is_bidi_ltr();
            let x_inset = if !native_select {
                0.0
            } else if ltr {
                4.0
            } else {
                let width = input_data.editor.try_layout().map_or(0.0, |l| l.width()) as f64;
                (self.frame.content_box().width() - width) / self.scale - 4.0
            };
            let pos = Point {
                x: pos.x + subpixel_offset.x as f64 + x_inset,
                y: pos.y + subpixel_offset.y as f64 + y_offset,
            };

            // Apply the scroll offset (stored in CSS pixels, scaled here to device pixels) so
            // that the caret stays visible. Single-line inputs scroll horizontally; multi-line
            // inputs scroll vertically.
            let scroll_offset = input_data.scroll_offset as f64 * self.scale;
            let (scroll_x, scroll_y) = if input_data.is_multiline {
                (0.0, scroll_offset)
            } else {
                (scroll_offset, 0.0)
            };

            let transform = self.transform
                * Affine::translate((pos.x * self.scale - scroll_x, pos.y * self.scale - scroll_y));

            // Krate patch: the label of a select is not edited, so it has
            // neither a caret nor a selection.
            if self.node.is_focussed() && !self.is_native_select_label() {
                // Render selection/caret
                for (rect, _line_idx) in input_data.editor.selection_geometry().iter() {
                    scene.fill(
                        Fill::NonZero,
                        transform,
                        SELECTION_COLOR,
                        None,
                        &convert_rect(rect),
                        AntiAliasing::Enabled,
                    );
                }
                // Krate patch: a line under what an input method composes.
                if let (Some(range), Some(layout)) =
                    (input_data.editor.raw_compose(), input_data.editor.try_layout())
                {
                    let at = |index| {
                        parley::Cursor::from_byte_index(layout, index, parley::Affinity::Downstream)
                    };
                    let composed = parley::Selection::new(at(range.start), at(range.end));
                    let color = self.style.get_inherited_text().color.as_srgb_color();
                    let thick = self.scale.max(1.0).round();
                    composed.geometry_with(layout, |rect, _| {
                        let y = rect.y1.round() - thick;
                        scene.fill(
                            Fill::NonZero,
                            transform,
                            color,
                            None,
                            &Rect::new(rect.x0, y, rect.x1, y + thick),
                            AntiAliasing::Enabled,
                        );
                    });
                }
                if let Some(cursor) = input_data.editor.cursor_geometry(1.5) {
                    let color = self.style.get_inherited_text().color;
                    let caret_color = match &self.style.get_inherited_ui().caret_color.0 {
                        ColorOrAuto::Auto => color,
                        ColorOrAuto::Color(caret_color) => caret_color.resolve_to_absolute(&color),
                    };

                    scene.fill(
                        Fill::NonZero,
                        transform,
                        caret_color.as_srgb_color(),
                        None,
                        &convert_rect(&cursor),
                        AntiAliasing::Enabled,
                    );
                };
            }

            // Render text. A control whose value changed since it was laid
            // out, as a slider that is dragged, has no layout until the next.
            let Some(layout) = input_data.editor.try_layout() else {
                return;
            };
            if native_select {
                let mut clip = self.frame.content_box();
                if clip.width() <= 20.0 * self.scale {
                    return;
                }
                clip.x0 += if ltr { 4.0 } else { 16.0 } * self.scale;
                clip.x1 -= if ltr { 16.0 } else { 4.0 } * self.scale;
                scene.push_clip_layer(Fill::NonZero, self.transform, &clip);
            }
            let mut draw_text_context = self.context.draw_text_context.borrow_mut();
            crate::text::stroke_text(
                scene,
                layout.lines(),
                self.context.dom,
                transform,
                TextPaintOptions {
                    scale: self.scale,
                    brush_override: None,
                    is_of_root: false,
                },
                self.node.id,
                &mut draw_text_context,
            );
            if native_select {
                scene.pop_layer();
            }
        }
    }

    fn draw_marker(&self, scene: &mut impl PaintScene, pos: Point) {
        if let Some(ListItemLayout {
            marker,
            position: ListItemLayoutPosition::Outside(layout),
            content_box_subpixel_offset,
            ..
        }) = self.list_item
        {
            // Right align and pad the bullet when rendering outside
            let x_padding = match marker {
                Marker::Char(_) => 8.0,
                Marker::String(_) => 0.0,
            };
            // Outside markers are placed outside the list item's border box
            // (`pos` is the origin of its content box)
            let item_layout = self.node.final_layout();
            let x_offset = -(layout.full_width() / layout.scale()
                + x_padding
                + item_layout.padding.left
                + item_layout.border.left);

            // Align the marker with the baseline of the first line of text in the list item
            let y_offset = if let Some((text_layout, first_text_line)) = &self
                .element
                .inline_layout_data
                .as_ref()
                .and_then(|text_layout| Some((text_layout, text_layout.layout.lines().next()?)))
            {
                (first_text_line.metrics().baseline
                    - layout.lines().next().unwrap().metrics().baseline)
                    / layout.scale()
                    + text_layout.block_offset
            } else {
                0.0
            };

            let pos = Point {
                x: pos.x + (content_box_subpixel_offset.x + x_offset) as f64,
                y: pos.y + (content_box_subpixel_offset.y + y_offset) as f64,
            };

            let transform =
                self.transform * Affine::translate((pos.x * self.scale, pos.y * self.scale));

            let mut draw_text_context = self.context.draw_text_context.borrow_mut();
            crate::text::stroke_text(
                scene,
                layout.lines(),
                self.context.dom,
                transform,
                TextPaintOptions {
                    scale: self.scale,
                    brush_override: None,
                    is_of_root: true,
                },
                self.node.id,
                &mut draw_text_context,
            );
        }
    }

    fn draw_children(
        &self,
        scene: &mut impl PaintScene,
        parent_style_transform: Affine,
        clip_rect: Rect,
    ) {
        // Negative z_index hoisted nodes

        if let Some(hoisted) = &self.node.stacking_context {
            for hoisted_child in hoisted.neg_z_hoisted_children() {
                let position = hoisted_child.position(self.node.tree(), self.node.id);
                let pos = kurbo::Vec2 {
                    x: position.x as f64 * self.scale,
                    y: position.y as f64 * self.scale,
                };
                self.render_node(
                    scene,
                    hoisted_child.node_id,
                    parent_style_transform.pre_translate(pos),
                    clip_rect,
                );
            }
        }

        // Regular children
        if let Some(children) = &*self.node.paint_children.borrow() {
            // Krate patch: only the children that can be in the clip rectangle,
            // which starts at the viewport.
            let to_screen = parent_style_transform
                .then_translate(Vec2::new(-self.context.initial_x, -self.context.initial_y));
            let near = if to_screen.determinant().abs() > 1e-9 {
                let area = to_screen.inverse().transform_rect_bbox(clip_rect);
                let area = taffy::Rect {
                    left: (area.x0 / self.scale) as f32,
                    top: (area.y0 / self.scale) as f32,
                    right: (area.x1 / self.scale) as f32,
                    bottom: (area.y1 / self.scale) as f32,
                };
                self.node.paint_children_near(children, area, self.scale)
            } else {
                std::iter::once(0..children.len()).collect()
            };
            for child_id in near.into_iter().flat_map(|run| &children[run]) {
                // Fixed-position children of the root element are positioned against
                // the viewport and do not scroll with it, so cancel out the viewport
                // scroll (applied in `paint_scene`). A fixed box contained by a
                // transformed ancestor scrolls with it like any out-of-flow box.
                let child = &self.context.dom.as_ref().tree()[*child_id];
                let child_transform = if child.is_viewport_fixed() {
                    let scroll = self.context.dom.as_ref().viewport_scroll();
                    parent_style_transform.pre_translate(kurbo::Vec2 {
                        x: scroll.x * self.scale,
                        y: scroll.y * self.scale,
                    })
                } else if let Some(offset) = child.lifted_paint_offset(self.node.id) {
                    parent_style_transform.pre_translate(kurbo::Vec2 {
                        x: offset.x as f64 * self.scale,
                        y: offset.y as f64 * self.scale,
                    })
                } else {
                    parent_style_transform
                };
                self.render_node(scene, *child_id, child_transform, clip_rect);
            }
        }

        // Positive z_index hoisted nodes
        if let Some(hoisted) = &self.node.stacking_context {
            for hoisted_child in hoisted.pos_z_hoisted_children() {
                let position = hoisted_child.position(self.node.tree(), self.node.id);
                let pos = kurbo::Vec2 {
                    x: position.x as f64 * self.scale,
                    y: position.y as f64 * self.scale,
                };
                self.render_node(
                    scene,
                    hoisted_child.node_id,
                    parent_style_transform.pre_translate(pos),
                    clip_rect,
                );
            }
        }
    }

    #[cfg(feature = "svg")]
    fn draw_svg(&self, scene: &mut impl PaintScene) {
        use style::properties::generated::longhands::object_fit::computed_value::T as ObjectFit;

        let Some(svg) = self.svg else {
            return;
        };

        let content_box = self.frame.content_box();
        let width = content_box.width() as f32;
        let height = content_box.height() as f32;
        let svg_size = svg.tree.size();

        let x = content_box.origin().x;
        let y = content_box.origin().y;

        // An SVG with an aspect ratio but no natural size is sized by the default sizing
        // algorithm, which for `none` and `scale-down` contains it within the content box.
        let object_fit = match self.style.clone_object_fit() {
            ObjectFit::None | ObjectFit::ScaleDown
                if svg.intrinsic_width().is_none()
                    && svg.intrinsic_height().is_none()
                    && svg.viewbox_aspect_ratio().is_some() =>
            {
                ObjectFit::Contain
            }
            object_fit => object_fit,
        };
        let object_position = self.style.get_object_position();

        // Apply object-fit algorithm
        let container_size = taffy::Size { width, height };
        let object_size = taffy::Size {
            width: svg_size.width(),
            height: svg_size.height(),
        };
        let paint_size = compute_object_fit(container_size, Some(object_size), object_fit);

        // Compute object-position
        let x_offset = object_position.horizontal.resolve(
            CSSPixelLength::new(container_size.width - paint_size.width) / self.scale as f32,
        ) * self.scale as f32;
        let y_offset = object_position.vertical.resolve(
            CSSPixelLength::new(container_size.height - paint_size.height) / self.scale as f32,
        ) * self.scale as f32;
        let x = x + x_offset.px() as f64;
        let y = y + y_offset.px() as f64;

        let inline = self.node.data.is_element_with_tag_name(&local_name!("svg"));
        let t = if inline && object_fit == ObjectFit::Fill {
            svg.inline_viewport_transform(paint_size.width, paint_size.height, self.scale as f32)
        } else {
            svg.viewport_transform(paint_size.width, paint_size.height)
        };
        let viewport = Affine::new([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from));
        let transform = (self.transform * viewport).then_translate(Vec2 { x, y });

        // An inline `<svg>`'s `transform` attribute is applied inside the tree, so its
        // viewport clip is left to `overflow`.
        if inline {
            let tree = if object_fit == ObjectFit::Fill { svg.inline_tree() } else { &svg.tree };
            self.with_replaced_content_clip(
                scene,
                container_size,
                paint_size,
                x_offset.px(),
                y_offset.px(),
                |scene| {
                    self.draw_svg_image(scene, tree, transform);
                },
            );
            return;
        }

        // An SVG image's root viewport clips its content, as does the content box when
        // the object-fit rect overflows it. The viewport is rounded out to whole pixels
        // so its clip doesn't anti-alias the content's own edges a second time.
        let viewport_rect = Rect::new(
            x,
            y,
            x + paint_size.width as f64,
            y + paint_size.height as f64,
        )
        .expand();
        self.context.layer_manager.maybe_with_layer(
            scene,
            true,
            BlendMode::default(),
            1.0,
            self.transform,
            &viewport_rect.intersect(content_box),
            None,
            None,
            |scene| {
                self.draw_svg_image(scene, &svg.tree, transform);
            },
        );
    }

    /// Clip replaced content to the content box when its object-fit/object-position
    /// rect overflows it.
    fn with_replaced_content_clip<S: PaintScene>(
        &self,
        scene: &mut S,
        container_size: taffy::Size<f32>,
        paint_size: taffy::Size<f32>,
        x_offset: f32,
        y_offset: f32,
        paint: impl FnOnce(&mut S),
    ) {
        let overflows = x_offset < 0.0
            || y_offset < 0.0
            || x_offset + paint_size.width > container_size.width
            || y_offset + paint_size.height > container_size.height;
        self.context.layer_manager.maybe_with_layer(
            scene,
            overflows,
            BlendMode::default(),
            1.0,
            self.transform,
            &self.frame.content_box_path(),
            None,
            None,
            paint,
        );
    }

    fn draw_image(&self, scene: &mut impl PaintScene) {
        if let Some(image) = self.element.raster_image_data() {
            let content_box = self.frame.content_box();
            let width = content_box.width() as u32;
            let height = content_box.height() as u32;
            let x = content_box.origin().x;
            let y = content_box.origin().y;

            let object_fit = self.style.clone_object_fit();
            let object_position = self.style.get_object_position();
            let image_rendering = self.style.clone_image_rendering();
            let quality = to_image_quality(image_rendering);

            // Apply object-fit algorithm
            let container_size = taffy::Size {
                width: width as f32,
                height: height as f32,
            };
            let object_size = taffy::Size {
                width: image.width as f32,
                height: image.height as f32,
            };
            let paint_size = compute_object_fit(container_size, Some(object_size), object_fit);

            // Compute object-position
            let x_offset = object_position.horizontal.resolve(
                CSSPixelLength::new(container_size.width - paint_size.width) / self.scale as f32,
            ) * self.scale as f32;
            let y_offset = object_position.vertical.resolve(
                CSSPixelLength::new(container_size.height - paint_size.height) / self.scale as f32,
            ) * self.scale as f32;
            let x = x + x_offset.px() as f64;
            let y = y + y_offset.px() as f64;

            let x_scale = paint_size.width as f64 / object_size.width as f64;
            let y_scale = paint_size.height as f64 / object_size.height as f64;
            let transform = self
                .transform
                .pre_translate(Vec2 { x, y })
                .pre_scale_non_uniform(x_scale, y_scale);

            self.with_replaced_content_clip(
                scene,
                container_size,
                paint_size,
                x_offset.px(),
                y_offset.px(),
                |scene| {
                    scene.draw_image(to_peniko_image(image, quality).as_ref(), transform);
                },
            );
        }
    }

    #[cfg(feature = "custom-widget")]
    fn draw_custom_widget(&self, scene: &mut impl PaintScene) {
        if let Some(widget_scene) = self.custom_widget_scene {
            let Point { x, y } = self.frame.content_box().origin();
            let transform = self.transform.then_translate(Vec2 { x, y });

            // TODO: eliminate clone
            scene.append_scene(widget_scene.clone(), transform);
        }
    }

    fn draw_sub_document(&self, scene: &mut impl PaintScene) {
        if let Some(sub_doc) = self.element.sub_doc_data().map(|doc| doc.inner()) {
            let scale = self.scale;
            let content_box = self.frame.content_box();
            let width = content_box.width() as u32;
            let height = content_box.height() as u32;

            // TODO: Support arbitrary transforms of subdocuments
            let translation = self.transform.translation();
            let initial_x = translation.x + content_box.origin().x;
            let initial_y = translation.y + content_box.origin().y;
            // let transform = self.transform.then_translate(Vec2 { x, y });

            let painter = BlitzDomPainter::new(
                &sub_doc,
                scale,
                width,
                height,
                initial_x,
                initial_y,
                self.custom_widget_scenes,
            );
            painter.paint_scene(scene);
        }
    }

    fn stroke_devtools(&self, scene: &mut impl PaintScene) {
        if self.devtools.show_layout {
            let shape = &self.frame.border_box;
            let stroke = Stroke::new(self.scale);

            let stroke_color = match self.node.taffy_display() {
                taffy::Display::Block | taffy::Display::FlowRoot => {
                    Color::new([1.0, 0.0, 0.0, 1.0])
                }
                taffy::Display::Flex => Color::new([0.0, 1.0, 0.0, 1.0]),
                taffy::Display::Grid => Color::new([0.0, 0.0, 1.0, 1.0]),
                taffy::Display::None => Color::new([0.0, 0.0, 1.0, 1.0]),
            };

            scene.stroke(
                &stroke,
                self.transform,
                stroke_color,
                None,
                &shape,
                AntiAliasing::Enabled,
            );
        }
    }
}
impl<'dom, 'a> std::ops::Deref for ElementCx<'dom, 'a> {
    type Target = BlitzDomPainter<'dom, 'a>;
    fn deref(&self) -> &Self::Target {
        self.context
    }
}

/// Both opacity groups and projected surfaces must enclose ink that
/// extends outside the border box.
fn decoration_bounds(style: &ComputedValues, frame: &CssBox, scale: f64) -> Rect {
    let bb = frame.border_box;
    let mut bounds = bb;
    let outline = style.get_outline();
    if !outline.outline_style.none_or_hidden() {
        let reach = frame.outline_width + outline.outline_offset.to_f64_px() * scale;
        bounds = bounds.union(bb.inset(reach.max(0.0)));
    }
    for shadow in style.get_effects().box_shadow.0.iter().filter(|s| !s.inset) {
        let base = &shadow.base;
        let offset = Vec2::new(base.horizontal.px() as f64, base.vertical.px() as f64);
        let reach = shadow.spread.px() as f64 + 1.5 * base.blur.px() as f64;
        bounds = bounds.union(bb.inset(reach.max(0.0) * scale) + offset * scale);
    }
    bounds
}

fn insets_from_taffy_rect(input: taffy::Rect<f64>) -> Insets {
    Insets {
        x0: input.left,
        y0: input.top,
        x1: input.right,
        y1: input.bottom,
    }
}

/// Convert Stylo and Taffy types into Kurbo types
fn create_css_rect(style: &ComputedValues, layout: &Layout, scale: f64) -> CssBox {
    // Resolve and rescale
    // We have to scale since document pixels are not same same as rendered pixels
    let width: f64 = layout.size.width as f64;
    let height: f64 = layout.size.height as f64;
    let border_box = Rect::new(0.0, 0.0, width * scale, height * scale);
    let border = insets_from_taffy_rect(layout.border.map(|p| p as f64 * scale));
    let padding = insets_from_taffy_rect(layout.padding.map(|p| p as f64 * scale));
    let outline_width = style.get_outline().outline_width.0.to_f64_px() * scale;

    // Resolve the radii to a length. need to downscale since the radii are in document pixels
    let resolve_w = CSSPixelLength::new(width as _);
    let resolve_h = CSSPixelLength::new(height as _);
    let resolve_radii = |radius: &BorderCornerRadius| -> Vec2 {
        Vec2 {
            x: scale * radius.0.width.0.resolve(resolve_w).px() as f64,
            y: scale * radius.0.height.0.resolve(resolve_h).px() as f64,
        }
    };
    let s_border = style.get_border();
    let border_radii = NonUniformRoundedRectRadii {
        top_left: resolve_radii(&s_border.border_top_left_radius),
        top_right: resolve_radii(&s_border.border_top_right_radius),
        bottom_right: resolve_radii(&s_border.border_bottom_right_radius),
        bottom_left: resolve_radii(&s_border.border_bottom_left_radius),
    };

    CssBox::new(border_box, border, padding, outline_width, border_radii)
}

/// Far enough past any viewport that an unclipped axis never clips, and small enough
/// that f32 path coordinates keep the clipped edges exact.
const UNCLIPPED_REACH: f64 = 1.0e6;

/// The overflow clip shape of a frame: its padding box, opened out along any axis
/// that does not clip.
fn overflow_clip_shape(
    frame: &CssBox,
    clipped_axes: BlitzPoint<bool>,
) -> anyrender::NonUniformRoundedRect {
    match clipped_axes {
        BlitzPoint { x: true, y: false } => {
            let rect = frame.padding_box();
            Rect::new(
                rect.x0,
                rect.y0 - UNCLIPPED_REACH,
                rect.x1,
                rect.y1 + UNCLIPPED_REACH,
            )
            .into()
        }
        BlitzPoint { x: false, y: true } => {
            let rect = frame.padding_box();
            Rect::new(
                rect.x0 - UNCLIPPED_REACH,
                rect.y0,
                rect.x1 + UNCLIPPED_REACH,
                rect.y1,
            )
            .into()
        }
        _ => frame.padding_box_shape(),
    }
}
