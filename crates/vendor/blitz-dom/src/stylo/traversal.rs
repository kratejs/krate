//! Running Stylo's style traversal over a document.

use blitz_traits::node_id::NodeId;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use crate::{NodeTree, StyleThreading};
use crate::node::Node;
use style::animation::{AnimationState, DocumentAnimationSet};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::ComputedValues;
use style::selector_parser::RestyleDamage;
use style::{
    Atom,
    context::{
        RegisteredSpeculativePainter, RegisteredSpeculativePainters, SharedStyleContext,
        StyleContext, ThreadLocalStyleContext,
    },
    dom::{TElement, TNode},
    global_style_data::GLOBAL_STYLE_DATA,
    servo_arc::Arc,
    shared_lock::StylesheetGuards,
    stylist::RuleInclusion,
    thread_state::ThreadState,
    traversal::{DomTraversal, recalc_style_at, resolve_style},
    traversal_flags::TraversalFlags,
};

use super::dom::BlitzNode;

impl crate::document::BaseDocument {
    pub fn resolve_stylist(&mut self, now: f64) {
        style::thread_state::enter(ThreadState::LAYOUT);

        let guard = &self.guard;
        let guards = StylesheetGuards {
            author: &guard.read(),
            ua_or_user: &guard.read(),
        };

        let root = BlitzNode(self.nodes[self.root_node_id].first_element_child().unwrap());

        self.stylist
            .flush(&guards)
            .process_style(root, Some(&self.snapshots));

        // Krate patch: see `invalidate_relative_selectors`
        self.invalidate_relative_selectors();

        // Mark actively animating nodes as dirty
        let mut sets = self.animations.sets.write();
        for (key, set) in sets.iter_mut() {
            let node_id = NodeId::from_u64(key.node.id() as u64);

            // Drop animations belonging to nodes that are no longer in the
            // document. A removed element is never restyled, so it would never
            // get a chance to cancel its own animations; an infinite animation
            // would then keep `has_active_animations` set forever and force a
            // redraw every frame. Emptying the set here lets the `retain` below
            // discard it so the flag can clear on this same pass.
            let in_document = self
                .nodes
                .get(node_id)
                .is_some_and(|node| node.flags.is_in_document());
            if !in_document {
                set.animations.clear();
                set.transitions.clear();
                continue;
            }

            let mut ended = false;
            for animation in set.animations.iter_mut() {
                if animation.state == AnimationState::Pending && animation.started_at <= now {
                    animation.state = AnimationState::Running;
                }
                animation.iterate_if_necessary(now);

                if animation.state == AnimationState::Running && animation.has_ended(now) {
                    animation.state = AnimationState::Finished;
                    ended = true;
                }
            }

            for transition in set.transitions.iter_mut() {
                if transition.state == AnimationState::Pending && transition.start_time <= now {
                    transition.state = AnimationState::Running;
                }
                if transition.state == AnimationState::Running && transition.has_ended(now) {
                    transition.state = AnimationState::Finished;
                    ended = true;
                }
            }

            // Krate patch: finished animations stay, so that they keep what they
            // fill with. One at rest asks for no style.
            if !ended && !set.needs_animation_ticks() {
                continue;
            }

            // Krate patch: while an animation or a transition only goes on, the
            // element needs no matching of selectors, and it does not have to be
            // found out whether other transitions start: its values are replaced.
            // The element is styled in full when one ends, which takes it away.
            let goes_on = key.pseudo_element.is_none() && !ended;
            self.nodes[node_id].set_restyle_hint(if goes_on {
                RestyleHint::RESTYLE_CSS_ANIMATIONS | RestyleHint::RESTYLE_CSS_TRANSITIONS
            } else {
                RestyleHint::RESTYLE_SELF
            });
        }
        drop(sets);

        // Build the style context used by the style traversal
        let context = SharedStyleContext {
            traversal_flags: TraversalFlags::empty(),
            stylist: &self.stylist,
            options: GLOBAL_STYLE_DATA.options.clone(),
            guards,
            visited_styles_enabled: false,
            animations: self.animations.clone(),
            current_time_for_animations: now,
            snapshot_map: &self.snapshots,
            registered_speculative_painters: &RegisteredPaintersImpl,
        };

        // components/layout_2020/lib.rs:983
        let root = BlitzNode(self.root_element());
        // dbg!(root);
        let token = RecalcStyle::pre_traverse(root, &context);

        let mut nodes_needing_style_image_flush = Vec::new();
        if token.should_traverse() {
            // Style the elements, resolving their data
            let mut traverser = RecalcStyle::new(context);
            // `Sequential` bypasses Stylo's global pool. See `StyleThreading`.
            // Krate patch: `Parallel` only wakes it for a change that is large
            // enough, and takes turns with other documents only then.
            match self.style_threading {
                StyleThreading::Parallel => style::driver::traverse_dom_adaptive(&traverser, token),
                StyleThreading::Sequential => {
                    style::driver::traverse_dom(&traverser, token, None);
                }
            }
            nodes_needing_style_image_flush =
                std::mem::take(traverser.nodes_needing_style_image_flush.get_mut().unwrap());
            // A subtree that becomes `display: none` skips the out-of-flow pass.
            // Clear its hoisted lists so rounding won't visit boxes from the
            // last visible layout that have lost their styles or been removed.
            let hidden = traverser.newly_hidden_nodes.into_inner().unwrap();
            for &node_id in &hidden {
                self.clear_subtree_hoisted_children(node_id);
            }
            end_animations_under(&self.animations, &self.nodes, &hidden);
        }
        self.pending_style_image_nodes
            .extend(nodes_needing_style_image_flush);

        for opaque in self.snapshots.keys() {
            let id = NodeId::from_u64(opaque.id() as u64);
            if let Some(node) = self.nodes.get_mut(id) {
                node.set_has_snapshot(false);
            }
        }
        self.snapshots.clear();

        let mut sets = self.animations.sets.write();
        for set in sets.values_mut() {
            set.clear_canceled_animations();
            for animation in set.animations.iter_mut() {
                // Krate patch: see `BaseDocument::needs_resolve_at`.
                self.animations_started |= animation.is_new;
                animation.is_new = false;
            }
            // A transition that starts now has its first value already: the element
            // was styled once more with it.
            for transition in set.transitions.iter_mut() {
                transition.is_new = false;
            }
        }
        let mut finished = Vec::new();
        sets.retain(|key, state| {
            let keep = !state.is_empty();
            if !keep {
                finished.push(key.node);
            }
            keep
        });
        // Clear `may_have_animations` on elements whose last set (including
        // their pseudo-elements' sets) was just removed.
        for node in finished {
            if sets.keys().any(|key| key.node == node) {
                continue;
            }
            let node_id = NodeId::from_u64(node.id() as u64);
            if let Some(data) = self.nodes.get(node_id).and_then(|node| node.element_data()) {
                // Krate patch: see `crate::script_animation`.
                data.may_have_animations
                    .store(data.script_animation.is_some(), Ordering::Relaxed);
            }
        }
        self.has_active_animations = sets.values().any(|state| state.needs_animation_ticks());
        drop(sets);

        // Maybe run garbage collection. Stylo has internal to determine whether to run or not.
        self.stylist.rule_tree().maybe_gc();

        style::thread_state::exit(ThreadState::LAYOUT);
    }

