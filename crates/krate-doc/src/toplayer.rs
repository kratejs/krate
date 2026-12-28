//! The top layer: open popovers and modal dialogs, in the order they
//! entered it, and what follows from it. The state lives in the elements
//! (`ElementState::POPOVER_OPEN` and `MODAL`, which `:popover-open` and
//! `:modal` match) and in a list per document of what is in the layer.
//! `ua.css` raises the elements of the layer above the page with Chromium's
//! rules for popovers and modal dialogs; there is no separate painting
//! layer, so a fixed box with the same `z-index` can still paint over one.
//!
//! This module holds the state and the questions the HTML standard's
//! popover and dialog algorithms ask; each page logic tier runs the
//! algorithms themselves, with its own events: the script engine in its
//! platform layer, compiled logic in the renderer.

use blitz_dom::{BaseDocument, NodeId};
use std::cell::RefCell;
use stylo_dom::ElementState;

/// What a `popover` attribute asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopoverKind {
    Auto,
    Manual,
    Hint,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Popover,
    Modal,
}

#[derive(Default)]
struct Layer {
    /// What is in the layer, bottom first.
    items: Vec<(NodeId, Entry)>,
    /// The element that opened a popover (`popovertarget`, `source`).
    invokers: Vec<(NodeId, NodeId)>,
    /// Where the focus was before a popover or a modal dialog took it.
    previous: Vec<(NodeId, NodeId)>,
}

thread_local! {
    static LAYERS: RefCell<Vec<(usize, Layer)>> = const { RefCell::new(Vec::new()) };
}

fn key(doc: &BaseDocument) -> usize {
    doc as *const BaseDocument as usize
}

fn with<R>(doc: &BaseDocument, f: impl FnOnce(&mut Layer) -> R) -> R {
    let k = key(doc);
    LAYERS.with(|l| {
        let mut all = l.borrow_mut();
        let at = match all.iter().position(|(x, _)| *x == k) {
            Some(i) => i,
            None => {
                all.push((k, Layer::default()));
                all.len() - 1
            }
        };
        f(&mut all[at].1)
    })
}

/// Forgets the layer of a document that is going away.
pub fn forget(doc: &BaseDocument) {
    let k = key(doc);
    LAYERS.with(|l| l.borrow_mut().retain(|(x, _)| *x != k));
}

/// The `popover` attribute of an element, as the standard reads it.
pub fn popover_kind(doc: &BaseDocument, id: NodeId) -> Option<PopoverKind> {
    let v = crate::dom::attribute(doc, id, "popover")?;
    Some(match v.to_ascii_lowercase().as_str() {
        "" | "auto" => PopoverKind::Auto,
        "hint" => PopoverKind::Hint,
        _ => PopoverKind::Manual,
    })
}

fn set_state(doc: &mut BaseDocument, id: NodeId, flag: ElementState, on: bool) {
    doc.snapshot_node_and(id, flag, |node| {
        if let Some(el) = node.element_data_mut() {
            el.element_state.set(flag, on);
        }
        node.mark_ancestors_dirty();
    });
}

fn has_state(doc: &BaseDocument, id: NodeId, flag: ElementState) -> bool {
    doc.get_node(id)
        .and_then(|n| n.element_data())
        .is_some_and(|el| el.element_state.contains(flag))
}

/// Whether a popover is showing.
pub fn popover_open(doc: &BaseDocument, id: NodeId) -> bool {
    has_state(doc, id, ElementState::POPOVER_OPEN)
}

/// Whether a dialog is open as a modal.
pub fn is_modal(doc: &BaseDocument, id: NodeId) -> bool {
    has_state(doc, id, ElementState::MODAL)
}

/// Puts a popover into the layer (open) or takes it out.
pub fn set_popover_open(doc: &mut BaseDocument, id: NodeId, open: bool, invoker: Option<NodeId>) {
    set_state(doc, id, ElementState::POPOVER_OPEN, open);
    with(doc, |l| {
        l.items.retain(|(n, _)| *n != id);
        l.invokers.retain(|(n, _)| *n != id);
        if open {
            l.items.push((id, Entry::Popover));
            if let Some(i) = invoker {
                l.invokers.push((id, i));
            }
        }
    });
}

/// Puts a modal dialog into the layer or takes it out.
pub fn set_modal(doc: &mut BaseDocument, id: NodeId, on: bool) {
    set_state(doc, id, ElementState::MODAL, on);
    with(doc, |l| {
        l.items.retain(|(n, _)| *n != id);
        if on {
            l.items.push((id, Entry::Modal));
        }
    });
}

/// Remembers where the focus was before `id` took it.
pub fn set_previous_focus(doc: &BaseDocument, id: NodeId, previous: Option<NodeId>) {
    with(doc, |l| {
        l.previous.retain(|(n, _)| *n != id);
        if let Some(p) = previous {
            l.previous.push((id, p));
        }
    });
}

/// Where the focus was before `id` took it, forgotten as it is read.
pub fn take_previous_focus(doc: &BaseDocument, id: NodeId) -> Option<NodeId> {
    with(doc, |l| {
        let at = l.previous.iter().position(|(n, _)| *n == id)?;
        Some(l.previous.remove(at).1)
    })
}

/// The elements of the layer that are still in the document, bottom first.
pub fn items(doc: &BaseDocument) -> Vec<NodeId> {
    with(doc, |l| l.items.iter().map(|(n, _)| *n).collect::<Vec<_>>())
        .into_iter()
        .filter(|n| crate::dom::connected(doc, *n))
        .collect()
}

