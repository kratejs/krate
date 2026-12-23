//! `Host` for a `krate_doc` document in the same program.
//!
//! Tests and tools run compiled pages on it. The native renderer has its own,
//! with what is outside the document: the first place of each operation here
//! is where that one starts from.

use blitz_dom::{BaseDocument, NodeData, NodeId, QualName};
use krate_doc::{Doc, dom as d, parse, toplayer};
use krate_logic_abi::{Host, Node, inserted};
use std::cell::RefCell;

pub struct DocHost {
    doc: RefCell<Doc>,
    url: RefCell<url::Url>,
    state: RefCell<Option<String>>,
    started: std::time::Instant,
}

fn id(n: Node) -> NodeId {
    NodeId::from_u64(n.0)
}
fn out(id: NodeId) -> Node {
    Node(id.as_u64())
}

/// The engine keeps the label of an input as a child; pages see none.
fn kids(doc: &BaseDocument, id: NodeId) -> &[NodeId] {
    match doc.get_node(id) {
        Some(n) if n.element_data().is_some_and(|e| &*e.name.local == "input") => &[],
        Some(n) => &n.children,
        None => &[],
    }
}

fn node_type(doc: &BaseDocument, id: NodeId) -> u32 {
    match doc.get_node(id).map(|n| &n.data) {
        Some(NodeData::Text(_)) => 3,
        Some(NodeData::Comment { .. }) => 8,
        Some(NodeData::Document(_)) => 9,
        Some(NodeData::Element(e) | NodeData::AnonymousBlock(e)) => match &*e.name.local {
            parse::FRAGMENT => 11,
            parse::DOCUMENT => 9,
            _ => 1,
        },
        None => 0,
    }
}

fn sibling(doc: &BaseDocument, id: NodeId, by: isize, elements: bool) -> Option<NodeId> {
    let list = kids(doc, d::parent(doc, id)?);
    let mut i = list.iter().position(|c| *c == id)? as isize + by;
    loop {
        let c = *list.get(usize::try_from(i).ok()?)?;
        if !elements || d::is_element(doc, c) {
            return Some(c);
        }
        i += by;
    }
}

fn text_of(doc: &BaseDocument, id: NodeId, out: &mut String) {
    for c in kids(doc, id) {
        match doc.get_node(*c).map(|n| &n.data) {
            Some(NodeData::Text(t)) => out.push_str(&t.content),
            Some(NodeData::Element(_)) => text_of(doc, *c, out),
            _ => {}
        }
    }
}

fn data(doc: &BaseDocument, id: NodeId) -> Option<String> {
    match doc.get_node(id).map(|n| &n.data)? {
        NodeData::Text(t) => Some(t.content.to_string()),
        NodeData::Comment { contents } => Some(contents.to_string()),
        _ => None,
    }
}

fn contains(doc: &BaseDocument, a: NodeId, b: NodeId) -> bool {
    let mut at = Some(b);
    while let Some(id) = at {
        if id == a {
            return true;
        }
        at = d::parent(doc, id);
    }
    false
}

fn parts(u: &url::Url) -> Vec<String> {
    let host = u.host_str().unwrap_or("");
    let port = u.port().map_or(String::new(), |p| p.to_string());
    let mark = |c: char, s: Option<&str>| match s {
        Some(s) if !s.is_empty() => format!("{c}{s}"),
        _ => String::new(),
    };
    vec![
        u.to_string(),
        format!("{}:", u.scheme()),
        if port.is_empty() {
            host.to_string()
        } else {
            format!("{host}:{port}")
        },
        host.to_string(),
        port,
        u.path().to_string(),
        mark('?', u.query()),
        mark('#', u.fragment()),
        u.origin().ascii_serialization(),
    ]
}

impl DocHost {
    /// A page at an address; `None` when it is none.
    pub fn new(doc: Doc, url: &str) -> Option<Self> {
        Some(DocHost {
            doc: RefCell::new(doc),
            url: RefCell::new(url::Url::parse(url).ok()?),
            state: RefCell::default(),
            started: std::time::Instant::now(),
        })
    }

    fn with<R>(&self, f: impl FnOnce(&mut BaseDocument) -> R) -> R {
        f(self.doc.borrow_mut().inner_mut())
    }
}

