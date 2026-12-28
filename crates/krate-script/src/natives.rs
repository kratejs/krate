//! The functions the platform layer (the JavaScript prelude) is written on.
//! A node is its id, a number: no handle objects cross the boundary.

use crate::host::{FetchRequest, FetchSink, Level};
use crate::parse::{self, DOCUMENT, FRAGMENT, attr_name, kids};
use crate::{Navigation, Shared, Traverse, hooked};
use atomic_refcell::AtomicRefCell;
use blitz_dom::CopyStyleGetters as _;
use blitz_dom::node::SpecialElementData;
use blitz_dom::node::TextInputData;
use blitz_dom::{
    Attribute, BaseDocument, Namespace, NodeData, NodeId, QualName, ScrollBehavior, local_name, ns,
};
use blitz_traits::events::{
    BlitzFocusEvent, BlitzInputEvent, BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, DomEvent,
    DomEventData, EventDispatchSource, KeyState, MouseEventButton, MouseEventButtons, Point,
    PointerCoords, PointerDetails,
};
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};
use krate_doc::Hooked;
use krate_doc::dom::{image_size, undisplayed};
use krate_doc::observe;
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Function, IntoJs, Object, Value};
use krate_doc::ids::NodeSet;
use std::collections::HashSet;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use style::computed_values::position::T as Position;
use style::properties::ComputedValues;
use stylo_dom::ElementState;

type Doc = BaseDocument;

/// A node id as the number scripts hold: slot and version in one value
/// (exact in a double while the version stays under 2^21).
pub(crate) fn num(id: NodeId) -> f64 {
    id.as_u64() as f64
}

pub(crate) fn nid(value: f64) -> NodeId {
    // A negative number stands for "no node": the null id never resolves.
    NodeId::from_u64(if value < 0.0 { 0 } else { value as u64 })
}

fn out(id: Option<NodeId>) -> f64 {
    id.map(num).unwrap_or(-1.0)
}

/// A node id or a list of them, for the mutation natives.
enum Out {
    Code(f64),
    Ids(Vec<f64>),
}

impl<'js> IntoJs<'js> for Out {
    fn into_js(self, ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        match self {
            Out::Code(c) => c.into_js(ctx),
            Out::Ids(v) => v.into_js(ctx),
        }
    }
}

fn is_element(doc: &Doc, id: NodeId) -> bool {
    doc.get_node(id).is_some_and(|n| n.is_element())
}

/// DOM node type and, for elements, name and namespace index.
fn kind_of(doc: &Doc, id: NodeId) -> (i32, String, i32) {
    let Some(node) = doc.get_node(id) else {
        return (0, String::new(), 0);
    };
    match &node.data {
        NodeData::Document(_) => (9, String::new(), 0),
        NodeData::Text(_) => (3, String::new(), 0),
        NodeData::Comment { .. } => (8, String::new(), 0),
        NodeData::Element(el) | NodeData::AnonymousBlock(el) => {
            let local = &*el.name.local;
            if local == FRAGMENT {
                let name = if node.is_shadow_root() { "#shadow" } else { "" };
                return (11, name.into(), 0);
            }
            if local == DOCUMENT {
                return (9, String::new(), 0);
            }
            let ns = if el.name.ns == ns!(html) {
                1
            } else if el.name.ns == ns!(svg) {
                2
            } else if el.name.ns == ns!(mathml) {
                3
            } else {
                0
            };
            (1, local.to_string(), ns)
        }
    }
}

fn namespace(index: i32) -> Namespace {
    match index {
        1 => ns!(html),
        2 => ns!(svg),
        3 => ns!(mathml),
        4 => ns!(xlink),
        5 => ns!(xml),
        6 => ns!(xmlns),
        _ => ns!(),
    }
}

fn connected(doc: &Doc, id: NodeId) -> bool {
    doc.get_node(id)
        .is_some_and(|n| n.flags.is_in_document() || n.id == doc.root_node().id)
}

fn root_of(doc: &Doc, mut id: NodeId) -> NodeId {
    while let Some(parent) = doc.get_node(id).and_then(|n| n.parent) {
        id = parent;
    }
    id
}

fn contains(doc: &Doc, ancestor: NodeId, mut id: NodeId) -> bool {
    loop {
        if id == ancestor {
            return true;
        }
        match doc.get_node(id).and_then(|n| n.parent) {
            Some(parent) => id = parent,
            None => return false,
        }
    }
}

/// `Node.contains`: a shadow tree is not inside its host.
fn dom_contains(doc: &Doc, ancestor: NodeId, mut id: NodeId) -> bool {
    loop {
        if id == ancestor {
            return true;
        }
        match doc.get_node(id) {
            Some(node) if !node.is_shadow_root() && node.parent.is_some() => {
                id = node.parent.unwrap()
            }
            _ => return false,
        }
    }
}

fn template_contents(doc: &Doc, id: NodeId) -> Option<NodeId> {
    doc.get_node(id)?.element_data()?.template_contents
}

/// The ids in the subtree of `root` that have a live wrapper.
pub(crate) fn live_in(doc: &Doc, live: &NodeSet, root: NodeId, into: &mut Vec<f64>) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if live.contains(&id) {
            into.push(num(id));
        }
        if let Some(node) = doc.get_node(id) {
            stack.extend(node.children.iter().copied());
            stack.extend(node.shadow_root_id());
        }
    }
}

/// Whether anything under `root`, template contents included, has a live
/// wrapper.
fn any_live(doc: &Doc, live: &NodeSet, root: NodeId) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if live.contains(&id) {
            return true;
        }
        if let Some(node) = doc.get_node(id) {
            stack.extend(node.children.iter().copied());
            stack.extend(node.shadow_root_id());
            if let Some(contents) = node.element_data().and_then(|e| e.template_contents) {
                stack.push(contents);
            }
        }
    }
    false
}

/// Frees a detached tree, with the contents of the templates in it.
fn drop_tree(s: &Shared, doc: &mut Doc, root: NodeId) {
    let mut contents = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let Some(node) = doc.get_node(id) {
            stack.extend(node.children.iter().copied());
            stack.extend(node.shadow_root_id());
            if let Some(c) = node.element_data().and_then(|e| e.template_contents) {
                contents.push(c);
            }
        }
    }
    let mut fragments = s.fragments.borrow_mut();
    if doc.get_node(root).is_some() {
        doc.mutate().remove_and_drop_node_with(root, &mut |id| {
            fragments.remove(&id);
        });
    }
    drop(fragments);
    for c in contents {
        drop_tree(s, doc, c);
    }
}

/// A detached root whose last wrapper went away: free its tree unless it is
/// still reachable.
pub(crate) fn drop_if_unreachable(s: &Shared, doc: &mut Doc, id: NodeId) {
    let Some(node) = doc.get_node(id) else {
        return;
    };
    if node.parent.is_some() || node.flags.is_in_document() || id == doc.root_node().id {
        return;
    }
    // The contents of a template live as long as the template does.
    if let NodeData::Element(el) = &node.data {
        if &*el.name.local == FRAGMENT && !s.fragments.borrow().contains(&id) {
            return;
        }
    }
    // An edit that can be undone may bring it back.
    if any_live(doc, &s.live.borrow(), id) || krate_doc::editing::holds(doc, id) {
        return;
    }
    drop_tree(s, doc, id);
}

pub(crate) fn detached_roots(s: &Shared, doc: &Doc) -> usize {
    let mut roots = HashSet::new();
    for &id in s.live.borrow().iter() {
        if doc.get_node(id).is_some() && !connected(doc, id) {
            roots.insert(root_of(doc, id));
        }
    }
    roots.len()
}

/// Detaches `id` from its parent. With no live wrapper under it the subtree
/// is freed; otherwise its live ids are appended to `runs` after a -1.
fn detach(s: &Shared, doc: &mut Doc, id: NodeId, runs: &mut Vec<f64>) {
    doc.mutate().remove_node(id);
    let live = s.live.borrow();
    let at = runs.len();
    runs.push(-1.0);
    live_in(doc, &live, id, runs);
    if runs.len() == at + 1 {
        runs.pop();
        if !any_live(doc, &live, id) && !krate_doc::editing::holds(doc, id) {
            drop(live);
            drop_tree(s, doc, id);
        }
    }
}

fn remove_children(s: &Shared, doc: &mut Doc, parent: NodeId) -> Vec<f64> {
    let children: Vec<NodeId> = doc
        .get_node(parent)
        .map(|n| n.children.to_vec())
        .unwrap_or_default();
    let mut runs = Vec::new();
    // From the last one, so that the others stay where they are.
    for child in children.into_iter().rev() {
        detach(s, doc, child, &mut runs);
    }
    runs
}

fn runs_out(runs: Vec<f64>) -> Out {
    if runs.is_empty() {
        Out::Code(0.0)
    } else {
        Out::Ids(runs)
    }
}

fn can_have_children(doc: &Doc, id: NodeId) -> bool {
    doc.get_node(id)
        .is_some_and(|n| matches!(n.data, NodeData::Element(_) | NodeData::Document(_)))
}

fn insert(s: &Shared, parent: f64, child: f64, reference: f64, blur: bool) -> Out {
    let doc = s.doc();
    let (parent, node) = (nid(parent), nid(child));
    if !can_have_children(doc, parent) || doc.get_node(node).is_none() {
        return Out::Code(-3.0);
    }
    if matches!(
        doc.get_node(node).map(|n| &n.data),
        Some(NodeData::Document(_))
    ) {
        return Out::Code(-3.0);
    }
    if contains(doc, node, parent) {
        return Out::Code(-1.0);
    }
    let mut anchor = (reference >= 0.0).then_some(nid(reference));
    if let Some(a) = anchor {
        if doc.get_node(a).and_then(|n| n.parent) != Some(parent) {
            return Out::Code(-2.0);
        }
        if a == node {
            let siblings = &doc.get_node(parent).unwrap().children;
            let at = siblings.iter().position(|c| *c == node).unwrap_or(0);
            anchor = siblings.get(at + 1).copied();
        }
    }
    // The old parent still receives focusout. A listener can move the
    // reference or the row, so recheck the insertion after dispatch.
    if blur && doc.get_node(node).is_some_and(|n| n.contains_focus()) {
        doc.clear_focus();
        s.dispatcher.borrow().clone().flush(doc);
        return insert(s, num(parent), child, reference, false);
    }
    let old_root = root_of(doc, node);
    let had_parent = doc.get_node(node).is_some_and(|n| n.parent.is_some());
    {
        let mut m = doc.mutate();
        if had_parent {
            m.remove_node(node);
        }
        match anchor {
            Some(a) => m.insert_nodes_before(a, &[node]),
            None => m.append_children(parent, &[node]),
        }
    }
    let new_root = root_of(doc, parent);
    if old_root == new_root {
        return Out::Code(0.0);
    }
    if had_parent && old_root != doc.root_node().id {
        s.candidates.borrow_mut().push(old_root);
    }
    let mut ids = Vec::new();
    live_in(doc, &s.live.borrow(), node, &mut ids);
    if ids.is_empty() {
        Out::Code(0.0)
    } else {
        Out::Ids(ids)
    }
}