    /// Compute the style of an element which the regular style traversal
    /// skipped because it lives inside a `display: none` subtree.
    ///
    /// The style traversal culls `display: none` subtrees, so such elements
    /// never have styles stored on them, but `getComputedStyle()` must still
    /// return their computed values. This resolves the style on demand
    /// (styling any unstyled ancestors along the way) without storing it on the
    /// node. Returns `None` for non-elements and elements outside the document.
    pub fn resolve_undisplayed_style(&self, node_id: NodeId) -> Option<Arc<ComputedValues>> {
        let node = self.nodes.get(node_id)?;
        if !node.is_element() || !node.flags.is_in_document() {
            return None;
        }

        style::thread_state::enter(ThreadState::LAYOUT);

        let guard = &self.guard;
        let guards = StylesheetGuards {
            author: &guard.read(),
            ua_or_user: &guard.read(),
        };
        let shared = SharedStyleContext {
            traversal_flags: TraversalFlags::empty(),
            stylist: &self.stylist,
            options: GLOBAL_STYLE_DATA.options.clone(),
            guards,
            visited_styles_enabled: false,
            animations: self.animations.clone(),
            current_time_for_animations: 0.0,
            snapshot_map: &self.snapshots,
            registered_speculative_painters: &RegisteredPaintersImpl,
        };
        // The thread-local context's sequential task list asserts the LAYOUT state when dropped
        let styles = {
            let mut thread_local = ThreadLocalStyleContext::new();
            let mut context = StyleContext {
                shared: &shared,
                thread_local: &mut thread_local,
            };
            resolve_style(
                &mut context,
                BlitzNode(node),
                RuleInclusion::All,
                None,
                None,
            )
        };

        style::thread_state::exit(ThreadState::LAYOUT);

        Some(styles.primary().clone())
    }
}