/// The showing auto (and hint) popovers, bottom first.
pub fn auto_stack(doc: &BaseDocument) -> Vec<NodeId> {
    let list: Vec<(NodeId, Entry)> = with(doc, |l| l.items.clone());
    list.into_iter()
        .filter(|(n, e)| {
            *e == Entry::Popover
                && popover_open(doc, *n)
                && matches!(
                    popover_kind(doc, *n),
                    Some(PopoverKind::Auto) | Some(PopoverKind::Hint)
                )
        })
        .map(|(n, _)| n)
        .collect()
}

/// The topmost modal dialog, which makes the rest of the page inert.
pub fn top_modal(doc: &BaseDocument) -> Option<NodeId> {
    let list: Vec<(NodeId, Entry)> = with(doc, |l| l.items.clone());
    list.into_iter()
        .rev()
        .find(|(n, e)| *e == Entry::Modal && is_modal(doc, *n) && crate::dom::connected(doc, *n))
        .map(|(n, _)| n)
}

fn contains(doc: &BaseDocument, ancestor: NodeId, mut id: NodeId) -> bool {
    loop {
        if id == ancestor {
            return true;
        }
        match doc.get_node(id).and_then(|n| n.parent) {
            Some(p) => id = p,
            None => return false,
        }
    }
}

/// The open auto popover `id` belongs to: the nearest one around it in the
/// tree, or the one whose invoker is around it.
pub fn popover_ancestor(doc: &BaseDocument, id: NodeId) -> Option<NodeId> {
    let stack = auto_stack(doc);
    let invokers: Vec<(NodeId, NodeId)> = with(doc, |l| l.invokers.clone());
    let mut at = Some(id);
    while let Some(n) = at {
        if stack.contains(&n) {
            return Some(n);
        }
        if let Some((p, _)) = invokers.iter().find(|(p, i)| *i == n && stack.contains(p)) {
            return Some(*p);
        }
        at = doc.get_node(n).and_then(|x| x.parent);
    }
    None
}

/// The auto popovers to hide, topmost first, so that `endpoint` (or
/// nothing) is the top of the stack.
pub fn hide_until(doc: &BaseDocument, endpoint: Option<NodeId>) -> Vec<NodeId> {
    let stack = auto_stack(doc);
    let keep = match endpoint.and_then(|e| stack.iter().position(|n| *n == e)) {
        Some(i) => i + 1,
        None => 0,
    };
    stack[keep..].iter().rev().copied().collect()
}

/// The auto popovers a click at `target` dismisses, topmost first: those
/// above the popover the click lands in (all of them for a click outside).
pub fn light_dismiss(doc: &BaseDocument, target: NodeId) -> Vec<NodeId> {
    hide_until(doc, popover_ancestor(doc, target))
}

/// Whether `id` is inert: in an `inert` subtree, or outside the topmost
/// modal dialog.
pub fn inert(doc: &BaseDocument, id: NodeId) -> bool {
    if let Some(m) = top_modal(doc) {
        if !contains(doc, m, id) {
            return true;
        }
    }
    let mut at = Some(id);
    while let Some(n) = at {
        if crate::dom::attribute(doc, n, "inert").is_some() {
            return true;
        }
        at = doc.get_node(n).and_then(|x| x.parent);
    }
    false
}

/// The element a popover's focusing steps focus: one with `autofocus`
/// inside it (the popover itself when it has the attribute).
pub fn autofocus_target(doc: &BaseDocument, popover: NodeId) -> Option<NodeId> {
    if crate::dom::attribute(doc, popover, "autofocus").is_some() {
        return Some(popover);
    }
    doc.query_selector_in(popover, "[autofocus]").ok().flatten()
}

/// The element a modal dialog's focusing steps focus: the one with
/// `autofocus`, else the first focusable descendant, else the dialog.
pub fn dialog_focus_target(doc: &BaseDocument, dialog: NodeId) -> NodeId {
    if let Some(a) = doc.query_selector_in(dialog, "[autofocus]").ok().flatten() {
        return a;
    }
    let mut stack: Vec<NodeId> = crate::dom::children(doc, dialog);
    stack.reverse();
    while let Some(n) = stack.pop() {
        if crate::focusable(doc, n).is_some_and(|i| i >= 0) {
            return n;
        }
        let mut kids = crate::dom::children(doc, n);
        kids.reverse();
        stack.extend(kids);
    }
    dialog
}

/// The popover a button's `popovertarget` names, and what clicking the
/// button does to it: "toggle", "show" or "hide".
pub fn invoked(doc: &BaseDocument, button: NodeId) -> Option<(NodeId, String)> {
    let tag = crate::dom::tag(doc, button);
    let kind = crate::dom::attribute(doc, button, "type").unwrap_or_default();
    let is_button = tag == "button"
        || (tag == "input" && matches!(kind.as_str(), "button" | "submit" | "reset" | "image"));
    if !is_button || crate::dom::attribute(doc, button, "disabled").is_some() {
        return None;
    }
    // A submit button in a form submits instead.
    if tag == "button" && !matches!(kind.as_str(), "button" | "reset") {
        let mut at = doc.get_node(button).and_then(|n| n.parent);
        while let Some(p) = at {
            if crate::dom::tag(doc, p) == "form" {
                return None;
            }
            at = doc.get_node(p).and_then(|n| n.parent);
        }
    }
    let id = crate::dom::attribute(doc, button, "popovertarget")?;
    let target = doc.get_element_by_id(&id)?;
    popover_kind(doc, target)?;
    let action = crate::dom::attribute(doc, button, "popovertargetaction")
        .map(|a| a.to_ascii_lowercase())
        .filter(|a| a == "show" || a == "hide")
        .unwrap_or_else(|| "toggle".to_string());
    Some((target, action))
}