impl Host for DocHost {
    fn node_type(&self, n: Node) -> u32 {
        self.with(|doc| node_type(doc, id(n)))
    }
    fn local_name(&self, n: Node) -> String {
        self.with(|doc| d::tag(doc, id(n)))
    }
    fn namespace(&self, n: Node) -> String {
        self.with(|doc| {
            let e = doc.get_node(id(n)).and_then(|n| n.element_data());
            e.map(|e| e.name.ns.to_string()).unwrap_or_default()
        })
    }
    fn document(&self) -> Node {
        self.with(|doc| out(doc.root_node().id))
    }
    fn root_element(&self) -> Option<Node> {
        self.with(|doc| doc.try_root_element().map(|n| out(n.id)))
    }
    fn parent(&self, n: Node) -> Option<Node> {
        self.with(|doc| d::parent(doc, id(n)).map(out))
    }
    fn child_count(&self, n: Node, elements: bool) -> u32 {
        self.with(|doc| {
            let k = kids(doc, id(n));
            if elements {
                k.iter().filter(|c| d::is_element(doc, **c)).count() as u32
            } else {
                k.len() as u32
            }
        })
    }
    fn child_at(&self, n: Node, index: u32, elements: bool) -> Option<Node> {
        self.with(|doc| {
            let mut k = kids(doc, id(n)).iter().copied();
            let c = if elements {
                k.filter(|c| d::is_element(doc, *c)).nth(index as usize)
            } else {
                k.nth(index as usize)
            };
            c.map(out)
        })
    }
    fn children(&self, n: Node) -> Vec<Node> {
        self.with(|doc| kids(doc, id(n)).iter().copied().map(out).collect())
    }
    fn first_child(&self, n: Node, elements: bool) -> Option<Node> {
        self.child_at(n, 0, elements)
    }
    fn last_child(&self, n: Node, elements: bool) -> Option<Node> {
        self.with(|doc| {
            let k = kids(doc, id(n));
            k.iter()
                .rev()
                .copied()
                .find(|c| !elements || d::is_element(doc, *c))
                .map(out)
        })
    }
    fn next_sibling(&self, n: Node, elements: bool) -> Option<Node> {
        self.with(|doc| sibling(doc, id(n), 1, elements).map(out))
    }
    fn previous_sibling(&self, n: Node, elements: bool) -> Option<Node> {
        self.with(|doc| sibling(doc, id(n), -1, elements).map(out))
    }
    fn ancestors(&self, n: Node) -> Vec<Node> {
        self.with(|doc| {
            std::iter::successors(d::parent(doc, id(n)), |p| d::parent(doc, *p))
                .map(out)
                .collect()
        })
    }
    fn is_connected(&self, n: Node) -> bool {
        self.with(|doc| d::connected(doc, id(n)))
    }
    fn contains(&self, n: Node, other: Node) -> bool {
        self.with(|doc| contains(doc, id(n), id(other)))
    }

    fn create_element(&self, namespace: &str, name: &str) -> Node {
        let name = QualName::new(None, namespace.into(), name.into());
        self.with(|doc| out(doc.mutate().create_element(name, Vec::new())))
    }
    fn create_text(&self, text: &str) -> Node {
        self.with(|doc| out(doc.mutate().create_text_node(text)))
    }
    fn create_comment(&self, text: &str) -> Node {
        self.with(|doc| out(doc.mutate().create_comment_node(text)))
    }
    fn create_fragment(&self) -> Node {
        self.with(|doc| out(parse::holder(&mut doc.mutate(), parse::FRAGMENT)))
    }
    fn template_contents(&self, n: Node) -> Option<Node> {
        self.with(|doc| {
            (d::tag(doc, id(n)) == "template").then(|| out(doc.mutate().template_contents(id(n))))
        })
    }
    fn clone_node(&self, n: Node, deep: bool) -> Node {
        self.with(|doc| {
            let new = doc.deep_clone_node(id(n));
            if !deep {
                for c in d::children(doc, new) {
                    doc.mutate().remove_and_drop_node(c);
                }
            }
            out(new)
        })
    }
    fn insert(&self, parent: Node, n: Node, before: Option<Node>) -> u32 {
        let (parent, node) = (id(parent), id(n));
        let mut anchor = before.map(id);
        self.with(|doc| {
            if !matches!(node_type(doc, parent), 1 | 9 | 11)
                || matches!(node_type(doc, node), 0 | 9)
            {
                return inserted::WRONG_KIND;
            }
            if contains(doc, node, parent) {
                return inserted::CYCLE;
            }
            if anchor.is_some_and(|a| d::parent(doc, a) != Some(parent)) {
                return inserted::NO_CHILD;
            }
            if anchor == Some(node) {
                anchor = sibling(doc, node, 1, false);
            }
            let nodes: Vec<NodeId> = if node_type(doc, node) == 11 {
                // Taken at once: one by one, each looks for its place.
                doc.get_node_mut(node)
                    .map(|n| n.children.drain(..).collect())
                    .unwrap_or_default()
            } else {
                vec![node]
            };
            if !nodes.is_empty() {
                let mut m = doc.mutate();
                match anchor {
                    Some(a) => m.insert_nodes_before(a, &nodes),
                    None => m.append_children(parent, &nodes),
                }
            }
            inserted::DONE
        })
    }
    fn remove(&self, n: Node) -> bool {
        self.with(|doc| {
            let has = d::parent(doc, id(n)).is_some();
            if has {
                doc.mutate().remove_node(id(n));
            }
            has
        })
    }
    fn drop_tree(&self, root: Node) {
        self.with(|doc| {
            if doc.get_node(id(root)).is_some() {
                doc.mutate().remove_and_drop_node(id(root));
            }
        });
    }
    fn parse_fragment(&self, context: Option<Node>, html: &str) -> Node {
        self.with(|doc| out(parse::fragment(doc, context.map(id), html)))
    }
    fn parse_document(&self, html: &str) -> Node {
        self.with(|doc| out(parse::document(doc, html)))
    }
    fn inner_html(&self, n: Node) -> String {
        let mut s = String::new();
        self.with(|doc| d::inner_html(doc, id(n), &mut s));
        s
    }
    fn outer_html(&self, n: Node) -> String {
        let mut s = String::new();
        self.with(|doc| d::outer_html(doc, id(n), &mut s));
        s
    }

