//! HTML in and out for scripts: fragments and whole documents parsed into
//! detached trees of the page's own node arena (`krate_doc::parse`), and the
//! serialization that `innerHTML` reads.

use blitz_dom::{BaseDocument, NodeData, NodeId, QualName};
use html5ever::{local_name, ns};
pub use krate_doc::parse::{document, fragment, holder, DOCUMENT, FRAGMENT};
use std::borrow::Cow;

const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];
const RAW_TEXT: &[&str] = &[
    "style",
    "script",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "plaintext",
    "noscript",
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

/// The qualified name of an attribute as scripts see it.
pub fn attr_name(name: &QualName) -> Cow<'_, str> {
    match &name.prefix {
        Some(prefix) if !prefix.is_empty() => Cow::Owned(format!("{prefix}:{}", name.local)),
        _ => Cow::Borrowed(&*name.local),
    }
}

/// The children of a node as scripts see them. The engine keeps the label
/// of a button-like `input` as a text child; the DOM has none.
pub fn kids(doc: &BaseDocument, id: NodeId) -> &[NodeId] {
    match doc.get_node(id) {
        Some(node) => match &node.data {
            NodeData::Element(el) if el.name.local == local_name!("input") => &[],
            _ => &node.children,
        },
        None => &[],
    }
}

/// The HTML fragment serialization of a node's children.
pub fn inner_html(doc: &BaseDocument, id: NodeId, out: &mut String) {
    let Some(node) = doc.get_node(id) else {
        return;
    };
    let mut from = id;
    let mut raw = false;
    if let Some(el) = node.element_data() {
        if el.name.local == local_name!("template") {
            match el.template_contents {
                Some(contents) => from = contents,
                None => return,
            }
        }
        raw = el.name.ns == ns!(html) && RAW_TEXT.contains(&&*el.name.local);
    }
    for &child in kids(doc, from) {
        write_node(doc, child, raw, out);
    }
}

pub fn outer_html(doc: &BaseDocument, id: NodeId, out: &mut String) {
    write_node(doc, id, false, out);
}

fn write_node(doc: &BaseDocument, id: NodeId, raw: bool, out: &mut String) {
    let Some(node) = doc.get_node(id) else {
        return;
    };
    match &node.data {
        NodeData::Text(text) => {
            if raw {
                out.push_str(&text.content);
            } else {
                escape(&text.content, false, out);
            }
        }
        NodeData::Comment { contents } => {
            out.push_str("<!--");
            out.push_str(contents);
            out.push_str("-->");
        }
        NodeData::Element(el) => {
            let name = &*el.name.local;
            if name.starts_with('#') {
                for &child in kids(doc, id) {
                    write_node(doc, child, false, out);
                }
                return;
            }
            out.push('<');
            out.push_str(name);
            for a in el.attrs() {
                out.push(' ');
                out.push_str(&attr_name(&a.name));
                out.push_str("=\"");
                escape(&a.value, true, out);
                out.push('"');
            }
            out.push('>');
            if el.name.ns == ns!(html) && VOID.contains(&name) {
                return;
            }
            inner_html(doc, id, out);
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
        _ => {}
    }
}
