//! Krate patch: shadow trees.
//!
//! A shadow root is a node that is not in its host's `children` and whose
//! `parent` is the host, so walks up the ancestors go on as they did. What is
//! styled, laid out and painted is the flat tree (`Node::flat_children`): a
//! host has the children of its root, a used slot the nodes assigned to it.
//! A document without shadow roots does none of this.

use std::sync::atomic::Ordering;

use style::author_styles::AuthorStyles;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::stylist::CascadeData;
use style::values::AtomIdent;
use thin_vec::ThinVec;

use crate::layout::damage::ALL_DAMAGE;
use crate::node::SpecialElementData;
use crate::{local_name, BaseDocument, Node, NodeData, NodeId};
use style::stylesheets::DocumentStyleSheet;

#[derive(Default)]
pub(crate) struct Shadow {
    /// On a host: its root.
    pub(crate) root: Option<NodeId>,
    /// This node is a shadow root.
    pub(crate) is_root: bool,
    pub(crate) open: bool,
    /// Made by the renderer for a control: scripts and events do not see it.
    pub(crate) internal: bool,
    /// Made by the parser; the first `attachShadow` takes it over.
    pub(crate) declarative: bool,
    /// On a root: the style sheets inside it.
    pub(crate) styles: Option<Box<AuthorStyles<DocumentStyleSheet>>>,
    /// On a root: the constructed sheets it has taken, after those inside it.
    pub(crate) adopted: Option<DocumentStyleSheet>,
    /// On an element that is assigned: the slot.
    pub(crate) slot: Option<NodeId>,
    /// On a host and on a slot with assigned nodes: the flat children.
    pub(crate) flat: Option<ThinVec<NodeId>>,
}

/// The shadow data of an element. A copy of an element has none.
#[derive(Default)]
pub(crate) struct ShadowSlot(pub(crate) Option<Box<Shadow>>);

impl Clone for ShadowSlot {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl Node {
    pub(crate) fn shadow_data(&self) -> Option<&Shadow> {
        match &self.data {
            NodeData::Element(element) => element.shadow.0.as_deref(),
            _ => None,
        }
    }

    fn shadow_data_mut(&mut self) -> Option<&mut Shadow> {
        match &mut self.data {
            NodeData::Element(element) => Some(element.shadow.0.get_or_insert_default()),
            _ => None,
        }
    }

    pub fn is_shadow_root(&self) -> bool {
        self.shadow_data().is_some_and(|s| s.is_root)
    }

    /// The shadow root of a host.
    pub fn shadow_root_id(&self) -> Option<NodeId> {
        self.shadow_data().and_then(|s| s.root)
    }

    /// The children in the flat tree.
    pub fn flat_children(&self) -> &ThinVec<NodeId> {
        self.shadow_data()
            .and_then(|s| s.flat.as_ref())
            .unwrap_or(&self.children)
    }

    /// The parent on the way to the document: the slot of an assigned element,
    /// otherwise the parent (the host for a shadow root).
    pub fn flat_parent_id(&self) -> Option<NodeId> {
        self.shadow_data().and_then(|s| s.slot).or(self.parent)
    }

    /// The parent in the flat tree: the host for what is right in its root.
    pub(crate) fn flat_tree_parent(&self) -> Option<&Node> {
        let parent = &self.tree()[self.flat_parent_id()?];
        match parent.is_shadow_root() {
            true => parent.parent_node(),
            false => Some(parent),
        }
    }

    /// The shadow root whose tree holds this node.
    pub fn containing_shadow_root(&self) -> Option<NodeId> {
        if !self.tree().has_shadow_roots {
            return None;
        }
        let mut at = self.parent;
        while let Some(id) = at {
            let node = &self.tree()[id];
            if node.is_shadow_root() {
                return Some(id);
            }
            at = node.parent;
        }
        None
    }