fn insert_fragment(s: &Shared, parent: f64, fragment: f64, reference: f64) -> Out {
    let doc = s.doc();
    let (parent, fragment) = (nid(parent), nid(fragment));
    if !can_have_children(doc, parent) {
        return Out::Code(-3.0);
    }
    if contains(doc, fragment, parent) {
        return Out::Code(-1.0);
    }
    let anchor = (reference >= 0.0).then_some(nid(reference));
    if let Some(a) = anchor {
        if doc.get_node(a).and_then(|n| n.parent) != Some(parent) {
            return Out::Code(-2.0);
        }
    }
    let children: Vec<NodeId> = doc
        .get_node(fragment)
        .map(|n| n.children.to_vec())
        .unwrap_or_default();
    if children.is_empty() {
        return Out::Code(0.0);
    }
    {
        let mut m = doc.mutate();
        for &child in &children {
            m.remove_node(child);
        }
        match anchor {
            Some(a) => m.insert_nodes_before(a, &children),
            None => m.append_children(parent, &children),
        }
    }
    let mut ids = Vec::new();
    let live = s.live.borrow();
    for &child in &children {
        live_in(doc, &live, child, &mut ids);
    }
    if ids.is_empty() {
        Out::Code(0.0)
    } else {
        Out::Ids(ids)
    }
}

fn find_attr<'a>(doc: &'a Doc, id: NodeId, name: &str) -> Option<&'a Attribute> {
    doc.get_node(id)?
        .element_data()?
        .attrs()
        .iter()
        .find(|a| attr_name(&a.name) == name)
}

fn text_input(doc: &Doc, id: NodeId) -> Option<&TextInputData> {
    doc.get_node(id)?.element_data()?.text_input_data()
}

/// Whether the element is a control that holds editable text.
fn is_text_control(doc: &Doc, id: NodeId) -> Option<bool> {
    let el = doc.get_node(id)?.element_data()?;
    if el.name.local == local_name!("textarea") {
        return Some(true);
    }
    if el.name.local != local_name!("input") {
        return None;
    }
    let kind = el.attr(local_name!("type")).unwrap_or("text");
    (!matches!(
        kind,
        "checkbox" | "radio" | "hidden" | "file" | "submit" | "image" | "reset" | "button"
    ))
    .then_some(false)
}

fn set_value(s: &Shared, id: NodeId, text: &str) {
    let doc = s.doc();
    if krate_doc::dom::is_date_field(doc, id) {
        doc.set_date_value(id, text);
        return;
    }
    let Some(multiline) = is_text_control(doc, id) else {
        return;
    };
    if text_input(doc, id).is_none() {
        // The engine makes the editor at the first layout of the field;
        // a value set before that needs it now.
        let mut data = TextInputData::new(multiline);
        data.editor.set_text(text);
        if let Some(el) = doc.get_node_mut(id).and_then(|n| n.element_data_mut()) {
            el.special_data = SpecialElementData::TextInput(data);
        }
        return;
    }
    if text_input(doc, id).is_some_and(|d| d.editor.raw_text() == text) {
        return;
    }
    doc.set_text_input_later(id, text);
    s.dispatcher.borrow().flush(doc);
    krate_redraw(s);
}

fn krate_redraw(s: &Shared) {
    s.frame_wanted.set(true);
}

fn set_checked(s: &Shared, id: NodeId, checked: bool) {
    let doc = s.doc();
    let Some(el) = doc.get_node(id).and_then(|n| n.element_data()) else {
        return;
    };
    if el.name.local != local_name!("input") {
        return;
    }
    let kind = el.attr(local_name!("type")).unwrap_or("");
    if kind != "checkbox" && kind != "radio" {
        return;
    }
    if el.checkbox_input_checked().is_none() {
        if let Some(el) = doc.get_node_mut(id).and_then(|n| n.element_data_mut()) {
            el.special_data = SpecialElementData::CheckboxInput(checked);
            el.element_state.set(ElementState::CHECKED, checked);
        }
        return;
    }
    if el.checkbox_input_checked() == Some(checked) {
        return;
    }
    let group = (checked && kind == "radio" && connected(doc, id))
        .then(|| el.attr(local_name!("name")).map(str::to_string))
        .flatten();
    if let Some(name) = group {
        doc.toggle_radio(name, id);
        return;
    }
    doc.snapshot_node_and(id, ElementState::CHECKED, |node| {
        if let Some(el) = node.element_data_mut() {
            el.set_checkbox_input_checked(checked);
        }
        node.mark_ancestors_dirty();
    });
}

/// Writes the element's declaration block back into its `style` attribute,
/// in the engine's serialization.
fn sync_style_attribute(doc: &mut Doc, id: NodeId) {
    let text = {
        let Some(el) = doc.get_node(id).and_then(|n| n.element_data()) else {
            return;
        };
        let Some(block) = &el.style_attribute else {
            return;
        };
        let guard = doc.guard().read();
        let mut text = String::new();
        let _ = block.read_with(&guard).to_css(&mut text);
        text
    };
    if let Some(el) = doc.get_node_mut(id).and_then(|n| n.element_data_mut()) {
        el.attrs
            .set(QualName::new(None, ns!(), local_name!("style")), &text);
    }
}

/// Whether neither the element nor one above it is `display: none`. What is
/// inside one keeps the style and layout it had before.
fn is_displayed(doc: &Doc, id: NodeId) -> bool {
    let mut at = Some(id);
    while let Some(node) = at {
        if !is_element(doc, node) {
            break;
        }
        if undisplayed(doc, node) {
            return false;
        }
        at = doc.get_node(node).and_then(|n| n.parent);
    }
    true
}

fn has_position(doc: &Doc, id: NodeId, position: Position) -> bool {
    doc.with_computed_style(id, |style| style.clone_position() == position)
        .unwrap_or(false)
}

/// Whether a script or a click can focus the element now: focusable by
/// its markup and rendered.
fn can_focus(doc: &Doc, id: NodeId) -> bool {
    if !connected(doc, id) || krate_doc::focusable(doc, id).is_none() {
        return false;
    }
    if !is_displayed(doc, id) {
        return false;
    }
    doc.resolved_style_value(id, "visibility") != "hidden"
}

/// When the focused element can no longer hold the focus (disabled,
/// hidden), the focus goes back to the page, without events, as browsers
/// fix it up before the next frame.
pub(crate) fn focus_fixup(s: &Shared, doc: &mut Doc) {
    let root = doc.try_root_element().map(|n| n.id);
    let Some(id) = doc.get_focussed_node_id().filter(|id| Some(*id) != root) else {
        return;
    };
    if can_focus(doc, id) {
        return;
    }
    doc.clear_focus();
    while doc.pop_pending_event().is_some() {}
    let _ = s;
}

fn px(doc: &Doc, id: NodeId, property: &str) -> f64 {
    doc.resolved_style_value(id, property)
        .trim_end_matches("px")
        .parse()
        .unwrap_or(0.0)
}

/// `scrollIntoView`: scroll containers inside the page as little as
/// needed, then the viewport to the alignment asked for, with the
/// element's scroll margin and the root's scroll padding.
fn scroll_into_view(s: &Shared, id: NodeId, block: &str, inline: &str) {
    let doc = s.doc();
    if !connected(doc, id) {
        return;
    }
    let Some(root) = doc.try_root_element().map(|n| n.id) else {
        return;
    };
    let before = doc.viewport_scroll();
    let (vw, vh) = doc.viewport_client_size();
    let axis = |align: &str,
                start: f64,
                size: f64,
                extent: f64,
                m0: f64,
                m1: f64,
                p0: f64,
                p1: f64|
     -> f64 {
        let lo = start - m0 - p0;
        let hi = start + size + m1 + p1 - extent;
        match align {
            "start" => lo,
            "end" => hi,
            // The centre of the box with its margins in the centre of the
            // scrollport without its padding.
            "center" => (start - m0 + start + size + m1) / 2.0 - (p0 + extent - p1) / 2.0,
            _ => {
                // Nearest: no move when it fits, else the closer edge.
                if lo >= 0.0 && hi <= 0.0 {
                    0.0
                } else if (lo < 0.0 && hi < 0.0) || (lo > 0.0 && hi > 0.0) {
                    if lo.abs() < hi.abs() { lo } else { hi }
                } else {
                    0.0
                }
            }
        }
    };
    let margin = [
        px(doc, id, "scroll-margin-top"),
        px(doc, id, "scroll-margin-bottom"),
        px(doc, id, "scroll-margin-left"),
        px(doc, id, "scroll-margin-right"),
    ];
    // Every scroll container on the way up aligns the element in its own
    // scrollport; a fixed box ends the chain before the viewport.
    let mut fixed = doc.resolved_style_value(id, "position") == "fixed";
    let mut at = doc.get_node(id).and_then(|n| n.parent);
    while let Some(a) = at.filter(|a| *a != root && is_element(doc, *a)) {
        if fixed {
            break;
        }
        let scrolls = |axis: &str| {
            matches!(
                doc.resolved_style_value(a, axis).as_str(),
                "auto" | "scroll" | "hidden"
            )
        };
        if scrolls("overflow-y") || scrolls("overflow-x") {
            if let (Some(node), Some(port), Some(r)) = (
                doc.get_node(a),
                doc.get_client_bounding_rect(a),
                doc.get_client_bounding_rect(id),
            ) {
                let border = node.final_layout().border;
                let (cw, ch) = (node.client_width() as f64, node.client_height() as f64);
                let can_y = node.scroll_height() as f64 > ch + 0.5 && scrolls("overflow-y");
                let can_x = node.scroll_width() as f64 > cw + 0.5 && scrolls("overflow-x");
                let offset = *node.scroll_offset();
                let dy = if can_y {
                    axis(
                        block,
                        r.y - port.y - border.top as f64,
                        r.height,
                        ch,
                        margin[0],
                        margin[1],
                        px(doc, a, "scroll-padding-top"),
                        px(doc, a, "scroll-padding-bottom"),
                    )
                } else {
                    0.0
                };
                let dx = if can_x {
                    axis(
                        inline,
                        r.x - port.x - border.left as f64,
                        r.width,
                        cw,
                        margin[2],
                        margin[3],
                        px(doc, a, "scroll-padding-left"),
                        px(doc, a, "scroll-padding-right"),
                    )
                } else {
                    0.0
                };
                if dx != 0.0 || dy != 0.0 {
                    doc.scroll_to(a, offset.x + dx, offset.y + dy, ScrollBehavior::Instant);
                }
            }
        }
        fixed = doc.resolved_style_value(a, "position") == "fixed";
        at = doc.get_node(a).and_then(|n| n.parent);
    }
    if fixed {
        return;
    }
    let Some(r) = doc.get_client_bounding_rect(id) else {
        return;
    };
    let dy = axis(
        block,
        r.y,
        r.height,
        vh,
        margin[0],
        margin[1],
        px(doc, root, "scroll-padding-top"),
        px(doc, root, "scroll-padding-bottom"),
    );
    let dx = axis(
        inline,
        r.x,
        r.width,
        vw,
        margin[2],
        margin[3],
        px(doc, root, "scroll-padding-left"),
        px(doc, root, "scroll-padding-right"),
    );
    doc.scroll_to(root, before.x + dx, before.y + dy, ScrollBehavior::Instant);
}

