//! Short questions about the elements of a document.

use blitz_dom::{BaseDocument, CopyStyleGetters, NodeId};
use style::computed_values::visibility::T as Visibility;
use style::values::specified::box_::{DisplayInside, DisplayOutside};

pub fn attr<'a>(doc: &'a BaseDocument, id: NodeId, name: &str) -> Option<&'a str> {
    let attrs = doc.get_node(id)?.element_data()?.attrs();
    let found = attrs.iter().find(|a| &*a.name.local == name)?;
    Some(&found.value)
}

pub fn has_attr(doc: &BaseDocument, id: NodeId, name: &str) -> bool {
    attr(doc, id, name).is_some()
}

/// An attribute of HTML that is true by being there.
pub fn attr_flag(doc: &BaseDocument, id: NodeId, name: &str) -> bool {
    has_attr(doc, id, name)
}

/// The value of an attribute, unless it is empty or white space.
pub fn text_attr<'a>(doc: &'a BaseDocument, id: NodeId, name: &str) -> Option<&'a str> {
    attr(doc, id, name).map(str::trim).filter(|v| !v.is_empty())
}

pub fn is_true(doc: &BaseDocument, id: NodeId, name: &str) -> bool {
    attr(doc, id, name).is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// The tag of an element, empty for anything else.
pub fn tag(doc: &BaseDocument, id: NodeId) -> &str {
    let el = doc.get_node(id).and_then(|n| n.element_data());
    el.map_or("", |el| &el.name.local)
}

pub fn is_element(doc: &BaseDocument, id: NodeId) -> bool {
    doc.get_node(id).is_some_and(|n| n.is_element())
}

/// The elements around one, the nearest first.
pub fn ancestors(doc: &BaseDocument, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    let up = |id: NodeId| doc.get_node(id).and_then(|n| n.parent);
    let shadow_root = |id: NodeId| doc.get_node(id).is_some_and(|n| n.is_shadow_root());
    std::iter::successors(up(id), move |id| up(*id))
        .filter(move |id| is_element(doc, *id) && !shadow_root(*id))
}

/// The elements directly in one.
pub fn elements(doc: &BaseDocument, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    let children = doc
        .get_node(id)
        .map(|n| &n.children[..])
        .unwrap_or_default();
    children.iter().copied().filter(|c| is_element(doc, *c))
}

/// What is in an element as it is shown: with the content of the style sheet
/// before and after it.
pub fn content(doc: &BaseDocument, id: NodeId) -> Vec<NodeId> {
    let Some(node) = doc.get_node(id) else {
        return Vec::new();
    };
    // The flat tree: what a shadow tree and its slots show.
    let own = node.flat_children().iter().copied();
    node.before()
        .into_iter()
        .chain(own)
        .chain(node.after())
        .collect()
}

/// Whether an element makes boxes, or could if it had something in it.
pub fn rendered(doc: &BaseDocument, id: NodeId) -> bool {
    doc.get_node(id)
        .and_then(|n| n.primary_styles().map(|s| !s.get_box().display.is_none()))
        .unwrap_or(false)
}

/// The same for the element and all around it.
pub fn shown(doc: &BaseDocument, id: NodeId) -> bool {
    rendered(doc, id) && visible(doc, id) && ancestors(doc, id).all(|a| rendered(doc, a))
}

pub fn visible(doc: &BaseDocument, id: NodeId) -> bool {
    let node = doc.get_node(id);
    node.and_then(|n| {
        n.primary_styles()
            .map(|s| s.clone_visibility() == Visibility::Visible)
    })
    .unwrap_or(false)
}

/// Whether an element starts a new line, so that a space is due between it and
/// what is before it.
pub fn is_block(doc: &BaseDocument, id: NodeId) -> bool {
    let Some(style) = doc
        .get_node(id)
        .and_then(|n| n.primary_styles().map(|s| s.clone()))
    else {
        return false;
    };
    let display = style.get_box().display;
    let inline = display.outside() == DisplayOutside::Inline
        || (display.outside() == DisplayOutside::None
            && display.inside() == DisplayInside::Contents);
    !inline
        || display.inside() != DisplayInside::Flow && display.inside() != DisplayInside::Contents
}

/// Whether white space between two things on a line is needed to tell them apart:
/// there is text or a picture on both sides, and not a control or a box, which are
/// read on their own.
pub fn joins(doc: &BaseDocument, parent: NodeId, text: NodeId) -> bool {
    fn reads(doc: &BaseDocument, id: NodeId, last: bool) -> Option<bool> {
        let node = doc.get_node(id)?;
        if let Some(text) = node.text_data() {
            let space = |c: char| c.is_whitespace();
            let text = &text.content;
            let blank = if last {
                text.ends_with(space)
            } else {
                text.starts_with(space)
            };
            return (!text.is_empty()).then_some(!blank);
        }
        if !node.is_element() || !rendered(doc, id) {
            return None;
        }
        if matches!(tag(doc, id), "img" | "svg" | "canvas") {
            return Some(true);
        }
        if tag(doc, id) == "br" || is_block(doc, id) || crate::focusable(doc, id).is_some() {
            return Some(false);
        }
        let inside = content(doc, id);
        if last {
            inside.into_iter().rev().find_map(|c| reads(doc, c, last))
        } else {
            inside.into_iter().find_map(|c| reads(doc, c, last))
        }
    }
    let side = |last: bool| {
        let (mut parent, mut at) = (parent, text);
        loop {
            let all = content(doc, parent);
            let Some(place) = all.iter().position(|c| *c == at) else {
                return false;
            };
            let found = if last {
                all[..place].iter().rev().find_map(|c| reads(doc, *c, last))
            } else {
                all[place + 1..].iter().find_map(|c| reads(doc, *c, last))
            };
            if let Some(found) = found {
                return found;
            }
            // Past the edge of something on the same line.
            if is_block(doc, parent) {
                return false;
            }
            at = parent;
            let Some(up) = doc.get_node(parent).and_then(|n| n.parent) else {
                return false;
            };
            parent = up;
        }
    };
    side(true) && side(false)
}

/// The elements named by an attribute with ids.
pub fn by_ids(doc: &BaseDocument, id: NodeId, name: &str) -> Vec<NodeId> {
    let Some(ids) = attr(doc, id, name) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for found in ids
        .split_ascii_whitespace()
        .filter_map(|i| doc.get_element_by_id(i))
    {
        if !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

/// Text with every run of white space as one space and none around it.
pub fn squeeze(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split(|c: char| c.is_whitespace() && c != '\u{a0}') {
        if !word.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}
