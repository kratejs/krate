//! Operations on the engine's document for an embedder that changes a page
//! from inside an event listener, where only the `BaseDocument` is at hand:
//! the host side of compiled page logic (`krate-native-renderer`).
//! Slots by id, text and attribute changes, form-control state, the swap of
//! a conditional's branches, and the rows of a list: insertion, moves, and
//! the patch that turns one rendering of a row into the next while keeping
//! its nodes.

use blitz_dom::node::{SpecialElementData, TextInputData};
use blitz_traits::events::BlitzPointerId;
use blitz_dom::{BaseDocument, CopyStyleGetters, NodeData, NodeId, QualName, local_name, ns};
use std::collections::HashMap;
use style::properties::ComputedValues;
use style::values::computed::Overflow;
use stylo_dom::ElementState;

fn attr_qual(name: &str) -> QualName {
    QualName::new(None, ns!(), name.into())
}

/// The name of an attribute as a page reads it (`xlink:href`).
pub fn attr_label(name: &QualName) -> String {
    match &name.prefix {
        Some(p) if !p.is_empty() => format!("{p}:{}", name.local),
        _ => String::from(&*name.local),
    }
}

/// Whether `attr_label` of the name is `label`.
fn is_label(name: &QualName, label: &str) -> bool {
    match &name.prefix {
        Some(p) if !p.is_empty() => label
            .strip_prefix(&**p)
            .and_then(|l| l.strip_prefix(':'))
            .is_some_and(|l| l == &*name.local),
        _ => &*name.local == label,
    }
}

pub fn children(doc: &BaseDocument, id: NodeId) -> Vec<NodeId> {
    doc.get_node(id)
        .map(|n| n.children.to_vec())
        .unwrap_or_default()
}

pub fn parent(doc: &BaseDocument, id: NodeId) -> Option<NodeId> {
    doc.get_node(id)?.parent
}

pub fn connected(doc: &BaseDocument, id: NodeId) -> bool {
    doc.get_node(id)
        .is_some_and(|n| n.flags.is_in_document() || n.id == doc.root_node().id)
}

/// Whether neither the node nor an element above it is `display: none`. What
/// is inside one keeps the style and layout it had before.
pub fn displayed(doc: &BaseDocument, id: NodeId) -> bool {
    let mut at = Some(id);
    while let Some(node) = at.filter(|n| is_element(doc, *n)) {
        if undisplayed(doc, node) {
            return false;
        }
        at = parent(doc, node);
    }
    true
}

pub fn svg_text_metrics(doc: &BaseDocument, id: NodeId) -> Vec<f64> {
    if connected(doc, id) && displayed(doc, id)
        && let Some(metrics) = doc.svg_text_metrics(id)
    {
        return metrics.to_vec();
    }
    vec![0.0; 5]
}

/// Whether an element itself is `display: none`. Asked of every ancestor of a
/// node, so without writing the style as text.
pub fn undisplayed(doc: &BaseDocument, id: NodeId) -> bool {
    doc.with_computed_style(id, |s| s.clone_display().is_none())
        .unwrap_or(false)
}

/// Whether an element clips what is in it, across and down.
pub fn clips(doc: &BaseDocument, id: NodeId) -> (bool, bool) {
    let clips = |s: &ComputedValues| {
        let style = s.get_box();
        (
            style.overflow_x != Overflow::Visible,
            style.overflow_y != Overflow::Visible,
        )
    };
    doc.with_computed_style(id, clips).unwrap_or_default()
}

pub fn comment(doc: &BaseDocument, id: NodeId) -> Option<&str> {
    match &doc.get_node(id)?.data {
        NodeData::Comment { contents } => Some(contents),
        _ => None,
    }
}

pub fn is_text(doc: &BaseDocument, id: NodeId) -> bool {
    doc.get_node(id).is_some_and(|n| n.is_text_node())
}

pub fn is_element(doc: &BaseDocument, id: NodeId) -> bool {
    doc.get_node(id).is_some_and(|n| n.is_element())
}

pub fn tag(doc: &BaseDocument, id: NodeId) -> String {
    doc.get_node(id)
        .and_then(|n| n.element_data())
        .map(|e| String::from(&*e.name.local))
        .unwrap_or_default()
}

pub fn attribute(doc: &BaseDocument, id: NodeId, name: &str) -> Option<String> {
    doc.get_node(id)?
        .element_data()?
        .attrs()
        .iter()
        .find(|a| is_label(&a.name, name))
        .map(|a| a.value.to_string())
}

/// Rewrites the text of every text node and the value of every attribute
/// of the document's elements that `f` changes, in document order, as a
/// TreeWalker over elements and text from the root sees them (template
/// contents are not walked). The native tier's param substitution
/// (`krate_logic::route`) uses it.
pub fn rewrite_text(doc: &mut BaseDocument, f: impl Fn(&str) -> Option<String>) {
    let mut stack = vec![doc.root_node().id];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        match &node.data {
            NodeData::Text(t) => {
                if let Some(next) = f(&t.content) {
                    doc.mutate().set_node_text(id, &next);
                }
            }
            NodeData::Element(el) => {
                let changes: Vec<(String, String)> = el
                    .attrs()
                    .iter()
                    .filter_map(|a| f(&a.value).map(|v| (attr_label(&a.name), v)))
                    .collect();
                for (name, value) in changes {
                    set_attribute(doc, id, &name, &value);
                }
            }
            _ => {}
        }
        stack.extend(children(doc, id).into_iter().rev());
    }
}

pub fn set_attribute(doc: &mut BaseDocument, id: NodeId, name: &str, value: &str) {
    if is_element(doc, id) {
        doc.mutate().set_attribute(id, attr_qual(name), value);
    }
}

pub fn remove_attribute(doc: &mut BaseDocument, id: NodeId, name: &str) {
    if is_element(doc, id) {
        doc.mutate().clear_attribute(id, attr_qual(name));
    }
}

