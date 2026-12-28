//! Resolve style and layout

use blitz_traits::node_id::NodeId;
use thin_vec::ThinVec;
use std::cell::RefCell;

use debug_timer::debug_timer;
use kurbo::{Rect, Vec2};
use parley::LayoutContext;

#[cfg(feature = "parallel-construct")]
use std::sync::Mutex;

// FIXME: static thread_local FontCtx isn't necessarily correct in multi-document context.
// Should use thread_local crate with ThreadLocal value store in the Document.
thread_local! {
    pub(crate) static LAYOUT_CTX: RefCell<Option<Box<LayoutContext<TextBrush>>>> = const { RefCell::new(None) };
}

use style::selector_parser::RestyleDamage;
use taffy::AvailableSpace;

use crate::{
    BaseDocument,
    document::DocumentFlags,
    layout::{
        LayoutPassState,
        construct::{
            ConstructionTask, ConstructionTaskData, ConstructionTaskResult,
            ConstructionTaskResultData, LayoutChildren, collect_layout_children,
        },
        damage::{ALL_DAMAGE, BOX_CHANGED, CONSTRUCT_BOX, CONSTRUCT_DESCENDENT, CONSTRUCT_FC},
        inline::build_inline_layout_into,
    },
    marks,
    node::TextBrush,
};

/// Krate patch: computed values compared by value, for
/// `KRATE_DOC_VERIFY_RESOLVE`. A restyle of an animated element makes the
/// rule node its animated values hang from anew, so that is left out.
struct StyleValues(style::servo_arc::Arc<style::properties::ComputedValues>);

impl PartialEq for StyleValues {
    fn eq(&self, other: &Self) -> bool {
        if style::servo_arc::Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        let text = |v: &Self| {
            let text = format!("{:?}", *v.0);
            match text.find("rules: Some(0x") {
                Some(at) => {
                    let end = text[at..].find(')').map_or(text.len(), |e| at + e);
                    format!("{}{}", &text[..at], &text[end..])
                }
                None => text,
            }
        };
        text(self) == text(other)
    }
}

impl std::fmt::Debug for StyleValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", *self.0)
    }
}

/// Krate patch: `KRATE_DOC_VERIFY_RESOLVE` runs the whole resolve after
/// every one that was skipped and panics if it changed anything.
pub fn verifying() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("KRATE_DOC_VERIFY_RESOLVE").is_some())
}

/// Krate patch: what several threads need of the document to shape texts of it.
struct Shaper<'a> {
    nodes: &'a crate::NodeTree,
    font_ctx: &'a std::sync::Mutex<parley::FontContext>,
    #[cfg(feature = "parallel-construct")]
    thread_font_contexts: &'a thread_local::ThreadLocal<RefCell<Box<parley::FontContext>>>,
    scale: f32,
}

impl Shaper<'_> {
    /// Shapes the text of one inline formatting context. The contexts it takes are
    /// of the calling thread.
    fn shape(&self, task: ConstructionTask) -> ConstructionTaskResult {
        let ConstructionTaskData::InlineLayout(mut layout) = task.data;
        let mut layout_ctx = LAYOUT_CTX
            .take()
            .unwrap_or_else(|| Box::new(LayoutContext::new()));

        #[cfg(feature = "parallel-construct")]
        let mut font_ctx = self
            .thread_font_contexts
            .get_or(|| RefCell::new(Box::new(self.font_ctx.lock().unwrap().clone())))
            .borrow_mut();
        #[cfg(not(feature = "parallel-construct"))]
        let mut font_ctx = self.font_ctx.lock().unwrap();

        layout.content_widths = None;
        build_inline_layout_into(
            self.nodes,
            &mut layout_ctx,
            &mut font_ctx,
            &mut layout,
            self.scale,
            task.node_id,
            &[],
        );
        crate::layout::inline::strut::measure(
            &mut layout.layout,
            &layout.text,
            self.nodes,
            task.node_id,
            self.scale,
        );
        LAYOUT_CTX.set(Some(layout_ctx));

        ConstructionTaskResult {
            node_id: task.node_id,
            data: ConstructionTaskResultData::InlineLayout(layout),
        }
    }
}

impl BaseDocument {
    /// Krate patch: `resolve` for a script that reads the layout. The element under
    /// the pointer is looked for by the next `resolve`: browsers do that once for a
    /// frame, and a script that scrolls and reads in turns would do it every time.
    pub fn resolve_for_script(&mut self, now: f64) {
        self.resolve_and(now, false);
    }

    /// Restyle the tree and then relayout it
    pub fn resolve(&mut self, current_time_for_animations: f64) {
        self.resolve_and(current_time_for_animations, true);
        if self.hover_later {
            self.refresh_hover();
        }
    }

