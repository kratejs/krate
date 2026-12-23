//! A part of the document as HTML for the clipboard, and what of the HTML of another
//! program may come in.

use super::{rich, sel};
use blitz_dom::live::Place;
use blitz_dom::{ns, BaseDocument, NodeId};

const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
];

/// Elements that come in without what is in them.
const NEVER: [&str; 16] = [
    "script", "style", "link", "meta", "title", "head", "base", "iframe", "object", "embed", "frame", "frameset", "template",
    "noscript", "form", "applet",
];

fn escape(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if attribute => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn open(doc: &BaseDocument, node: NodeId, out: &mut String) {
    let Some(el) = doc.get_node(node).and_then(|n| n.element_data()) else {
        return;
    };
    out.push('<');
    out.push_str(&el.name.local);
    for a in el.attrs() {
        let name = &*a.name.local;
        if name == "contenteditable" || name.starts_with("on") {
            continue;
        }
        // Addresses that another program can follow too.
        let mut value = a.value.to_string();
        if matches!(name, "href" | "src") && !value.starts_with('#') && !value.starts_with("data:") {
            if let Ok(whole) = doc.base_url().join(&value) {
                value = whole.to_string();
            }
        }
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape(&value, true, out);
        out.push('"');
    }
    out.push('>');
}

fn close(doc: &BaseDocument, node: NodeId, out: &mut String) {
    let Some(el) = doc.get_node(node).and_then(|n| n.element_data()) else {
        return;
    };
    if el.name.ns == ns!(html) && VOID.contains(&&*el.name.local) {
        return;
    }
    out.push_str("</");
    out.push_str(&el.name.local);
    out.push('>');
}

fn write(doc: &BaseDocument, node: NodeId, from: Place, to: Place, out: &mut String) {
    use std::cmp::Ordering::{Greater, Less};
    let Some(n) = doc.get_node(node) else { return };
    if let Some(t) = n.text_data() {
        let len = super::length(doc, node);
        let a = if from.node == node { from.offset } else { 0 };
        let b = if to.node == node { to.offset } else { len };
        let text = &t.content;
        let part = &text[super::words::byte_of(text, a)..super::words::byte_of(text, b.max(a))];
        escape(part, false, out);
        return;
    }
    if !n.is_element() || matches!(rich::tag(doc, node), "script" | "style" | "template") || super::flow::hidden(doc, node) {
        return;
    }
    open(doc, node, out);
    for (i, kid) in n.children.iter().enumerate() {
        let front = Place { node, offset: i };
        let after = Place { node, offset: i + 1 };
        if sel::compare(doc, front, to) == Less && sel::compare(doc, after, from) == Greater {
            write(doc, *kid, from, to, out);
        }
    }
    close(doc, node, out);
}

/// What is between two places, inside the elements that give it its look.
pub fn between(doc: &BaseDocument, from: Place, to: Place) -> String {
    let mut common = from.node;
    while !doc.is_inside(to.node, common) {
        match doc.get_node(common).and_then(|n| n.parent) {
            Some(up) => common = up,
            None => break,
        }
    }
    // A part of one line keeps its formatting and its heading.
    let mut around = Vec::new();
    let mut at = Some(common);
    while let Some(id) = at {
        let t = rich::tag(doc, id);
        if matches!(
            t,
            "a" | "b" | "strong" | "i" | "em" | "u" | "s" | "strike" | "del" | "ins" | "sub" | "sup" | "code" | "kbd" | "mark"
                | "small" | "span" | "font" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "pre" | "ul" | "ol"
        ) && id != common
        {
            around.push(id);
        }
        at = doc.get_node(id).and_then(|n| n.parent);
        if at.is_some_and(|up| super::edit_attribute(doc, up).is_some()) {
            break;
        }
    }
    let mut out = String::new();
    for id in around.iter().rev() {
        open(doc, *id, &mut out);
    }
    let whole = rich::tag(doc, common);
    let bare = matches!(whole, "" | "html" | "body" | "div" | "main" | "section" | "article" | "td" | "th" | "tr" | "tbody") || super::edit_attribute(doc, common).is_some();
    if bare && doc.get_node(common).is_some_and(|n| n.is_element()) {
        let mut inner = String::new();
        write(doc, common, from, to, &mut inner);
        // Without the element itself.
        let start = inner.find('>').map_or(0, |i| i + 1);
        let end = inner.rfind("</").unwrap_or(inner.len()).max(start);
        out.push_str(&inner[start..end]);
    } else {
        write(doc, common, from, to, &mut out);
    }
    for id in &around {
        close(doc, *id, &mut out);
    }
    out
}

/// Takes out of a parsed fragment what must not come into a page: scripts, handlers of
/// events, addresses that run something, and what programs put around it.
pub fn clean(doc: &mut BaseDocument, root: NodeId) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        for kid in crate::dom::children(doc, id) {
            let Some(n) = doc.get_node(kid) else { continue };
            let gone = match n.element_data() {
                Some(el) => NEVER.contains(&&*el.name.local),
                None => n.text_data().is_none(),
            };
            if gone {
                // A form goes, what is in it stays.
                if rich::tag(doc, kid) == "form" {
                    for inner in crate::dom::children(doc, kid) {
                        doc.mutate().insert_nodes_before(kid, &[inner]);
                        stack.push(id);
                    }
                }
                doc.mutate().remove_and_drop_node(kid);
                continue;
            }
            let bad: Vec<String> = n
                .element_data()
                .map(|el| {
                    let attrs = el.attrs().iter();
                    let bad = attrs.filter(|a| {
                        let name = a.name.local.to_ascii_lowercase();
                        let runs = a.value.trim_start().to_ascii_lowercase().replace(['\t', '\n', '\r'], "").starts_with("javascript:");
                        name.starts_with("on") || &*name == "srcdoc" || runs || &*name == "contenteditable"
                    });
                    bad.map(|a| crate::dom::attr_label(&a.name)).collect()
                })
                .unwrap_or_default();
            for name in bad {
                crate::dom::remove_attribute(doc, kid, &name);
            }
            stack.push(kid);
        }
    }
}

/// The part of the HTML of the clipboard that was selected in the other program.
pub fn selected_part(html: &str) -> &str {
    let start = html.find("<!--StartFragment-->").map(|i| i + 20);
    let end = html.find("<!--EndFragment-->");
    match (start, end) {
        (Some(a), Some(b)) if a <= b => &html[a..b],
        _ => html,
    }
}