/// Sets one property of an element's inline style (an empty value removes
/// it) and writes the declaration block back into the `style` attribute in
/// the engine's serialization, as a browser's `style.setProperty` leaves
/// it.
/// Writes a `style` attribute as its declaration block serializes.
pub fn normalize_style(doc: &mut BaseDocument, id: NodeId) {
    let text = (|| {
        let block = doc.get_node(id)?.element_data()?.style_attribute.as_ref()?;
        let guard = doc.guard().read();
        let mut text = String::new();
        let _ = block.read_with(&guard).to_css(&mut text);
        Some(text)
    })();
    if let (Some(text), Some(el)) = (
        text,
        doc.get_node_mut(id).and_then(|n| n.element_data_mut()),
    ) {
        el.attrs
            .set(QualName::new(None, ns!(), local_name!("style")), &text);
    }
}

pub fn set_style(doc: &mut BaseDocument, id: NodeId, name: &str, value: &str) {
    if !is_element(doc, id) {
        return;
    }
    let serialized = |doc: &BaseDocument| -> Option<String> {
        let el = doc.get_node(id)?.element_data()?;
        let block = el.style_attribute.as_ref()?;
        let guard = doc.guard().read();
        let mut text = String::new();
        let _ = block.read_with(&guard).to_css(&mut text);
        Some(text)
    };
    let before = serialized(doc);
    if value.is_empty() {
        doc.mutate().remove_style_property(id, name);
    } else {
        doc.mutate().set_style_property(id, name, value);
    }
    let after = serialized(doc);
    // A declaration that was already there leaves the attribute as it was
    // written, as in a browser.
    if before == after {
        return;
    }
    if let (Some(text), Some(el)) = (
        after,
        doc.get_node_mut(id).and_then(|n| n.element_data_mut()),
    ) {
        el.attrs
            .set(QualName::new(None, ns!(), local_name!("style")), &text);
    }
}

/// The contents of a template element.
pub fn template_contents(doc: &BaseDocument, id: NodeId) -> Option<NodeId> {
    doc.get_node(id)?.element_data()?.template_contents
}

/// Slots of a page by id: elements with `data-k`, the opening comments of
/// `<!--k:ID-->` ranges and `template[data-kc]`, in the document and in the
/// contents of its templates.
#[derive(Default)]
pub struct Slots {
    pub elements: HashMap<String, NodeId>,
    pub ranges: HashMap<String, NodeId>,
    pub templates: HashMap<String, NodeId>,
}

impl Slots {
    pub fn build(doc: &BaseDocument) -> Slots {
        let mut slots = Slots::default();
        slots.walk(doc, doc.root_node().id);
        slots
    }

    fn walk(&mut self, doc: &BaseDocument, id: NodeId) {
        let Some(node) = doc.get_node(id) else { return };
        match &node.data {
            NodeData::Comment { contents } => {
                if let Some(key) = contents.strip_prefix("k:") {
                    // Row markers (`k:ID:KEY`) are not slots.
                    if !key.contains(':') {
                        self.ranges.entry(key.to_string()).or_insert(id);
                    }
                }
            }
            NodeData::Element(el) => {
                for a in el.attrs() {
                    match &*a.name.local {
                        "data-k" => {
                            for token in a.value.split_ascii_whitespace() {
                                let key = token.strip_prefix("k:").unwrap_or(token);
                                self.elements.entry(key.to_string()).or_insert(id);
                            }
                        }
                        "data-kc" if el.name.local == local_name!("template") => {
                            self.templates.entry(a.value.to_string()).or_insert(id);
                        }
                        _ => {}
                    }
                }
                if let Some(contents) = el.template_contents {
                    self.walk(doc, contents);
                }
            }
            _ => {}
        }
        for &child in &node.children {
            self.walk(doc, child);
        }
    }
}

/// The comment that closes the range `start` opens: the next sibling
/// comment `/` + its text.
pub fn range_end(doc: &BaseDocument, start: NodeId) -> Option<NodeId> {
    let want = format!("/{}", comment(doc, start)?);
    let siblings = children(doc, parent(doc, start)?);
    let at = siblings.iter().position(|c| *c == start)?;
    siblings[at + 1..]
        .iter()
        .copied()
        .find(|c| comment(doc, *c) == Some(want.as_str()))
}

fn between(doc: &BaseDocument, start: NodeId, end: NodeId) -> Vec<NodeId> {
    let Some(p) = parent(doc, start) else {
        return Vec::new();
    };
    let siblings = children(doc, p);
    let (Some(a), Some(b)) = (
        siblings.iter().position(|c| *c == start),
        siblings.iter().position(|c| *c == end),
    ) else {
        return Vec::new();
    };
    if a < b {
        siblings[a + 1..b].to_vec()
    } else {
        Vec::new()
    }
}

thread_local! {
    /// Nodes taken out of a document that are freed later: an event may be
    /// on its way through one of them (a handler that removes the row its
    /// button is in), and the engine looks its target up again after the
    /// listeners ran. The first field tells documents apart.
    static REMOVED: std::cell::RefCell<Vec<(usize, NodeId)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn doc_key(doc: &BaseDocument) -> usize {
    doc as *const BaseDocument as usize
}

/// Takes nodes out of the document now and frees them after the event
/// being dispatched (`free_removed`).
pub fn discard(doc: &mut BaseDocument, nodes: &[NodeId]) {
    drop_nodes(doc, nodes)
}

fn drop_nodes(doc: &mut BaseDocument, nodes: &[NodeId]) {
    let key = doc_key(doc);
    for &id in nodes {
        if doc.get_node(id).is_some() {
            doc.mutate().remove_node(id);
            REMOVED.with(|r| r.borrow_mut().push((key, id)));
        }
    }
}

/// Frees the nodes the operations here took out of `doc`. Called when no
/// event is being dispatched.
pub fn free_removed(doc: &mut BaseDocument) {
    free_removed_except(doc, &|_| false);
}

/// `free_removed`, except for the trees that hold a node `keep` names: code
/// still holds such a node (compiled page logic keeps the nodes it has an
/// object for), so its tree stays, detached, until that code lets it go.
pub fn free_removed_except(doc: &mut BaseDocument, keep: &dyn Fn(NodeId) -> bool) {
    let key = doc_key(doc);
    let mine: Vec<NodeId> = REMOVED.with(|r| {
        let mut all = r.borrow_mut();
        let mine = all
            .iter()
            .filter(|(k, _)| *k == key)
            .map(|(_, n)| *n)
            .collect();
        all.retain(|(k, _)| *k != key);
        mine
    });
    for id in mine {
        if doc.get_node(id).is_some_and(|n| n.parent.is_none()) && !tree_holds(doc, id, keep) {
            doc.mutate().remove_and_drop_node(id);
        }
    }
}

/// Whether a node of the tree under `root`, template contents included,
/// is one `keep` names.
pub fn tree_holds(doc: &BaseDocument, root: NodeId, keep: &dyn Fn(NodeId) -> bool) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if keep(id) {
            return true;
        }
        if let Some(node) = doc.get_node(id) {
            stack.extend(node.children.iter().copied());
            if let Some(c) = node.element_data().and_then(|e| e.template_contents) {
                stack.push(c);
            }
        }
    }
    false
}