    fn resolve_and(&mut self, current_time_for_animations: f64, hover: bool) {
        self.settle_text_inputs();
        if self.root_node().first_element_child().is_none() {
            #[cfg(feature = "tracing")]
            tracing::warn!("No DOM - not resolving");
            return;
        }

        // Process messages that have been sent to our message channel (e.g. loaded resource)
        self.handle_messages();
        // Krate patch: see `crate::datefield` and `crate::shadow`.
        self.update_date_fields();
        if !self.shadow_roots.is_empty() {
            self.flush_pending_device_changes();
            self.update_shadow_trees();
        }

        // While render-blocking resources (e.g. stylesheets linked from the `<head>`) are
        // still loading, don't resolve styles or layout (matching how browsers block
        // rendering). Resolving styles before the document's stylesheets have loaded would
        // give elements computed styles based on an incomplete cascade, and a later restyle
        // (once the stylesheet loads) would treat those as genuine "before-change styles",
        // spuriously starting CSS transitions from unstyled values. See issue #689.
        //
        // `handle_messages` above must still run so that loaded resources are ingested and
        // this state can clear.
        if self.has_pending_critical_resources() {
            return;
        }

        self.resolve_wheel_scroll(current_time_for_animations);
        self.advance_scrollbar_press();

        // Krate patch: a resolve with nothing to restyle or lay out (a
        // script's second layout read in a row, a frame after a scroll)
        // only moves what follows the scroll offsets. Walking the whole
        // tree every time made each layout read of a script cost as much as
        // a small relayout.
        let mut skipped = None;
        if !self.needs_resolve_at(current_time_for_animations) {
            {
                use crate::node::scrollbar::{FADE_DELAY, FADE_DURATION};
                self.scrollbar_activity
                    .retain(|_, last| last.elapsed() < FADE_DELAY + FADE_DURATION);
            }
            if self.resolved_geometry != Some(self.nodes.geometry_generation()) {
                self.clamp_viewport_scroll();
                self.clamp_scroll_animation();
                self.nodes.bump_geometry_generation();
                self.update_sticky_positions();
                if hover {
                    self.refresh_hover();
                } else {
                    self.hover_later = true;
                }
                self.resolved_geometry = Some(self.nodes.geometry_generation());
            }
            // A change of the hovered element is restyled by the next
            // resolve, as after a whole one.
            if !verifying() || self.needs_resolve_at(current_time_for_animations) {
                return;
            }
            // The whole resolve follows and must change nothing.
            skipped = Some((self.resolve_digest(true), self.nodes.geometry_generation()));
        }

        self.resolve_scroll_animation();

        // Drop scrollbar-activity entries whose fade-out has finished (also
        // sheds entries for removed nodes).
        {
            use crate::node::scrollbar::{FADE_DELAY, FADE_DURATION};
            self.scrollbar_activity
                .retain(|_, last| last.elapsed() < FADE_DELAY + FADE_DURATION);
        }

        self.animations_started = false;
        let root_node_id = self.root_element().id;
        debug_timer!(timer, feature = "log-phase-times");

        // Apply any device changes (viewport resize, zoom, color-scheme, etc)
        // accumulated since the last resolve as a single device rebuild.
        self.flush_pending_device_changes();

        // Krate patch: container queries make style depend on layout. When a
        // query container comes out of layout with another size than the one
        // its descendants were styled with, they are restyled and layout runs
        // again, a bounded number of times (a container's inline size does
        // not depend on its contents, so one extra pass per nesting level
        // settles it).
        for pass in 0..6 {
            // we need to resolve stylist first since it will need to drive our layout bits
            // Krate patch: the animations of scripts stand in the cascade before
            // it runs; an element styled for the first time, or whose style
            // changed under its keyframes, is styled once more.
            if !self.stylist.stylesheets_have_changed() {
                self.update_script_animations(current_time_for_animations);
            }
            self.resolve_stylist(current_time_for_animations);
            if self.update_script_animations(current_time_for_animations) {
                self.resolve_stylist(current_time_for_animations);
            }
            // Krate patch: see `crate::animation_events`.
            self.note_animation_phases(current_time_for_animations);
            timer.record_time("style");
            // Krate patch: counted before boxes are built from the values.
            self.resolve_counters();

            // Non-incremental mode is "every node is damaged every frame": mark the
            // whole tree and let the same damage pipeline reconstruct and relayout
            // everything.
            if !self.incremental_layout {
                self.mark_all_damaged();
                timer.record_time("mark_all");
            }

            // Propagate damage flags (from mutation and restyles) up and down the tree
            self.propagate_damage_flags(root_node_id);
            timer.record_time("damage");

            // Fix up tree for layout (insert anonymous blocks as necessary, etc)
            self.resolve_layout_children();
            self.check_layout_lists(false);
            #[cfg(debug_assertions)]
            self.assert_layout_parents_consistent();
            timer.record_time("construct");

            self.resolve_deferred_tasks();
            // Flush background/mask images from style to dedicated storage on the
            // nodes whose style changed (queued by the style traversal and by
            // pseudo-element box construction), fetching any not-yet-loaded images.
            self.flush_pending_style_images();
            timer.record_time("pconstruct");

            // Next we resolve layout with the data resolved by stlist
            self.resolve_layout();
            self.nodes.work.resolved.add(1);
            // Geometry exists from here on (a query container answers
            // "unknown" before the first layout).
            self.nodes.bump_geometry_generation();
            // Krate patch: bars that appear or go take room from their box.
            let bars = self.update_scrollbars(pass);
            if !self.restyle_resized_query_containers() && !bars {
                break;
            }
        }
        self.clamp_viewport_scroll();
        self.clamp_scroll_animation();
        self.check_resize_observers();
        timer.record_time("layout");
        self.nodes.bump_geometry_generation();

        // Resolve transforms
        let resolve_all = self.flags.contains(DocumentFlags::RESOLVE_ALL_TRANSFORMS);
        self.flags.remove(DocumentFlags::RESOLVE_ALL_TRANSFORMS);
        self.resolve_transforms(root_node_id, resolve_all);
        timer.record_time("transform");

        // Krate patch: `position: sticky` follows the scroll offsets
        self.update_sticky_positions();

        // Build paint children / stacking contexts for damaged subtrees. Runs
        // after layout and transforms so that stacking-context roots created by
        // this frame's transforms are picked up, and before damage is cleared.
        self.build_paint_tree(root_node_id);
        self.check_layout_lists(true);
        timer.record_time("paint_tree");

        // Clear all damage and dirty flags, walking only subtrees which are
        // marked as (potentially) containing damage.
        let doc_node_id = self.root_node().id;
        self.clear_damage_and_dirty_flags(doc_node_id);
        timer.record_time("c_damage");
        if verifying() && skipped.is_none() {
            self.verify_changed_layout();
        }

        // Re-resolve the hover node from the pointer position against the fresh
        // layout. This must run *after* the damage/dirty flags are cleared
        // above, so that the restyle hint and ancestor `dirty_descendants`
        // flags set by any resulting hover change survive into the next resolve
        // pass (the clearing loop would otherwise wipe them). Any resulting
        // restyle is picked up on the next resolve pass; a redraw is requested
        // if the hovered node actually changes.
        if hover {
            self.refresh_hover();
        } else {
            self.hover_later = true;
        }

        let mut subdoc_is_animating = false;
        for &node_id in &self.sub_document_nodes {
            let node = &mut self.nodes[node_id];
            let size = node.final_layout().size;
            if let Some(mut sub_doc) = node.subdoc_mut().map(|doc| doc.inner_mut()) {
                // Set viewport
                // viewport_mut handles change detection. So we just unconditionally set the values;
                let mut sub_viewport = sub_doc.viewport_mut();
                sub_viewport.hidpi_scale = self.viewport.hidpi_scale;
                sub_viewport.zoom = self.viewport.zoom;
                sub_viewport.color_scheme = self.viewport.color_scheme;

                let viewport_scale = self.viewport.scale();
                sub_viewport.window_size = (
                    (size.width * viewport_scale) as u32,
                    (size.height * viewport_scale) as u32,
                );
                drop(sub_viewport);

                sub_doc.resolve(current_time_for_animations);

                subdoc_is_animating |= sub_doc.is_animating();
            }
        }
        self.subdoc_is_animating = subdoc_is_animating;
        self.resolved_geometry = Some(self.nodes.geometry_generation());
        self.resolved_time = current_time_for_animations;
        if let Some((before, generation)) = skipped {
            self.nodes.verified += self.nodes.geometry_generation() - generation;
            let after = self.resolve_digest(true);
            if let Some((a, b)) = before.iter().zip(&after).find(|(a, b)| a != b) {
                panic!(
                    "KRATE_DOC_VERIFY_RESOLVE: a skipped resolve would have changed the document:\n  {a:?}\n  {b:?}"
                );
            }
            assert_eq!(before.len(), after.len(), "KRATE_DOC_VERIFY_RESOLVE: nodes");
        }
        timer.record_time("subdocs");

        timer.print_times(&format!("Resolve({}): ", self.id()));
    }