/// Krate patch: the animations and transitions of what became `display:
/// none`, and of all inside it, end, so that they start again when it
/// comes back. The descendants are not styled, which would tell.
fn end_animations_under(animations: &DocumentAnimationSet, nodes: &NodeTree, hidden: &[NodeId]) {
    if hidden.is_empty() {
        return;
    }
    let mut sets = animations.sets.write();
    for (key, set) in sets.iter_mut() {
        let mut at = Some(NodeId::from_u64(key.node.id() as u64));
        while let Some(id) = at {
            if hidden.contains(&id) {
                set.animations.clear();
                set.transitions.clear();
                break;
            }
            at = nodes.get(id).and_then(|node| node.flat_parent_id());
        }
    }
}

/// Handle custom painters like images for layouting
///
/// todo: actually implement this
pub struct RegisteredPaintersImpl;
impl RegisteredSpeculativePainters for RegisteredPaintersImpl {
    fn get(&self, _name: &Atom) -> Option<&dyn RegisteredSpeculativePainter> {
        None
    }
}

pub struct RecalcStyle<'a> {
    context: SharedStyleContext<'a>,
    /// Nodes whose `background-image`/`mask-image` layers need flushing to
    /// dedicated storage on the node (see `flush_image_layers_from_style`)
    /// because their style changed during this traversal.
    nodes_needing_style_image_flush: Mutex<Vec<NodeId>>,
    newly_hidden_nodes: Mutex<Vec<NodeId>>,
}

impl<'a> RecalcStyle<'a> {
    pub fn new(context: SharedStyleContext<'a>) -> Self {
        RecalcStyle {
            context,
            nodes_needing_style_image_flush: Mutex::new(Vec::new()),
            newly_hidden_nodes: Mutex::new(Vec::new()),
        }
    }
}

#[allow(unsafe_code)]
impl<'dom> DomTraversal<BlitzNode<'dom>> for RecalcStyle<'_> {
    fn process_preorder<F: FnMut(BlitzNode<'dom>)>(
        &self,
        context: &mut StyleContext<BlitzNode<'dom>>,
        node: BlitzNode<'dom>,
        note_child: F,
    ) {
        if let Some(el) = node.as_element() {
            el.tree().work.styled.add_shared(1);
            // let mut data = el.mutate_data().unwrap();
            let mut data = unsafe { el.ensure_data() };
            let was_displayed =
                data.styles.get_primary().is_some() && !data.styles.is_display_none();
            recalc_style_at(self, context, el, &mut data, note_child);

            if was_displayed && data.styles.is_display_none() {
                self.newly_hidden_nodes.lock().unwrap().push(el.id);
            }
            // Krate patch: count only in trees with content that needs it.
            if !data.styles.pseudos.is_empty() {
                crate::counters::note_pseudos(el.tree(), &data.styles.pseudos);
            }
            sync_pseudo_element_styles(
                el.0,
                &data,
                &self.nodes_needing_style_image_flush,
                &self.newly_hidden_nodes,
            );
            if let Some(style) = data.styles.get_primary() {
                el.record_out_of_flow(style);
            }

            if !data.damage.is_empty() {
                // Mark the ancestor chain so that the damage propagation pass
                // visits this element.
                el.mark_damaged();

                if data
                    .styles
                    .get_primary()
                    .is_some_and(|style| needs_style_image_flush(el.0, style))
                {
                    self.nodes_needing_style_image_flush
                        .lock()
                        .unwrap()
                        .push(el.id);
                }
            }

            // Gets set later on
            el.0.unset_dirty_descendants();
        }
    }

    #[inline]
    fn needs_postorder_traversal() -> bool {
        false
    }

    fn process_postorder(
        &self,
        _style_context: &mut StyleContext<BlitzNode<'dom>>,
        _node: BlitzNode<'dom>,
    ) {
        panic!("this should never be called")
    }

    #[inline]
    fn shared_context(&self) -> &SharedStyleContext<'_> {
        &self.context
    }
}