/// Forgets the nodes of a document that is going away.
pub fn forget_removed(doc: &BaseDocument) {
    let key = doc_key(doc);
    REMOVED.with(|r| r.borrow_mut().retain(|(k, _)| *k != key));
}

/// `kbindText`: the text node after a marker gets the text; one is made
/// when the marker is followed by something else.
pub fn text_after(doc: &mut BaseDocument, marker: NodeId, text: &str) {
    let Some(p) = parent(doc, marker) else { return };
    let siblings = children(doc, p);
    let next = siblings
        .iter()
        .position(|c| *c == marker)
        .and_then(|i| siblings.get(i + 1).copied());
    match next {
        Some(n) if is_text(doc, n) => doc.mutate().set_node_text(n, text),
        Some(n) => {
            let mut m = doc.mutate();
            let t = m.create_text_node(text);
            m.insert_nodes_before(n, &[t]);
        }
        None => {
            let mut m = doc.mutate();
            let t = m.create_text_node(text);
            m.append_children(p, &[t]);
        }
    }
}

/// `kbindContent` for text: what the range holds becomes one text node.
pub fn range_text(doc: &mut BaseDocument, marker: NodeId, text: &str) {
    let Some(end) = range_end(doc, marker) else {
        return;
    };
    let inside = between(doc, marker, end);
    if let [only] = inside[..] {
        if is_text(doc, only) {
            doc.mutate().set_node_text(only, text);
            return;
        }
    }
    drop_nodes(doc, &inside);
    let mut m = doc.mutate();
    let t = m.create_text_node(text);
    m.insert_nodes_before(end, &[t]);
}

pub fn set_text_content(doc: &mut BaseDocument, node: NodeId, text: &str) {
    let kids = children(doc, node);
    if let [only] = kids[..] {
        if is_text(doc, only) {
            doc.mutate().set_node_text(only, text);
            return;
        }
    }
    drop_nodes(doc, &kids);
    if !text.is_empty() {
        let mut m = doc.mutate();
        let t = m.create_text_node(text);
        m.append_children(node, &[t]);
    }
}

/// Whether an element is a date or time field, which keeps its value beside the
/// `value` attribute.
pub fn is_date_field(doc: &BaseDocument, id: NodeId) -> bool {
    let el = doc.get_node(id).and_then(|n| n.element_data());
    el.filter(|e| e.name.local == local_name!("input"))
        .and_then(|e| e.attr(local_name!("type")))
        .is_some_and(|t| crate::editing::dates::is_date(&t.to_ascii_lowercase()))
}

fn is_text_control(doc: &BaseDocument, id: NodeId) -> Option<bool> {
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

/// The value of a form control as its `value` property reads.
pub fn value(doc: &BaseDocument, id: NodeId) -> Option<String> {
    let el = doc.get_node(id)?.element_data()?;
    if el.name.local == local_name!("select") {
        // Its editor holds the label it shows, not its value.
        return Some(crate::select::value(doc, id));
    }
    if let Some(input) = el.text_input_data() {
        return Some(input.editor.raw_text().to_string());
    }
    if let Some(value) = doc.date_value(id) {
        return Some(value.to_string());
    }
    match &*el.name.local {
        "input" => {
            let kind = el.attr(local_name!("type")).unwrap_or("text");
            let default = if matches!(kind, "checkbox" | "radio") {
                "on"
            } else {
                ""
            };
            Some(el.attr(local_name!("value")).unwrap_or(default).to_string())
        }
        "textarea" => Some(doc.get_node(id)?.text_content()),
        "option" | "button" => Some(
            el.attr(local_name!("value"))
                .unwrap_or_default()
                .to_string(),
        ),
        _ => None,
    }
}

/// Sets the value of a text control without touching its attribute.
pub fn set_value(doc: &mut BaseDocument, id: NodeId, text: &str) {
    if is_date_field(doc, id) {
        doc.set_date_value(id, text);
        return;
    }
    let Some(multiline) = is_text_control(doc, id) else {
        // Other controls keep their value in the attribute.
        if matches!(
            tag(doc, id).as_str(),
            "input" | "select" | "option" | "button"
        ) {
            set_attribute(doc, id, "value", text);
        }
        return;
    };
    let has_editor = doc
        .get_node(id)
        .and_then(|n| n.element_data())
        .is_some_and(|e| e.text_input_data().is_some());
    if !has_editor {
        // The engine makes the editor at the first layout of the field; a
        // value set before that needs it now.
        let mut data = TextInputData::new(multiline);
        data.editor.set_text(text);
        if let Some(el) = doc.get_node_mut(id).and_then(|n| n.element_data_mut()) {
            el.special_data = SpecialElementData::TextInput(data);
        }
        return;
    }
    if value(doc, id).as_deref() == Some(text) {
        return;
    }
    doc.set_text_input_later(id, text);
}

pub fn checked(doc: &BaseDocument, id: NodeId) -> Option<bool> {
    doc.get_node(id)?.element_data()?.checkbox_input_checked()
}

/// Whether a checkbox is neither on nor off, which only a script can say.
pub fn set_indeterminate(doc: &mut BaseDocument, id: NodeId, on: bool) {
    if doc.get_node(id).is_none() {
        return;
    }
    doc.snapshot_node_and(id, ElementState::INDETERMINATE, |node| {
        if let Some(el) = node.element_data_mut() {
            el.element_state.set(ElementState::INDETERMINATE, on);
        }
        node.mark_ancestors_dirty();
    });
}

/// The pointer that scripts name `pointer`: 1 is the mouse.
fn pointer_of(pointer: u32) -> BlitzPointerId {
    let code = crate::contact::pointer_code() as u64;
    match pointer {
        0 | 1 => BlitzPointerId::MOUSE,
        _ if code % 10 == 2 => BlitzPointerId::PEN,
        p => BlitzPointerId::finger(u64::from(p - 2)),
    }
}

/// `setPointerCapture` and `releasePointerCapture` of an element.
pub fn capture_pointer(doc: &mut BaseDocument, id: NodeId, pointer: u32, on: bool) {
    if on {
        doc.set_pointer_capture(id, pointer_of(pointer));
    } else {
        doc.release_pointer_capture(pointer_of(pointer), Some(id));
    }
}

pub fn has_pointer_capture(doc: &BaseDocument, id: NodeId, pointer: u32) -> bool {
    doc.has_pointer_capture(id, pointer_of(pointer))
}

pub fn set_checked(doc: &mut BaseDocument, id: NodeId, on: bool) {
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
            el.special_data = SpecialElementData::CheckboxInput(on);
            el.element_state.set(ElementState::CHECKED, on);
        }
        return;
    }
    if el.checkbox_input_checked() == Some(on) {
        return;
    }
    let group = (on && kind == "radio" && connected(doc, id))
        .then(|| el.attr(local_name!("name")).map(str::to_string))
        .flatten();
    if let Some(name) = group {
        doc.toggle_radio(name, id);
        return;
    }
    doc.snapshot_node_and(id, ElementState::CHECKED, |node| {
        if let Some(el) = node.element_data_mut() {
            el.set_checkbox_input_checked(on);
        }
        node.mark_ancestors_dirty();
    });
}