    /// Krate patch: whether `resolve` has anything to restyle or lay out:
    /// a restyle hint, damage or a snapshot anywhere in the tree, changed
    /// style sheets or device, animations, images or boxes waiting, or no
    /// resolve yet. A scroll alone needs none. Animations count when the
    /// animation clock has moved since the last resolve (`needs_resolve_at`
    /// with the time a resolve would get; here, always), or when the last
    /// resolve started some: their values come with the next restyle.
    pub fn needs_resolve(&self) -> bool {
        self.needs_resolve_at(f64::NAN)
    }

    /// `needs_resolve` for a resolve at `now`: animations that the last
    /// resolve brought to that time need nothing more.
    pub fn needs_resolve_at(&self, now: f64) -> bool {
        if self.resolved_geometry.is_none()
            || !self.late_inputs.is_empty()
            || !self.incremental_layout
            || !self.pending_device_changes.is_empty()
            || self.stylist.stylesheets_have_changed()
            || self.text_area_bars_outdated()
            || !self.snapshots.is_empty()
            || self.animations_started
            || self.script_animations_pending(now)
            || (self.has_active_animations && now != self.resolved_time)
            || !self.pending_style_image_nodes.is_empty()
            || !self.deferred_construction_nodes.is_empty()
            || self.flags.contains(DocumentFlags::RESOLVE_ALL_TRANSFORMS)
            || !self.sub_document_nodes.is_empty()
            || !matches!(
                self.scroll_animation,
                crate::scrolling::ScrollAnimationState::None
                    | crate::scrolling::ScrollAnimationState::Wheel(_)
            )
        {
            return true;
        }
        let root = self.root_node();
        let Some(element) = root.first_element_child() else {
            return false;
        };
        let element_dirty = match element.try_stylo_element_data() {
            Some(data) => match data.get() {
                Some(data) => !data.hint.is_empty() || !data.damage.is_empty(),
                None => true,
            },
            None => true,
        };
        // The document node's own flags are left out: style and damage
        // passes start at the root element, and nothing clears the document
        // node's `dirty_descendants` after a restyle.
        element_dirty || element.has_dirty_descendants() || element.has_damaged_descendants()
    }