    pub(crate) fn shadow_cascade_data(&self) -> Option<&CascadeData> {
        self.shadow_data()?.styles.as_ref().map(|s| &*s.data)
    }
}

impl BaseDocument {
    /// Gives an element a shadow root, or returns None if it has one.
    /// `root` is a detached element that becomes the root.
    pub fn attach_shadow(&mut self, host: NodeId, root: NodeId, open: bool) -> bool {
        let Some(node) = self.nodes.get(host) else {
            return false;
        };
        if node.element_data().is_none() || node.shadow_root_id().is_some() {
            return false;
        }
        let in_document = node.flags.is_in_document();
        let Some(data) = self.nodes[root].shadow_data_mut() else {
            return false;
        };
        data.is_root = true;
        data.open = open;
        let node = &mut self.nodes[root];
        node.parent = Some(host);
        node.flags
            .set(crate::node::NodeFlags::IS_IN_DOCUMENT, in_document);
        let data = self.nodes[host].shadow_data_mut().unwrap();
        data.root = Some(root);
        self.shadow_roots.push(root);
        self.nodes.has_shadow_roots = true;
        self.shadow_styles_dirty = true;
        self.has_changes = true;
        self.nodes[host].insert_damage(ALL_DAMAGE);
        self.nodes[host].mark_ancestors_dirty();
        true
    }

    /// The root of a host, and whether it is open.
    pub fn shadow_root_of(&self, host: NodeId) -> Option<(NodeId, bool)> {
        let root = self.get_node(host)?.shadow_root_id()?;
        Some((root, self.get_node(root)?.shadow_data()?.open))
    }