/// Parses `html` as content of `context` would be parsed; the nodes are
/// children of a holder that is not in the page.
fn parse_fragment(doc: &mut BaseDocument, context: NodeId, html: &str) -> (NodeId, Vec<NodeId>) {
    let name = doc
        .get_node(context)
        .and_then(|n| n.element_data())
        .map(|el| el.name.clone())
        .unwrap_or_else(|| QualName::new(None, ns!(html), local_name!("div")));
    let mut m = doc.mutate();
    let holder = m.create_element(name, vec![]);
    m.set_inner_html(holder, html);
    let nodes = m.child_ids(holder).to_vec();
    (holder, nodes)
}

fn drop_holder(doc: &mut BaseDocument, holder: NodeId) {
    doc.mutate().remove_and_drop_node(holder);
}

/// The state of the conditional slots and lists of one page that the
/// markup does not hold.
#[derive(Default)]
pub struct Live {
    conds: HashMap<NodeId, Cond>,
    /// Row start to row end, per list.
    rows: HashMap<NodeId, Vec<(NodeId, NodeId)>>,
    /// The handler sites of row elements (`krate:h`).
    pub sites: HashMap<NodeId, String>,
}

struct Cond {
    /// Whether the consequent is between the markers.
    shown: bool,
    /// The nodes of the other branch once it was swapped out.
    other: Option<Vec<NodeId>>,
    template: Option<NodeId>,
}

impl Live {
    /// `krateCondSwap`: shows the consequent or the alternate branch of a
    /// conditional. The branch that leaves keeps its nodes, so that what
    /// was bound to them stays bound.
    pub fn cond_show(
        &mut self,
        doc: &mut BaseDocument,
        start: NodeId,
        template: Option<NodeId>,
        consequent: bool,
    ) {
        if !self.conds.contains_key(&start) {
            let held = template.and_then(|t| attribute(doc, t, "data-kb"));
            let shown = match held.as_deref() {
                Some("c") => false,
                Some("a") => true,
                _ => consequent,
            };
            self.conds.insert(
                start,
                Cond {
                    shown,
                    other: None,
                    template,
                },
            );
        }
        let Some(state) = self.conds.get_mut(&start) else {
            return;
        };
        if state.shown == consequent {
            return;
        }
        let Some(end) = range_end(doc, start) else {
            return;
        };
        let out = between(doc, start, end);
        for &n in &out {
            doc.mutate().remove_node(n);
        }
        let incoming = match state.other.take() {
            Some(nodes) => nodes,
            None => {
                let mut nodes = state
                    .template
                    .and_then(|t| template_contents(doc, t))
                    .map(|c| children(doc, c))
                    .unwrap_or_default();
                // An SVG branch is wrapped in an <svg> so that it parses in
                // the SVG namespace.
                let svg = state
                    .template
                    .is_some_and(|t| attribute(doc, t, "data-kns").as_deref() == Some("svg"));
                if svg {
                    if let Some(&wrap) = nodes.first() {
                        if is_element(doc, wrap) {
                            nodes = children(doc, wrap);
                        }
                    }
                }
                for &n in &nodes {
                    doc.mutate().remove_node(n);
                }
                nodes
            }
        };
        doc.mutate().insert_nodes_before(end, &incoming);
        state.other = Some(out);
        state.shown = consequent;
    }