    /// Krate patch: with `KRATE_DOC_VERIFY_RESOLVE` everything is constructed and laid
    /// out from the start after the resolve of a change, which must come to what the
    /// change alone came to: the boxes it did not construct, the children it moved
    /// without asking them, the lists it kept.
    fn verify_changed_layout(&mut self) {
        let generation = self.nodes.geometry_generation();
        let before = self.resolve_digest(false);
        let root = self.root_element().id;
        // It is no change of the document.
        let changes = self.changes.take();
        self.mark_all_damaged();
        self.nodes.block_runs.clear();
        self.propagate_damage_flags(root);
        self.resolve_layout_children();
        self.resolve_deferred_tasks();
        self.flush_pending_style_images();
        self.resolve_layout();
        self.resolve_transforms(root, true);
        self.update_sticky_positions();
        self.build_paint_tree(root);
        let document = self.root_node().id;
        self.clear_damage_and_dirty_flags(document);
        self.changes = changes;
        let after = self.resolve_digest(false);
        self.nodes.verified += self.nodes.geometry_generation() - generation;
        assert_eq!(before.len(), after.len(), "KRATE_DOC_VERIFY_RESOLVE: nodes");
        let differ: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).collect();
        if let Some((a, b)) = differ.first() {
            let short = |node: &(Option<NodeId>, String, Option<StyleValues>)| {
                let text: String = node.1.chars().take(150).collect();
                format!("{:?} {text}", node.0)
            };
            let all: String = differ
                .iter()
                .take(12)
                .map(|(a, b)| format!("\n  was  {}\n  full {}", short(a), short(b)))
                .collect();
            eprintln!("KRATE_DOC_VERIFY_RESOLVE: {} nodes differ:{all}", differ.len());
            panic!(
                "KRATE_DOC_VERIFY_RESOLVE: a change left out what a whole layout changes:\n  {a:?}\n  {b:?}"
            );
        }
    }

    /// Krate patch: what a resolve decides about every node in the
    /// document, for `KRATE_DOC_VERIFY_RESOLVE`: its boxes and its style. An
    /// anonymous box is another one after each construction.
    fn resolve_digest(&self, anonymous: bool) -> Vec<(Option<NodeId>, String, Option<StyleValues>)> {
        let mut out = Vec::new();
        for (id, node) in self.nodes.iter() {
            if !node.flags.is_in_document()
                || !matches!(
                    node.data,
                    crate::NodeData::Element(_)
                        | crate::NodeData::AnonymousBlock(_)
                        | crate::NodeData::Document(_)
                )
                || (node.is_anonymous() && !anonymous)
            {
                continue;
            }
            out.push((
                Some(id),
                format!(
                    "{:?} final {:?} unrounded {:?} scroll {:?} paint {:?}",
                    node.data.downcast_element().map(|e| e.name.local.to_string()),
                    node.final_layout(),
                    node.unrounded_layout(),
                    node.scroll_offset(),
                    node.paint_children.borrow().as_ref().map_or(0, |c| c.len()),
                ),
                node.primary_styles().map(|style| StyleValues((*style).clone())),
            ));
        }
        out.push((
            None,
            format!("hover {:?} scroll {:?}", self.hover_node_id, self.viewport_scroll()),
            None,
        ));
        out
    }

    fn resolve_transforms(&mut self, node_id: NodeId, resolve_all: bool) -> Rect {
        if !self.nodes.contains_key(node_id) {
            return Rect::ZERO;
        }

        let scale = self.viewport.scale_f64();

        // Anonymous boxes are never skipped: damage marking walks the DOM
        // parent chain, which bypasses them, so a damaged descendant may be
        // reachable only through an undamaged anonymous box.
        if !resolve_all
            && !self.nodes[node_id].is_anonymous()
            && !self.nodes[node_id]
                .damage()
                .map(|d| d.contains(style::selector_parser::RestyleDamage::RECALCULATE_OVERFLOW))
                .unwrap_or(false)
        {
            let node = &self.nodes[node_id];
            let location = node.final_layout().location.map(|v| v as f64 * scale);

            let overflow = *node.scrollable_overflow();
            let bounds = node.transform().as_deref().map_or(overflow, |t| t.transform_rect_bbox(overflow));
            return bounds + Vec2::new(location.x, location.y);
        }

        let old_transform = self.nodes[node_id].transform().as_deref().copied();
        let flag = crate::node::NodeFlags::HAD_PERSPECTIVE;
        let previously_projected = self.nodes[node_id].flags.contains(flag);
        let transform = self.nodes[node_id].set_transform(scale as f32);

        // The child's matrix depends on its parent's perspective and
        // vanishing point. Recompute even if the child itself is clean,
        // including the transition back to perspective: none.
        let resolve_all =
            resolve_all || previously_projected || self.nodes[node_id].flags.contains(flag);

        let w = self.nodes[node_id].final_layout().size.width as f64 * scale;
        let h = self.nodes[node_id].final_layout().size.height as f64 * scale;
        let mut overflow = Rect::new(0.0, 0.0, w, h);

        let layout_children = std::mem::take(self.nodes[node_id].layout_children.get_mut());

        // Krate patch: boxes that nothing changed in and nothing reaches out of are
        // in what the layout algorithm found the contents to reach.
        let mut has_skipped = false;
        if let Some(ref children) = layout_children {
            for &child_id in children {
                const SKIPPED: u16 = marks::PLAIN | marks::INSIDE;
                if !resolve_all && self.nodes.marks.of(child_id) & (SKIPPED | marks::TOUCHED) == SKIPPED {
                    has_skipped = true;
                    continue;
                }
                // Out-of-flow children are laid out relative to their containing
                // block, not their DOM parent: they are visited (and their overflow
                // accounted for) via the containing block's hoisted list below.
                if self.nodes[child_id].is_out_of_flow() {
                    continue;
                }
                let child_rect_in_self = self.resolve_transforms(child_id, resolve_all);
                overflow = overflow.union(child_rect_in_self);
            }
        }
        let hoisted_children =
            (self.nodes[node_id].rare.get()).map_or_else(ThinVec::new, |r| r.hoisted_children.take());
        for &child_id in &hoisted_children {
            if !self.nodes.contains_key(child_id) {
                continue;
            }
            let child_rect_in_self = self.resolve_transforms(child_id, resolve_all);
            overflow = overflow.union(child_rect_in_self);
        }
        if let Some(rare) = self.nodes[node_id].rare.get() {
            rare.hoisted_children.replace(hoisted_children);
        }
        for pseudo in [self.nodes[node_id].before(), self.nodes[node_id].after()] {
            let Some(pseudo) = pseudo else { continue };
            if self.nodes[pseudo].is_out_of_flow() {
                continue;
            }
            let child_rect_in_self = self.resolve_transforms(pseudo, resolve_all);
            overflow = overflow.union(child_rect_in_self);
        }

        if has_skipped {
            let layout = self.nodes[node_id].final_layout();
            let contents = layout.scrollable_overflow_rect.rect();
            // It starts at the padding box, or after a scrollbar.
            let left = layout.border.left + layout.scrollbar_size.width;
            let top = layout.border.top + layout.scrollbar_size.height;
            overflow = overflow.union(
                Rect::new(
                    f64::from(contents.left.min(0.0)),
                    f64::from(contents.top.min(0.0)),
                    f64::from(contents.right + left),
                    f64::from(contents.bottom + top),
                )
                .scale_from_origin(scale),
            );
        }
        let is_inside = transform.is_none() && overflow == Rect::new(0.0, 0.0, w, h);
        self.nodes.marks.put(node_id, marks::INSIDE, is_inside);

        // Krate patch: see `layout::paint_index`.
        if transform != old_transform || *self.nodes[node_id].scrollable_overflow() != overflow {
            self.forget_place_in_parent(node_id);
        }
        *self.nodes[node_id].scrollable_overflow_mut() = overflow;
        *self.nodes[node_id].layout_children.get_mut() = layout_children;

        let scaled_x = self.nodes[node_id].final_layout().location.x as f64 * scale;
        let scaled_y = self.nodes[node_id].final_layout().location.y as f64 * scale;

        transform.map_or(overflow, |t| t.transform_rect_bbox(overflow))
            + Vec2::new(scaled_x, scaled_y)
    }

    /// Ensure that the layout_children field is populated for all nodes
    pub fn resolve_layout_children(&mut self) {
        /// What a construction settles.
        const CONSTRUCTED: RestyleDamage = CONSTRUCT_DESCENDENT
            .union(CONSTRUCT_FC)
            .union(CONSTRUCT_BOX)
            .union(BOX_CHANGED);

        resolve_layout_children_recursive(self, self.root_node().id);

        fn resolve_layout_children_recursive(doc: &mut BaseDocument, node_id: NodeId) {
            // Anonymous blocks and pseudo-elements can be removed from the slab
            // between render passes. Bail out rather than panicking on a stale key.
            let Some(node) = doc.nodes.get(node_id) else {
                return;
            };

            // Krate patch: a box without a list was never built, or was no box for
            // a while (`Node::forget_own_box`). It may be listed now without
            // anything having changed in it: a sibling left, or it moved.
            let is_unbuilt = node.element_data().is_some() && node.layout_children.borrow().is_none();

            // Krate patch: a subtree without damage was constructed before
            // and nothing in it changed; walking it rebuilt the same lists.
            // The same subtrees `propagate_damage_flags` skips.
            if !is_unbuilt
                && node.damage().is_some_and(|d| d.is_empty())
                && !node.has_damaged_descendants()
                && !node.is_anonymous()
            {
                return;
            }

            let mut damage = doc.nodes[node_id].damage().unwrap_or(ALL_DAMAGE);
            if is_unbuilt {
                doc.nodes[node_id].invalidate_layout_cache();
                damage |= ALL_DAMAGE;
            }

            if damage.intersects(CONSTRUCT_FC | CONSTRUCT_BOX) {
                //} || flags.contains(NodeFlags::IS_INLINE_ROOT) {

                // Deallocate the anonymous blocks created for this node in the
                // previous construction round. They live only in the slab, so
                // reconstructing without freeing them would leak a slab entry per
                // anonymous block per reconstruction.
                let old_anonymous_blocks = std::mem::take(&mut doc.nodes[node_id].anonymous_blocks);
                for anon_id in old_anonymous_blocks {
                    doc.deallocate_anonymous_block(anon_id);
                }

                let mut collected = LayoutChildren::default();
                collect_layout_children(doc, node_id, &mut collected);
                let layout_children = collected.children;
                doc.nodes[node_id].anonymous_blocks = collected.anonymous_blocks;

                // Recurse into newly collected layout children
                // Krate patch: but for those that were here before and are as they were.
                let before = doc.nodes[node_id].layout_children.get_mut().take();
                let before = before.unwrap_or_default();
                let mut place = 0;
                for child_id in layout_children.iter().copied() {
                    let was_here = (place..place + 2).find(|at| before.get(*at) == Some(&child_id));
                    place = was_here.map_or(place, |at| at + 1);
                    // Also for a child skipped here: inline construction
                    // points it at the inline box it is in.
                    doc.nodes.set_layout_parent(child_id, node_id);
                    if was_here.is_some() && doc.nodes.marks.is_clean(child_id) {
                        continue;
                    }
                    resolve_layout_children_recursive(doc, child_id);
                    doc.nodes.set_layout_parent(child_id, node_id);
                    if let Some(mut data) = doc.nodes[child_id]
                        .try_stylo_element_data_mut()
                        .and_then(|s| s.get_mut())
                    {
                        data.damage
                            .remove(CONSTRUCTED);
                    }
                }

                *doc.nodes[node_id].layout_children.borrow_mut() = Some(layout_children);
                // *doc.nodes[node_id].paint_children.borrow_mut() = Some(layout_children);

                damage.remove(CONSTRUCTED);
                // damage.insert(RestyleDamage::RELAYOUT | RestyleDamage::REPAINT);
            } else {
                //if damage.contains(CONSTRUCT_DESCENDENT) {
                let layout_children = doc.nodes[node_id].layout_children.borrow_mut().take();
                if let Some(layout_children) = layout_children {
                    for child_id in layout_children.iter().copied() {
                        // Anonymous blocks and pseudo-elements can be removed from the
                        // slab between render passes; skip stale IDs.
                        // Krate patch: clean ones are skipped too.
                        if doc.nodes.marks.is_clean(child_id) || !doc.nodes.contains_key(child_id) {
                            continue;
                        }
                        resolve_layout_children_recursive(doc, child_id);
                        doc.nodes.set_layout_parent(child_id, node_id);
                    }

                    *doc.nodes[node_id].layout_children.borrow_mut() = Some(layout_children);
                }

                // damage.remove(CONSTRUCT_DESCENDENT);
                // damage.insert(RestyleDamage::RELAYOUT | RestyleDamage::REPAINT);
            }

            doc.nodes[node_id].set_damage(damage);
        }
    }

    /// Krate patch: no box layout can reach names a node that has left the
    /// slab. Layout reads those lists without asking, so one that does is a
    /// bug: the id is taken out, the box built again and the error logged, in
    /// place of the end of the app. A node that is no box of the tree any more
    /// may still hold an old list, which nothing reads.
    ///
    /// Only the owners of removed nodes are looked at; with
    /// `KRATE_DOC_VERIFY_RESOLVE` every list in reach is, and it panics. The
    /// lists of children are made by construction, those of paint after
    /// layout: each are read when they are made.
    fn check_layout_lists(&mut self, paint: bool) {
        let mut listers = if paint {
            std::mem::take(&mut self.listers_of_removed)
        } else {
            self.listers_of_removed.clone()
        };
        if verifying() {
            listers = self.reachable_boxes();
        }
        listers.sort_unstable();
        listers.dedup();
        for id in listers {
            let Some(node) = self.nodes.get(id) else {
                continue;
            };
            let list = if paint {
                &node.paint_children
            } else {
                &node.layout_children
            };
            let live: ThinVec<NodeId> = match list.borrow().as_ref() {
                Some(list) if list.iter().any(|&c| !self.nodes.contains_key(c)) => list
                    .iter()
                    .copied()
                    .filter(|&c| self.nodes.contains_key(c))
                    .collect(),
                _ => continue,
            };
            let read = self.is_reachable_box(id);
            if read {
                assert!(
                    !verifying(),
                    "a layout list of {id:?} names a removed node (paint: {paint})"
                );
                eprintln!("krate: a layout list of {id:?} named a removed node; its box is built again");
                self.mended_lists += 1;
            }
            let node = &mut self.nodes[id];
            let list = if paint {
                &mut node.paint_children
            } else {
                &mut node.layout_children
            };
            *list.get_mut() = Some(live);
            node.forget_paint_index();
            if !read {
                continue;
            }
            // Built again by the next resolve, from its nearest element up.
            let mut at = Some(id);
            while let Some(node) = at.and_then(|id| self.nodes.get_mut(id)) {
                node.invalidate_layout_cache();
                node.insert_damage(ALL_DAMAGE);
                node.set_dirty_descendants();
                at = node.parent.or(node.layout_parent.get());
            }
            self.resolved_geometry = None;
        }
    }

    /// Whether the lists lead from the root to the box.
    fn is_reachable_box(&self, mut id: NodeId) -> bool {
        while id != self.root_node_id {
            let Some(parent) = self.nodes.get(id).and_then(|n| n.layout_parent.get()) else {
                return false;
            };
            let listed = self.nodes.get(parent).is_some_and(|p| {
                p.layout_children
                    .borrow()
                    .as_ref()
                    .is_some_and(|list| list.contains(&id))
            });
            if !listed {
                return false;
            }
            id = parent;
        }
        true
    }

    /// Every node the lists of layout lead to from the root.
    fn reachable_boxes(&self) -> Vec<NodeId> {
        let mut found = vec![self.root_node_id];
        let mut at = 0;
        while at < found.len() {
            if let Some(node) = self.nodes.get(found[at])
                && let Some(list) = node.layout_children.borrow().as_ref()
            {
                found.extend(list.iter().copied());
            }
            at += 1;
        }
        found
    }

    /// How often a layout list had to be mended, which is never without a bug.
    pub fn mended_layout_lists(&self) -> u64 {
        self.mended_lists
    }

    /// Every layout child must point back at its container via
    /// `layout_parent`, which `propagate_damage_flags` relies on to reach
    /// anonymous boxes.
    #[cfg(debug_assertions)]
    fn assert_layout_parents_consistent(&self) {
        for parent_id in self.reachable_boxes() {
            let Some(node) = self.nodes.get(parent_id) else {
                continue;
            };
            let Some(children) = node.layout_children.borrow().clone() else {
                continue;
            };
            for child_id in children {
                let Some(child) = self.nodes.get(child_id) else {
                    panic!("layout child {child_id:?} of {parent_id:?} is not in the slab");
                };
                debug_assert_eq!(
                    child.layout_parent.get(),
                    Some(parent_id),
                    "layout_parent of {child_id:?} does not point at its layout container {parent_id:?}"
                );
            }
        }
    }

    pub fn resolve_deferred_tasks(&mut self) {
        let mut deferred_construction_nodes = std::mem::take(&mut self.deferred_construction_nodes);

        // Deduplicate deferred tasks by node_id to avoid redundant work
        deferred_construction_nodes.sort_unstable_by_key(|task| task.node_id);
        deferred_construction_nodes.dedup_by_key(|task| task.node_id);

        self.nodes
            .work
            .shaped
            .add(deferred_construction_nodes.len() as u64);

        // Krate patch: the threads of the style traversal help with many texts
        // (upstream: with any, those of rayon's own pool).
        #[cfg(feature = "parallel-construct")]
        const WORTH_THREADS: usize = 32;
        #[cfg(feature = "parallel-construct")]
        if deferred_construction_nodes.len() >= WORTH_THREADS
            && self.style_threading == crate::StyleThreading::Parallel
        {
            let pool = style::global_style_data::STYLE_THREAD_POOL.pool();
            if let Some(pool) = pool.as_ref() {
                let shaper = self.shaper();
                let count = deferred_construction_nodes.len();
                let results = Mutex::new(Vec::with_capacity(count));
                let tasks = Mutex::new(deferred_construction_nodes.into_iter());
                // This thread is none of the pool and takes its share beside it.
                let work = || loop {
                    let some: Vec<_> = tasks.lock().unwrap().by_ref().take(4).collect();
                    if some.is_empty() {
                        break;
                    }
                    let some: Vec<_> = some.into_iter().map(|task| shaper.shape(task)).collect();
                    results.lock().unwrap().extend(some);
                };
                pool.in_place_scope(|scope| {
                    for _ in 0..pool.current_num_threads().min(count / 4) {
                        scope.spawn(|_| work());
                    }
                    work();
                });
                return self.keep_shaped(results.into_inner().unwrap());
            }
        }

        let shaper = self.shaper();
        let results = deferred_construction_nodes.into_iter();
        let results = results.map(|task| shaper.shape(task)).collect();
        self.keep_shaped(results);
    }

    fn shaper(&self) -> Shaper<'_> {
        Shaper {
            nodes: &self.nodes,
            font_ctx: &self.font_ctx,
            #[cfg(feature = "parallel-construct")]
            thread_font_contexts: &self.thread_font_contexts,
            scale: self.viewport.scale(),
        }
    }

    fn keep_shaped(&mut self, results: Vec<ConstructionTaskResult>) {
        for result in results {
            match result.data {
                ConstructionTaskResultData::InlineLayout(layout) => {
                    self.nodes[result.node_id].clear_layout_cache();
                    self.nodes[result.node_id]
                        .element_data_mut()
                        .unwrap()
                        .inline_layout_data = Some(layout);
                }
            }
        }

        self.deferred_construction_nodes.clear();
    }

    /// Walk the nodes now that they're properly styled and transfer their styles to the taffy style system
    ///
    /// TODO: update taffy to use an associated type instead of slab key
    /// TODO: update taffy to support traited styles so we don't even need to rely on taffy for storage
    pub fn resolve_layout(&mut self) {
        let mut size = self.stylist.device().au_viewport_size();
        // Krate patch: the initial containing block is beside the page's bars.
        let (right, bottom) = self.viewport_bar_room();
        size.width -= style::values::computed::Au::from_f32_px(right);
        size.height -= style::values::computed::Au::from_f32_px(bottom);

        let available_space = taffy::Size {
            width: AvailableSpace::Definite(size.width.to_f32_px()),
            height: AvailableSpace::Definite(size.height.to_f32_px()),
        };

        let root_element_id = crate::taffy_node_id(self.root_element().id);

        // println!("\n\nRESOLVE LAYOUT\n===========\n");

        let mut state = LayoutPassState::new(self);
        #[cfg(feature = "writing-mode")]
        let available_space = {
            state.layout_wm = state.layout_wm_of(crate::dom_node_id(root_element_id));
            if state.layout_wm.is_vertical() {
                available_space.transpose()
            } else {
                available_space
            }
        };
        taffy::compute_root_layout(&mut state, root_element_id, available_space);
        state.round_changed_layout(root_element_id);

        // println!("\n\n");
        // taffy::print_tree(self, root_node_id)
    }
}

impl BaseDocument {
    /// Krate patch: marks the descendants of every query container whose
    /// content box is no longer the size its container queries were answered
    /// with for restyling. Returns whether there was one.
    fn restyle_resized_query_containers(&mut self) -> bool {
        use std::sync::atomic::Ordering;
        use style::invalidation::element::restyle_hints::RestyleHint;

        if !crate::stylo::CONTAINER_QUERIED.load(Ordering::Relaxed) {
            return false;
        }
        let resized: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|(_, node)| node.flags.is_in_document())
            .filter_map(|(id, node)| {
                let answered = node.element_data()?.container_query_size.get()?;
                let size = node.query_container_content_size();
                let differs = (answered.0 - size.0).abs() > 0.01 || (answered.1 - size.1).abs() > 0.01;
                differs.then_some(id)
            })
            .collect();
        for id in &resized {
            let node = &mut self.nodes[*id];
            // The next answer is recorded when a descendant asks again.
            if let Some(element) = node.element_data() {
                element.container_query_size.set(None);
            }
            node.set_restyle_hint(RestyleHint::RESTYLE_DESCENDANTS);
            node.mark_ancestors_dirty();
        }
        !resized.is_empty()
    }
}