/// Flush updated pseudo-element (`::before`/`::after`) styles from the owning
/// element's freshly-computed stylo data to the pseudo-element's anonymous node.
///
/// Pseudo-element styles are normally flushed to the pseudo-element's node
/// during box construction (see `flush_pseudo_elements`), but in incremental
/// mode box construction only runs for nodes with construction damage.
/// Pseudo-element style changes which don't require reconstruction (e.g.
/// animations/transitions of repaint- or relayout-only properties) must still
/// be flushed to the pseudo-element's node - along with the damage they imply -
/// so that layout and paint see the new style.
///
/// This runs during the style traversal, immediately after the owning element
/// has been restyled, because that is where the old and new pseudo styles can
/// be diffed precisely (the pseudo node's stored primary style is the "old"
/// style; the owner's just-computed pseudo styles are the "new" ones).
///
/// SAFETY: the style traversal has exclusive access to the tree, and each
/// pseudo-element node is only ever accessed from its owning element's
/// `process_preorder` (pseudo nodes are not part of the DOM child list and are
/// not themselves visited by the traversal), so mutating the pseudo node's
/// stylo data here cannot race with any other traversal thread.
#[allow(unsafe_code)]
fn sync_pseudo_element_styles(
    el: &Node,
    data: &style::data::ElementData,
    nodes_needing_style_image_flush: &Mutex<Vec<NodeId>>,
    newly_hidden_nodes: &Mutex<Vec<NodeId>>,
) {
    let before_node_id = el.before();
    let after_node_id = el.after();
    if before_node_id.is_none() && after_node_id.is_none() {
        return;
    }

    // Note: yes these are kinda backwards (see `flush_pseudo_elements`)
    let pseudos = data.styles.pseudos.as_array();
    let before_style = pseudos[1].clone();
    let after_style = pseudos[0].clone();

    // Creation and removal of pseudo-elements is handled during box construction
    // (Stylo generates construction damage for those cases), so only the case
    // where the pseudo-element both was and remains present is handled here.
    for (pe_node_id, pe_style) in [(before_node_id, before_style), (after_node_id, after_style)] {
        let (Some(pe_node_id), Some(pe_style)) = (pe_node_id, pe_style) else {
            continue;
        };
        let pe_node = el.with(pe_node_id);
        let Some(stylo_data) = pe_node.try_stylo_element_data() else {
            continue;
        };
        let mut pe_data = match unsafe { stylo_data.unsafe_stylo_only_mut() } {
            Some(data) => data,
            None => continue,
        };
        let Some(old_style) = pe_data.styles.primary.clone() else {
            continue;
        };
        if std::ptr::eq(&*old_style, &*pe_style) {
            continue;
        }

        let diff = RestyleDamage::compute_style_difference::<BlitzNode>(&old_style, &pe_style);
        if !old_style.get_box().get_display().is_none()
            && pe_style.get_box().get_display().is_none()
        {
            newly_hidden_nodes.lock().unwrap().push(pe_node_id);
        }
        if !diff.damage.is_empty() {
            pe_data.damage.insert(diff.damage);
            pe_node.mark_damaged();

            if needs_style_image_flush(pe_node, &pe_style) {
                nodes_needing_style_image_flush
                    .lock()
                    .unwrap()
                    .push(pe_node_id);
            }
        }
        pe_node.record_out_of_flow(&pe_style);
        pe_data.styles.primary = Some(pe_style);
        pe_data.set_restyled();
    }
}

/// Whether a node's `background-image`/`mask-image` layers need flushing to
/// dedicated storage on the node: the URLs referenced by the new style differ
/// from the image data currently stored on the node.
fn needs_style_image_flush(node: &Node, style: &ComputedValues) -> bool {
    use crate::node::ImageResourceData;
    use style::url::ComputedUrl;
    use style::values::computed::image::Image;

    fn out_of_sync(style_images: &[Image], stored: &[Option<ImageResourceData>]) -> bool {
        if style_images.len() != stored.len() {
            // Differing lengths only matter if either side references an image
            // (a style list of `none` layers and empty storage are in sync).
            return style_images
                .iter()
                .any(|image| matches!(image, Image::Url(_)))
                || stored.iter().any(Option::is_some);
        }
        std::iter::zip(style_images, stored).any(|(style_image, stored)| {
            match (style_image, stored) {
                (Image::Url(ComputedUrl::Valid(url)), Some(data)) => **url != *data.url,
                (Image::Url(ComputedUrl::Valid(_)), None) => true,
                (_, Some(_)) => true,
                (_, None) => false,
            }
        })
    }

    node.data.downcast_element().is_some_and(|el| {
        out_of_sync(
            &style.get_background().background_image.0,
            &el.background_images,
        ) || out_of_sync(&style.get_svg().mask_image.0, &el.mask_images)
    })
}