    /// Makes the roots that `<template shadowrootmode>` declares in a page.
    pub fn attach_declarative_shadow_roots(&mut self) {
        let mut stack = vec![self.root_node().id];
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id];
            let template = node
                .element_data()
                .filter(|e| e.name.local == local_name!("template"));
            let mode = template.and_then(|e| e.attr(crate::LocalName::from("shadowrootmode")));
            let open = match mode {
                Some("open") => Some(true),
                Some("closed") => Some(false),
                _ => None,
            };
            let (Some(open), Some(host)) = (open, node.parent) else {
                stack.extend(node.children.iter().rev().copied());
                continue;
            };
            if self.nodes[host].element_data().is_none() || self.shadow_root_of(host).is_some() {
                continue;
            }
            let mut mutator = self.mutate();
            let contents = mutator.template_contents(id);
            let name = crate::QualName::new(None, crate::ns!(html), "#document-fragment".into());
            let root = mutator.create_element(name, Vec::new());
            drop(mutator);
            self.attach_shadow(host, root, open);
            if let Some(data) = self.nodes[root].shadow_data_mut() {
                data.declarative = true;
            }
            let mut mutator = self.mutate();
            mutator.reparent_children(contents, root);
            mutator.remove_and_drop_node(id);
            drop(mutator);
            stack.push(root);
        }
    }

    /// The root the parser made for a host, emptied for a script that
    /// attaches one of the same mode.
    pub fn take_declarative_root(&mut self, host: NodeId, open: bool) -> Option<NodeId> {
        let root = self.get_node(host)?.shadow_root_id()?;
        let data = self.nodes[root].shadow_data_mut()?;
        if !data.declarative || data.open != open {
            return None;
        }
        data.declarative = false;
        self.mutate().remove_and_drop_all_children(root);
        Some(root)
    }

    /// The shadow roots that the page made.
    pub fn shadow_root_count(&self) -> usize {
        let internal = |id: &&NodeId| {
            let data = self.nodes.get(**id).and_then(|n| n.shadow_data());
            data.is_some_and(|d| d.internal)
        };
        self.shadow_roots.iter().filter(|id| !internal(id)).count()
    }

    pub(crate) fn set_internal_shadow(&mut self, root: NodeId) {
        if let Some(data) = self.nodes[root].shadow_data_mut() {
            data.internal = true;
        }
    }

    /// The control a node is a part of, or the node itself.
    pub(crate) fn outside_internal(&self, id: NodeId) -> NodeId {
        if self.date_fields.is_empty() {
            return id;
        }
        let root = self.get_node(id).and_then(|n| n.containing_shadow_root());
        match root.map(|r| &self.nodes[r]) {
            Some(root) if root.shadow_data().is_some_and(|d| d.internal) => {
                root.parent.unwrap_or(id)
            }
            _ => id,
        }
    }

    /// The elements of a shadow tree that are slots, in tree order.
    fn slots_of(&self, root: NodeId) -> Vec<NodeId> {
        let mut slots = Vec::new();
        let mut stack: Vec<NodeId> = self.nodes[root].children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id];
            if node.data.is_element_with_tag_name(&local_name!("slot")) {
                slots.push(id);
            }
            stack.extend(node.children.iter().rev().copied());
        }
        slots
    }

    fn slot_name(&self, id: NodeId, attr: crate::LocalName) -> &str {
        self.nodes[id].attr(attr).unwrap_or("")
    }

    /// The slot a node is assigned to, as of now.
    pub fn assigned_slot(&self, id: NodeId) -> Option<NodeId> {
        let node = self.get_node(id)?;
        if !matches!(node.data, NodeData::Element(_) | NodeData::Text(_)) {
            return None;
        }
        let root = self.get_node(node.parent?)?.shadow_root_id()?;
        if root == id {
            return None;
        }
        let name = self.slot_name(id, local_name!("slot"));
        self.slots_of(root)
            .into_iter()
            .find(|slot| self.slot_name(*slot, local_name!("name")) == name)
    }

    /// The nodes assigned to a slot, as of now.
    pub fn assigned_nodes(&self, slot: NodeId) -> Vec<NodeId> {
        let Some(root) = self
            .get_node(slot)
            .and_then(|n| n.containing_shadow_root())
        else {
            return Vec::new();
        };
        let host = self.nodes[root].parent.expect("a shadow root has a host");
        self.nodes[host]
            .children
            .iter()
            .copied()
            .filter(|child| self.assigned_slot(*child) == Some(slot))
            .collect()
    }

    /// Assigns the slots anew and builds the style data of the shadow trees.
    /// Called before a resolve of a document with shadow roots.
    pub(crate) fn update_shadow_trees(&mut self) {
        let nodes = &self.nodes;
        self.shadow_roots.retain(|id| nodes.contains_key(*id));
        if std::mem::take(&mut self.shadow_styles_dirty) {
            self.rebuild_shadow_styles();
        }
        for root in self.shadow_roots.clone() {
            let Some(host) = self.nodes[root].parent else {
                continue;
            };
            let slots = self.slots_of(root);
            let mut assigned: Vec<ThinVec<NodeId>> = vec![ThinVec::new(); slots.len()];
            let mut names: Vec<(NodeId, Option<NodeId>)> = Vec::new();
            for &child in &self.nodes[host].children {
                if !matches!(self.nodes[child].data, NodeData::Element(_) | NodeData::Text(_)) {
                    continue;
                }
                let name = self.slot_name(child, local_name!("slot"));
                let at = slots
                    .iter()
                    .position(|slot| self.slot_name(*slot, local_name!("name")) == name);
                if let Some(at) = at {
                    assigned[at].push(child);
                }
                names.push((child, at.map(|at| slots[at])));
            }
            for (child, slot) in names {
                let node = &mut self.nodes[child];
                if node.shadow_data().and_then(|s| s.slot) != slot {
                    if let Some(data) = node.shadow_data_mut() {
                        data.slot = slot;
                        self.flat_child_changed(child);
                    }
                }
            }
            let root_children = self.nodes[root].children.clone();
            self.set_flat_children(host, Some(root_children));
            // What changed below the host is below its slots.
            let damage = self.nodes[host].damage();
            for (slot, assigned) in slots.into_iter().zip(assigned) {
                let flat = (!assigned.is_empty()).then_some(assigned);
                let used = flat.is_some();
                self.set_flat_children(slot, flat);
                if let Some(damage) = damage.filter(|d| used && !d.is_empty()) {
                    self.nodes[slot].insert_damage(damage);
                    self.nodes[slot].mark_ancestors_dirty();
                }
            }
        }
    }

    fn set_flat_children(&mut self, id: NodeId, flat: Option<ThinVec<NodeId>>) {
        let node = &self.nodes[id];
        let new = flat.as_ref().unwrap_or(&node.children);
        let old = node.flat_children();
        if new == old {
            if let Some(data) = self.nodes[id].shadow_data_mut() {
                data.flat = flat;
            }
            return;
        }
        let gone: Vec<NodeId> = old.iter().copied().filter(|c| !new.contains(c)).collect();
        let come: Vec<NodeId> = new.iter().copied().filter(|c| !old.contains(c)).collect();
        if let Some(data) = self.nodes[id].shadow_data_mut() {
            data.flat = flat;
        }
        for child in gone {
            if self.nodes.contains_key(child) {
                self.forget_flat_subtree(child);
            }
        }
        for child in come {
            // Nothing cleared the flags of what was outside the flat tree.
            self.forget_flat_subtree(child);
            self.flat_child_changed(child);
        }
        self.has_changes = true;
        self.nodes[id].insert_damage(ALL_DAMAGE);
        self.nodes[id].set_restyle_hint(RestyleHint::restyle_subtree());
        self.nodes[id].mark_ancestors_dirty();
    }

    fn flat_child_changed(&mut self, id: NodeId) {
        let node = &mut self.nodes[id];
        node.insert_damage(ALL_DAMAGE);
        node.set_restyle_hint(RestyleHint::restyle_subtree());
        node.mark_ancestors_dirty();
    }

    /// Drops the styles and boxes of what left the flat tree, so that nothing
    /// answers for it and it is styled anew if it comes back.
    fn forget_flat_subtree(&mut self, id: NodeId) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            let node = &mut self.nodes[id];
            if let Some(data) = node.try_stylo_element_data_mut() {
                // SAFETY: the node is borrowed exclusively.
                unsafe { data.clear() };
            }
            if let Some(flag) = node.dirty_descendants_flag() {
                flag.store(false, Ordering::Relaxed);
            }
            node.layout_parent.set(None);
            node.layout_children.get_mut().take();
            node.paint_children.get_mut().take();
            if let Some(data) = node.try_layout_data_mut() {
                data.unrounded_layout = taffy::Layout::new();
                data.final_layout = taffy::Layout::new();
            }
            stack.extend(node.flat_children().iter().copied());
        }
    }

    /// The rules of the sheets a script has given a shadow root, or with no
    /// root the document, as one sheet (`adoptedStyleSheets`).
    pub fn set_adopted_styles(&mut self, root: Option<NodeId>, css: &str) {
        let sheet = (!css.is_empty())
            .then(|| self.make_stylesheet(css, style::stylesheets::Origin::Author));
        match root {
            Some(root) => {
                let Some(data) = self.nodes.get_mut(root).and_then(|n| n.shadow_data_mut()) else {
                    return;
                };
                data.adopted = sheet;
                self.shadow_styles_dirty = true;
            }
            None => {
                if let Some(old) = std::mem::replace(&mut self.adopted_sheet, sheet.clone()) {
                    self.stylist.remove_stylesheet(old, &self.guard.read());
                }
                if let Some(sheet) = sheet {
                    self.stylist.append_stylesheet(sheet, &self.guard.read());
                }
                self.stylesheet_generation += 1;
            }
        }
        self.has_changes = true;
    }

    fn rebuild_shadow_styles(&mut self) {
        for root in self.shadow_roots.clone() {
            let mut styles: AuthorStyles<DocumentStyleSheet> = AuthorStyles::new();
            let guard = self.guard.read();
            let mut stack: Vec<NodeId> = self.nodes[root].children.iter().rev().copied().collect();
            while let Some(id) = stack.pop() {
                let node = &self.nodes[id];
                if let Some(SpecialElementData::Stylesheet(sheet)) =
                    node.element_data().map(|e| &e.special_data)
                {
                    styles
                        .stylesheets
                        .append_stylesheet(sheet.clone(), &guard);
                }
                stack.extend(node.children.iter().rev().copied());
            }
            let adopted = self.nodes[root].shadow_data().and_then(|s| s.adopted.clone());
            if let Some(sheet) = adopted {
                styles.stylesheets.append_stylesheet(sheet, &guard);
            }
            let _ = styles.flush(&mut self.stylist, &guard);
            drop(guard);
            let Some(data) = self.nodes[root].shadow_data_mut() else {
                continue;
            };
            data.styles = Some(Box::new(styles));
            if let Some(host) = self.nodes[root].parent {
                self.nodes[host].set_restyle_hint(RestyleHint::restyle_subtree());
                self.nodes[host].mark_ancestors_dirty();
            }
        }
        self.stylesheet_generation += 1;
    }

    /// The `part` names of an element.
    pub(crate) fn parts_of(node: &Node) -> impl Iterator<Item = AtomIdent> + '_ {
        node.attr(crate::LocalName::from("part"))
            .unwrap_or("")
            .split_ascii_whitespace()
            .map(|p| AtomIdent::from(p))
    }
}

impl Node {
    /// Takes the flat children out while their node is walked; see
    /// `put_flat_children`.
    pub(crate) fn take_flat_children(&mut self) -> ThinVec<NodeId> {
        if let NodeData::Element(element) = &mut self.data {
            if let Some(flat) = element.shadow.0.as_mut().and_then(|s| s.flat.as_mut()) {
                return std::mem::take(flat);
            }
        }
        std::mem::take(&mut self.children)
    }

    pub(crate) fn put_flat_children(&mut self, children: ThinVec<NodeId>) {
        if let NodeData::Element(element) = &mut self.data {
            if let Some(flat) = element.shadow.0.as_mut().and_then(|s| s.flat.as_mut()) {
                *flat = children;
                return;
            }
        }
        self.children = children;
    }
}
