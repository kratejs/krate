//! What compiled pages ask of the renderer: `Host` over the document of a
//! view's window, with its network, history and storage. What the engine does
//! for its pages in `krate-script/src/natives.rs` is done the same way here.
//!
//! The logic only calls while the renderer calls it, inside [`State::enter`],
//! which says which document that is.

// The document is a pointer for the time of a call.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use krate_doc::{BaseDocument, Doc, NodeId, QualName, Scheme, dom as d, observe, parse, toplayer};
use krate_doc::Dispatcher;
use krate_doc::editing::script::{self, Scripted};
use krate_doc::editing::transfer::Format;
use krate_logic_abi::{Host, Logic, Node, inserted, pack, unpack};

use super::{App, Runs};
use crate::net::{PageNet, Parts, inside};
use crate::script::{FetchRequest, Host as _, Navigation, Session};

/// Ids of requests of compiled pages, apart from those of an engine.
const REQUESTS: u64 = 1 << 40;
/// The parts of an answer, as `Logic::answer` counts them.
const HEAD: u32 = 0;
const CHUNK: u32 = 1;
const END: u32 = 2;
const ERROR: u32 = 3;

fn id(n: Node) -> NodeId {
    NodeId::from_u64(n.0)
}

pub fn out(id: NodeId) -> Node {
    Node(id.as_u64())
}

pub struct Answer {
    id: u32,
    part: u32,
    status: u32,
    text: String,
    bytes: Vec<u8>,
    /// Lets the producer of the chunk go on once the page has it.
    _held: Option<Box<dyn Send>>,
}

impl Answer {
    pub fn deliver(self, logic: &dyn Logic) {
        logic.answer(self.id, self.part, self.status, &self.text, &self.bytes);
    }
}

type Answers = Arc<Mutex<VecDeque<Answer>>>;

struct Sink {
    id: u32,
    queue: Answers,
    wake: Box<dyn Fn() + Send>,
}

impl Sink {
    fn push(
        &self,
        part: u32,
        status: u32,
        text: String,
        bytes: Vec<u8>,
        held: Option<Box<dyn Send>>,
    ) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.push_back(Answer {
            id: self.id,
            part,
            status,
            text,
            bytes,
            _held: held,
        });
        drop(queue);
        (self.wake)();
    }
}

impl Parts for Sink {
    fn head(&self, status: u16, _: &str, headers: Vec<(String, String)>) {
        let lines = headers.iter().map(|(k, v)| format!("{k}: {v}"));
        let lines = lines.collect::<Vec<_>>().join("\n");
        self.push(HEAD, status.into(), lines, Vec::new(), None);
    }

    fn chunk_held(&self, bytes: Vec<u8>, held: Box<dyn Send>) {
        self.push(CHUNK, 0, String::new(), bytes, Some(held));
    }

    fn end(&self) {
        self.push(END, 0, String::new(), Vec::new(), None);
    }

    fn error(&self, message: &str) {
        self.push(ERROR, 0, message.to_owned(), Vec::new(), None);
    }
}