    fn data(&self, n: Node) -> Option<String> {
        self.with(|doc| data(doc, id(n)))
    }
    fn set_data(&self, n: Node, text: &str) {
        self.with(|doc| doc.mutate().set_node_text(id(n), text));
    }
    fn text(&self, n: Node) -> String {
        let mut s = String::new();
        self.with(|doc| text_of(doc, id(n), &mut s));
        s
    }
    fn set_text(&self, n: Node, text: &str) -> bool {
        self.with(|doc| match *kids(doc, id(n)) {
            [only] if d::is_text(doc, only) && !text.is_empty() => {
                doc.mutate().set_node_text(only, text);
                true
            }
            [] => {
                if !text.is_empty() {
                    let mut m = doc.mutate();
                    let t = m.create_text_node(text);
                    m.append_children(id(n), &[t]);
                }
                true
            }
            _ => false,
        })
    }
    fn attribute(&self, n: Node, name: &str) -> Option<String> {
        self.with(|doc| d::attribute(doc, id(n), name))
    }
    fn set_attribute(&self, n: Node, name: &str, value: &str) {
        self.with(|doc| d::set_attribute(doc, id(n), name, value));
    }
    fn remove_attribute(&self, n: Node, name: &str) {
        self.with(|doc| d::remove_attribute(doc, id(n), name));
    }
    fn attributes(&self, n: Node) -> Vec<String> {
        self.with(|doc| {
            let e = doc.get_node(id(n)).and_then(|n| n.element_data());
            let list = e.map(|e| {
                e.attrs()
                    .iter()
                    .flat_map(|a| [d::attr_label(&a.name), a.value.to_string()])
                    .collect()
            });
            list.unwrap_or_default()
        })
    }

    fn query(&self, scope: Node, selector: &str, limit: u32) -> Option<Vec<Node>> {
        self.with(|doc| {
            if limit == 1 {
                let found = doc.query_selector_in(id(scope), selector).ok()?;
                return Some(found.into_iter().map(out).collect());
            }
            let all = doc.query_selector_all_in(id(scope), selector).ok()?;
            let limit = if limit == 0 {
                usize::MAX
            } else {
                limit as usize
            };
            Some(all.into_iter().take(limit).map(out).collect())
        })
    }
    fn closest(&self, n: Node, selector: &str) -> Option<Vec<Node>> {
        self.with(|doc| {
            Some(
                doc.closest(id(n), selector)
                    .ok()?
                    .into_iter()
                    .map(out)
                    .collect(),
            )
        })
    }
    fn matches(&self, n: Node, selector: &str) -> i32 {
        self.with(|doc| doc.matches_selector(id(n), selector).map_or(-1, i32::from))
    }
    fn element_by_id(&self, name: &str) -> Option<Node> {
        self.with(|doc| doc.get_element_by_id(name).map(out))
    }