/// The padding box before pixel snapping: what `clientWidth` rounds.
fn client_size(n: &blitz_dom::Node) -> (f32, f32) {
    let u = n.unrounded_layout();
    let (across, down) = n.extra_scrollbar_room();
    (
        u.size.width - u.border.left - u.border.right - u.scrollbar_size.width - across,
        u.size.height - u.border.top - u.border.bottom - u.scrollbar_size.height - down,
    )
}

fn is_root_element(doc: &Doc, id: NodeId) -> bool {
    doc.try_root_element().is_some_and(|n| n.id == id)
}

fn modifiers(bits: u32) -> Modifiers {
    let mut mods = Modifiers::empty();
    if bits & 1 != 0 {
        mods |= Modifiers::SHIFT;
    }
    if bits & 2 != 0 {
        mods |= Modifiers::CONTROL;
    }
    if bits & 4 != 0 {
        mods |= Modifiers::ALT;
    }
    if bits & 8 != 0 {
        mods |= Modifiers::META;
    }
    mods
}

fn mods_bits(mods: Modifiers) -> i32 {
    let mut bits = 0;
    if mods.contains(Modifiers::SHIFT) {
        bits |= 1;
    }
    if mods.contains(Modifiers::CONTROL) {
        bits |= 2;
    }
    if mods.contains(Modifiers::ALT) {
        bits |= 4;
    }
    if mods.contains(Modifiers::META) {
        bits |= 8;
    }
    bits
}

/// Event data for an event a script dispatches through the engine.
fn script_event(
    doc: &Doc,
    name: &str,
    x: f32,
    y: f32,
    button: i32,
    text: &str,
) -> Option<DomEventData> {
    use DomEventData as D;
    let pointer = || {
        let scroll = doc.viewport_scroll();
        BlitzPointerEvent {
            id: BlitzPointerId::MOUSE,
            is_primary: true,
            coords: PointerCoords {
                page_x: x + scroll.x as f32,
                page_y: y + scroll.y as f32,
                screen_x: x,
                screen_y: y,
                client_x: x,
                client_y: y,
            },
            button: match button {
                1 => MouseEventButton::Auxiliary,
                2 => MouseEventButton::Secondary,
                _ => MouseEventButton::Main,
            },
            buttons: MouseEventButtons::None,
            mods: Modifiers::empty(),
            details: PointerDetails::default(),
            element: Point::default(),
            active_pointers: Arc::new(AtomicRefCell::new(Vec::new())),
        }
    };
    let key = |state| {
        let parsed = match NamedKey::from_str(text) {
            Ok(named) => Key::Named(named),
            Err(_) => Key::Character(text.to_string()),
        };
        BlitzKeyEvent {
            code: Code::Unidentified,
            key: parsed,
            modifiers: modifiers(0),
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state,
            text: None,
        }
    };
    Some(match name {
        "click" => D::Click(pointer()),
        "dblclick" => D::DoubleClick(pointer()),
        "contextmenu" => D::ContextMenu(pointer()),
        "mousedown" => D::MouseDown(pointer()),
        "mouseup" => D::MouseUp(pointer()),
        "mousemove" => D::MouseMove(pointer()),
        "mouseover" => D::MouseOver(pointer()),
        "mouseout" => D::MouseOut(pointer()),
        "mouseenter" => D::MouseEnter(pointer()),
        "mouseleave" => D::MouseLeave(pointer()),
        "pointerdown" => D::PointerDown(pointer()),
        "pointerup" => D::PointerUp(pointer()),
        "pointermove" => D::PointerMove(pointer()),
        "pointerover" => D::PointerOver(pointer()),
        "pointerout" => D::PointerOut(pointer()),
        "pointerenter" => D::PointerEnter(pointer()),
        "pointerleave" => D::PointerLeave(pointer()),
        "pointercancel" => D::PointerCancel(pointer()),
        "keydown" => D::KeyDown(key(KeyState::Pressed)),
        "keyup" => D::KeyUp(key(KeyState::Released)),
        "keypress" => D::KeyPress(key(KeyState::Pressed)),
        "input" => D::Input(BlitzInputEvent {
            value: text.to_string(),
        }),
        "focus" => D::Focus(BlitzFocusEvent),
        "blur" => D::Blur(BlitzFocusEvent),
        "focusin" => D::FocusIn(BlitzFocusEvent),
        "focusout" => D::FocusOut(BlitzFocusEvent),
        _ => return None,
    })
}

/// The document's hook: one DOM event on its way to its default action.
pub(crate) fn on_event(
    sh: &Rc<Shared>,
    event: &DomEvent,
    doc: &mut Doc,
    prevented: bool,
) -> Hooked {
    use DomEventData as D;
    let name = crate::event_name(&event.data);
    let mut flags = (event.bubbles as i32) | ((event.cancelable as i32) << 1);
    // A listener of the host prevented it: the page does not activate either.
    flags |= (prevented as i32) << 3;
    let (mut kind, mut x, mut y, mut button, mut buttons, mut mods) = (0, 0.0f32, 0.0f32, 0, 0, 0);
    let (mut text, mut code) = (String::new(), String::new());
    let (mut dx, mut dy) = (0.0f64, 0.0f64);
    match &event.data {
        D::PointerMove(e)
        | D::PointerDown(e)
        | D::PointerUp(e)
        | D::PointerCancel(e)
        | D::GotPointerCapture(e)
        | D::LostPointerCapture(e)
        | D::PointerEnter(e)
        | D::PointerLeave(e)
        | D::PointerOver(e)
        | D::PointerOut(e)
        | D::MouseMove(e)
        | D::MouseDown(e)
        | D::MouseUp(e)
        | D::MouseEnter(e)
        | D::MouseLeave(e)
        | D::MouseOver(e)
        | D::MouseOut(e)
        | D::Click(e)
        | D::ContextMenu(e)
        | D::DoubleClick(e) => {
            kind = 1;
            x = e.client_x();
            y = e.client_y();
            button = e.button as i32;
            buttons = e.buttons.bits() as i32;
            mods = mods_bits(e.mods);
        }
        D::Wheel(e) => {
            kind = 5;
            x = e.client_x();
            y = e.client_y();
            let (ex, ey) = e.delta.to_pixels(20.0);
            // The engine's delta says how the content moves.
            dx = -ex;
            dy = -ey;
            mods = mods_bits(e.mods);
        }
        D::KeyDown(e) | D::KeyUp(e) | D::KeyPress(e) => {
            kind = 2;
            mods = mods_bits(e.modifiers);
            text = match &e.key {
                Key::Character(c) => c.to_string(),
                Key::Named(named) => named.to_string(),
            };
            code = e.code.to_string();
            if e.is_auto_repeating {
                flags |= 4;
            }
        }
        D::Input(e) => {
            kind = 3;
            text = e.value.clone();
        }
        D::Focus(_) | D::Blur(_) | D::FocusIn(_) | D::FocusOut(_) => {
            kind = 4;
            // A focus event has no movement; it says its other node here.
            dx = krate_doc::related_target().map_or(0.0, num);
        }
        D::TouchStart(e) | D::TouchMove(e) | D::TouchEnd(e) | D::TouchCancel(e) => {
            kind = 6;
            x = e.client_x();
            y = e.client_y();
            mods = mods_bits(e.mods);
        }
        // The input method's own events have no DOM counterpart here.
        D::Ime(_) => return Hooked::default(),
        _ => {}
    }
    let target = num(event.target);
    let top = (sh.depth.get() == 0) as i32;
    let s = sh.clone();
    let bits = sh
        .enter(doc, |ctx| {
            let Some(f) = s.entry(ctx, |e| &e.ev) else {
                return 0;
            };
            let mut args = rquickjs::function::Args::new(ctx.clone(), 14);
            let pushed = (|| -> rquickjs::Result<()> {
                args.push_arg(target)?;
                args.push_arg(name)?;
                args.push_arg(kind)?;
                args.push_arg(flags)?;
                args.push_arg(x as f64)?;
                args.push_arg(y as f64)?;
                args.push_arg(button)?;
                args.push_arg(buttons)?;
                args.push_arg(mods)?;
                args.push_arg(text.as_str())?;
                args.push_arg(code.as_str())?;
                args.push_arg(dx)?;
                args.push_arg(dy)?;
                args.push_arg(top)?;
                Ok(())
            })();
            if pushed.is_err() {
                return 0;
            }
            match f.call_arg::<i32>(args) {
                Ok(bits) => bits,
                Err(e) => {
                    let (message, stack) = crate::caught(ctx, e);
                    s.log(Level::Error, format!("Uncaught {message}"), stack);
                    0
                }
            }
        })
        .unwrap_or(0);
    hooked(bits)
}

#[allow(unsafe_code)]
pub(crate) fn bytes_of(value: &Value<'_>) -> Option<Vec<u8>> {
    if let Some(s) = value.as_string() {
        return s.to_string().ok().map(String::into_bytes);
    }
    let obj = value.as_object()?;
    // SAFETY: the bytes are copied before any script can run again.
    unsafe {
        if let Some(a) = obj.as_typed_array::<u8>() {
            return a.as_bytes().map(<[u8]>::to_vec);
        }
        obj.as_array_buffer()
            .and_then(|b| b.as_bytes().map(<[u8]>::to_vec))
    }
}