/// Name and value in lines, as `name: value` or in turns.
fn headers(text: &str) -> Vec<(String, String)> {
    let mut lines = text.lines().filter(|l| !l.is_empty()).peekable();
    let colons = lines.peek().is_some_and(|l| l.contains(':'));
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        let pair = if colons {
            line.split_once(':')
        } else {
            lines.next().map(|v| (line, v))
        };
        if let Some((k, v)) = pair {
            out.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    out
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

/// The state of the compiled pages of one view. Its fields for a document are
/// set by `begin`.
pub struct State {
    doc: Cell<*mut BaseDocument>,
    net: Rc<PageNet>,
    session: Rc<Session>,
    app: Rc<App>,
    /// The number of the document in the session history.
    number: Cell<u64>,
    /// Scripts the logic asked an engine to run.
    beside: RefCell<Vec<String>>,
    url: RefCell<String>,
    started: Cell<Instant>,
    time: Cell<f64>,
    size: Cell<(u32, u32)>,
    scale: Cell<f32>,
    dark: Cell<bool>,
    scroll: Cell<(f64, f64)>,
    /// The page scrolls itself on the way back.
    manual: Cell<bool>,
    navigation: RefCell<Option<Navigation>>,
    frame: Cell<bool>,
    /// What `change` of the text control with the focus is measured from.
    pub(super) held: super::Held,
    /// Reads the files of the site, as the document does.
    files: RefCell<Option<Arc<krate_doc::DirProvider>>>,
    answers: RefCell<Answers>,
    /// Entries of this document that history moved to.
    traversals: RefCell<Vec<(String, String)>>,
    /// The address changed, which an engine beside has to hear.
    moved: RefCell<Option<String>>,
    errors: RefCell<Vec<String>>,
    /// The transfers scripts hold.
    scripted: RefCell<Rc<Scripted>>,
    /// Tells the events of an edit a script asks for.
    dispatcher: RefCell<Dispatcher>,
    /// Formats approved for one synchronous clipboard read in this call.
    clipboard_read: RefCell<Vec<String>>,
    /// The logic ran since it was last told that the page stands still.
    pub ran: Cell<bool>,
}

impl State {
    pub fn new(net: Rc<PageNet>, session: Rc<Session>, app: Rc<App>) -> Self {
        Self {
            doc: Cell::new(std::ptr::null_mut()),
            net,
            session,
            app,
            number: Cell::new(0),
            beside: RefCell::default(),
            url: RefCell::default(),
            started: Cell::new(Instant::now()),
            time: Cell::new(0.0),
            size: Cell::new((1, 1)),
            scale: Cell::new(1.0),
            dark: Cell::new(false),
            scroll: Cell::default(),
            manual: Cell::default(),
            navigation: RefCell::default(),
            frame: Cell::new(false),
            held: Default::default(),
            files: RefCell::default(),
            answers: RefCell::default(),
            traversals: RefCell::default(),
            moved: RefCell::default(),
            errors: RefCell::default(),
            scripted: RefCell::default(),
            dispatcher: RefCell::default(),
            clipboard_read: RefCell::default(),
            ran: Cell::default(),
        }
    }

    /// A new document at `url`.
    pub fn begin(&self, url: &str) {
        self.end();
        *self.url.borrow_mut() = url.to_owned();
        self.started.set(Instant::now());
    }

    /// Its number in the session history.
    pub fn number(&self, number: u64) {
        self.number.set(number);
    }

    /// Nothing of the document is left.
    pub fn end(&self) {
        self.navigation.take();
        self.frame.set(false);
        // Requests of the document that still run answer into the old queue.
        self.answers.take();
        self.traversals.take();
        self.moved.take();
        self.errors.take();
        self.beside.take();
        self.scripted.take();
        self.dispatcher.take();
    }

    pub fn scripted(&self) -> Rc<Scripted> {
        self.scripted.borrow().clone()
    }

    pub fn document(&self) -> u64 {
        self.number.get()
    }

    fn sync(&self, doc: &Doc) {
        self.size.set(doc.viewport());
        self.scale.set(doc.scale());
        self.dark.set(doc.scheme() == Scheme::Dark);
        self.time.set(doc.time());
        *self.files.borrow_mut() = Some(doc.net());
        *self.dispatcher.borrow_mut() = doc.dispatcher();
    }

    /// Calls the logic with `doc` as the document its requests are about.
    pub fn enter<R>(&self, doc: &mut Doc, f: impl FnOnce() -> R) -> R {
        self.sync(doc);
        self.enter_base(doc.inner_mut(), f)
    }

    /// The same from inside a listener, where only the engine's document is.
    pub fn enter_base<R>(&self, doc: &mut BaseDocument, f: impl FnOnce() -> R) -> R {
        self.ran.set(true);
        let before = self.doc.replace(std::ptr::from_mut(doc));
        let previous = self.clipboard_read.take();
        let result = f();
        self.clipboard_read.replace(previous);
        self.doc.set(before);
        if before.is_null() && krate_doc::editing::watched(doc) {
            let dispatcher = self.dispatcher.borrow().clone();
            if !dispatcher.is_editing() {
                krate_doc::editing::note_selection(doc, &dispatcher, true);
            }
        }
        result
    }

    #[allow(clippy::mut_from_ref)]
    fn doc(&self) -> &mut BaseDocument {
        let ptr = self.doc.get();
        assert!(!ptr.is_null(), "compiled logic asked outside of a call");
        // SAFETY: `enter` set it from an exclusive borrow that lasts as long as
        // the call, the logic runs on this thread only, and no operation keeps
        // the reference while another one runs.
        unsafe { &mut *ptr }
    }

    fn redraw(&self) {
        self.doc().shell_provider.request_redraw();
    }

    fn layout(&self) -> &mut BaseDocument {
        let doc = self.doc();
        doc.resolve_for_script(self.time.get());
        doc
    }

    pub fn take_navigation(&self) -> Option<Navigation> {
        self.navigation.take()
    }

    /// Has the view run the scripts again soon.
    pub fn wake_view(&self) {
        self.net.wake();
    }

    /// The address the page has now.
    pub fn url(&self) -> String {
        self.url.borrow().clone()
    }

    pub fn take_beside(&self) -> Vec<String> {
        self.beside.take()
    }

    /// Takes over an address that the engine beside the logic moved to.
    pub fn follow(&self, doc: &mut Doc, url: &str) {
        if *self.url.borrow() != url {
            *self.url.borrow_mut() = url.to_owned();
            doc.inner_mut().set_base_url(url);
        }
    }

    pub fn take_frame(&self) -> bool {
        self.frame.take()
    }

    pub fn take_answers(&self) -> VecDeque<Answer> {
        std::mem::take(
            &mut *self
                .answers
                .borrow()
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        )
    }

    pub fn take_traversals(&self) -> Vec<(String, String)> {
        self.traversals.take()
    }

    pub fn take_moved(&self) -> Option<String> {
        self.moved.take()
    }

    pub fn take_errors(&self) -> Vec<String> {
        self.errors.take()
    }

    /// Notes where the page is scrolled to; true when that changed.
    pub fn scrolled_to(&self, scroll: (f64, f64)) -> bool {
        self.scroll.replace(scroll) != scroll
    }

    fn set_url(&self, url: &str) {
        *self.url.borrow_mut() = url.to_owned();
        self.doc().set_base_url(url);
        *self.moved.borrow_mut() = Some(url.to_owned());
    }

    fn viewport_scroll(&self) -> (f64, f64) {
        let at = self.doc().viewport_scroll();
        (at.x, at.y)
    }

    fn load(&self, url: &str, replace: bool, history_index: Option<usize>) {
        *self.navigation.borrow_mut() = Some(Navigation {
            url: url.to_owned(),
            replace,
            history_index,
        });
        self.net.wake();
    }

    fn scroll_root(&self, x: f64, y: f64) {
        let doc = self.layout();
        if let Some(root) = doc.try_root_element().map(|n| n.id) {
            doc.scroll_to(root, x, y, krate_doc::ScrollBehavior::Instant);
        }
    }

    pub fn go(&self, by: i32) {
        if by == 0 {
            let url = self.url.borrow().clone();
            return self.load(&url, true, None);
        }
        let at = self.viewport_scroll();
        let Some(to) = self.session.go(self.number.get(), by, at) else {
            return;
        };
        if to.same_document {
            self.set_url(&to.url);
            self.traversals.borrow_mut().push((to.url, to.state));
            // Before the page hears of it, so not when it wants to do this.
            if !self.manual.get() {
                self.scroll_root(to.scroll.0, to.scroll.1);
            }
            self.net.wake();
        } else {
            self.load(&to.url, false, Some(to.index));
        }
    }

    /// A link to a part of the page that is shown.
    pub fn pushed(&self, doc: &mut Doc, url: &str) {
        self.enter(doc, || {
            let at = self.viewport_scroll();
            self.session.push(self.number.get(), url, "null", false, at);
            self.set_url(url);
            self.traversals
                .borrow_mut()
                .push((url.to_owned(), "null".to_owned()));
        });
        self.net.wake();
    }
}

/// The `Host` of a view's compiled pages.
pub struct Bridge(pub Rc<State>);

impl Bridge {
    fn doc(&self) -> &mut BaseDocument {
        self.0.doc()
    }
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
    use krate_doc::NodeData;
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
    use krate_doc::NodeData;
    for c in kids(doc, id) {
        match doc.get_node(*c).map(|n| &n.data) {
            Some(NodeData::Text(t)) => out.push_str(&t.content),
            Some(NodeData::Element(_)) => text_of(doc, *c, out),
            _ => {}
        }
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

/// The nodes from the root down to `node`.
fn path(doc: &BaseDocument, node: NodeId) -> Vec<NodeId> {
    let mut list: Vec<NodeId> = std::iter::successors(Some(node), |n| d::parent(doc, *n)).collect();
    list.reverse();
    list
}

/// Focusable by its markup and rendered.
fn can_focus(doc: &BaseDocument, id: NodeId) -> bool {
    if !d::connected(doc, id) || krate_doc::focusable(doc, id).is_none() {
        return false;
    }
    let mut at = Some(id);
    while let Some(node) = at.filter(|n| d::is_element(doc, *n)) {
        if doc.resolved_style_value(node, "display") == "none" {
            return false;
        }
        at = doc.get_node(node).and_then(|n| n.parent);
    }
    doc.resolved_style_value(id, "visibility") != "hidden"
}

fn is_root(doc: &BaseDocument, id: NodeId) -> bool {
    doc.try_root_element().is_some_and(|n| n.id == id)
}

/// The padding box before pixel snapping: what `clientWidth` rounds.
fn client_size(n: &krate_doc::DomNode) -> (f32, f32) {
    let u = n.unrounded_layout();
    (
        u.size.width - u.border.left - u.border.right - u.scrollbar_size.width,
        u.size.height - u.border.top - u.border.bottom - u.scrollbar_size.height,
    )
}

fn px(doc: &BaseDocument, id: NodeId, property: &str) -> f64 {
    doc.resolved_style_value(id, property)
        .trim_end_matches("px")
        .parse()
        .unwrap_or(0.0)
}

/// How far to scroll along one axis to align a box as `scrollIntoView` asks.
/// `m` are the scroll margins of the element, `p` the scroll paddings of the
/// port.
fn aligned(align: &str, start: f64, size: f64, extent: f64, m: (f64, f64), p: (f64, f64)) -> f64 {
    let lo = start - m.0 - p.0;
    let hi = start + size + m.1 + p.1 - extent;
    match align {
        "start" => lo,
        "end" => hi,
        "center" => (start - m.0 + start + size + m.1) / 2.0 - (p.0 + extent - p.1) / 2.0,
        // Nearest: no move when it fits, else the closer edge.
        _ if lo >= 0.0 && hi <= 0.0 => 0.0,
        _ if (lo < 0.0 && hi < 0.0) || (lo > 0.0 && hi > 0.0) => {
            if lo.abs() < hi.abs() {
                lo
            } else {
                hi
            }
        }
        _ => 0.0,
    }
}

/// `scrollIntoView`: scroll containers inside the page as little as needed, then
/// the viewport to the alignment asked for.
fn scroll_into_view(doc: &mut BaseDocument, id: NodeId, block: &str, inline: &str) {
    use krate_doc::ScrollBehavior::Instant;
    if !d::connected(doc, id) {
        return;
    }
    let Some(root) = doc.try_root_element().map(|n| n.id) else {
        return;
    };
    let before = doc.viewport_scroll();
    let view = doc.viewport_client_size();
    let margin = ["top", "bottom", "left", "right"]
        .map(|side| px(doc, id, &format!("scroll-margin-{side}")));
    let (my, mx) = ((margin[0], margin[1]), (margin[2], margin[3]));
    let padding = |doc: &BaseDocument, of: NodeId, a: &str, b: &str| {
        let side = |s: &str| px(doc, of, &format!("scroll-padding-{s}"));
        (side(a), side(b))
    };
    // Every scroll container on the way up aligns the element in its own port; a
    // fixed box ends the chain before the viewport.
    let mut fixed = doc.resolved_style_value(id, "position") == "fixed";
    let mut at = doc.get_node(id).and_then(|n| n.parent);
    while let Some(a) = at.filter(|a| *a != root && d::is_element(doc, *a)) {
        if fixed {
            break;
        }
        let scrolls = |axis: &str| {
            matches!(
                doc.resolved_style_value(a, axis).as_str(),
                "auto" | "scroll" | "hidden"
            )
        };
        let (y, x) = (scrolls("overflow-y"), scrolls("overflow-x"));
        if (y || x)
            && let (Some(node), Some(port), Some(r)) = (
                doc.get_node(a),
                doc.get_client_bounding_rect(a),
                doc.get_client_bounding_rect(id),
            )
        {
            let border = node.final_layout().border;
            let (cw, ch) = (node.client_width() as f64, node.client_height() as f64);
            let offset = *node.scroll_offset();
            let dy = if y && node.scroll_height() as f64 > ch + 0.5 {
                let start = r.y - port.y - border.top as f64;
                let p = padding(doc, a, "top", "bottom");
                aligned(block, start, r.height, ch, my, p)
            } else {
                0.0
            };
            let dx = if x && node.scroll_width() as f64 > cw + 0.5 {
                let start = r.x - port.x - border.left as f64;
                let p = padding(doc, a, "left", "right");
                aligned(inline, start, r.width, cw, mx, p)
            } else {
                0.0
            };
            if dx != 0.0 || dy != 0.0 {
                doc.scroll_to(a, offset.x + dx, offset.y + dy, Instant);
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
    let dy = aligned(
        block,
        r.y,
        r.height,
        view.1,
        my,
        padding(doc, root, "top", "bottom"),
    );
    let dx = aligned(
        inline,
        r.x,
        r.width,
        view.0,
        mx,
        padding(doc, root, "left", "right"),
    );
    doc.scroll_to(root, before.x + dx, before.y + dy, Instant);
}

impl Host for Bridge {
    fn node_type(&self, n: Node) -> u32 {
        node_type(self.doc(), id(n))
    }
    fn local_name(&self, n: Node) -> String {
        d::tag(self.doc(), id(n))
    }
    fn namespace(&self, n: Node) -> String {
        let e = self.doc().get_node(id(n)).and_then(|n| n.element_data());
        e.map(|e| e.name.ns.to_string()).unwrap_or_default()
    }
    fn document(&self) -> Node {
        out(self.doc().root_node().id)
    }
    fn root_element(&self) -> Option<Node> {
        self.doc().try_root_element().map(|n| out(n.id))
    }
    fn parent(&self, n: Node) -> Option<Node> {
        d::parent(self.doc(), id(n)).map(out)
    }
    fn child_count(&self, n: Node, elements: bool) -> u32 {
        let doc = self.doc();
        let k = kids(doc, id(n));
        if elements {
            k.iter().filter(|c| d::is_element(doc, **c)).count() as u32
        } else {
            k.len() as u32
        }
    }
    fn child_at(&self, n: Node, index: u32, elements: bool) -> Option<Node> {
        let doc = self.doc();
        let mut k = kids(doc, id(n)).iter().copied();
        let c = if elements {
            k.filter(|c| d::is_element(doc, *c)).nth(index as usize)
        } else {
            k.nth(index as usize)
        };
        c.map(out)
    }
    fn children(&self, n: Node) -> Vec<Node> {
        kids(self.doc(), id(n)).iter().copied().map(out).collect()
    }
    fn first_child(&self, n: Node, elements: bool) -> Option<Node> {
        self.child_at(n, 0, elements)
    }
    fn last_child(&self, n: Node, elements: bool) -> Option<Node> {
        let doc = self.doc();
        let k = kids(doc, id(n));
        k.iter()
            .rev()
            .copied()
            .find(|c| !elements || d::is_element(doc, *c))
            .map(out)
    }
    fn next_sibling(&self, n: Node, elements: bool) -> Option<Node> {
        sibling(self.doc(), id(n), 1, elements).map(out)
    }
    fn previous_sibling(&self, n: Node, elements: bool) -> Option<Node> {
        sibling(self.doc(), id(n), -1, elements).map(out)
    }
    fn ancestors(&self, n: Node) -> Vec<Node> {
        let doc = self.doc();
        std::iter::successors(d::parent(doc, id(n)), |p| d::parent(doc, *p))
            .map(out)
            .collect()
    }
    fn is_connected(&self, n: Node) -> bool {
        d::connected(self.doc(), id(n))
    }
    fn contains(&self, n: Node, other: Node) -> bool {
        contains(self.doc(), id(n), id(other))
    }
    fn compare(&self, a: Node, b: Node) -> u32 {
        // The bits of `compareDocumentPosition`.
        let (a, b) = (id(a), id(b));
        if a == b {
            return 0;
        }
        let doc = self.doc();
        let (pa, pb) = (path(doc, a), path(doc, b));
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
        if at(pa[shared]) < at(pb[shared]) {
            4
        } else {
            2
        }
    }

    fn create_element(&self, namespace: &str, name: &str) -> Node {
        let name = QualName::new(None, namespace.into(), name.into());
        out(self.doc().mutate().create_element(name, Vec::new()))
    }
    fn create_text(&self, text: &str) -> Node {
        out(self.doc().mutate().create_text_node(text))
    }
    fn create_comment(&self, text: &str) -> Node {
        out(self.doc().mutate().create_comment_node(text))
    }
    fn create_fragment(&self) -> Node {
        out(parse::holder(&mut self.doc().mutate(), parse::FRAGMENT))
    }
    fn template_contents(&self, n: Node) -> Option<Node> {
        let doc = self.doc();
        (d::tag(doc, id(n)) == "template").then(|| out(doc.mutate().template_contents(id(n))))
    }
    fn clone_node(&self, n: Node, deep: bool) -> Node {
        let doc = self.doc();
        let new = doc.deep_clone_node(id(n));
        if !deep {
            for c in d::children(doc, new) {
                doc.mutate().remove_and_drop_node(c);
            }
        }
        out(new)
    }
    fn insert(&self, parent: Node, n: Node, before: Option<Node>) -> u32 {
        let (parent, node) = (id(parent), id(n));
        let mut anchor = before.map(id);
        let doc = self.doc();
        if !matches!(node_type(doc, parent), 1 | 9 | 11) || matches!(node_type(doc, node), 0 | 9) {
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
    }
    fn remove(&self, n: Node) -> bool {
        let doc = self.doc();
        let has = d::parent(doc, id(n)).is_some();
        if has {
            doc.mutate().remove_node(id(n));
        }
        has
    }
    fn drop_tree(&self, root: Node) {
        let doc = self.doc();
        if doc.get_node(id(root)).is_some() {
            doc.mutate().remove_and_drop_node(id(root));
        }
    }
    fn parse_fragment(&self, context: Option<Node>, html: &str) -> Node {
        out(parse::fragment(self.doc(), context.map(id), html))
    }
    fn parse_document(&self, html: &str) -> Node {
        out(parse::document(self.doc(), html))
    }
    fn inner_html(&self, n: Node) -> String {
        let mut s = String::new();
        d::inner_html(self.doc(), id(n), &mut s);
        s
    }
    fn outer_html(&self, n: Node) -> String {
        let mut s = String::new();
        d::outer_html(self.doc(), id(n), &mut s);
        s
    }

    fn data(&self, n: Node) -> Option<String> {
        use krate_doc::NodeData;
        match self.doc().get_node(id(n)).map(|n| &n.data)? {
            NodeData::Text(t) => Some(t.content.to_string()),
            NodeData::Comment { contents } => Some(contents.to_string()),
            _ => None,
        }
    }
    fn set_data(&self, n: Node, text: &str) {
        self.doc().mutate().set_node_text(id(n), text);
    }
    fn text(&self, n: Node) -> String {
        let mut s = String::new();
        text_of(self.doc(), id(n), &mut s);
        s
    }
    fn set_text(&self, n: Node, text: &str) -> bool {
        let doc = self.doc();
        match *kids(doc, id(n)) {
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
        }
    }
    fn attribute(&self, n: Node, name: &str) -> Option<String> {
        d::attribute(self.doc(), id(n), name)
    }
    fn set_attribute(&self, n: Node, name: &str, value: &str) {
        d::set_attribute(self.doc(), id(n), name, value);
    }
    fn set_attribute_ns(&self, n: Node, namespace: &str, name: &str, value: &str) {
        let doc = self.doc();
        if !d::is_element(doc, id(n)) {
            return;
        }
        let qual = match name.split_once(':') {
            Some((prefix, local)) if !namespace.is_empty() => {
                QualName::new(Some(prefix.into()), namespace.into(), local.into())
            }
            _ => QualName::new(None, "".into(), name.into()),
        };
        doc.mutate().set_attribute(id(n), qual, value);
    }
    fn remove_attribute(&self, n: Node, name: &str) {
        d::remove_attribute(self.doc(), id(n), name);
    }
    fn attributes(&self, n: Node) -> Vec<String> {
        let e = self.doc().get_node(id(n)).and_then(|n| n.element_data());
        let list = e.map(|e| {
            e.attrs()
                .iter()
                .flat_map(|a| [d::attr_label(&a.name), a.value.to_string()])
                .collect()
        });
        list.unwrap_or_default()
    }

    fn query(&self, scope: Node, selector: &str, limit: u32) -> Option<Vec<Node>> {
        let doc = self.doc();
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
    }
    fn closest(&self, n: Node, selector: &str) -> Option<Vec<Node>> {
        let found = self.doc().closest(id(n), selector).ok()?;
        Some(found.into_iter().map(out).collect())
    }
    fn matches(&self, n: Node, selector: &str) -> i32 {
        self.doc()
            .matches_selector(id(n), selector)
            .map_or(-1, i32::from)
    }
    fn element_by_id(&self, name: &str) -> Option<Node> {
        self.doc().get_element_by_id(name).map(out)
    }

    fn value(&self, n: Node) -> Option<String> {
        d::value(self.doc(), id(n))
    }
    fn set_value(&self, n: Node, text: &str) {
        self.0.redraw();
        // What a script sets is what `change` is measured from, unless the user
        // has typed since.
        let value = || d::value(self.doc(), id(n));
        let unedited = matches!(
            &*self.0.held.borrow(),
            Some((held, was)) if *held == id(n) && value().as_ref() == Some(was)
        );
        d::set_value(self.doc(), id(n), text);
        if unedited {
            let now = value().unwrap_or_default();
            self.0.held.replace(Some((id(n), now)));
        }
    }
    fn checked(&self, n: Node) -> Option<bool> {
        d::checked(self.doc(), id(n))
    }
    fn capture_pointer(&self, n: Node, pointer: u32, on: bool) {
        d::capture_pointer(self.doc(), id(n), pointer, on);
    }
    fn has_pointer_capture(&self, n: Node, pointer: u32) -> bool {
        d::has_pointer_capture(self.doc(), id(n), pointer)
    }
    fn set_checked(&self, n: Node, on: bool) {
        self.0.redraw();
        d::set_checked(self.doc(), id(n), on);
    }
    fn option_selected(&self, n: Node) -> Option<bool> {
        krate_doc::select::option_state(self.doc(), id(n))
    }
    fn set_option_selected(&self, n: Node, on: bool) {
        self.0.redraw();
        krate_doc::select::set_option_selected(self.doc(), id(n), on);
    }
    fn selection(&self, n: Node) -> Vec<f64> {
        let selection = || {
            let e = self
                .doc()
                .get_node(id(n))?
                .element_data()?
                .text_input_data()?;
            let (r, text) = (e.editor.raw_selection().text_range(), e.editor.raw_text());
            let at = |i: usize| text.get(..i).map(|t| t.encode_utf16().count() as f64);
            Some(vec![at(r.start)?, at(r.end)?])
        };
        selection().unwrap_or_default()
    }
    /// The engine does not move the caret either.
    fn set_selection(&self, _: Node, _: u32, _: u32) {}

    fn active(&self) -> Option<Node> {
        let doc = self.doc();
        let root = doc.try_root_element().map(|n| n.id);
        doc.get_focussed_node_id()
            .filter(|i| Some(*i) != root)
            .map(out)
    }
    fn focus(&self, n: Node) -> i32 {
        let doc = self.0.layout();
        if !can_focus(doc, id(n)) {
            return -1;
        }
        if doc.get_focussed_node_id() == Some(id(n)) {
            return 0;
        }
        // We drain the pending blur below, so finish its typing group here.
        let dispatcher = self.0.dispatcher.borrow().clone();
        krate_doc::editing::Editor::new(doc, &dispatcher, self.0.time.get()).close_typing();
        doc.set_focus_to(id(n));
        // The logic sends the events.
        while doc.pop_pending_event().is_some() {}
        if krate_doc::editing::edit_attribute(doc, id(n)) == Some(true) {
            let mut editor = krate_doc::editing::Editor::new(doc, &dispatcher, self.0.time.get());
            editor.caret_into(id(n));
            if !dispatcher.is_editing() {
                editor.note_selection();
            }
        }
        if matches!(super::control(doc, id(n)), Some(super::Control::Text)) {
            let value = d::value(doc, id(n)).unwrap_or_default();
            self.0.held.replace(Some((id(n), value)));
        }
        1
    }
    fn blur(&self) {
        let doc = self.doc();
        let dispatcher = self.0.dispatcher.borrow().clone();
        krate_doc::editing::Editor::new(doc, &dispatcher, self.0.time.get()).close_typing();
        doc.clear_focus();
        while doc.pop_pending_event().is_some() {}
    }
    fn tab_index(&self, n: Node) -> Option<i32> {
        krate_doc::focusable(self.doc(), id(n))
    }

    fn flush(&self) {
        self.0.layout();
    }
    fn svg_text_metrics(&self, n: Node) -> Vec<f64> {
        d::svg_text_metrics(self.0.layout(), id(n))
    }
    fn rect(&self, n: Node) -> Vec<f64> {
        let doc = self.0.layout();
        let found = doc.get_transformed_bounding_rect(id(n));
        let found = found.filter(|_| d::displayed(doc, id(n)));
        found.map_or_else(|| vec![0.0; 4], |r| vec![r.x, r.y, r.width, r.height])
    }
    fn offsets(&self, n: Node) -> Vec<f64> {
        let doc = self.0.layout();
        let id = id(n);
        let none = vec![0.0, 0.0, 0.0, 0.0, -1.0];
        if !d::displayed(doc, id) || !d::connected(doc, id) {
            return none;
        }
        // The offset parent: the nearest positioned ancestor, else the body.
        let mut parent = doc.get_node(id).and_then(|n| n.parent);
        let mut offset_parent: Option<NodeId> = None;
        let body = doc.find_body_node().map(|n| n.id);
        if Some(id) != body
            && !is_root(doc, id)
            && doc.resolved_style_value(id, "position") != "fixed"
        {
            while let Some(p) = parent.filter(|p| d::is_element(doc, *p)) {
                if Some(p) == body || doc.resolved_style_value(p, "position") != "static" {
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
                let border = doc
                    .get_node(op)
                    .map(|n| (n.final_layout().border.left, n.final_layout().border.top));
                let (left, top) = border.unwrap_or((0.0, 0.0));
                x -= p.x + left as f64;
                y -= p.y + top as f64;
            }
        } else {
            let scroll = doc.viewport_scroll();
            x += scroll.x;
            y += scroll.y;
        }
        let parent = offset_parent.map_or(-1.0, |p| p.as_u64() as f64);
        vec![x.round(), y.round(), w.round(), h.round(), parent]
    }
    fn client(&self, n: Node) -> Vec<f64> {
        let doc = self.0.layout();
        if is_root(doc, id(n)) {
            let (w, h) = doc.viewport_client_size();
            return vec![0.0, 0.0, w.round(), h.round()];
        }
        match doc.get_node(id(n)) {
            Some(n) => {
                let (w, h) = client_size(n);
                let border = n.final_layout().border;
                [border.left, border.top, w, h]
                    .map(|v| f64::from(v.round()))
                    .to_vec()
            }
            None => vec![0.0; 4],
        }
    }
    fn boxes(&self, n: Node) -> Vec<f64> {
        let (doc, id) = (self.0.layout(), id(n));
        let Some(n) = doc.get_node(id).filter(|_| d::displayed(doc, id)) else {
            return vec![0.0; 6];
        };
        let l = n.final_layout();
        let cw = l.size.width
            - l.border.left
            - l.border.right
            - l.padding.left
            - l.padding.right
            - l.scrollbar_size.width;
        let ch = l.size.height
            - l.border.top
            - l.border.bottom
            - l.padding.top
            - l.padding.bottom
            - l.scrollbar_size.height;
        [
            cw.max(0.0),
            ch.max(0.0),
            l.size.width,
            l.size.height,
            l.padding.left,
            l.padding.top,
        ]
        .map(f64::from)
        .to_vec()
    }
    fn visible_rect(&self, n: Node) -> Vec<f64> {
        let doc = self.0.layout();
        let id = id(n);
        let found = doc.get_transformed_bounding_rect(id);
        let Some(r) = found.filter(|_| d::displayed(doc, id)) else {
            return Vec::new();
        };
        let mut v = [r.x, r.y, r.x + r.width, r.y + r.height];
        let mut at = d::parent(doc, id);
        while let Some(a) = at.filter(|a| !is_root(doc, *a) && d::is_element(doc, *a)) {
            let (cx, cy) = d::clips(doc, a);
            if (cx || cy)
                && let (Some(node), Some(b)) = (doc.get_node(a), doc.get_client_bounding_rect(a))
            {
                let border = node.final_layout().border;
                if cx {
                    v[0] = v[0].max(b.x + f64::from(border.left));
                    v[2] = v[2].min(b.x + b.width - f64::from(border.right));
                }
                if cy {
                    v[1] = v[1].max(b.y + f64::from(border.top));
                    v[3] = v[3].min(b.y + b.height - f64::from(border.bottom));
                }
            }
            at = d::parent(doc, a);
        }
        v.to_vec()
    }
    fn rendered(&self, n: Node) -> u32 {
        let doc = self.0.layout();
        let id = id(n);
        if !d::connected(doc, id) {
            return 0;
        }
        let mut at = Some(id);
        while let Some(a) = at.filter(|a| d::is_element(doc, *a)) {
            if d::undisplayed(doc, a) {
                return 0;
            }
            at = d::parent(doc, a);
        }
        if doc.resolved_style_value(id, "display") == "contents" {
            2
        } else {
            1
        }
    }
    fn normalize_style(&self, n: Node) {
        d::normalize_style(self.doc(), id(n));
    }
    fn set_indeterminate(&self, n: Node, on: bool) {
        self.0.redraw();
        d::set_indeterminate(self.doc(), id(n), on);
    }
    fn scroll_restoration(&self, manual: bool) {
        self.0.manual.set(manual);
    }
    fn exists(&self, url: &str) -> bool {
        let files = self.0.files.borrow().clone();
        files.is_some_and(|f| f.read_url(url).is_some())
    }
    fn image_size(&self, url: &str) -> Vec<f64> {
        let files = self.0.files.borrow().clone();
        match files.and_then(|f| f.read_url(url)) {
            Some(bytes) => {
                let (w, h) = d::image_size(&bytes);
                vec![w.into(), h.into()]
            }
            None => Vec::new(),
        }
    }
    fn sanitize_value(&self, n: Node, kind: &str, text: &str) -> String {
        krate_doc::editing::list::sanitized(self.doc(), id(n), kind, text)
    }
    fn stepped_value(&self, n: Node, text: &str, by: f64) -> Option<String> {
        krate_doc::editing::list::stepped(self.doc(), id(n), text, by)
    }
    fn value_faults(&self, n: Node, kind: &str, text: &str) -> Vec<f64> {
        let all = krate_doc::editing::list::faults(self.doc(), id(n), kind, text);
        all.map(|f| f64::from(u8::from(f))).to_vec()
    }
    fn date_number(&self, kind: &str, text: &str) -> f64 {
        krate_doc::editing::dates::number(kind, text).unwrap_or(f64::NAN)
    }
    fn date_text(&self, kind: &str, number: f64) -> String {
        krate_doc::editing::dates::text(kind, number)
    }
    fn scroll(&self, n: Node) -> Vec<f64> {
        let doc = self.0.layout();
        let id = id(n);
        let Some(n) = doc.get_node(id) else {
            return vec![0.0; 4];
        };
        if is_root(doc, id) {
            let scroll = doc.viewport_scroll();
            let (w, h) = doc.viewport_client_size();
            return vec![
                scroll.x,
                scroll.y,
                f64::from(n.scroll_width().round()).max(w.round()),
                f64::from(n.scroll_height().round()).max(h.round()),
            ];
        }
        // Without overflow the extent is the padding box, which browsers round
        // from its unsnapped size.
        let (w, h) = client_size(n);
        let extent = |scroll: f32, snapped: f32, exact: f32| {
            f64::from(
                if scroll <= snapped + 1.0 {
                    exact
                } else {
                    scroll
                }
                .round(),
            )
        };
        vec![
            n.scroll_offset().x,
            n.scroll_offset().y,
            extent(n.scroll_width(), n.client_width(), w),
            extent(n.scroll_height(), n.client_height(), h),
        ]
    }
    fn set_scroll(&self, n: Node, x: f64, y: f64) {
        let doc = self.0.layout();
        doc.scroll_to(id(n), x, y, krate_doc::ScrollBehavior::Instant);
    }
    fn scroll_into_view(&self, n: Node, block: &str, inline: &str) {
        scroll_into_view(self.0.layout(), id(n), block, inline);
    }
    fn show_picker(&self, n: Node) {
        self.0.layout().ask_date_picker(id(n));
    }
    fn element_at(&self, x: f64, y: f64) -> Option<Node> {
        let doc = self.0.layout();
        doc.element_from_point(x as f32, y as f32).map(out)
    }
    fn style(&self, n: Node, property: &str) -> String {
        self.0.layout().resolved_style_value(id(n), property)
    }
    fn set_style(&self, n: Node, property: &str, value: &str) {
        d::set_style(self.doc(), id(n), property, value);
    }
    fn css_supports(&self, property: &str, value: &str) -> bool {
        if value.is_empty() {
            return krate_doc::css_property_is_supported(property);
        }
        // Whether a style attribute takes the declaration.
        let doc = self.doc();
        let name = QualName::new(None, "http://www.w3.org/1999/xhtml".into(), "div".into());
        let probe = doc.mutate().create_element(name, Vec::new());
        d::set_style(doc, probe, property, value);
        let kept = d::attribute(doc, probe, "style").is_some_and(|s| !s.trim().is_empty());
        doc.mutate().remove_and_drop_node(probe);
        kept
    }
    fn viewport(&self) -> Vec<f64> {
        let (w, h) = self.0.size.get();
        let scroll = self.doc().viewport_scroll();
        vec![
            w.into(),
            h.into(),
            scroll.x,
            scroll.y,
            self.0.scale.get().into(),
            f64::from(u8::from(self.0.dark.get())),
            krate_doc::preference_bits(),
            krate_doc::pointer_code(),
            f64::from(u8::from(self.0.net.hidden.get())),
        ]
    }
    fn scroll_to(&self, x: f64, y: f64) {
        self.0.scroll_root(x, y);
    }

    fn set_modal(&self, n: Node, on: bool) {
        self.0.redraw();
        toplayer::set_modal(self.doc(), id(n), on);
    }
    fn is_modal(&self, n: Node) -> bool {
        toplayer::is_modal(self.doc(), id(n))
    }
    fn dialog_focus(&self, n: Node) -> Node {
        out(toplayer::dialog_focus_target(self.doc(), id(n)))
    }
    fn set_previous_focus(&self, n: Node, previous: Option<Node>) {
        toplayer::set_previous_focus(self.doc(), id(n), previous.map(id));
    }
    fn take_previous_focus(&self, n: Node) -> Option<Node> {
        toplayer::take_previous_focus(self.doc(), id(n)).map(out)
    }
    fn popover_kind(&self, n: Node) -> Option<String> {
        use toplayer::PopoverKind;
        let kind = toplayer::popover_kind(self.doc(), id(n))?;
        Some(
            match kind {
                PopoverKind::Auto => "auto",
                PopoverKind::Manual => "manual",
                PopoverKind::Hint => "hint",
            }
            .to_owned(),
        )
    }
    fn popover_open(&self, n: Node) -> bool {
        toplayer::popover_open(self.doc(), id(n))
    }
    fn set_popover_open(&self, n: Node, open: bool, invoker: Option<Node>) {
        self.0.redraw();
        toplayer::set_popover_open(self.doc(), id(n), open, invoker.map(id));
    }
    fn popovers_until(&self, n: Option<Node>) -> Vec<Node> {
        self.0.redraw();
        let above = toplayer::hide_until(self.doc(), n.map(id));
        above.into_iter().map(out).collect()
    }
    fn popover_ancestor(&self, n: Node) -> Option<Node> {
        toplayer::popover_ancestor(self.doc(), id(n)).map(out)
    }

    fn now(&self) -> f64 {
        self.0.started.get().elapsed().as_secs_f64() * 1000.0
    }
    fn epoch(&self) -> f64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let since = self.now();
        now.map_or(0.0, |d| d.as_secs_f64() * 1000.0 - since)
    }
    fn wake(&self, _ms: f64) {
        // The next pump says how long it is until the timer.
        self.0.net.wake();
    }
    fn request_frame(&self) {
        self.0.frame.set(true);
        self.0.net.wake();
    }
    fn random(&self, bytes: u32) -> Vec<u8> {
        let mut out = vec![0; bytes.min(65536) as usize];
        if getrandom::fill(&mut out).is_err() {
            eprintln!("krate: page: the system gave no random bytes");
        }
        out
    }
    fn user_agent(&self) -> String {
        format!(
            "Mozilla/5.0 ({}) KrateNative/{}",
            krate_doc::user_agent_platform(),
            env!("CARGO_PKG_VERSION")
        )
    }
    fn log(&self, level: u32, message: &str) {
        let error = level >= 3;
        if error || self.0.net.debug() {
            eprintln!("krate: page: {message}");
        }
        if error {
            self.0.errors.borrow_mut().push(message.to_owned());
        }
    }
    fn url(&self) -> String {
        self.0.url.borrow().clone()
    }
    fn parse_url(&self, url: &str, base: Option<&str>) -> Vec<String> {
        let base = base.and_then(|b| url::Url::parse(b).ok());
        match url::Url::options().base_url(base.as_ref()).parse(url) {
            Ok(u) => parts(&u),
            Err(_) => Vec::new(),
        }
    }
    fn set_url_part(&self, url: &str, part: u32, value: &str) -> Vec<String> {
        use url::quirks as q;
        let Ok(mut u) = url::Url::parse(url) else {
            return Vec::new();
        };
        match part {
            0 => match url::Url::parse(value) {
                Ok(new) => u = new,
                Err(_) => return Vec::new(),
            },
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
    fn push_state(&self, url: &str, state: &str, replace: bool) {
        let at = self.0.viewport_scroll();
        let s = &self.0;
        s.session.push(s.number.get(), url, state, replace, at);
        s.set_url(url);
        // The router shows that page itself, which only works when its code is
        // compiled too: an engine needs a document of its own.
        if matches!(s.app.page(url), Some((_, Runs::Engine))) {
            s.load(url, true, None);
        }
    }
    fn state(&self) -> Option<String> {
        self.0.session.state()
    }
    fn history_go(&self, delta: i32) {
        self.0.go(delta);
    }
    fn history_length(&self) -> u32 {
        self.0.session.history_len() as u32
    }
    fn navigate(&self, url: &str, replace: bool) {
        let s = &self.0;
        let here = s.url.borrow().clone();
        let Ok(to) = url::Url::parse(&here).and_then(|b| b.join(url)) else {
            return;
        };
        let to = to.to_string();
        let to = inside(&to).unwrap_or(to);
        // Another part of this page needs no load.
        if to.split_once('#').map(|p| p.0) == here.split('#').next() {
            let at = s.viewport_scroll();
            s.session.push(s.number.get(), &to, "null", replace, at);
            s.set_url(&to);
            s.traversals
                .borrow_mut()
                .push((to.clone(), "null".to_owned()));
            let name = to.split_once('#').map_or("", |p| p.1);
            let doc = s.layout();
            match doc.get_element_by_id(name) {
                Some(target) => scroll_into_view(doc, target, "start", "nearest"),
                None if name.is_empty() => s.scroll_root(0.0, 0.0),
                None => {}
            }
            s.net.wake();
        } else {
            s.load(&to, replace, None);
        }
    }
    fn storage(&self, kind: u32) -> Vec<String> {
        let area = self.0.session.storage_area(kind).borrow();
        area.iter()
            .flat_map(|(k, v)| [k.clone(), v.clone()])
            .collect()
    }
    fn store(&self, kind: u32, key: Option<&str>, value: Option<&str>) {
        {
            let mut area = self.0.session.storage_area(kind).borrow_mut();
            match (key, value) {
                (Some(key), Some(value)) => match area.iter_mut().find(|(k, _)| k == key) {
                    Some(pair) => pair.1 = value.to_owned(),
                    None => area.push((key.to_owned(), value.to_owned())),
                },
                (Some(key), None) => area.retain(|(k, _)| k != key),
                (None, _) => area.clear(),
            }
        }
        if kind == 0 {
            self.0.session.persist_local();
        }
    }
    fn cookies(&self) -> String {
        self.0.session.cookies()
    }
    fn set_cookie(&self, text: &str) {
        self.0.session.set_cookie(text);
    }
    fn fetch(
        &self,
        request: u32,
        method: &str,
        url: &str,
        header_lines: &str,
        body: Option<&[u8]>,
    ) {
        let here = self.0.url.borrow().clone();
        let url = url::Url::parse(&here)
            .and_then(|b| b.join(url))
            .map_or_else(|_| url.to_owned(), |u| u.to_string());
        let sink = Sink {
            id: request,
            queue: self.0.answers.borrow().clone(),
            wake: Box::new(self.0.net.wake_from_thread()),
        };
        // What a script made is here already.
        if url.starts_with("blob:") {
            let files = self.0.files.borrow().clone();
            match files.and_then(|f| f.local(&url)) {
                Some((media, bytes)) => {
                    let lines = format!("content-type: {media}");
                    sink.push(HEAD, 200, lines, Vec::new(), None);
                    sink.push(CHUNK, 0, String::new(), bytes.to_vec(), None);
                    sink.end();
                }
                None => sink.error("no such blob"),
            }
            return;
        }
        let request = FetchRequest {
            id: REQUESTS | u64::from(request),
            method: method.to_owned(),
            url: inside(&url).unwrap_or(url),
            headers: headers(header_lines),
            body: body.map(<[u8]>::to_vec),
        };
        self.0.net.start(request, sink);
    }
    fn fetch_abort(&self, request: u32) {
        self.0.net.fetch_abort(REQUESTS | u64::from(request));
        let answers = self.0.answers.borrow();
        let mut queue = answers.lock().unwrap_or_else(|e| e.into_inner());
        queue.retain(|a| a.id != request);
    }
    fn clipboard(&self) -> Option<String> {
        self.0.net.clipboard_read()
    }
    fn resized(&self, targets: &[Node], known: &[f64]) -> Vec<f64> {
        observe::resized(self.0.layout(), targets.iter().map(|n| id(*n)), known)
    }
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
        observe::crossed(self.0.layout(), targets.iter().map(|n| id(*n)), &known, within.map(id), root, thresholds)
    }
    fn editing(&self, name: &str, numbers: &[f64], strings: &[u8]) -> Vec<u8> {
        let strings = unpack(strings).1;
        let net = &self.0.net;
        match name {
            "clipFormats" => {
                self.0.clipboard_read.borrow_mut().clear();
                let Some(all) = net.clipboard_formats() else {
                    // A denied read is distinct from an empty clipboard.
                    return pack(&[0.0], &[]);
                };
                let names: Vec<&[u8]> = all.iter().map(String::as_bytes).collect();
                let answer = pack(&[], &names);
                self.0.clipboard_read.replace(all);
                return answer;
            }
            "clipReadFormat" => {
                let format = String::from_utf8_lossy(strings.first().copied().unwrap_or_default());
                let mut allowed = self.0.clipboard_read.borrow_mut();
                let Some(index) = allowed.iter().position(|name| name == &format) else {
                    return pack(&[], &[]);
                };
                allowed.swap_remove(index);
                drop(allowed);
                let found = net.clipboard_read_format(&format);
                let found: Vec<&[u8]> = found.iter().map(Vec::as_slice).collect();
                return pack(&[], &found);
            }
            "clipWriteFormats" => {
                let (names, data) = strings.split_at(strings.len() / 2);
                let formats = names.iter().zip(data);
                let formats =
                    formats.map(|(n, d)| Format::new(&String::from_utf8_lossy(n), d.to_vec()));
                net.clipboard_write_formats(formats.collect());
                return pack(&[], &[]);
            }
            _ => {}
        }
        // Both are taken out: the edit may tell events, whose listeners ask here again.
        let scripted = self.0.scripted();
        let dispatcher = self.0.dispatcher.borrow().clone();
        let doc = if script::needs_layout(name) {
            self.0.layout()
        } else {
            self.doc()
        };
        let time = self.0.time.get();
        let answer = scripted.call(doc, &dispatcher, time, name, numbers, &strings);
        self.0.redraw();
        // A script reads the clipboard right after it copied.
        if let Some(copied) = answer.copied {
            net.clipboard_write_formats(copied);
        }
        let items: Vec<&[u8]> = answer.items.iter().map(Vec::as_slice).collect();
        pack(&answer.numbers, &items)
    }
    fn set_clipboard(&self, text: &str) {
        crate::native::write_text(text);
    }
    fn dialog(&self, kind: u32, message: &str, default: &str) -> Option<String> {
        let kind = u8::try_from(kind).unwrap_or(0);
        let answer = self.0.net.dialog(kind, message, default);
        // As the engine's platform layer reads it.
        answer.map(|(accepted, text)| {
            if accepted {
                format!("1{text}")
            } else {
                String::new()
            }
        })
    }
    fn blob_put(&self, url: &str, media: &str, body: &[u8]) {
        if let Some(files) = &*self.0.files.borrow() {
            files.put_blob(url.to_owned(), media.to_owned(), body.to_vec());
        }
    }
    fn blob_drop(&self, url: &str) {
        if let Some(files) = &*self.0.files.borrow() {
            files.drop_blob(url);
        }
    }
    fn download(&self, url: &str, name: &str) {
        let files = self.0.files.borrow().clone();
        let body = files.and_then(|f| f.local(url).map(|(_, bytes)| bytes.to_vec()));
        if body.is_some() || !(url.starts_with("data:") || url.starts_with("blob:")) {
            self.0.net.download(url, name, body);
        }
    }
    fn open_external(&self, url: &str) {
        self.0.net.open_external(url);
    }
    fn run_beside(&self, url: &str) {
        let here = self.0.url();
        if let Ok(to) = url::Url::parse(&here).and_then(|b| b.join(url)) {
            self.0.beside.borrow_mut().push(to.to_string());
            self.0.wake_view();
        }
    }
    fn close(&self) {
        self.0.net.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_come_in_either_form() {
        let want = vec![
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "x:y".to_owned()),
        ];
        assert_eq!(headers("a: 1\nb: x:y"), want);
        assert_eq!(headers("a\n1\nb\nx:y\n"), want);
        assert_eq!(headers(""), []);
    }
}