    /// The rows a list was built with (`collectServerRows`): start comment
    /// and key. Whatever else sits between the list's markers is removed.
    pub fn list_rows(&mut self, doc: &mut BaseDocument, list: NodeId) -> Vec<(NodeId, String)> {
        let Some(end) = range_end(doc, list) else {
            return Vec::new();
        };
        let id = comment(doc, list)
            .and_then(|c| c.strip_prefix("k:"))
            .unwrap_or("")
            .to_string();
        let prefix = format!("k:{id}:");
        let inside = between(doc, list, end);
        let mut rows = Vec::new();
        let mut pairs = Vec::new();
        let mut stray = Vec::new();
        let mut i = 0;
        while i < inside.len() {
            let n = inside[i];
            let text = comment(doc, n).unwrap_or("").to_string();
            if !id.is_empty() && text.starts_with(&prefix) {
                let close = format!("/{text}");
                if let Some(j) = inside[i + 1..]
                    .iter()
                    .position(|m| comment(doc, *m) == Some(close.as_str()))
                {
                    let m = inside[i + 1 + j];
                    rows.push((n, text[prefix.len()..].to_string()));
                    pairs.push((n, m));
                    i += j + 2;
                    continue;
                }
            }
            stray.push(n);
            i += 1;
        }
        drop_nodes(doc, &stray);
        self.rows.insert(list, pairs);
        rows
    }

    fn row_end(&self, list: NodeId, row: NodeId) -> Option<NodeId> {
        self.rows
            .get(&list)?
            .iter()
            .find(|(s, _)| *s == row)
            .map(|(_, e)| *e)
    }

    /// Takes the private attributes off the elements of new row nodes and
    /// applies what they stand for.
    fn adopt_private(&mut self, doc: &mut BaseDocument, nodes: &[NodeId]) {
        let mut stack: Vec<NodeId> = nodes.to_vec();
        while let Some(n) = stack.pop() {
            stack.extend(children(doc, n));
            let private: Vec<(String, String)> = doc
                .get_node(n)
                .and_then(|x| x.element_data())
                .map(|el| {
                    el.attrs()
                        .iter()
                        .map(|a| (attr_label(&a.name), a.value.to_string()))
                        .filter(|(k, _)| k.starts_with("krate:"))
                        .collect()
                })
                .unwrap_or_default();
            for (name, v) in private {
                remove_attribute(doc, n, &name);
                self.apply_private(doc, n, &name, Some(&v));
            }
        }
    }

    fn apply_private(&mut self, doc: &mut BaseDocument, n: NodeId, name: &str, v: Option<&str>) {
        match name {
            "krate:h" => match v {
                Some(v) => {
                    self.sites.insert(n, v.to_string());
                }
                None => {
                    self.sites.remove(&n);
                }
            },
            "krate:value" => {
                if let Some(v) = v {
                    set_value(doc, n, v);
                }
            }
            "krate:checked" => {
                if let Some(v) = v {
                    set_checked(doc, n, !v.is_empty());
                }
            }
            "krate:style" => {
                for decl in v.unwrap_or("").split(';') {
                    if let Some((k, x)) = decl.split_once(':') {
                        set_style(doc, n, k, x);
                    }
                }
            }
            _ => {}
        }
    }

    /// Inserts a new row before `before` (None: at the end of the list).
    /// Rows the client makes sit between two empty comments.
    pub fn row_insert(
        &mut self,
        doc: &mut BaseDocument,
        list: NodeId,
        before: Option<NodeId>,
        html: &str,
    ) -> Option<NodeId> {
        let p = parent(doc, list)?;
        let anchor = match before {
            Some(row) => row,
            None => range_end(doc, list)?,
        };
        let (holder, nodes) = parse_fragment(doc, p, html);
        let (start, end) = {
            let mut m = doc.mutate();
            (m.create_comment_node(""), m.create_comment_node(""))
        };
        let mut all = vec![start];
        all.extend(&nodes);
        all.push(end);
        doc.mutate().insert_nodes_before(anchor, &all);
        drop_holder(doc, holder);
        self.adopt_private(doc, &nodes);
        self.rows.entry(list).or_default().push((start, end));
        Some(start)
    }

    pub fn row_move(
        &mut self,
        doc: &mut BaseDocument,
        list: NodeId,
        row: NodeId,
        before: Option<NodeId>,
    ) {
        let Some(end) = self.row_end(list, row) else {
            return;
        };
        let anchor = match before {
            Some(r) => r,
            None => match range_end(doc, list) {
                Some(e) => e,
                None => return,
            },
        };
        let mut nodes = vec![row];
        nodes.extend(between(doc, row, end));
        nodes.push(end);
        // Already in place: the row ends right before the anchor.
        let siblings = parent(doc, row)
            .map(|p| children(doc, p))
            .unwrap_or_default();
        if siblings
            .iter()
            .position(|c| *c == end)
            .is_some_and(|i| siblings.get(i + 1) == Some(&anchor))
        {
            return;
        }
        let focus = doc.get_focussed_node_id();
        for &n in &nodes {
            doc.mutate().remove_node(n);
        }
        doc.mutate().insert_nodes_before(anchor, &nodes);
        // A move keeps the focus where it was.
        if let Some(f) = focus {
            if connected(doc, f) && doc.get_focussed_node_id() != Some(f) {
                doc.set_focus_to(f);
            }
        }
    }

    pub fn row_remove(&mut self, doc: &mut BaseDocument, list: NodeId, row: NodeId) {
        let Some(end) = self.row_end(list, row) else {
            return;
        };
        let mut nodes = vec![row];
        nodes.extend(between(doc, row, end));
        nodes.push(end);
        for &n in &nodes {
            let mut stack = vec![n];
            while let Some(x) = stack.pop() {
                self.sites.remove(&x);
                stack.extend(children(doc, x));
            }
        }
        drop_nodes(doc, &nodes);
        if let Some(rows) = self.rows.get_mut(&list) {
            rows.retain(|(s, _)| *s != row);
        }
    }

    /// The row of `list` that holds `node`.
    pub fn row_of(&self, doc: &BaseDocument, list: NodeId, node: NodeId) -> Option<NodeId> {
        let p = parent(doc, list)?;
        let rows = self.rows.get(&list)?;
        // The ancestor of the node that is a sibling of the rows.
        let mut at = node;
        loop {
            let up = parent(doc, at)?;
            if up == p {
                break;
            }
            at = up;
        }
        let siblings = children(doc, p);
        let i = siblings.iter().position(|c| *c == at)?;
        siblings[..=i]
            .iter()
            .rev()
            .copied()
            .find(|c| rows.iter().any(|(s, _)| s == c))
    }

