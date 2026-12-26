//! HTML in: fragments and whole documents parsed into detached trees of a
//! page's own node arena (`DOMParser`, `createContextualFragment` and the
//! like), for both page logic tiers.

use blitz_dom::{Attribute, BaseDocument, DocumentMutator, NodeId, QualName};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tokenizer::TokenizerOpts;
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilderOpts, TreeSink};
use html5ever::{local_name, ns, ParseOpts};
use std::borrow::Cow;
use std::cell::{Ref, RefCell, RefMut};

/// The name of the element that stands for a fragment (the engine's own
/// convention for template contents).
pub const FRAGMENT: &str = "#document-fragment";
/// The name of the element that stands for a document made by `DOMParser`.
pub const DOCUMENT: &str = "#document";

pub fn holder(m: &mut DocumentMutator<'_>, name: &str) -> NodeId {
    m.create_element(QualName::new(None, ns!(html), name.into()), Vec::new())
}

/// A tree sink like the engine's, but rooted in a detached node instead of
/// the page's document node.
struct Sink<'m, 'doc> {
    m: RefCell<&'m mut DocumentMutator<'doc>>,
    root: NodeId,
}

impl<'m, 'doc> Sink<'m, 'doc> {
    fn m(&self) -> RefMut<'_, &'m mut DocumentMutator<'doc>> {
        self.m.borrow_mut()
    }
}

fn attr(a: html5ever::Attribute) -> Attribute {
    Attribute {
        name: a.name,
        value: a.value.to_string(),
    }
}

impl<'m, 'doc> TreeSink for Sink<'m, 'doc> {
    type Output = ();
    type Handle = NodeId;
    type ElemName<'a>
        = Ref<'a, QualName>
    where
        Self: 'a;

    fn finish(self) {}

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> NodeId {
        self.root
    }

    fn elem_name<'a>(&'a self, target: &'a NodeId) -> Self::ElemName<'a> {
        Ref::map(self.m.borrow(), |m| {
            m.element_name(*target)
                .expect("elem_name of a node that is not an element")
        })
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<html5ever::Attribute>,
        _flags: ElementFlags,
    ) -> NodeId {
        let attrs = attrs.into_iter().map(attr).collect();
        self.m().create_element(name, attrs)
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        self.m().create_comment_node(&text)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> NodeId {
        self.m().create_comment_node("")
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        match child {
            NodeOrText::AppendNode(id) => self.m().append_children(*parent, &[id]),
            NodeOrText::AppendText(text) => {
                let last = self.m().last_child_id(*parent);
                let joined = match last {
                    Some(id) => self.m().append_text_to_node(id, &text).is_ok(),
                    None => false,
                };
                if !joined {
                    let new = self.m().create_text_node(&text);
                    self.m().append_children(*parent, &[new]);
                }
            }
        }
    }

    fn append_before_sibling(&self, sibling: &NodeId, new_node: NodeOrText<NodeId>) {
        match new_node {
            NodeOrText::AppendNode(id) => self.m().insert_nodes_before(*sibling, &[id]),
            NodeOrText::AppendText(text) => {
                let previous = self.m().previous_sibling_id(*sibling);
                let joined = match previous {
                    Some(id) => self.m().append_text_to_node(id, &text).is_ok(),
                    None => false,
                };
                if !joined {
                    let new = self.m().create_text_node(&text);
                    self.m().insert_nodes_before(*sibling, &[new]);
                }
            }
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        prev_element: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        if self.m().node_has_parent(*element) {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        self.m().template_contents(*target)
    }

    fn same_node(&self, x: &NodeId, y: &NodeId) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<html5ever::Attribute>) {
        let attrs = attrs.into_iter().map(attr).collect();
        self.m().add_attrs_if_missing(*target, attrs);
    }

    fn remove_from_parent(&self, target: &NodeId) {
        self.m().remove_node(*target);
    }

    fn reparent_children(&self, old_parent: &NodeId, new_parent: &NodeId) {
        self.m().reparent_children(*old_parent, *new_parent);
    }
}

fn opts() -> ParseOpts {
    ParseOpts {
        tokenizer: TokenizerOpts::default(),
        tree_builder: TreeBuilderOpts {
            exact_errors: false,
            // Scripts run in this document, so `noscript` holds text.
            scripting_enabled: true,
            iframe_srcdoc: false,
            drop_doctype: true,
            quirks_mode: QuirksMode::NoQuirks,
        },
    }
}

/// Build the live page as HTML. Blitz sniffs the whole first line for
/// "xhtml", including links such as "#indexhtml" in a minified HTML page.
/// XML parsing there loses HTML namespaces, browser defaults and templates.
pub(crate) fn page(html: &str, config: blitz_dom::DocumentConfig, path: &str) -> BaseDocument {
    if path.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("xhtml") || ext.eq_ignore_ascii_case("xht")
    }) {
        return blitz_html::HtmlDocument::from_xml(html, config).into_inner();
    }
    let mut doc = BaseDocument::new(config);
    {
        let mut mutator = doc.mutate();
        let sink = blitz_html::DocumentHtmlParser::new(&mut mutator);
        let mut options = opts();
        // Match the live page's existing handling of noscript.
        options.tree_builder.scripting_enabled = false;
        html5ever::parse_document(sink, options).one(html);
    }
    doc
}

/// Parses `html` as the children of an element like `context` and returns a
/// new detached fragment node that holds them.
pub fn fragment(doc: &mut BaseDocument, context: Option<NodeId>, html: &str) -> NodeId {
    let name = context
        .and_then(|id| doc.get_node(id))
        .and_then(|n| n.element_data())
        .map(|el| el.name.clone())
        .filter(|name| !name.local.starts_with('#'))
        .unwrap_or_else(|| QualName::new(None, ns!(html), local_name!("div")));
    let mut m = doc.mutate();
    let root = holder(&mut m, DOCUMENT);
    let out = holder(&mut m, FRAGMENT);
    let ctx = m.create_element(name, Vec::new());
    {
        let sink = Sink {
            m: RefCell::new(&mut m),
            root,
        };
        html5ever::driver::parse_fragment_for_element(sink, opts(), ctx, false, None)
            .from_utf8()
            .read_from(&mut html.as_bytes())
            .unwrap();
    }
    // The parser builds under a root element it appends to the document.
    if let Some(built) = m.last_child_id(root) {
        m.reparent_children(built, out);
    }
    m.remove_and_drop_node(root);
    m.remove_and_drop_node(ctx);
    out
}

/// Parses a whole document into a detached `#document` node.
pub fn document(doc: &mut BaseDocument, html: &str) -> NodeId {
    let mut m = doc.mutate();
    let root = holder(&mut m, DOCUMENT);
    let sink = Sink {
        m: RefCell::new(&mut m),
        root,
    };
    html5ever::parse_document(sink, opts())
        .from_utf8()
        .read_from(&mut html.as_bytes())
        .unwrap();
    root
}