/// Krate patch: called by the relative selector invalidator for each anchor
/// of a `:has()` it invalidated (the invalidator has set the restyle hints).
/// Makes the style traversal reach it.
pub(crate) fn relative_selector_invalidated_at(
    element: BlitzNode<'_>,
    _result: &style::invalidation::element::invalidator::InvalidationResult,
) {
    element.mark_ancestors_dirty();
}

impl crate::document::BaseDocument {
    /// Krate patch: `:has()` invalidation.
    ///
    /// An element's state, class, id or attribute change can change what a
    /// `:has()` on an ancestor or an earlier sibling matches. Stylo keeps the
    /// dependencies of relative selectors in a map of their own, apart from
    /// the one the style traversal consults for a snapshot, and the embedder
    /// has to run the invalidation for them. Upstream never does, so after
    /// `input:checked` changed, a rule such as `.tabs:has(input:checked)
    /// .panel` kept its old result.
    ///
    /// Every change goes through a snapshot (attribute changes in the mutator,
    /// state changes in `snapshot_node_and`), so running this over the
    /// snapshots before the traversal covers all of them, whichever API made
    /// the change: for each changed element, the dependencies that mention
    /// what changed are collected and Stylo walks up to the anchors
    /// (ancestors, earlier siblings and their ancestors), which it flagged
    /// when the `:has()` was first matched, and invalidates exactly what the
    /// outer selector says: the anchor, its descendants or its later siblings.
    fn invalidate_relative_selectors(&self) {
        use style::invalidation::element::element_wrapper::{ElementSnapshot, Snapshots};
        use style::invalidation::element::relative_selector::RelativeSelectorInvalidator;

        let uses_relative_selectors = self
            .stylist
            .iter_origins()
            .any(|(data, _)| data.relative_invalidation_map_attributes().used);
        if !uses_relative_selectors || self.snapshots.is_empty() {
            return;
        }

        let quirks_mode = self.stylist.quirks_mode();
        let snapshots = Snapshots::new(&self.snapshots);
        for (opaque, snapshot) in self.snapshots.iter() {
            let node_id = NodeId::from_u64(opaque.id() as u64);
            let Some(node) = self.nodes.get(node_id) else {
                continue;
            };
            if !node.is_element() || !node.flags.is_in_document() {
                continue;
            }
            let element = BlitzNode(node);
            let state_changes = snapshot
                .state
                .map(|old| old ^ element.state())
                .unwrap_or(style_dom::ElementState::empty());
            // The classes and the id before and after: a dependency on one
            // that did not change is dropped by the collector.
            let mut classes: Vec<Atom> = Vec::new();
            let mut ids: Vec<Atom> = Vec::new();
            if snapshot.class_changed {
                snapshot.each_class(|class| classes.push(class.0.clone()));
                element.each_class(|class| classes.push(class.0.clone()));
            }
            if snapshot.id_changed {
                ids.extend(snapshot.id_attr().map(|id| id.clone()));
                ids.extend(element.id().cloned());
            }
            if state_changes.is_empty()
                && classes.is_empty()
                && ids.is_empty()
                && snapshot.changed_attrs.is_empty()
            {
                continue;
            }

            let invalidator = RelativeSelectorInvalidator {
                element,
                quirks_mode,
                snapshots: Some(&snapshots),
                invalidated: relative_selector_invalidated_at,
                sibling_traversal_map: Default::default(),
            };
            invalidator.invalidate_relative_selectors_for_this(
                &self.stylist,
                |element, scope, data, quirks_mode, collector| {
                    let map = data.relative_selector_invalidation_map();
                    if !state_changes.is_empty() {
                        map.state_affecting_selectors.lookup_with_additional(
                            *element,
                            quirks_mode,
                            None,
                            &[],
                            state_changes,
                            |dependency| {
                                if dependency.state.intersects(state_changes) {
                                    collector.add_dependency(&dependency.dep, *element, scope);
                                }
                                true
                            },
                        );
                    }
                    for class in &classes {
                        if let Some(dependencies) = map.class_to_selector.get(class, quirks_mode) {
                            for dependency in dependencies {
                                collector.add_dependency(dependency, *element, scope);
                            }
                        }
                    }
                    for id in &ids {
                        if let Some(dependencies) = map.id_to_selector.get(id, quirks_mode) {
                            for dependency in dependencies {
                                collector.add_dependency(dependency, *element, scope);
                            }
                        }
                    }
                    for attr in &snapshot.changed_attrs {
                        if let Some(dependencies) = map.other_attribute_affecting_selectors.get(attr)
                        {
                            for dependency in dependencies {
                                collector.add_dependency(dependency, *element, scope);
                            }
                        }
                    }
                },
            );
        }
    }
}