    fn value(&self, n: Node) -> Option<String> {
        self.with(|doc| d::value(doc, id(n)))
    }
    fn set_value(&self, n: Node, text: &str) {
        self.with(|doc| d::set_value(doc, id(n), text));
    }
    fn checked(&self, n: Node) -> Option<bool> {
        self.with(|doc| d::checked(doc, id(n)))
    }
    fn set_checked(&self, n: Node, on: bool) {
        self.with(|doc| d::set_checked(doc, id(n), on));
    }
    fn option_selected(&self, n: Node) -> Option<bool> {
        self.with(|doc| krate_doc::select::option_state(doc, id(n)))
    }
    fn set_option_selected(&self, n: Node, on: bool) {
        self.with(|doc| krate_doc::select::set_option_selected(doc, id(n), on));
    }
    fn selection(&self, n: Node) -> Vec<f64> {
        self.with(|doc| {
            let e = doc.get_node(id(n))?.element_data()?.text_input_data()?;
            let (r, text) = (e.editor.raw_selection().text_range(), e.editor.raw_text());
            let at = |i: usize| text.get(..i).map(|t| t.encode_utf16().count() as f64);
            Some(vec![at(r.start)?, at(r.end)?])
        })
        .unwrap_or_default()
    }

    fn active(&self) -> Option<Node> {
        self.with(|doc| {
            let root = doc.try_root_element().map(|n| n.id);
            doc.get_focussed_node_id()
                .filter(|i| Some(*i) != root)
                .map(out)
        })
    }
    fn focus(&self, n: Node) -> i32 {
        self.flush();
        self.with(|doc| {
            if !d::connected(doc, id(n)) || krate_doc::focusable(doc, id(n)).is_none() {
                return -1;
            }
            if doc.get_focussed_node_id() == Some(id(n)) {
                return 0;
            }
            doc.set_focus_to(id(n));
            // The logic sends the events.
            while doc.pop_pending_event().is_some() {}
            1
        })
    }
    fn blur(&self) {
        self.with(|doc| {
            doc.clear_focus();
            while doc.pop_pending_event().is_some() {}
        });
    }
    fn tab_index(&self, n: Node) -> Option<i32> {
        self.with(|doc| krate_doc::focusable(doc, id(n)))
    }

    fn flush(&self) {
        self.doc.borrow_mut().resolve();
    }
    fn rect(&self, n: Node) -> Vec<f64> {
        self.flush();
        self.doc
            .borrow()
            .rect(id(n))
            .map_or(Vec::new(), |r| r.to_vec())
    }
    fn scroll_into_view(&self, n: Node, _: &str, _: &str) {
        self.flush();
        self.doc.borrow_mut().scroll_into_view(id(n));
    }
    fn style(&self, n: Node, property: &str) -> String {
        self.with(|doc| doc.resolved_style_value(id(n), property))
    }
    fn set_style(&self, n: Node, property: &str, value: &str) {
        self.with(|doc| d::set_style(doc, id(n), property, value));
    }
    fn viewport(&self) -> Vec<f64> {
        let doc = self.doc.borrow();
        let ((w, h), (x, y)) = (doc.viewport(), doc.viewport_scroll());
        let dark = matches!(doc.scheme(), krate_doc::Scheme::Dark);
        vec![
            w as f64,
            h as f64,
            x,
            y,
            doc.scale() as f64,
            dark as u8 as f64,
        ]
    }
    fn scroll_to(&self, x: f64, y: f64) {
        self.doc.borrow_mut().scroll_viewport_to(x, y);
    }

    fn set_modal(&self, n: Node, on: bool) {
        self.with(|doc| toplayer::set_modal(doc, id(n), on));
    }
    fn is_modal(&self, n: Node) -> bool {
        self.with(|doc| toplayer::is_modal(doc, id(n)))
    }
    fn dialog_focus(&self, n: Node) -> Node {
        self.with(|doc| out(toplayer::dialog_focus_target(doc, id(n))))
    }
    fn set_previous_focus(&self, n: Node, previous: Option<Node>) {
        self.with(|doc| toplayer::set_previous_focus(doc, id(n), previous.map(id)));
    }
    fn take_previous_focus(&self, n: Node) -> Option<Node> {
        self.with(|doc| toplayer::take_previous_focus(doc, id(n)).map(out))
    }

    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }
    fn url(&self) -> String {
        self.url.borrow().to_string()
    }
    fn parse_url(&self, url: &str, base: Option<&str>) -> Vec<String> {
        let base = base.and_then(|b| url::Url::parse(b).ok());
        match url::Url::options().base_url(base.as_ref()).parse(url) {
            Ok(u) => parts(&u),
            Err(_) => Vec::new(),
        }
    }
    fn push_state(&self, url: &str, state: &str, _: bool) {
        if let Ok(u) = url::Url::parse(url) {
            *self.url.borrow_mut() = u;
        }
        *self.state.borrow_mut() = Some(state.to_string());
    }
    fn state(&self) -> Option<String> {
        self.state.borrow().clone()
    }
    /// One page is one entry here.
    fn history_go(&self, _: i32) {}
}