    /// Makes the nodes of a row what `new` renders. With an empty `old` the
    /// row holds the page's own markup and is adopted as hydration adopts
    /// it (`adoptValue`); otherwise the difference between the renderings
    /// `old` and `new` is applied, which leaves every node that both have
    /// in place, with its focus and its input state.
    pub fn row_update(
        &mut self,
        doc: &mut BaseDocument,
        list: NodeId,
        row: NodeId,
        old: &str,
        new: &str,
    ) {
        let (Some(end), Some(p)) = (self.row_end(list, row), parent(doc, list)) else {
            return;
        };
        let (new_holder, new_nodes) = parse_fragment(doc, p, new);
        if old.is_empty() {
            let mut cursor = Cursor {
                parent: p,
                live: between(doc, row, end),
                at: 0,
                end: Some(end),
            };
            for &n in &new_nodes {
                self.adopt(doc, n, &mut cursor);
            }
            cursor.remove_rest(doc);
        } else {
            let (old_holder, old_nodes) = parse_fragment(doc, p, old);
            let live = between(doc, row, end);
            if !self.patch_children(doc, p, &live, Some(end), &old_nodes, &new_nodes) {
                // The nodes are not what the rendering before left: the
                // row is made anew.
                let fresh = between(doc, row, end);
                for &n in &fresh {
                    let mut stack = vec![n];
                    while let Some(x) = stack.pop() {
                        self.sites.remove(&x);
                        stack.extend(children(doc, x));
                    }
                }
                drop_nodes(doc, &fresh);
                let (holder, nodes) = parse_fragment(doc, p, new);
                doc.mutate().insert_nodes_before(end, &nodes);
                drop_holder(doc, holder);
                self.adopt_private(doc, &nodes);
            }
            drop_holder(doc, old_holder);
        }
        drop_holder(doc, new_holder);
    }

