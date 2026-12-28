//! `Host` for a `krate_doc` document in the same program.
//!
//! Tests and tools run compiled pages on it. The native renderer has its own,
//! with what is outside the document: the first place of each operation here
//! is where that one starts from.

use crate::heap::Lent;
use blitz_dom::{BaseDocument, NodeData, NodeId, QualName};
use krate_doc::editing::script::Scripted;
use krate_doc::{Dispatcher, Doc, dom as d, observe, parse, toplayer};
use krate_logic_abi::pack;
use krate_logic_abi::{Host, Node, inserted};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;

/// The wall clock at which a virtual clock starts, for runs that repeat.
pub const VIRTUAL_EPOCH: f64 = 1_700_000_000_000.0;

/// A part of the answer to a request, to be given to `Logic::answer`.
pub struct Answer {
    pub id: u32,
    pub part: u32,
    pub status: u32,
    pub text: String,
    pub bytes: Vec<u8>,
}

/// What a test or a tool sees of the host after the page has it.
#[derive(Default)]
pub struct Shared {
    /// The virtual clock in milliseconds; the real clock when unset.
    pub clock: Cell<Option<f64>>,
    /// Answers to requests, in order.
    pub answers: RefCell<VecDeque<Answer>>,
    /// The page asked for a frame.
    pub frame: Cell<bool>,
    /// Collect after every task of `advance`, to find what is not kept.
    pub stress: Cell<bool>,
    /// What went to the console of a `Page`.
    pub logs: RefCell<Vec<(u32, String)>>,
    /// The entries of the session with their states, and the one that is shown.
    entries: RefCell<Vec<(String, String)>>,
    entry: Cell<usize>,
    /// The page scrolls itself on the way back; this host never does.
    pub manual: Cell<bool>,
    /// Scripts for an engine beside the logic, which is not here.
    pub beside: RefCell<Vec<String>>,
    /// Pages it would have loaded.
    pub navigated: RefCell<Vec<String>>,
    /// Entries the session went to, which the page has to be told.
    pub traversed: RefCell<VecDeque<(String, String)>>,
}