fn url_parts(u: &url::Url) -> Vec<String> {
    use url::quirks as q;
    vec![
        q::href(u).to_string(),
        q::protocol(u).to_string(),
        q::username(u).to_string(),
        q::password(u).to_string(),
        q::host(u).to_string(),
        q::hostname(u).to_string(),
        q::port(u).to_string(),
        q::pathname(u).to_string(),
        q::search(u).to_string(),
        q::hash(u).to_string(),
        q::origin(u),
    ]
}

pub(crate) fn install<'js>(ctx: &Ctx<'js>, sh: &Rc<Shared>) -> rquickjs::Result<Object<'js>> {
    let o = Object::new(ctx.clone())?;
    macro_rules! def {
        ($name:literal, |$s:ident $(, $a:ident : $t:ty)*| -> $r:ty $body:block) => {{
            let $s = sh.clone();
            o.set($name, Function::new(ctx.clone(), move |$($a: $t),*| -> $r { $body })?)?;
        }};
        ($name:literal, |$s:ident $(, $a:ident : $t:ty)*| $body:expr) => {{
            let $s = sh.clone();
            o.set($name, Function::new(ctx.clone(), move |$($a: $t),*| $body)?)?;
        }};
    }

    // Wrappers.
    {
        let s = sh.clone();
        o.set(
            "track",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, id: f64| -> rquickjs::Result<Array<'js>> {
                    let doc = s.doc();
                    let (kind, name, ns) = kind_of(doc, nid(id));
                    s.live.borrow_mut().insert(nid(id));
                    let a = Array::new(ctx)?;
                    a.set(0, kind)?;
                    a.set(1, name)?;
                    a.set(2, ns)?;
                    a.set(3, connected(doc, nid(id)) as i32)?;
                    Ok(a)
                },
            )?,
        )?;
    }
    {
        let s = sh.clone();
        o.set(
            "kind",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, id: f64| -> rquickjs::Result<Array<'js>> {
                    let (kind, name, ns) = kind_of(s.doc(), nid(id));
                    let a = Array::new(ctx)?;
                    a.set(0, kind)?;
                    a.set(1, name)?;
                    a.set(2, ns)?;
                    Ok(a)
                },
            )?,
        )?;
    }
    def!("untrack", |s, id: f64| {
        let id = nid(id);
        s.live.borrow_mut().remove(&id);
        // Called from a finalizer: the document may not be in scope.
        if s.doc.get().is_null() {
            s.candidates.borrow_mut().push(id);
            return;
        }
        let doc = s.doc();
        if doc.get_node(id).is_some() && !connected(doc, id) {
            let root = root_of(doc, id);
            s.candidates.borrow_mut().push(root);
        }
    });
    def!("docId", |s| num(s.doc().root_node().id));
    def!("hasInline", |s| {
        let doc = s.doc();
        let mut stack = vec![doc.root_node().id];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            if let Some(el) = node.element_data() {
                if el.attrs().iter().any(|a| a.name.local.starts_with("on")) {
                    return 1;
                }
            }
            stack.extend(node.children.iter().copied());
        }
        0
    });

    // The tree.
    def!("parent", |s, id: f64| out(s
        .doc()
        .get_node(nid(id))
        .filter(|n| !n.is_shadow_root())
        .and_then(|n| n.parent)));
    def!("first", |s, id: f64| out(kids(s.doc(), nid(id))
        .first()
        .copied()));
    def!("last", |s, id: f64| out(kids(s.doc(), nid(id))
        .last()
        .copied()));
    def!("next", |s, id: f64| {
        let doc = s.doc();
        let id = nid(id);
        let Some(parent) = doc.get_node(id).and_then(|n| n.parent) else {
            return -1.0;
        };
        let siblings = kids(doc, parent);
        let at = siblings.iter().position(|c| *c == id);
        out(at.and_then(|i| siblings.get(i + 1).copied()))
    });
    def!("prev", |s, id: f64| {
        let doc = s.doc();
        let id = nid(id);
        let Some(parent) = doc.get_node(id).and_then(|n| n.parent) else {
            return -1.0;
        };
        let siblings = kids(doc, parent);
        let at = siblings.iter().position(|c| *c == id);
        out(at.filter(|i| *i > 0).map(|i| siblings[i - 1]))
    });
    def!("nextEl", |s, id: f64| {
        let doc = s.doc();
        let id = nid(id);
        let Some(parent) = doc.get_node(id).and_then(|n| n.parent) else {
            return -1.0;
        };
        let siblings = kids(doc, parent);
        let at = siblings
            .iter()
            .position(|c| *c == id)
            .unwrap_or(siblings.len());
        out(siblings
            .iter()
            .skip(at + 1)
            .copied()
            .find(|c| is_element(doc, *c)))
    });
    def!("prevEl", |s, id: f64| {
        let doc = s.doc();
        let id = nid(id);
        let Some(parent) = doc.get_node(id).and_then(|n| n.parent) else {
            return -1.0;
        };
        let siblings = kids(doc, parent);
        let at = siblings.iter().position(|c| *c == id).unwrap_or(0);
        out(siblings[..at]
            .iter()
            .rev()
            .copied()
            .find(|c| is_element(doc, *c)))
    });
    def!("firstEl", |s, id: f64| {
        let doc = s.doc();
        out(kids(doc, nid(id))
            .iter()
            .copied()
            .find(|c| is_element(doc, *c)))
    });
    def!("lastEl", |s, id: f64| {
        let doc = s.doc();
        out(kids(doc, nid(id))
            .iter()
            .rev()
            .copied()
            .find(|c| is_element(doc, *c)))
    });
    def!("kids", |s, id: f64| -> Vec<f64> {
        kids(s.doc(), nid(id)).iter().map(|c| num(*c)).collect()
    });
    def!("elKids", |s, id: f64| -> Vec<f64> {
        let doc = s.doc();
        kids(doc, nid(id))
            .iter()
            .filter(|c| is_element(doc, **c))
            .map(|c| num(*c))
            .collect()
    });
    // UTF-8 as text, how much of it was read, and whether all was valid. Of a
    // stream, a sequence that the end cuts off is left for the next part.
    o.set(
        "utf8Decode",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             bytes: rquickjs::TypedArray<'js, u8>,
             stream: bool|
             -> rquickjs::Result<Array<'js>> {
                // SAFETY: no script runs until the text is made, so that nothing
                // writes to the bytes or detaches them.
                #[allow(unsafe_code)]
                let bytes = unsafe { bytes.as_bytes() }.unwrap_or_default();
                let (mut text, mut used, mut valid) = (String::new(), bytes.len(), true);
                for chunk in bytes.utf8_chunks() {
                    text.push_str(chunk.valid());
                    let broken = chunk.invalid();
                    let cut = std::str::from_utf8(broken)
                        .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none());
                    if stream && cut {
                        used -= broken.len();
                    } else if !broken.is_empty() {
                        text.push(char::REPLACEMENT_CHARACTER);
                        valid = false;
                    }
                }
                let found = Array::new(ctx)?;
                found.set(0, text)?;
                found.set(1, used as f64)?;
                found.set(2, valid)?;
                Ok(found)
            },
        )?,
    )?;
    o.set(
        "utf8Encode",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, text: String| {
            rquickjs::TypedArray::<u8>::new(ctx, text.into_bytes())
        })?,
    )?;
    def!("kid", |s, id: f64, i: f64| -> f64 {
        let doc = s.doc();
        let found = (i >= 0.0).then(|| kids(doc, nid(id)).get(i as usize).copied());
        found.flatten().map_or(-1.0, num)
    });
    def!("kidCount", |s, id: f64| -> f64 {
        kids(s.doc(), nid(id)).len() as f64
    });
    def!("elKid", |s, id: f64, i: f64| -> f64 {
        let doc = s.doc();
        let mut all = kids(doc, nid(id)).iter().filter(|c| is_element(doc, **c));
        let found = (i >= 0.0).then(|| all.nth(i as usize).copied());
        found.flatten().map_or(-1.0, num)
    });
    def!("elKidCount", |s, id: f64| -> f64 {
        let doc = s.doc();
        let all = kids(doc, nid(id)).iter();
        all.filter(|c| is_element(doc, **c)).count() as f64
    });
    def!("connected", |s, id: f64| connected(s.doc(), nid(id)) as i32);
    def!(
        "contains",
        |s, a: f64, b: f64| dom_contains(s.doc(), nid(a), nid(b)) as i32
    );
    def!("compare", |s, a: f64, b: f64| {
        let doc = s.doc();
        let (a, b) = (nid(a), nid(b));
        if a == b {
            return 0;
        }
        let chain = |mut id: NodeId| {
            let mut c = vec![id];
            while let Some(p) = doc.get_node(id).and_then(|n| n.parent) {
                c.push(p);
                id = p;
            }
            c.reverse();
            c
        };
        let (ca, cb) = (chain(a), chain(b));
        if ca[0] != cb[0] {
            // Disconnected, with a consistent order.
            return 1 | 32 | if a < b { 4 } else { 2 };
        }
        let common = ca.iter().zip(&cb).take_while(|(x, y)| x == y).count();
        if common == ca.len() {
            return 16 | 4;
        }
        if common == cb.len() {
            return 8 | 2;
        }
        let siblings = &doc.get_node(ca[common - 1]).unwrap().children;
        let ia = siblings.iter().position(|c| *c == ca[common]);
        let ib = siblings.iter().position(|c| *c == cb[common]);
        if ia < ib { 4 } else { 2 }
    });

    // Creation.
    def!("createElement", |s, ns: i32, name: String| {
        let name = QualName::new(None, namespace(ns), name.as_str().into());
        num(s.doc().mutate().create_element(name, Vec::new()))
    });
    def!("createText", |s, text: String| num(s
        .doc()
        .mutate()
        .create_text_node(&text)));
    def!("createComment", |s, text: String| num(s
        .doc()
        .mutate()
        .create_comment_node(&text)));
    // Shadow trees and custom elements.
    def!("showPicker", |s, id: f64| {
        s.flush();
        s.redraw();
        s.doc().ask_date_picker(nid(id));
    });
    // A negative root is the document.
    def!("adoptStyles", |s, root: f64, css: String| {
        s.redraw();
        let root = (root >= 0.0).then(|| nid(root));
        s.doc().set_adopted_styles(root, &css);
    });
    def!("attachShadow", |s, host: f64, open: i32| {
        let doc = s.doc();
        if let Some(root) = doc.take_declarative_root(nid(host), open != 0) {
            return num(root);
        }
        let root = parse::holder(&mut doc.mutate(), FRAGMENT);
        if doc.attach_shadow(nid(host), root, open != 0) {
            num(root)
        } else {
            doc.mutate().remove_and_drop_node(root);
            -1.0
        }
    });
    def!("shadows", |s| s.doc().shadow_root_count() as i32);
    def!("shadowRoot", |s, host: f64| out(s
        .doc()
        .get_node(nid(host))
        .and_then(|n| n.shadow_root_id())));
    def!("shadowHost", |s, root: f64| out(s
        .doc()
        .get_node(nid(root))
        .filter(|n| n.is_shadow_root())
        .and_then(|n| n.parent)));
    def!("shadowOpen", |s, root: f64| {
        let doc = s.doc();
        let host = doc.get_node(nid(root)).and_then(|n| n.parent);
        host.and_then(|h| doc.shadow_root_of(h))
            .is_some_and(|(_, open)| open) as i32
    });
    def!("assignedSlot", |s, id: f64| out(s.doc().assigned_slot(nid(id))));
    def!("assigned", |s, slot: f64| -> Vec<f64> {
        s.doc().assigned_nodes(nid(slot)).into_iter().map(num).collect()
    });
    def!("customs", |s, id: f64| -> Vec<f64> {
        let doc = s.doc();
        let mut found = Vec::new();
        let mut stack = vec![nid(id)];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            if node
                .element_data()
                .is_some_and(|e| e.name.ns == ns!(html) && e.name.local.contains('-'))
                && &*node.element_data().unwrap().name.local != FRAGMENT
                && &*node.element_data().unwrap().name.local != DOCUMENT
            {
                found.push(num(id));
            }
            stack.extend(node.children.iter().rev().copied());
            stack.extend(node.shadow_root_id());
        }
        found
    });
    def!("setDefined", |s, id: f64| {
        let doc = s.doc();
        doc.snapshot_node_and(nid(id), ElementState::DEFINED, |node| {
            if let Some(element) = node.element_data_mut() {
                element.element_state.insert(ElementState::DEFINED);
            }
            node.mark_ancestors_dirty();
        });
    });
    def!("createFragment", |s| {
        let id = parse::holder(&mut s.doc().mutate(), FRAGMENT);
        s.fragments.borrow_mut().insert(id);
        num(id)
    });
    def!("content", |s, id: f64| num(s
        .doc()
        .mutate()
        .template_contents(nid(id))));
    def!("clone", |s, id: f64, deep: i32| {
        let doc = s.doc();
        let id = nid(id);
        let Some(node) = doc.get_node(id) else {
            return -1.0;
        };
        let is_fragment =
            matches!(&node.data, NodeData::Element(el) if el.name.local.starts_with('#'));
        let new = if deep != 0 {
            let new = doc.deep_clone_node(id);
            clone_contents(doc, id, new);
            new
        } else {
            let mut data = node.data.clone();
            if let NodeData::Element(el) = &mut data {
                el.template_contents = None;
                if let Some(arc) = el.style_attribute.as_mut() {
                    let guard = doc.guard().read();
                    let block = arc.read_with(&guard).clone();
                    *arc = style::servo_arc::Arc::new(doc.guard().wrap(block));
                }
            }
            doc.create_node(data)
        };
        if is_fragment {
            s.fragments.borrow_mut().insert(new);
        }
        num(new)
    });

    // Mutation.
    def!(
        "insert",
        |s, parent: f64, node: f64, reference: f64, blur: i32| {
            insert(&s, parent, node, reference, blur != 0)
        }
    );
    def!("insertFrag", |s, parent: f64, node: f64, reference: f64| {
        insert_fragment(&s, parent, node, reference)
    });
    def!("remove", |s, id: f64| {
        let doc = s.doc();
        let id = nid(id);
        if doc.get_node(id).is_none_or(|n| n.parent.is_none()) {
            return Out::Code(0.0);
        }
        let mut runs = Vec::new();
        detach(&s, doc, id, &mut runs);
        runs_out(runs)
    });
    def!("removeKids", |s, id: f64| runs_out(remove_children(
        &s,
        s.doc(),
        nid(id)
    )));
    def!("setText", |s, id: f64, text: String| {
        let doc = s.doc();
        let id = nid(id);
        if !can_have_children(doc, id) {
            return Out::Code(0.0);
        }
        doc.places_empty(id);
        // One text child is the common case: no node is made.
        if let [only] = *kids(doc, id) {
            if doc.get_node(only).is_some_and(|n| n.is_text_node()) && !text.is_empty() {
                doc.mutate().set_node_text(only, &text);
                return Out::Code(0.0);
            }
        }
        let runs = remove_children(&s, doc, id);
        if !text.is_empty() {
            let mut m = doc.mutate();
            let new = m.create_text_node(&text);
            m.append_children(id, &[new]);
        }
        runs_out(runs)
    });
    def!("setInner", |s, id: f64, html: String| {
        let doc = s.doc();
        let id = nid(id);
        let target = match doc.get_node(id).and_then(|n| n.element_data()) {
            Some(el) if el.name.local == local_name!("template") => {
                doc.mutate().template_contents(id)
            }
            Some(_) => id,
            None => return Out::Code(0.0),
        };
        let runs = remove_children(&s, doc, target);
        if !html.is_empty() {
            let context = doc
                .get_node(id)
                .filter(|n| n.is_shadow_root())
                .and_then(|n| n.parent);
            let fragment = parse::fragment(doc, Some(context.unwrap_or(id)), &html);
            let mut m = doc.mutate();
            m.reparent_children(fragment, target);
            m.remove_and_drop_node(fragment);
        }
        runs_out(runs)
    });
    def!("parse", |s, context: f64, html: String| {
        let id = parse::fragment(s.doc(), (context >= 0.0).then_some(nid(context)), &html);
        s.fragments.borrow_mut().insert(id);
        num(id)
    });
    def!("parseDoc", |s, html: String| {
        let id = parse::document(s.doc(), &html);
        s.fragments.borrow_mut().insert(id);
        num(id)
    });
    def!("inner", |s, id: f64| {
        let mut text = String::new();
        parse::inner_html(s.doc(), nid(id), &mut text);
        text
    });
    def!("outer", |s, id: f64| {
        let mut text = String::new();
        parse::outer_html(s.doc(), nid(id), &mut text);
        text
    });

    // Character data.
    def!("data", |s, id: f64| -> String {
        match s.doc().get_node(nid(id)).map(|n| &n.data) {
            Some(NodeData::Text(t)) => t.content.clone(),
            Some(NodeData::Comment { contents }) => contents.clone(),
            _ => String::new(),
        }
    });
    def!("setData", |s, id: f64, text: String| s
        .doc()
        .mutate()
        .set_node_text(nid(id), &text));
    def!("text", |s, id: f64| -> String {
        let doc = s.doc();
        let mut text = String::new();
        let mut stack: Vec<NodeId> = kids(doc, nid(id)).iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            match doc.get_node(id).map(|n| &n.data) {
                Some(NodeData::Text(t)) => text.push_str(&t.content),
                Some(NodeData::Element(_)) => stack.extend(kids(doc, id).iter().rev().copied()),
                _ => {}
            }
        }
        text
    });

    // Attributes.
    def!("attr", |s, id: f64, name: String| -> Option<String> {
        find_attr(s.doc(), nid(id), &name).map(|a| a.value.clone())
    });
    def!("setAttr", |s, id: f64, name: String, value: String| {
        let doc = s.doc();
        let id = nid(id);
        if !is_element(doc, id) {
            return;
        }
        let name = match find_attr(doc, id, &name) {
            Some(a) => a.name.clone(),
            None => QualName::new(None, ns!(), name.as_str().into()),
        };
        doc.mutate().set_attribute(id, name, &value);
    });
    def!("setAttrNS", |s,
                       id: f64,
                       namespace: String,
                       name: String,
                       value: String| {
        let doc = s.doc();
        let id = nid(id);
        if !is_element(doc, id) {
            return;
        }
        let qual = match find_attr(doc, id, &name) {
            Some(a) => a.name.clone(),
            None => match name.split_once(':') {
                Some((prefix, local)) if !namespace.is_empty() => QualName::new(
                    Some(prefix.into()),
                    Namespace::from(namespace.as_str()),
                    local.into(),
                ),
                _ => QualName::new(None, ns!(), name.as_str().into()),
            },
        };
        doc.mutate().set_attribute(id, qual, &value);
    });
    def!("delAttr", |s, id: f64, name: String| {
        let doc = s.doc();
        let id = nid(id);
        if let Some(name) = find_attr(doc, id, &name).map(|a| a.name.clone()) {
            doc.mutate().clear_attribute(id, name);
        }
    });
    def!("attrs", |s, id: f64| -> Vec<String> {
        s.doc()
            .get_node(nid(id))
            .and_then(|n| n.element_data())
            .map(|el| {
                el.attrs()
                    .iter()
                    .flat_map(|a| [attr_name(&a.name).into_owned(), a.value.clone()])
                    .collect()
            })
            .unwrap_or_default()
    });

    // Selectors, matched by the style engine.
    def!("q", |s, scope: f64, selector: String| {
        match s.doc().query_selector_in(nid(scope), &selector) {
            Ok(found) => out(found),
            Err(_) => -2.0,
        }
    });
    def!("qa", |s,
                scope: f64,
                selector: String|
     -> Option<Vec<f64>> {
        s.doc()
            .query_selector_all_in(nid(scope), &selector)
            .ok()
            .map(|found| found.iter().map(|id| num(*id)).collect())
    });
    def!("matches", |s, id: f64, selector: String| {
        let doc = s.doc();
        if !is_element(doc, nid(id)) {
            return 0;
        }
        match doc.matches_selector(nid(id), &selector) {
            Ok(m) => m as i32,
            Err(_) => -2,
        }
    });
    def!("closest", |s, id: f64, selector: String| {
        let doc = s.doc();
        if !is_element(doc, nid(id)) {
            return -1.0;
        }
        match doc.closest(nid(id), &selector) {
            Ok(found) => out(found),
            Err(_) => -2.0,
        }
    });
    def!("byId", |s, id: String| out(s.doc().get_element_by_id(&id)));

    // Form controls.
    def!("value", |s, id: f64| -> Option<String> {
        let doc = s.doc();
        let typed = text_input(doc, nid(id)).map(|d| d.editor.raw_text().to_string());
        typed.or_else(|| doc.date_value(nid(id)).map(str::to_string))
    });
    def!("setValue", |s, id: f64, text: String| {
        s.redraw();
        set_value(&s, nid(id), &text)
    });
    def!("checked", |s, id: f64| -> Option<i32> {
        s.doc()
            .get_node(nid(id))?
            .element_data()?
            .checkbox_input_checked()
            .map(|c| c as i32)
    });
    def!("capture", |s, id: f64, pointer: f64, on: i32| {
        krate_doc::dom::capture_pointer(s.doc(), nid(id), pointer as u32, on != 0)
    });
    def!("captured", |s, id: f64, pointer: f64| -> i32 {
        krate_doc::dom::has_pointer_capture(s.doc(), nid(id), pointer as u32) as i32
    });
    def!("setChecked", |s, id: f64, checked: i32| {
        s.redraw();
        set_checked(&s, nid(id), checked != 0)
    });
    def!("setIndeterminate", |s, id: f64, on: i32| {
        s.redraw();
        krate_doc::dom::set_indeterminate(s.doc(), nid(id), on != 0)
    });
    def!("selected", |s, id: f64| -> Option<i32> {
        krate_doc::select::option_state(s.doc(), nid(id)).map(|c| c as i32)
    });
    def!("setSelected", |s, id: f64, on: i32| {
        s.redraw();
        krate_doc::select::set_option_selected(s.doc(), nid(id), on != 0)
    });

    // Focus.
    def!("focus", |s, id: f64| {
        s.flush();
        let doc = s.doc();
        let id = nid(id);
        if !can_focus(doc, id) {
            return 0;
        }
        if doc.get_focussed_node_id() == Some(id) {
            return 1;
        }
        doc.set_focus_to(id);
        s.dispatcher.borrow().clone().flush(doc);
        if krate_doc::editing::edit_attribute(doc, id) == Some(true) {
            s.edit(|ed| ed.caret_into(id));
        }
        1
    });
    def!("focusable", |s, id: f64| {
        s.flush();
        can_focus(s.doc(), nid(id)) as i32
    });
    // Gives the focus back to a node that a move took it from, silently.
    def!("refocus", |s, id: f64| {
        let doc = s.doc();
        if doc.set_focus_to(nid(id)) {
            while doc.pop_pending_event().is_some() {}
        }
    });
    def!("blur", |s| {
        let doc = s.doc();
        doc.clear_focus();
        s.dispatcher.borrow().clone().flush(doc);
    });
    def!("active", |s| {
        let doc = s.doc();
        let root = doc.try_root_element().map(|n| n.id);
        out(doc.get_focussed_node_id().filter(|id| Some(*id) != root))
    });

    // Events a script sends through the engine's dispatcher.
    def!(
        "hostListeners",
        |s| (!s.dispatcher.borrow().listeners_empty()) as i32
    );
    def!("dispatch", |s,
                      id: f64,
                      name: String,
                      flags: i32,
                      x: f64,
                      y: f64,
                      button: f64,
                      text: String| {
        let doc = s.doc();
        let Some(data) = script_event(doc, &name, x as f32, y as f32, button as i32, &text) else {
            return;
        };
        let mut event = DomEvent::new(nid(id), data, EventDispatchSource::Script);
        event.bubbles = flags & 1 != 0;
        event.cancelable = flags & 2 != 0;
        let dispatcher = s.dispatcher.borrow().clone();
        dispatcher.dispatch_event(doc, event);
    });
    // An event a script made up, for the host's listeners alone: it has no
    // default action.
    def!("notify", |s,
                    id: f64,
                    name: String,
                    flags: i32,
                    x: f64,
                    y: f64,
                    button: f64,
                    text: String|
     -> i32 {
        let doc = s.doc();
        // The engine's documents have no such event, the host's listeners do.
        if name == "change" {
            let dispatcher = s.dispatcher.borrow().clone();
            dispatcher.synthetic(doc, nid(id), &name, flags & 1 != 0, flags & 2 != 0, 0);
            return 0;
        }
        let Some(data) = script_event(doc, &name, x as f32, y as f32, button as i32, &text) else {
            return 0;
        };
        let mut event = DomEvent::new(nid(id), data, EventDispatchSource::Script);
        event.bubbles = flags & 1 != 0;
        event.cancelable = flags & 2 != 0;
        let dispatcher = s.dispatcher.borrow().clone();
        dispatcher.notify(doc, &event) as i32
    });
    def!("drain", |s, ctx: Ctx<'js>| {
        if s.depth.get() == 1 {
            s.checkpoint(&ctx);
        }
    });

    // Layout. A read flushes style and layout first, as in a browser.
    def!("rect", |s, id: f64| -> Vec<f64> {
        s.flush();
        let (doc, id) = (s.doc(), nid(id));
        match doc.get_transformed_bounding_rect(id) {
            Some(r) if is_displayed(doc, id) => vec![r.x, r.y, r.width, r.height],
            _ => vec![0.0; 4],
        }
    });
    def!("svgTextMetrics", |s, id: f64| -> Vec<f64> {
        s.flush();
        krate_doc::dom::svg_text_metrics(s.doc(), nid(id))
    });
    def!("offsets", |s, id: f64| -> Vec<f64> {
        s.flush();
        let doc = s.doc();
        let id = nid(id);
        if !connected(doc, id) || !is_displayed(doc, id) {
            return vec![0.0, 0.0, 0.0, 0.0, -1.0];
        }
        // The offset parent: the nearest positioned ancestor, else the body.
        let mut parent = doc.get_node(id).and_then(|n| n.parent);
        let mut offset_parent: Option<NodeId> = None;
        let body = doc.find_body_node().map(|n| n.id);
        if Some(id) != body && !is_root_element(doc, id) && !has_position(doc, id, Position::Fixed)
        {
            // What is not positioned stops at a table or a cell too.
            let in_tables = has_position(doc, id, Position::Static);
            while let Some(p) = parent {
                if !is_element(doc, p) {
                    break;
                }
                let table = doc.get_node(p).and_then(|n| n.element_data());
                let table = table.is_some_and(|e| matches!(&*e.name.local, "td" | "th" | "table"));
                if Some(p) == body || (in_tables && table) || !has_position(doc, p, Position::Static) {
                    offset_parent = Some(p);
                    break;
                }
                parent = doc.get_node(p).and_then(|n| n.parent);
            }
        }
        let r = doc.get_client_bounding_rect(id);
        let (mut x, mut y, w, h) = r.map(|r| (r.x, r.y, r.width, r.height)).unwrap_or_default();
        if let Some(op) = offset_parent {
            if let Some(p) = doc.get_client_bounding_rect(op) {
                let (left, top) = doc
                    .get_node(op)
                    .map(|n| (n.final_layout().border.left, n.final_layout().border.top))
                    .unwrap_or((0.0, 0.0));
                x -= p.x + left as f64;
                y -= p.y + top as f64;
            }
        } else {
            let scroll = doc.viewport_scroll();
            x += scroll.x;
            y += scroll.y;
        }
        vec![
            x.round(),
            y.round(),
            w.round(),
            h.round(),
            out(offset_parent),
        ]
    });
    def!("client", |s, id: f64| -> Vec<f64> {
        s.flush();
        let doc = s.doc();
        let id = nid(id);
        if is_root_element(doc, id) {
            let (w, h) = doc.viewport_client_size();
            return vec![0.0, 0.0, w.round(), h.round()];
        }
        match doc.get_node(id) {
            Some(n) => {
                let (w, h) = client_size(n);
                let border = n.final_layout().border;
                vec![
                    border.left.round() as f64,
                    border.top.round() as f64,
                    w.round() as f64,
                    h.round() as f64,
                ]
            }
            None => vec![0.0; 4],
        }
    });
    def!("boxes", |s, id: f64| -> Vec<f64> {
        s.flush();
        observe::sizes(s.doc(), nid(id)).to_vec()
    });
    // The targets of an observer as the next two take them.
    def!("targets", |_s, ctx: Ctx<'js>, ids: Vec<f64>| -> rquickjs::Result<rquickjs::TypedArray<'js, f64>> {
        rquickjs::TypedArray::new(ctx, ids)
    });
    // Which targets of an observer changed, by their places in the list;
    // nothing when none did. `known` is what the observer was told last.
    // `crossed` says nine numbers of each, see `krate_doc::observe::crossed`.
    def!("resized", |s,
                     targets: rquickjs::TypedArray<'js, f64>,
                     known: rquickjs::TypedArray<'js, f64>|
     -> Option<Vec<f64>> {
        s.flush();
        // SAFETY: no script runs from here on, so that nothing writes to them.
        #[allow(unsafe_code)]
        let (targets, known) = unsafe { (targets.as_slice(), known.as_slice()) };
        let ids = targets.iter().map(|id| nid(*id));
        Some(observe::resized(s.doc(), ids, known)).filter(|found| !found.is_empty())
    });
    def!("crossed", |s,
                     targets: rquickjs::TypedArray<'js, f64>,
                     known: rquickjs::TypedArray<'js, i32>,
                     within: Option<f64>,
                     root: Vec<f64>,
                     thresholds: Vec<f64>|
     -> Option<Vec<f64>> {
        s.flush();
        let root = <[f64; 4]>::try_from(root).ok()?;
        // SAFETY: no script runs from here on, so that nothing writes to them.
        #[allow(unsafe_code)]
        let (targets, known) = unsafe { (targets.as_slice(), known.as_slice()) };
        let ids = targets.iter().map(|id| nid(*id));
        let found = observe::crossed(s.doc(), ids, known, within.map(nid), root, &thresholds);
        Some(found).filter(|found| !found.is_empty())
    });
    def!("scroll", |s, id: f64| -> Vec<f64> {
        s.flush();
        let doc = s.doc();
        let id = nid(id);
        let Some(n) = doc.get_node(id) else {
            return vec![0.0; 4];
        };
        if is_root_element(doc, id) {
            let scroll = doc.viewport_scroll();
            let (w, h) = doc.viewport_client_size();
            let (w, h) = (w.round() as f32, h.round() as f32);
            return vec![
                scroll.x,
                scroll.y,
                (n.scroll_width().round() as f64).max(w as f64),
                (n.scroll_height().round() as f64).max(h as f64),
            ];
        }
        // Without overflow the extent is the padding box, which browsers
        // round from its unsnapped size.
        let (w, h) = client_size(n);
        let extent = |scroll: f32, snapped: f32, exact: f32| {
            if scroll <= snapped + 1.0 {
                exact.round() as f64
            } else {
                scroll.round() as f64
            }
        };
        vec![
            n.scroll_offset().x,
            n.scroll_offset().y,
            extent(n.scroll_width(), n.client_width(), w),
            extent(n.scroll_height(), n.client_height(), h),
        ]
    });
    def!("setScroll", |s, id: f64, x: f64, y: f64| {
        s.flush();
        s.doc().scroll_to(nid(id), x, y, ScrollBehavior::Instant);
        s.frame_wanted.set(true);
    });
    def!("scrollTo", |s, x: f64, y: f64| {
        s.flush();
        let doc = s.doc();
        if let Some(root) = doc.try_root_element().map(|n| n.id) {
            doc.scroll_to(root, x, y, ScrollBehavior::Instant);
        }
        s.frame_wanted.set(true);
    });
    def!("intoView", |s, id: f64, block: String, inline: String| {
        s.flush();
        scroll_into_view(&s, nid(id), &block, &inline);
        s.frame_wanted.set(true);
    });
    // As a focus change scrolls: nothing when in view, else centred.
    def!("intoViewIfNeeded", |s, id: f64| {
        s.flush();
        let doc = s.doc();
        let id = nid(id);
        let (w, h) = doc.viewport_client_size();
        let Some(r) = doc.get_client_bounding_rect(id) else {
            return;
        };
        let fits_x = r.x >= 0.0 && r.x + r.width <= w;
        let fits_y = r.y >= 0.0 && r.y + r.height <= h;
        if fits_x && fits_y {
            return;
        }
        scroll_into_view(&s, id, "center", if fits_x { "nearest" } else { "center" });
        s.frame_wanted.set(true);
    });
    def!("scrollToFragment", |s, name: String| {
        s.flush();
        let doc = s.doc();
        let target = if name.is_empty() {
            None
        } else {
            doc.get_element_by_id(&name).or_else(|| {
                let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
                doc.query_selector(&format!("a[name=\"{escaped}\"]"))
                    .ok()
                    .flatten()
            })
        };
        s.frame_wanted.set(true);
        match target {
            Some(id) => {
                scroll_into_view(&s, id, "start", "nearest");
                num(id)
            }
            None => {
                if name.is_empty() || name.eq_ignore_ascii_case("top") {
                    if let Some(root) = doc.try_root_element().map(|n| n.id) {
                        doc.scroll_to(root, 0.0, 0.0, ScrollBehavior::Instant);
                    }
                }
                -1.0
            }
        }
    });
    // The top layer (`krate_doc::toplayer`): the state of popovers and modal
    // dialogs; the platform layer runs their algorithms and events.
    def!("setModal", |s, id: f64, on: i32| {
        s.redraw();
        krate_doc::toplayer::set_modal(s.doc(), nid(id), on != 0);
    });
    def!("popKind", |s, id: f64| -> Option<String> {
        krate_doc::toplayer::popover_kind(s.doc(), nid(id)).map(|k| {
            match k {
                krate_doc::toplayer::PopoverKind::Auto => "auto",
                krate_doc::toplayer::PopoverKind::Manual => "manual",
                krate_doc::toplayer::PopoverKind::Hint => "hint",
            }
            .to_string()
        })
    });
    def!(
        "popOpen",
        |s, id: f64| krate_doc::toplayer::popover_open(s.doc(), nid(id)) as i32
    );
    def!("popSet", |s, id: f64, open: i32, invoker: f64| {
        s.redraw();
        krate_doc::toplayer::set_popover_open(
            s.doc(),
            nid(id),
            open != 0,
            (invoker >= 0.0).then(|| nid(invoker)),
        )
    });
    def!("popAncestor", |s, id: f64| out(
        krate_doc::toplayer::popover_ancestor(s.doc(), nid(id))
    ));
    def!("popHideUntil", |s, id: f64| -> Vec<f64> {
        s.redraw();
        krate_doc::toplayer::hide_until(s.doc(), (id >= 0.0).then(|| nid(id)))
            .into_iter()
            .map(num)
            .collect()
    });
    def!("popInvoked", |s, id: f64| -> Option<Vec<String>> {
        krate_doc::toplayer::invoked(s.doc(), nid(id)).map(|(t, a)| vec![num(t).to_string(), a])
    });
    def!("topLayer", |s| -> Vec<f64> {
        krate_doc::toplayer::items(s.doc())
            .into_iter()
            .map(num)
            .collect()
    });
    def!(
        "isModal",
        |s, id: f64| krate_doc::toplayer::is_modal(s.doc(), nid(id)) as i32
    );
    def!("setPrevFocus", |s, id: f64, prev: f64| {
        krate_doc::toplayer::set_previous_focus(s.doc(), nid(id), (prev >= 0.0).then(|| nid(prev)))
    });
    def!("takePrevFocus", |s, id: f64| out(
        krate_doc::toplayer::take_previous_focus(s.doc(), nid(id))
    ));
    def!("autofocusIn", |s, id: f64| out(
        krate_doc::toplayer::autofocus_target(s.doc(), nid(id))
    ));
    def!("dialogFocus", |s, id: f64| num(
        krate_doc::toplayer::dialog_focus_target(s.doc(), nid(id))
    ));
    def!("fontFaces", |s| -> Vec<String> { s.doc().font_face_css() });
    def!("exists", |s, url: String| s.net.read_url(&url).is_some()
        as i32);
    def!("pageHidden", |s| s.host.page_hidden());
    def!("vp", |s| -> Vec<f64> {
        let (w, h) = s.viewport.get();
        let scroll = s.doc().viewport_scroll();
        vec![w as f64, h as f64, scroll.x, scroll.y, s.scale.get() as f64]
    });
    def!("fromPoint", |s, x: f64, y: f64| {
        s.flush();
        out(s.doc().element_from_point(x as f32, y as f32))
    });
    def!("style", |s, id: f64, property: String| -> String {
        s.flush();
        s.doc().resolved_style_value(nid(id), &property)
    });
    // 1 when the element has a box, 2 when it is rendered without one
    // (`display: contents`), 0 when it or an ancestor is `display: none`.
    def!("rendered", |s, id: f64| {
        s.flush();
        let doc = s.doc();
        let id = nid(id);
        if !connected(doc, id) {
            return 0;
        }
        let mut at = Some(id);
        while let Some(node) = at {
            if !is_element(doc, node) {
                break;
            }
            if undisplayed(doc, node) {
                return 0;
            }
            at = doc.get_node(node).and_then(|n| n.parent);
        }
        let is_contents = |style: &ComputedValues| style.clone_display().is_contents();
        match doc.with_computed_style(id, is_contents) {
            Some(true) => 2,
            _ => 1,
        }
    });
    def!("scheme", |s| if s.dark.get() { "dark" } else { "light" });
    // Bit 1: less motion. Bit 2: more contrast.
    def!("preferences", |_s| -> f64 { krate_doc::preference_bits() });

    // Inline style.
    def!("styleSet", |s, id: f64, name: String, value: String| {
        let doc = s.doc();
        let id = nid(id);
        if !is_element(doc, id) {
            return;
        }
        doc.set_style_property(id, &name, &value);
        sync_style_attribute(doc, id);
    });
    def!("styleDel", |s, id: f64, name: String| {
        let doc = s.doc();
        let id = nid(id);
        if !is_element(doc, id) {
            return;
        }
        doc.remove_style_property(id, &name);
        sync_style_attribute(doc, id);
    });
    def!("styleNormalize", |s, id: f64| sync_style_attribute(
        s.doc(),
        nid(id)
    ));
    def!(
        "cssSupports",
        |_s, name: String| krate_doc::css_property_is_supported(&name) as i32
    );
    def!("cssValid", |s, name: String, value: String| {
        let doc = s.doc();
        let mut m = doc.mutate();
        let probe = m.create_element(
            QualName::new(None, ns!(html), local_name!("div")),
            Vec::new(),
        );
        drop(m);
        doc.set_style_property(probe, &name, &value);
        let valid = doc
            .get_node(probe)
            .and_then(|n| n.element_data())
            .and_then(|el| el.style_attribute.as_ref())
            .is_some_and(|block| {
                !block
                    .read_with(&doc.guard().read())
                    .declarations()
                    .is_empty()
            });
        doc.mutate().remove_and_drop_node(probe);
        valid as i32
    });

    // Time, tasks, console.
    def!("now", |s| s.now());
    def!("epoch", |s| s.epoch());
    def!("virtual", |s| s.options.virtual_time.is_some() as i32);
    def!("wake", |s| s.wake());
    // The animations of scripts; see `krate_doc::waapi`.
    o.set(
        "animationsModule",
        Function::new(ctx.clone(), |ctx: Ctx<'js>| crate::animations_module(&ctx))?,
    )?;
    {
        let s = sh.clone();
        let call = move |ctx: Ctx<'js>,
                         read: i32,
                         numbers: Vec<f64>,
                         strings: Vec<String>|
              -> rquickjs::Result<Array<'js>> {
            if read != 0 {
                s.flush();
            }
            let strings: Vec<&[u8]> = strings.iter().map(String::as_bytes).collect();
            let answer = krate_doc::waapi::call(s.doc(), &numbers, &strings);
            if !matches!(
                strings.first(),
                Some(&(b"time" | b"progress" | b"easing" | b"css"))
            ) {
                s.wake();
            }
            let out = Array::new(ctx)?;
            for (i, number) in answer.numbers.iter().enumerate() {
                out.set(i, *number)?;
            }
            for (i, item) in answer.items.iter().enumerate() {
                out.set(i, String::from_utf8_lossy(item).into_owned())?;
            }
            Ok(out)
        };
        o.set("anim", Function::new(ctx.clone(), call)?)?;
    }
    def!("requestFrame", |s| {
        s.frame_wanted.set(true);
        s.wake();
    });
    def!("log", |s, level: i32, message: String, stack: String| {
        let level = match level {
            0 => Level::Debug,
            1 => Level::Log,
            2 => Level::Warn,
            _ => Level::Error,
        };
        s.log(level, message, stack);
    });
    // A dialog of the page: "" when it was dismissed, else "1" and the
    // text; undefined when the embedder shows none.
    def!("dialog", |s,
                    kind: i32,
                    message: String,
                    default: String|
     -> Option<String> {
        s.host
            .dialog(kind as u8, &message, &default)
            .map(|(accepted, text)| {
                if accepted {
                    format!("1{text}")
                } else {
                    String::new()
                }
            })
    });
    def!("random", |s, len: u32| -> Vec<u8> {
        s.random(len.min(65536) as usize)
    });
    def!("userAgent", |s| s.options.user_agent.clone());
    def!("platform", |_s| {
        if cfg!(target_os = "macos") {
            "MacIntel"
        } else if cfg!(windows) {
            "Win32"
        } else {
            "Linux x86_64"
        }
    });

    def!("imageInfo", |s, url: String| -> Option<Vec<f64>> {
        let bytes = s.net.read_url(&url)?;
        let (w, h) = image_size(&bytes);
        Some(vec![w as f64, h as f64])
    });

    // Scripts and modules.
    def!("read", |s, url: String| -> Option<String> {
        s.net
            .read_url(&url)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    });
    {
        o.set(
            "evalScript",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, source: String, url: String| -> rquickjs::Result<()> {
                    let mut options = rquickjs::context::EvalOptions::default();
                    options.strict = false;
                    options.filename = Some(url);
                    ctx.eval_with_options::<(), _>(source, options)
                },
            )?,
        )?;
        o.set(
            "evalModule",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      source: String,
                      name: String|
                      -> rquickjs::Result<Value<'js>> {
                    let module = rquickjs::Module::declare(ctx.clone(), name.clone(), source)?;
                    module.meta()?.set("url", name)?;
                    let (_, promise) = module.eval()?;
                    Ok(promise.into_value())
                },
            )?,
        )?;
    }
    {
        let s = sh.clone();
        o.set(
            "importMap",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, json: String, base: String| {
                    let Ok(value) = ctx.json_parse(json) else {
                        s.log(
                            Level::Error,
                            "An import map could not be parsed".to_string(),
                            String::new(),
                        );
                        return;
                    };
                    let Some(imports) = value
                        .as_object()
                        .and_then(|o| o.get::<_, Object>("imports").ok())
                    else {
                        return;
                    };
                    let base = url::Url::parse(&base).ok();
                    let mut map = s.import_map.borrow_mut();
                    for key in imports.keys::<String>().flatten() {
                        let Ok(target) = imports.get::<_, String>(key.as_str()) else {
                            continue;
                        };
                        let resolved = match &base {
                            Some(b) => b.join(&target).map(|u| u.to_string()).unwrap_or(target),
                            None => target,
                        };
                        map.imports.retain(|(k, _)| *k != key);
                        map.imports.push((key, resolved));
                    }
                },
            )?,
        )?;
    }

    // Requests.
    {
        let s = sh.clone();
        o.set(
            "fetch",
            Function::new(
                ctx.clone(),
                move |id: f64,
                      method: String,
                      url: String,
                      headers: Vec<String>,
                      body: Opt<Value<'js>>| {
                    let body = body.0.as_ref().and_then(bytes_of);
                    let headers = headers
                        .chunks(2)
                        .filter(|c| c.len() == 2)
                        .map(|c| (c[0].clone(), c[1].clone()))
                        .collect();
                    let request = FetchRequest {
                        id: id as u64,
                        method,
                        url,
                        headers,
                        body,
                    };
                    let waker = s.waker.clone();
                    let sink = FetchSink {
                        id: id as u64,
                        queue: s.fetch_queue.clone(),
                        wake: Arc::new(move || {
                            waker.store(true, std::sync::atomic::Ordering::Relaxed);
                        }),
                    };
                    if let Some((media, bytes)) = s.net.local(&request.url) {
                        sink.head(200, "OK", vec![("content-type".into(), media)]);
                        sink.chunk(bytes.to_vec());
                        sink.end();
                    } else {
                        s.host.fetch(request, sink);
                    }
                    s.wake();
                },
            )?,
        )?;
    }
    def!("fetchAbort", |s, id: f64| {
        s.fetch_aborted.borrow_mut().insert(id as u64);
        s.host.fetch_abort(id as u64);
    });

    // URLs.
    def!("urlParse", |_s,
                      input: String,
                      base: Opt<String>|
     -> Option<Vec<String>> {
        let parsed = match base.0 {
            Some(base) => url::Url::parse(&base).ok()?.join(&input).ok()?,
            None => url::Url::parse(&input).ok()?,
        };
        Some(url_parts(&parsed))
    });
    def!("urlSet", |_s,
                    href: String,
                    part: i32,
                    value: String|
     -> Option<Vec<String>> {
        use url::quirks as q;
        let mut u = url::Url::parse(&href).ok()?;
        let v = value.as_str();
        match part {
            1 => {
                let _ = q::set_protocol(&mut u, v);
            }
            2 => {
                let _ = q::set_username(&mut u, v);
            }
            3 => {
                let _ = q::set_password(&mut u, v);
            }
            4 => {
                let _ = q::set_host(&mut u, v);
            }
            5 => {
                let _ = q::set_hostname(&mut u, v);
            }
            6 => {
                let _ = q::set_port(&mut u, v);
            }
            7 => q::set_pathname(&mut u, v),
            8 => q::set_search(&mut u, v),
            9 => q::set_hash(&mut u, v),
            _ => {}
        }
        Some(url_parts(&u))
    });

    // Location and history.
    def!("lateScripts", |s| -> i32 { s.options.late_scripts as i32 });
    def!("url", |s| -> String {
        s.session
            .url()
            .unwrap_or_else(|| s.doc().base_url().to_string())
    });
    def!("baseHref", |s| -> Option<String> {
        s.doc().base_href().map(str::to_owned)
    });
    def!("setUrl", |s, href: String| s.doc().set_base_url(&href));
    def!("navigate", |s, url: String, replace: i32| {
        *s.navigation.borrow_mut() = Some(Navigation {
            url,
            replace: replace != 0,
            history_index: None,
        });
        s.wake();
    });
    def!("openExternal", |s, url: String| s.host.open_external(&url));
    def!("download", |s, url: String, name: String| {
        let body = s.net.local(&url).map(|(_, bytes)| bytes.to_vec());
        if body.is_some() || !(url.starts_with("data:") || url.starts_with("blob:")) {
            s.host.download(&url, &name, body);
            s.wake();
        }
    });
    {
        let s = sh.clone();
        o.set(
            "blobPut",
            Function::new(
                ctx.clone(),
                move |url: String, media: String, body: Value<'js>| {
                    s.net.put_blob(url, media, bytes_of(&body).unwrap_or_default());
                },
            )?,
        )?;
    }
    def!("blobDrop", |s, url: String| s.net.drop_blob(&url));
    def!("close", |s| s.host.close());
    def!("histLen", |s| s.session.history.borrow().entries.len()
        as i32);
    def!("histState", |s| -> Option<String> {
        let h = s.session.history.borrow();
        h.entries.get(h.index).map(|e| e.state.clone())
    });
    def!("histMode", |s, manual: i32| s
        .scroll_manual
        .set(manual != 0));
    def!("histPush", |s, url: String, state: String, replace: i32| {
        let scroll = s.doc().viewport_scroll();
        let mut h = s.session.history.borrow_mut();
        let at = h.index;
        if replace != 0 {
            if let Some(e) = h.entries.get_mut(at) {
                e.url = url;
                e.state = state;
            }
            return;
        }
        if let Some(e) = h.entries.get_mut(at) {
            e.scroll = (scroll.x, scroll.y);
        }
        h.entries.truncate(at + 1);
        h.entries.push(crate::host::Entry {
            url,
            state,
            doc: s.doc_seq,
            scroll: (0.0, 0.0),
        });
        h.index = h.entries.len() - 1;
    });
    // A page hands over any number: `as` keeps it in range.
    def!("histGo", |s, delta: f64| {
        let scroll = s.doc().viewport_scroll();
        let mut h = s.session.history.borrow_mut();
        let target = h.index as i64 + i64::from(delta as i32);
        if target < 0 || target >= h.entries.len() as i64 {
            return;
        }
        let target = target as usize;
        let at = h.index;
        h.entries[at].scroll = (scroll.x, scroll.y);
        let entry = h.entries[target].clone();
        if entry.doc == s.doc_seq {
            h.index = target;
            *s.traversed.borrow_mut() = Some((entry.url.clone(), entry.state.clone()));
            *s.traverse.borrow_mut() = Some(Traverse {
                url: entry.url,
                state: entry.state,
                scroll: entry.scroll,
                restore: true,
                silent: false,
            });
        } else {
            *s.navigation.borrow_mut() = Some(Navigation {
                url: entry.url,
                replace: false,
                history_index: Some(target),
            });
        }
        drop(h);
        s.wake();
    });

    // Storage, cookies, clipboard.
    def!("storeAll", |s, kind: i32| -> Vec<String> {
        s.session
            .area(kind)
            .borrow()
            .iter()
            .flat_map(|(k, v)| [k.clone(), v.clone()])
            .collect()
    });
    def!("storeSet", |s,
                      kind: i32,
                      key: String,
                      value: Opt<String>| {
        {
            let mut area = s.session.area(kind).borrow_mut();
            match value.0 {
                Some(value) => match area.iter_mut().find(|(k, _)| *k == key) {
                    Some(pair) => pair.1 = value,
                    None => area.push((key, value)),
                },
                None => area.retain(|(k, _)| *k != key),
            }
        }
        if kind == 0 {
            s.session.persist();
        }
    });
    def!("cookieGet", |s| -> String { s.session.cookies() });
    def!("cookieSet", |s, text: String| s.session.set_cookie(&text));
    def!("clipWrite", |s, text: String| s.host.clipboard_write(&text));
    def!("selectAll", |s, id: f64| {
        s.redraw();
        krate_doc::dom::select_all(s.doc(), nid(id))
    });
    def!("clipRead", |s| -> Option<String> {
        s.host.clipboard_read()
    });
    crate::editing::install(ctx, sh, &o)?;

    Ok(o)
}

/// Gives the clone of a subtree copies of the template contents in it.
fn clone_contents(doc: &mut Doc, from: NodeId, to: NodeId) {
    let a: Vec<NodeId> = doc
        .get_node(from)
        .map(|n| n.children.to_vec())
        .unwrap_or_default();
    let b: Vec<NodeId> = doc
        .get_node(to)
        .map(|n| n.children.to_vec())
        .unwrap_or_default();
    if let Some(contents) = template_contents(doc, from) {
        let copy = doc.deep_clone_node(contents);
        clone_contents(doc, contents, copy);
        if let Some(el) = doc.get_node_mut(to).and_then(|n| n.element_data_mut()) {
            el.template_contents = Some(copy);
        }
    }
    for (x, y) in a.into_iter().zip(b) {
        clone_contents(doc, x, y);
    }
}