    /// One step of adoption: `v` is a node of the new rendering, the cursor
    /// is at the page's nodes.
    fn adopt(&mut self, doc: &mut BaseDocument, v: NodeId, c: &mut Cursor) {
        if is_text(doc, v) {
            let text = doc
                .get_node(v)
                .map(|n| n.text_content())
                .unwrap_or_default();
            c.skip_comments(doc);
            match c.peek() {
                Some(n) if !text.is_empty() && is_text(doc, n) => {
                    let have = doc
                        .get_node(n)
                        .map(|x| x.text_content())
                        .unwrap_or_default();
                    if have != text {
                        // A longer text node is split in a browser; one node
                        // with the text of both parts reads the same.
                        if !(have.len() > text.len() && have.starts_with(&text)) {
                            doc.mutate().set_node_text(n, &text);
                            c.at += 1;
                        } else {
                            c.split(doc, n, &text, &have);
                        }
                    } else {
                        c.at += 1;
                    }
                }
                _ => {
                    let t = doc.mutate().create_text_node(&text);
                    c.insert(doc, t);
                }
            }
            return;
        }
        if comment(doc, v).is_some() {
            // The markers of a region: new comments at the cursor.
            let t = doc.mutate().create_comment_node("");
            c.insert(doc, t);
            return;
        }
        if !is_element(doc, v) {
            return;
        }
        c.skip_comments(doc);
        let matches = c
            .peek()
            .is_some_and(|n| is_element(doc, n) && tag(doc, n).eq_ignore_ascii_case(&tag(doc, v)));
        if !matches {
            let copy = doc.mutate().deep_clone_node(v);
            c.insert(doc, copy);
            self.adopt_private(doc, &[copy]);
            return;
        }
        let Some(el) = c.peek() else { return };
        c.at += 1;
        // The props of the rendering are applied; what else the page's
        // element carries stays.
        let attrs: Vec<(String, String)> = doc
            .get_node(v)
            .and_then(|x| x.element_data())
            .map(|e| {
                e.attrs()
                    .iter()
                    .map(|a| (attr_label(&a.name), a.value.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        for (name, value) in attrs {
            if name.starts_with("krate:") {
                self.apply_private(doc, el, &name, Some(&value));
            } else if attribute(doc, el, &name).as_deref() != Some(value.as_str()) {
                set_attribute(doc, el, &name, &value);
            }
        }
        let mut inner = Cursor {
            parent: el,
            live: children(doc, el),
            at: 0,
            end: None,
        };
        for child in children(doc, v) {
            self.adopt(doc, child, &mut inner);
        }
        inner.remove_rest(doc);
    }

    /// Applies the difference between the child lists `old` and `new` of
    /// two renderings to `live`, the page's nodes for `old`. False when the
    /// page's nodes do not correspond to `old`.
    fn patch_children(
        &mut self,
        doc: &mut BaseDocument,
        parent_id: NodeId,
        live: &[NodeId],
        end: Option<NodeId>,
        old: &[NodeId],
        new: &[NodeId],
    ) -> bool {
        // Markers the page was built with are not part of a rendering, and
        // a text of the rendering may be several text nodes of the page.
        let mut units: Vec<Vec<NodeId>> = Vec::new();
        for &n in live {
            if comment(doc, n).is_some_and(|c| !c.is_empty()) {
                continue;
            }
            if is_text(doc, n) {
                if let Some(last) = units.last_mut() {
                    if is_text(doc, last[0]) {
                        last.push(n);
                        continue;
                    }
                }
            }
            units.push(vec![n]);
        }
        // An empty text of a rendering has no node in the markup it parses
        // to, so the page may hold one more empty text than `old`.
        units.retain(|u| {
            !(is_text(doc, u[0])
                && u.iter().all(|n| {
                    doc.get_node(*n)
                        .is_some_and(|x| x.text_content().is_empty())
                }))
        });
        if units.len() != old.len() {
            return false;
        }
        let kind = |doc: &BaseDocument, n: NodeId| -> (u8, String) {
            if is_text(doc, n) {
                (0, String::new())
            } else if comment(doc, n).is_some() {
                (1, String::new())
            } else {
                (2, tag(doc, n))
            }
        };
        for (u, o) in units.iter().zip(old) {
            if kind(doc, u[0]) != kind(doc, *o) {
                return false;
            }
        }
        // The common prefix and suffix stay; the middle is replaced unless
        // both sides have the same shape there.
        let same_shape = old.len() == new.len()
            && old
                .iter()
                .zip(new)
                .all(|(o, n)| kind(doc, *o) == kind(doc, *n));
        if same_shape {
            for ((u, o), n) in units.iter().zip(old).zip(new) {
                if !self.patch_node(doc, u, *o, *n) {
                    return false;
                }
            }
            return true;
        }
        let mut pre = 0;
        while pre < old.len() && pre < new.len() && kind(doc, old[pre]) == kind(doc, new[pre]) {
            pre += 1;
        }
        let mut suf = 0;
        while suf < old.len() - pre
            && suf < new.len() - pre
            && kind(doc, old[old.len() - 1 - suf]) == kind(doc, new[new.len() - 1 - suf])
        {
            suf += 1;
        }
        for i in 0..pre {
            if !self.patch_node(doc, &units[i], old[i], new[i]) {
                return false;
            }
        }
        for i in 0..suf {
            let (ui, oi, ni) = (units.len() - 1 - i, old.len() - 1 - i, new.len() - 1 - i);
            if !self.patch_node(doc, &units[ui], old[oi], new[ni]) {
                return false;
            }
        }
        let anchor = units.get(units.len() - suf).map(|u| u[0]).or(end);
        for u in &units[pre..units.len() - suf] {
            for &n in u {
                let mut stack = vec![n];
                while let Some(x) = stack.pop() {
                    self.sites.remove(&x);
                    stack.extend(children(doc, x));
                }
            }
            drop_nodes(doc, u);
        }
        let mut fresh = Vec::new();
        for &n in &new[pre..new.len() - suf] {
            fresh.push(doc.mutate().deep_clone_node(n));
        }
        if !fresh.is_empty() {
            match anchor {
                Some(a) => doc.mutate().insert_nodes_before(a, &fresh),
                None => doc.mutate().append_children(parent_id, &fresh),
            }
            self.adopt_private(doc, &fresh);
        }
        true
    }

    fn patch_node(
        &mut self,
        doc: &mut BaseDocument,
        live: &[NodeId],
        old: NodeId,
        new: NodeId,
    ) -> bool {
        let el = live[0];
        if is_text(doc, old) {
            let (a, b) = (
                doc.get_node(old)
                    .map(|n| n.text_content())
                    .unwrap_or_default(),
                doc.get_node(new)
                    .map(|n| n.text_content())
                    .unwrap_or_default(),
            );
            if a != b || live.len() > 1 {
                doc.mutate().set_node_text(el, &b);
                drop_nodes(doc, &live[1..]);
            }
            return true;
        }
        if comment(doc, old).is_some() {
            return true;
        }
        let read = |doc: &BaseDocument, n: NodeId| -> Vec<(String, String)> {
            doc.get_node(n)
                .and_then(|x| x.element_data())
                .map(|e| {
                    e.attrs()
                        .iter()
                        .map(|a| (attr_label(&a.name), a.value.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let (before, after) = (read(doc, old), read(doc, new));
        for (name, v) in &after {
            if before.iter().any(|(k, x)| k == name && x == v) {
                continue;
            }
            if name.starts_with("krate:") {
                self.apply_private(doc, el, name, Some(v));
            } else {
                set_attribute(doc, el, name, v);
            }
        }
        for (name, _) in &before {
            if after.iter().any(|(k, _)| k == name) {
                continue;
            }
            if name.starts_with("krate:") {
                self.apply_private(doc, el, name, None);
            } else {
                remove_attribute(doc, el, name);
            }
        }
        let live_kids = children(doc, el);
        let (old_kids, new_kids) = (children(doc, old), children(doc, new));
        self.patch_children(doc, el, &live_kids, None, &old_kids, &new_kids)
    }
}

/// Where adoption is in the page's nodes.
struct Cursor {
    parent: NodeId,
    live: Vec<NodeId>,
    at: usize,
    end: Option<NodeId>,
}

impl Cursor {
    fn peek(&self) -> Option<NodeId> {
        self.live.get(self.at).copied()
    }

    fn skip_comments(&mut self, doc: &BaseDocument) {
        while self.peek().is_some_and(|n| comment(doc, n).is_some()) {
            self.at += 1;
        }
    }

    fn insert(&mut self, doc: &mut BaseDocument, node: NodeId) {
        match self.peek().or(self.end) {
            Some(anchor) => doc.mutate().insert_nodes_before(anchor, &[node]),
            None => doc.mutate().append_children(self.parent, &[node]),
        }
        self.live.insert(self.at, node);
        self.at += 1;
    }

    /// `splitText`: the node keeps `head`, a new node after it the rest.
    fn split(&mut self, doc: &mut BaseDocument, node: NodeId, head: &str, whole: &str) {
        doc.mutate().set_node_text(node, head);
        let rest = doc.mutate().create_text_node(&whole[head.len()..]);
        self.at += 1;
        match self.peek().or(self.end) {
            Some(anchor) => doc.mutate().insert_nodes_before(anchor, &[rest]),
            None => doc.mutate().append_children(self.parent, &[rest]),
        }
        self.live.insert(self.at, rest);
    }

    fn remove_rest(&mut self, doc: &mut BaseDocument) {
        let rest: Vec<NodeId> = self.live.drain(self.at..).collect();
        drop_nodes(doc, &rest);
    }
}

/// The pixel size an image file declares, without decoding it. Zero for a
/// format not known here.
pub fn image_size(b: &[u8]) -> (u32, u32) {
    let be16 = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]) as u32;
    let le16 = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u32;
    let le24 = |i: usize| b[i] as u32 | (b[i + 1] as u32) << 8 | (b[i + 2] as u32) << 16;
    if b.len() >= 24 && b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return (
            u32::from_be_bytes([b[16], b[17], b[18], b[19]]),
            u32::from_be_bytes([b[20], b[21], b[22], b[23]]),
        );
    }
    if b.len() >= 10 && (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")) {
        return (le16(6), le16(8));
    }
    if b.len() >= 30 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" {
        return match &b[12..16] {
            b"VP8 " => (le16(26) & 0x3fff, le16(28) & 0x3fff),
            b"VP8L" => {
                let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
                ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
            }
            b"VP8X" => (le24(24) + 1, le24(27) + 1),
            _ => (0, 0),
        };
    }
    if b.len() >= 4 && b[0] == 0xff && b[1] == 0xd8 {
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xff {
                i += 1;
                continue;
            }
            let marker = b[i + 1];
            if (0xc0..=0xcf).contains(&marker) && marker != 0xc4 && marker != 0xc8 && marker != 0xcc
            {
                return (be16(i + 7), be16(i + 5));
            }
            if marker == 0xff || (0xd0..=0xd9).contains(&marker) {
                i += 2;
                continue;
            }
            i += 2 + be16(i + 2) as usize;
        }
        return (0, 0);
    }
    // SVG: the size attributes of the root, else the default object size.
    let head = String::from_utf8_lossy(&b[..b.len().min(2048)]);
    if let Some(at) = head.find("<svg") {
        let tag = &head[at..head[at..].find('>').map(|e| at + e).unwrap_or(head.len())];
        let attr = |name: &str| -> Option<f32> {
            let i = tag.find(&format!(" {name}=\""))? + name.len() + 3;
            let rest = &tag[i..];
            let value = &rest[..rest.find('"')?];
            value.trim_end_matches("px").parse().ok()
        };
        let view = tag.find(" viewBox=\"").and_then(|i| {
            let rest = &tag[i + 10..];
            let parts: Vec<f32> = rest[..rest.find('"')?]
                .split([' ', ','])
                .filter_map(|p| p.parse().ok())
                .collect();
            (parts.len() == 4).then(|| (parts[2], parts[3]))
        });
        let w = attr("width").or(view.map(|v| v.0)).unwrap_or(300.0);
        let h = attr("height").or(view.map(|v| v.1)).unwrap_or(150.0);
        return (w.round() as u32, h.round() as u32);
    }
    (0, 0)
}

const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

fn esc(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            // In attributes too, as Chromium writes them.
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if attr => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

/// The markup of what an element holds (`innerHTML`).
pub fn inner_html(doc: &BaseDocument, id: NodeId, out: &mut String) {
    let from = template_contents(doc, id).unwrap_or(id);
    let raw = matches!(tag(doc, id).as_str(), "script" | "style");
    for child in children(doc, from) {
        write_node(doc, child, raw, false, out);
    }
}

/// The markup of a node with itself (`outerHTML`).
pub fn outer_html(doc: &BaseDocument, id: NodeId, out: &mut String) {
    let raw = parent(doc, id).is_some_and(|p| matches!(tag(doc, p).as_str(), "script" | "style"));
    write_node(doc, id, raw, false, out);
}

fn write_node(doc: &BaseDocument, id: NodeId, raw: bool, sorted: bool, out: &mut String) {
    let Some(node) = doc.get_node(id) else { return };
    match &node.data {
        NodeData::Text(text) => {
            if raw {
                out.push_str(&text.content);
            } else {
                esc(&text.content, false, out);
            }
        }
        NodeData::Comment { contents } => {
            out.push_str("<!--");
            out.push_str(contents);
            out.push_str("-->");
        }
        NodeData::Element(el) => {
            let name = &*el.name.local;
            if sorted
                && name == "script"
                && el.attr(local_name!("type")) == Some("speculationrules")
            {
                return;
            }
            out.push('<');
            out.push_str(name);
            let mut attrs: Vec<(String, String)> = el
                .attrs()
                .iter()
                .map(|a| (attr_label(&a.name), a.value.to_string()))
                .collect();
            if sorted {
                attrs.sort_by(|a, b| a.0.cmp(&b.0));
            }
            for (k, v) in attrs {
                out.push(' ');
                out.push_str(&k);
                out.push_str("=\"");
                if sorted {
                    esc(&v.replace(crate::ORIGIN, "ORIGIN"), true, out);
                } else {
                    esc(&v, true, out);
                }
                out.push('"');
            }
            out.push('>');
            if el.name.ns == ns!(html) && VOID.contains(&name) {
                return;
            }
            if sorted && name == "noscript" {
                out.push_str("</noscript>");
                return;
            }
            let from = el.template_contents.unwrap_or(id);
            let raw = !sorted && matches!(name, "script" | "style");
            for child in children(doc, from) {
                write_node(doc, child, raw, sorted, out);
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
        _ => {}
    }
}

/// The document as the differential tests compare it (`snapshot.js` of
/// `tools/scriptdiff`): attributes sorted by name, the origin replaced,
/// speculation rules and the content of `noscript` left out.
pub fn snapshot_html(doc: &BaseDocument) -> String {
    let mut out = String::new();
    if let Some(root) = doc.try_root_element() {
        write_node(doc, root.id, false, true, &mut out);
    }
    out
}

/// Every element in document order, as `querySelectorAll('*')` lists them.
pub fn all_elements(doc: &BaseDocument) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![doc.root_node().id];
    while let Some(id) = stack.pop() {
        if let Some(node) = doc.get_node(id) {
            if let Some(el) = node.element_data() {
                let rules = &*el.name.local == "script"
                    && el.attr(local_name!("type")) == Some("speculationrules");
                if !rules {
                    out.push(id);
                }
            }
            for &c in node.children.iter().rev() {
                stack.push(c);
            }
        }
    }
    out
}

/// Selects the whole text of a text control (`select()`).
pub fn select_all(doc: &mut BaseDocument, id: NodeId) {
    doc.with_text_input(id, |mut driver| driver.select_all());
}

/// The selected text of a text control, when the selection is not empty.
pub fn selected_text(doc: &BaseDocument, id: NodeId) -> Option<String> {
    let input = doc.get_node(id)?.element_data()?.text_input_data()?;
    input.editor.selected_text().map(str::to_string)
}