pub struct DocHost {
    shared: Rc<Shared>,
    /// The directory requests are answered from.
    files: Option<PathBuf>,
    stores: [RefCell<Vec<(String, String)>>; 2],
    cookies: RefCell<HashMap<String, String>>,
    clipboard: RefCell<Option<String>>,
    doc: RefCell<Doc>,
    net: std::sync::Arc<krate_doc::DirProvider>,
    /// The document while an edit holds it, for the calls that come from the
    /// events of the edit.
    inside: Lent<BaseDocument>,
    scripted: Rc<Scripted>,
    /// That of the document while `inside` is set.
    dispatcher: RefCell<Dispatcher>,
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

fn client_size(n: &blitz_dom::Node) -> (f32, f32) {
    let u = n.unrounded_layout();
    (
        u.size.width - u.border.left - u.border.right - u.scrollbar_size.width,
        u.size.height - u.border.top - u.border.bottom - u.scrollbar_size.height,
    )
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
            net: doc.net(),
            doc: RefCell::new(doc),
            inside: Lent::default(),
            scripted: Rc::default(),
            dispatcher: RefCell::default(),
            url: RefCell::new(url::Url::parse(url).ok()?),
            state: RefCell::default(),
            started: std::time::Instant::now(),
            shared: Rc::default(),
            files: None,
            stores: Default::default(),
            cookies: RefCell::default(),
            clipboard: RefCell::default(),
        })
    }

    /// The animations of a page on a clock of its own are on that clock.
    fn tick(&self) {
        if let Some(ms) = self.shared.clock.get()
            && let Ok(mut doc) = self.doc.try_borrow_mut()
        {
            doc.set_time(ms / 1000.0);
        }
    }

    /// Answers requests for the page's own origin from the files of a site.
    pub fn files(mut self, root: impl Into<PathBuf>) -> Self {
        self.files = Some(root.into());
        self
    }

    /// Makes the clock one that moves only when `Shared::clock` is set.
    pub fn virtual_clock(self) -> Self {
        self.shared.clock.set(Some(0.0));
        self
    }

    pub fn shared(&self) -> Rc<Shared> {
        self.shared.clone()
    }

    /// A file of the site, by its address.
    fn file(&self, url: &str) -> Option<Vec<u8>> {
        let u = url::Url::parse(url).ok()?;
        if u.origin() != self.url.borrow().origin() {
            return None;
        }
        let path = u.path().trim_start_matches('/');
        if path.split('/').any(|p| p == "..") {
            return None;
        }
        std::fs::read(self.files.as_ref()?.join(path)).ok()
    }

    fn answer(&self, id: u32, url: &str) {
        let page = self.url.borrow();
        let found = url::Url::parse(url)
            .ok()
            .filter(|u| u.origin() == page.origin())
            .and_then(|u| {
                let mut path = u.path().trim_start_matches('/').to_string();
                if path.is_empty() || path.ends_with('/') {
                    path.push_str("index.html");
                }
                let root = self.files.as_ref()?;
                // A page is asked for without its file, as a link names it.
                if !root.join(&path).is_file() && root.join(&path).join("index.html").is_file() {
                    path.push_str("/index.html");
                }
                let ok = !path.split('/').any(|p| p == "..");
                ok.then(|| std::fs::read(root.join(&path)).ok())
                    .flatten()
                    .map(|b| (b, path))
            });
        let mut answers = self.shared.answers.borrow_mut();
        let mut push = |part, status, text: String, bytes| {
            answers.push_back(Answer {
                id,
                part,
                status,
                text,
                bytes,
            })
        };
        let Some((bytes, path)) = found else {
            push(0, 404, "content-type: text/plain".into(), Vec::new());
            push(2, 0, String::new(), Vec::new());
            return;
        };
        let kind = match path.rsplit('.').next() {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "text/javascript",
            Some("css") => "text/css",
            Some("json") => "application/json",
            Some("txt") => "text/plain; charset=utf-8",
            Some("xml") => "application/xml",
            Some("svg") => "image/svg+xml",
            _ => "application/octet-stream",
        };
        push(0, 200, format!("content-type: {kind}"), Vec::new());
        if !bytes.is_empty() {
            push(1, 0, String::new(), bytes);
        }
        push(2, 0, String::new(), Vec::new());
    }

    fn with<R>(&self, f: impl FnOnce(&mut BaseDocument) -> R) -> R {
        // An edit has the document while its events are told.
        let mut f = Some(f);
        let lent = self.inside.again(|doc| (f.take().expect("once"))(doc));
        lent.unwrap_or_else(|| (f.take().expect("not yet"))(self.doc.borrow_mut().inner_mut()))
    }

    /// Who hears what edits say, for a test.
    pub fn set_user_hook(&self, hook: krate_doc::UserHook) {
        self.doc.borrow_mut().set_user_hook(Some(hook));
    }

    /// The transfers scripts hold, for a test that tells events of edits.
    #[must_use]
    pub fn scripted(&self) -> Rc<Scripted> {
        self.scripted.clone()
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
            let fragment = node_type(doc, node) == 11;
            let nodes: Vec<NodeId> = if fragment {
                // Taken at once: one by one, each looks for its place.
                doc.get_node_mut(node)
                    .map(|n| n.children.drain(..).collect())
                    .unwrap_or_default()
            } else {
                vec![node]
            };
            if !nodes.is_empty() {
                let detach = !fragment && d::parent(doc, node).is_some();
                let mut m = doc.mutate();
                if detach {
                    m.prepare_dom_move(node);
                }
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
    fn capture_pointer(&self, n: Node, pointer: u32, on: bool) {
        self.with(|doc| d::capture_pointer(doc, id(n), pointer, on));
    }
    fn has_pointer_capture(&self, n: Node, pointer: u32) -> bool {
        self.with(|doc| d::has_pointer_capture(doc, id(n), pointer))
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
        self.tick();
        self.doc.borrow_mut().resolve_for_script();
    }
    fn svg_text_metrics(&self, n: Node) -> Vec<f64> {
        self.flush();
        d::svg_text_metrics(self.doc.borrow().inner(), id(n))
    }
    fn rect(&self, n: Node) -> Vec<f64> {
        self.flush();
        let doc = self.doc.borrow();
        if !d::displayed(doc.inner(), id(n)) {
            return vec![0.0; 4];
        }
        doc.rect(id(n)).map_or(Vec::new(), |r| r.to_vec())
    }
    fn show_picker(&self, n: Node) {
        self.doc.borrow_mut().inner_mut().ask_date_picker(id(n));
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
            krate_doc::preference_bits(),
            krate_doc::pointer_code(),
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
        self.shared
            .clock
            .get()
            .unwrap_or_else(|| self.started.elapsed().as_secs_f64() * 1000.0)
    }
    fn epoch(&self) -> f64 {
        if self.shared.clock.get().is_some() {
            return VIRTUAL_EPOCH;
        }
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        since.map_or(0.0, |d| d.as_secs_f64() * 1000.0) - self.now()
    }
    fn wake(&self, _: f64) {}
    fn request_frame(&self) {
        self.shared.frame.set(true);
    }
    fn user_agent(&self) -> String {
        "KrateNative".into()
    }
    fn compare(&self, a: Node, b: Node) -> u32 {
        // The bits of `compareDocumentPosition`.
        let (a, b) = (id(a), id(b));
        if a == b {
            return 0;
        }
        self.with(|doc| {
            let path = |mut at: NodeId| {
                let mut all = vec![at];
                while let Some(up) = doc.get_node(at).and_then(|n| n.parent) {
                    all.push(up);
                    at = up;
                }
                all.reverse();
                all
            };
            let (pa, pb) = (path(a), path(b));
            if pa.first() != pb.first() {
                return 1 | 32 | if a.as_u64() < b.as_u64() { 4 } else { 2 };
            }
            let shared = pa.iter().zip(&pb).take_while(|(x, y)| x == y).count();
            if shared == pa.len() {
                return 16 | 4;
            }
            if shared == pb.len() {
                return 8 | 2;
            }
            let siblings = kids(doc, pa[shared - 1]);
            let at = |n: NodeId| siblings.iter().position(|c| *c == n);
            if at(pa[shared]) < at(pb[shared]) { 4 } else { 2 }
        })
    }

    fn log(&self, level: u32, message: &str) {
        eprintln!("{message}");
        self.shared.logs.borrow_mut().push((level, message.into()));
    }
    fn storage(&self, kind: u32) -> Vec<String> {
        let area = self.stores[(kind & 1) as usize].borrow();
        area.iter()
            .flat_map(|(k, v)| [k.clone(), v.clone()])
            .collect()
    }
    fn store(&self, kind: u32, key: Option<&str>, value: Option<&str>) {
        let mut area = self.stores[(kind & 1) as usize].borrow_mut();
        match (key, value) {
            (Some(key), Some(value)) => match area.iter_mut().find(|p| p.0 == key) {
                Some(pair) => pair.1 = value.to_string(),
                None => area.push((key.to_string(), value.to_string())),
            },
            (Some(key), None) => area.retain(|p| p.0 != key),
            (None, _) => area.clear(),
        }
    }
    /// Not random: tests print what they were given.
    fn random(&self, bytes: u32) -> Vec<u8> {
        (0..bytes.min(65536)).map(|i| (i * 37 + 11) as u8).collect()
    }
    fn element_at(&self, x: f64, y: f64) -> Option<Node> {
        self.flush();
        let found = self.with(|doc| doc.element_from_point(x as f32, y as f32));
        found.map(|n| Node(n.as_u64()))
    }
    fn cookies(&self) -> String {
        let jar = self.cookies.borrow();
        let mut all: Vec<String> = jar.iter().map(|(k, v)| format!("{k}={v}")).collect();
        all.sort();
        all.join("; ")
    }
    fn set_cookie(&self, text: &str) {
        let pair = text.split(';').next().unwrap_or_default();
        let (name, value) = pair.split_once('=').unwrap_or(("", pair));
        let gone = text.to_ascii_lowercase().contains("max-age=0");
        let mut jar = self.cookies.borrow_mut();
        if gone {
            jar.remove(name.trim());
        } else {
            jar.insert(name.trim().to_string(), value.trim().to_string());
        }
    }
    fn fetch(&self, id: u32, _: &str, url: &str, _: &str, _: Option<&[u8]>) {
        self.answer(id, url);
    }
    fn fetch_abort(&self, id: u32) {
        self.shared.answers.borrow_mut().retain(|a| a.id != id);
    }
    fn clipboard(&self) -> Option<String> {
        self.clipboard.borrow().clone()
    }
    fn set_clipboard(&self, text: &str) {
        *self.clipboard.borrow_mut() = Some(text.to_string());
    }
    fn resized(&self, targets: &[Node], known: &[f64]) -> Vec<f64> {
        self.flush();
        self.with(|doc| observe::resized(doc, targets.iter().map(|n| id(*n)), known))
    }
    fn blob_put(&self, url: &str, media: &str, body: &[u8]) {
        self.net
            .put_blob(url.to_owned(), media.to_owned(), body.to_vec());
    }
    fn blob_drop(&self, url: &str) {
        self.net.drop_blob(url);
    }
    fn download(&self, _: &str, _: &str) {}
    fn crossed(
        &self,
        targets: &[Node],
        known: &[f64],
        within: Option<Node>,
        root: &[f64],
        thresholds: &[f64],
    ) -> Vec<f64> {
        let known: Vec<i32> = known.iter().map(|n| *n as i32).collect();
        let Ok(root) = root.try_into() else {
            return Vec::new();
        };
        self.flush();
        self.with(|doc| observe::crossed(doc, targets.iter().map(|n| id(*n)), &known, within.map(id), root, thresholds))
    }
    fn editing(&self, name: &str, numbers: &[f64], strings: &[u8]) -> Vec<u8> {
        let strings = krate_logic_abi::unpack(strings).1;
        if name.starts_with("anim") {
            self.tick();
        }
        match name {
            "animHear" => {
                let Ok(mut doc) = self.doc.try_borrow_mut() else {
                    return pack(&[], &[]);
                };
                let (mut numbers, mut said) = (Vec::new(), Vec::new());
                for event in doc.take_animation_events() {
                    let pseudo = ["", "::before", "::after"].iter().position(|p| *p == event.pseudo);
                    numbers.extend([event.target.as_u64() as f64, event.elapsed, pseudo.unwrap_or(0) as f64]);
                    said.push(event.kind.name().to_string().into_bytes());
                    said.push(event.name.into_bytes());
                }
                drop(doc);
                let said: Vec<&[u8]> = said.iter().map(Vec::as_slice).collect();
                return pack(&numbers, &said);
            }
            "animNext" => {
                let next = self.doc.try_borrow().ok().and_then(|d| d.next_animation_event());
                return pack(&next.into_iter().collect::<Vec<_>>(), &[]);
            }
            "clipFormats" => {
                let found = self.clipboard.borrow().is_some();
                let formats: &[&[u8]] = if found { &[b"text/plain"] } else { &[] };
                return pack(&[], formats);
            }
            "clipReadFormat" => {
                let text = self.clipboard.borrow();
                let text = text
                    .as_ref()
                    .filter(|_| strings.first() == Some(&&b"text/plain"[..]));
                return pack(&[], &text.iter().map(|t| t.as_bytes()).collect::<Vec<_>>());
            }
            "clipWriteFormats" => {
                let half = strings.len() / 2;
                for (name, data) in strings[..half].iter().zip(&strings[half..]) {
                    if *name == b"text/plain" {
                        self.set_clipboard(&String::from_utf8_lossy(data));
                    }
                }
                return pack(&[], &[]);
            }
            _ => {}
        }
        let dispatcher = self.dispatcher.borrow().clone();
        let nested = self.inside.again(|doc| {
            self.scripted
                .call(doc, &dispatcher, 0.0, name, numbers, &strings)
        });
        let answer = nested.unwrap_or_else(|| {
            let dispatcher = self.doc.borrow().dispatcher();
            self.dispatcher.replace(dispatcher.clone());
            let mut doc = self.doc.borrow_mut();
            if krate_doc::editing::script::needs_layout(name) {
                doc.resolve();
            }
            let mut base = doc.inner_mut();
            self.inside.lend(&mut base, |doc| {
                self.scripted
                    .call(doc, &dispatcher, 0.0, name, numbers, &strings)
            })
        });
        if let Some(copied) = &answer.copied
            && let Some(text) = copied.iter().find(|f| f.name == "text/plain")
        {
            self.set_clipboard(&text.text());
        }
        let items: Vec<&[u8]> = answer.items.iter().map(Vec::as_slice).collect();
        pack(&answer.numbers, &items)
    }
    fn set_url_part(&self, url: &str, part: u32, value: &str) -> Vec<String> {
        use url::quirks as q;
        let Ok(mut u) = url::Url::parse(url) else {
            return Vec::new();
        };
        match part {
            0 => return self.parse_url(value, None),
            1 => drop(q::set_protocol(&mut u, value)),
            2 => drop(q::set_host(&mut u, value)),
            3 => drop(q::set_hostname(&mut u, value)),
            4 => drop(q::set_port(&mut u, value)),
            5 => q::set_pathname(&mut u, value),
            6 => q::set_search(&mut u, value),
            7 => q::set_hash(&mut u, value),
            _ => {}
        }
        parts(&u)
    }
    fn history_length(&self) -> u32 {
        self.shared.entries.borrow().len().max(1) as u32
    }
    fn scroll_restoration(&self, manual: bool) {
        self.shared.manual.set(manual);
    }
    fn exists(&self, url: &str) -> bool {
        self.file(url).is_some()
    }
    fn run_beside(&self, url: &str) {
        self.shared.beside.borrow_mut().push(url.to_string());
    }
    fn set_indeterminate(&self, n: Node, on: bool) {
        self.with(|doc| d::set_indeterminate(doc, id(n), on));
    }
    fn set_selection(&self, n: Node, start: u32, end: u32) {
        // The engine's natives set no other range.
        if start == 0 && end > 0 {
            self.with(|doc| d::select_all(doc, id(n)));
        }
    }
    fn navigate(&self, url: &str, _: bool) {
        self.shared.navigated.borrow_mut().push(url.to_string());
    }
    fn sanitize_value(&self, n: Node, kind: &str, text: &str) -> String {
        self.with(|doc| krate_doc::editing::list::sanitized(doc, id(n), kind, text))
    }
    fn stepped_value(&self, n: Node, text: &str, by: f64) -> Option<String> {
        self.with(|doc| krate_doc::editing::list::stepped(doc, id(n), text, by))
    }
    fn value_faults(&self, n: Node, kind: &str, text: &str) -> Vec<f64> {
        let all = self.with(|doc| krate_doc::editing::list::faults(doc, id(n), kind, text));
        all.map(|f| f64::from(u8::from(f))).to_vec()
    }
    fn date_number(&self, kind: &str, text: &str) -> f64 {
        krate_doc::editing::dates::number(kind, text).unwrap_or(f64::NAN)
    }
    fn date_text(&self, kind: &str, number: f64) -> String {
        krate_doc::editing::dates::text(kind, number)
    }
    fn image_size(&self, url: &str) -> Vec<f64> {
        let bytes = self.file(url);
        match bytes {
            Some(b) => {
                let (w, h) = d::image_size(&b);
                vec![w.into(), h.into()]
            }
            None => Vec::new(),
        }
    }
    fn normalize_style(&self, n: Node) {
        self.with(|doc| d::normalize_style(doc, id(n)));
    }
    fn offsets(&self, n: Node) -> Vec<f64> {
        self.flush();
        self.with(|doc| {
            let node = id(n);
            if !d::displayed(doc, node) || !d::connected(doc, node) {
                return vec![0.0; 4];
            }
            // The offset parent: the nearest positioned ancestor, else the body.
            let body = doc.find_body_node().map(|n| n.id);
            let root = doc.try_root_element().map(|n| n.id);
            let mut offset_parent = None;
            if Some(node) != body
                && Some(node) != root
                && doc.resolved_style_value(node, "position") != "fixed"
            {
                // What is not positioned stops at a table or a cell too.
                let in_tables = doc.resolved_style_value(node, "position") == "static";
                let mut parent = d::parent(doc, node);
                while let Some(p) = parent.filter(|p| d::is_element(doc, *p)) {
                    let table = matches!(d::tag(doc, p).to_ascii_lowercase().as_str(), "td" | "th" | "table");
                    if Some(p) == body
                        || (in_tables && table)
                        || doc.resolved_style_value(p, "position") != "static"
                    {
                        offset_parent = Some(p);
                        break;
                    }
                    parent = d::parent(doc, p);
                }
            }
            let r = doc.get_client_bounding_rect(node);
            let (mut x, mut y, w, h) = r.map(|r| (r.x, r.y, r.width, r.height)).unwrap_or_default();
            if let Some(op) = offset_parent {
                if let Some(p) = doc.get_client_bounding_rect(op) {
                    let border = doc.get_node(op).map(|n| n.final_layout().border);
                    x -= p.x + border.map_or(0.0, |b| b.left as f64);
                    y -= p.y + border.map_or(0.0, |b| b.top as f64);
                }
            } else {
                let scroll = doc.viewport_scroll();
                x += scroll.x;
                y += scroll.y;
            }
            let mut all = vec![x.round(), y.round(), w.round(), h.round()];
            all.extend(offset_parent.map(|p| p.as_u64() as f64));
            all
        })
    }
    fn scroll(&self, n: Node) -> Vec<f64> {
        self.flush();
        let (w, h) = self.doc.borrow().viewport();
        self.with(|doc| {
            let node = id(n);
            let Some(found) = doc.get_node(node) else {
                return Vec::new();
            };
            let (sw, sh) = (found.scroll_width(), found.scroll_height());
            if doc.try_root_element().is_some_and(|r| r.id == node) {
                let at = doc.viewport_scroll();
                return vec![
                    at.x,
                    at.y,
                    (sw.round() as f64).max(w as f64),
                    (sh.round() as f64).max(h as f64),
                ];
            }
            let at = *found.scroll_offset();
            // Without overflow the extent is the padding box, which browsers
            // round from its unsnapped size.
            let (w, h) = client_size(found);
            let extent = |scroll: f32, snapped: f32, exact: f32| {
                if scroll <= snapped + 1.0 {
                    exact.round() as f64
                } else {
                    scroll.round() as f64
                }
            };
            vec![
                at.x,
                at.y,
                extent(found.scroll_width(), found.client_width(), w),
                extent(found.scroll_height(), found.client_height(), h),
            ]
        })
    }
    fn set_scroll(&self, n: Node, x: f64, y: f64) {
        self.flush();
        self.with(|doc| doc.scroll_to(id(n), x, y, blitz_dom::ScrollBehavior::Instant));
    }
    fn client(&self, n: Node) -> Vec<f64> {
        self.flush();
        let (vw, vh) = self.doc.borrow().viewport();
        self.with(|doc| {
            if doc.try_root_element().is_some_and(|r| r.id == id(n)) {
                return vec![0.0, 0.0, vw as f64, vh as f64];
            }
            let Some(node) = doc.get_node(id(n)) else {
                return Vec::new();
            };
            let (w, h) = client_size(node);
            let border = node.final_layout().border;
            [border.left, border.top, w, h]
                .map(|v| v.round() as f64)
                .to_vec()
        })
    }
    fn boxes(&self, n: Node) -> Vec<f64> {
        self.flush();
        self.with(|doc| {
            let Some(node) = doc.get_node(id(n)).filter(|_| d::displayed(doc, id(n))) else {
                return Vec::new();
            };
            let l = node.final_layout();
            let w =
                l.size.width - l.border.left - l.border.right - l.padding.left - l.padding.right;
            let h =
                l.size.height - l.border.top - l.border.bottom - l.padding.top - l.padding.bottom;
            [
                w.max(0.0),
                h.max(0.0),
                l.size.width,
                l.size.height,
                l.padding.left,
                l.padding.top,
            ]
            .map(f64::from)
            .to_vec()
        })
    }
    fn visible_rect(&self, n: Node) -> Vec<f64> {
        self.flush();
        self.with(|doc| {
            let id = id(n);
            let Some(r) = doc.get_transformed_bounding_rect(id) else {
                return Vec::new();
            };
            let mut v = [r.x, r.y, r.x + r.width, r.y + r.height];
            let root = doc.try_root_element().map(|n| n.id);
            let mut at = d::parent(doc, id);
            while let Some(a) = at.filter(|a| Some(*a) != root && d::is_element(doc, *a)) {
                let (cx, cy) = d::clips(doc, a);
                if (cx || cy)
                    && let (Some(node), Some(b)) =
                        (doc.get_node(a), doc.get_client_bounding_rect(a))
                {
                    let border = node.final_layout().border;
                    if cx {
                        v[0] = v[0].max(b.x + border.left as f64);
                        v[2] = v[2].min(b.x + b.width - border.right as f64);
                    }
                    if cy {
                        v[1] = v[1].max(b.y + border.top as f64);
                        v[3] = v[3].min(b.y + b.height - border.bottom as f64);
                    }
                }
                at = d::parent(doc, a);
            }
            v.to_vec()
        })
    }
    fn rendered(&self, n: Node) -> u32 {
        self.flush();
        self.with(|doc| {
            let id = id(n);
            if !d::connected(doc, id) {
                return 0;
            }
            let own = doc.resolved_style_value(id, "display");
            let mut at = d::parent(doc, id);
            while let Some(a) = at.filter(|a| d::is_element(doc, *a)) {
                if d::undisplayed(doc, a) {
                    return 0;
                }
                at = d::parent(doc, a);
            }
            match own.as_str() {
                "none" => 0,
                "contents" => 2,
                _ => 1,
            }
        })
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
    fn push_state(&self, url: &str, state: &str, replace: bool) {
        let mut all = self.shared.entries.borrow_mut();
        if all.is_empty() {
            all.push((self.url.borrow().to_string(), "null".into()));
        }
        let at = self.shared.entry.get() + usize::from(!replace);
        all.truncate(at);
        all.push((url.to_string(), state.to_string()));
        self.shared.entry.set(at);
        if let Ok(u) = url::Url::parse(url) {
            *self.url.borrow_mut() = u;
        }
        *self.state.borrow_mut() = Some(state.to_string());
    }
    fn state(&self) -> Option<String> {
        self.state.borrow().clone()
    }
    fn history_go(&self, by: i32) {
        let to = self.shared.entry.get() as i64 + i64::from(by);
        let all = self.shared.entries.borrow();
        let Some(entry) = usize::try_from(to).ok().and_then(|i| all.get(i)) else {
            return;
        };
        self.shared.entry.set(to as usize);
        if let Ok(u) = url::Url::parse(&entry.0) {
            *self.url.borrow_mut() = u;
        }
        self.shared.traversed.borrow_mut().push_back(entry.clone());
    }
}

/// Lets `ms` milliseconds pass on the virtual clock of a `DocHost`, as
/// `krate-headless` does for a page on the script engine: tasks and timers in
/// order, answers to requests, frames on a 16 ms grid.
pub fn advance(vm: &mut crate::Vm, host: &Shared, ms: f64) {
    const FRAME: f64 = 16.0;
    let start = host.clock.get().unwrap_or(0.0);
    let end = start + ms;
    let mut frame_at = 0.0_f64;
    // A page that reschedules itself forever must not hang the caller.
    for _ in 0..200_000 {
        let answer = host.answers.borrow_mut().pop_front();
        if let Some(a) = answer {
            vm.enter(|cx| cx.answer(a.id, a.part, a.status, &a.text, &a.bytes));
            continue;
        }
        let went = host.traversed.borrow_mut().pop_front();
        if let Some((url, state)) = went {
            vm.enter(|cx| cx.traversed(&url, &state));
            continue;
        }
        let heard = vm.enter(|cx| cx.hear_animations());
        let wait = vm.enter(|cx| cx.turn(false));
        match host.stress.get() {
            // Both kinds: what one misses may only show after the other.
            true if vm.enter(|cx| cx.pools.objs.len()) % 4 == 0 => vm.collect(),
            true => vm.collect_new_checked(),
            false => vm.tidy(),
        }
        if heard || wait == Some(0.0) || !host.answers.borrow().is_empty() {
            continue;
        }
        let now = host.clock.get().unwrap_or(0.0);
        let frame = vm
            .enter(|cx| cx.wants_frame())
            .then(|| (((now / FRAME).floor() + 1.0) * FRAME).max(frame_at));
        let timer = wait.map(|w| now + w);
        let timer = match (timer, vm.enter(|cx| cx.next_animation_event()).map(|left| now + left.max(1.0))) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let next = match (frame, timer) {
            (Some(f), Some(t)) => Some(f.min(t)),
            (a, b) => a.or(b),
        };
        let Some(next) = next.filter(|n| *n <= end) else {
            break;
        };
        host.clock.set(Some(next.max(now)));
        if frame == Some(next) {
            frame_at = next + FRAME;
            vm.enter(|cx| cx.hear_animations());
            vm.enter(|cx| cx.run_frame());
        }
    }
    host.clock.set(Some(end));
    vm.enter(|cx| cx.turn(false));
}
