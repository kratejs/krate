//! The document for somebody who does not see it: a tree of what is on the page
//! with roles, names, states and text, as ARIA 1.2, HTML-AAM and the computation
//! of accessible names say.
//!
//! No system and no library of one is in here. A window hands the tree to an
//! assistive technology and brings back what that asks for ([`Doc::act`]).
//!
//! A [`Tree`] exists only while somebody listens. [`Tree::update`] then looks at
//! what changed since the last call (`BaseDocument::take_changes`) and at what
//! depends on it: the elements around it, those it names and those it is counted
//! with. A page nobody listens to pays for one test of an `Option` for each change.

mod act;
mod dom;
mod dump;
mod name;
mod role;
mod state;
mod text;

pub use act::{Action, Scroll, Target};
pub use name::From;
pub use role::Role;
pub use state::{Complete, Current, Invalid, Live, Popup, Range, Sort, State, Tristate};
pub use text::{Run, Text};

use crate::Doc;
use blitz_dom::{BaseDocument, NodeId};
use dom::*;
use name::Namer;
use std::collections::{HashMap, HashSet};
use text::Layouts;

/// Names something in a tree as long as it is there: a node of the document, or
/// the marker of a list item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u64);

/// The ids of the engine have a version that counts up in the bits above.
const MARKER: u64 = 1 << 62;

impl Id {
    pub fn of(node: NodeId) -> Self {
        Self(node.as_u64())
    }

    fn marker(item: NodeId) -> Self {
        Self(item.as_u64() | MARKER)
    }

    /// The node of the document, for a marker its list item.
    pub fn node(self) -> NodeId {
        NodeId::from_u64(self.0 & !MARKER)
    }

    fn is_marker(self) -> bool {
        self.0 & MARKER != 0
    }
}

/// Where something is, in pixels of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    /// From the corner of what it is in. What is in a scroll container moves with
    /// its content, so this does not change when that is scrolled.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// How far its own content is scrolled and can be.
    pub scroll: Option<[f64; 4]>,
    /// It has a box.
    pub known: bool,
}

/// Something on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub role: Role,
    pub name: String,
    pub name_from: From,
    pub description: String,
    pub children: Vec<Id>,
    pub state: State,
    pub place: Place,
    /// Of a text, or of a field with text.
    pub text: Option<Text>,
    /// Those it names in relations. Some may not be in the tree.
    pub labelled_by: Vec<Id>,
    pub described_by: Vec<Id>,
    pub controls: Vec<Id>,
    pub details: Vec<Id>,
    pub flows_to: Vec<Id>,
    pub error: Option<Id>,
    pub active: Option<Id>,
}

impl Node {
    fn new(role: Role) -> Self {
        Self {
            role,
            name: String::new(),
            name_from: From::Nothing,
            description: String::new(),
            children: Vec::new(),
            state: State::default(),
            place: Place::default(),
            text: None,
            labelled_by: Vec::new(),
            described_by: Vec::new(),
            controls: Vec::new(),
            details: Vec::new(),
            flows_to: Vec::new(),
            error: None,
            active: None,
        }
    }

    /// Whether there is nothing to tell of it but what is in it.
    pub fn ignored(&self) -> bool {
        let s = &self.state;
        matches!(self.role, Role::Generic | Role::None)
            && self.name.is_empty()
            && self.description.is_empty()
            && !s.focusable
            && s.live.is_none()
            && !s.busy
            && s.role_description.is_none()
    }
}

struct Entry {
    node: Node,
    parent: Option<Id>,
    /// Whether it is in the modal dialog that is open.
    within: bool,
    laid: Option<Laid>,
}

/// How a text was laid out when its lines were looked at.
#[derive(Clone, Copy)]
struct Laid {
    /// The element that did, and its size then.
    by: (NodeId, [u32; 3]),
    /// The box around the lines, from the corner of that element.
    at: [f64; 4],
}

/// What an update changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    /// Those that are new or not as they were, parents before children.
    pub nodes: Vec<Id>,
    pub removed: Vec<Id>,
    pub focus: bool,
    /// How many nodes were looked at.
    pub looked: usize,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.removed.is_empty() && !self.focus
    }
}

/// How much of the document an update looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    /// What changed, but not whether anything else moved.
    Content,
    /// Also the places of everything, when something moved.
    Places,
}

pub struct Tree {
    root: Id,
    entries: HashMap<Id, Entry>,
    focus: Id,
    /// What the elements were named or described by, to name them again.
    refs: HashMap<NodeId, Vec<NodeId>>,
    /// The controls and their labels.
    labels: HashMap<NodeId, Vec<NodeId>>,
    /// Who has an element that is elsewhere in the document (`aria-owns`).
    owners: HashMap<NodeId, NodeId>,
    modal: Option<NodeId>,
    selected: Vec<NodeId>,
    /// `NodeTree::moves` when the places were last looked at.
    moves: Option<u64>,
    focused: Option<NodeId>,
    /// What changed since the places of everything were looked at: the lines in it
    /// may be others.
    relaid: HashSet<NodeId>,
}

impl Tree {
    /// The tree of all of the document, which must be laid out.
    pub fn new(doc: &mut Doc) -> Self {
        let base = doc.inner_mut();
        base.watch_changes(true);
        let mut tree = Self {
            root: Id::of(base.root_element().id),
            entries: HashMap::new(),
            focus: Id(0),
            refs: HashMap::new(),
            labels: HashMap::new(),
            owners: HashMap::new(),
            modal: None,
            selected: Vec::new(),
            moves: None,
            focused: None,
            relaid: HashSet::new(),
        };
        tree.build_all(doc, None);
        tree
    }

    /// Nobody listens any more.
    pub fn end(self, doc: &mut Doc) {
        doc.inner_mut().watch_changes(false);
    }

    pub fn root(&self) -> Id {
        self.root
    }

    /// What has the focus, the root when it is the page itself.
    pub fn focus(&self) -> Id {
        self.focus
    }

    pub fn get(&self, id: Id) -> Option<&Node> {
        self.entries.get(&id).map(|e| &e.node)
    }

    pub fn parent(&self, id: Id) -> Option<Id> {
        self.entries.get(&id)?.parent
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Everything, parents before children.
    pub fn all(&self) -> Vec<Id> {
        let mut out = Vec::with_capacity(self.entries.len());
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(entry) = self.entries.get(&id) {
                out.push(id);
                stack.extend(entry.node.children.iter().rev());
            }
        }
        out
    }

    fn build_all(&mut self, doc: &Doc, focus: Option<NodeId>) -> Changes {
        self.entries.clear();
        self.refs.clear();
        self.selected.clear();
        let base = doc.inner();
        self.root = Id::of(base.root_element().id);
        self.modal = crate::toplayer::top_modal(base);
        self.focused = focus.or_else(|| doc.focused());
        let all = in_order(base);
        self.labels = labels(base, &all);
        self.owners = owners(base, &all);
        let mut pass = Pass::new(doc, self);
        pass.visit(pass.tree.root, None, false);
        let looked = pass.looked;
        self.moves = None;
        self.places(doc, &mut HashSet::new());
        self.focus = self.focus_in(base);
        Changes {
            nodes: self.all(),
            removed: Vec::new(),
            focus: true,
            looked,
        }
    }

    /// Brings the tree up to the document, which must be laid out. `focus` names
    /// the element that has the focus when the document does not know: an entry of
    /// a menu.
    pub fn update(&mut self, doc: &mut Doc, focus: Option<NodeId>, extent: Extent) -> Changes {
        let changed = doc.inner_mut().take_changes();
        let base = doc.inner();
        let modal = crate::toplayer::top_modal(base);
        if Id::of(base.root_element().id) != self.root || modal != self.modal {
            let before: HashSet<Id> = self.entries.keys().copied().collect();
            let mut changes = self.build_all(doc, focus);
            let gone = before.iter().filter(|id| !self.entries.contains_key(id));
            changes.removed = gone.copied().collect();
            return changes;
        }
        let mut dirty: HashSet<NodeId> = changed.into_iter().collect();
        self.relaid.extend(&dirty);
        let focused = focus.or_else(|| doc.focused());
        // Its caret may have moved without a word.
        dirty.extend(focused);
        if focused != self.focused {
            dirty.extend(self.focused);
        }
        self.focused = focused;
        dirty.extend(self.selected.drain(..));
        for (root, ..) in base.get_text_selection_ranges() {
            let inline = base
                .get_node(root)
                .and_then(|n| n.element_data()?.inline_layout_data.as_ref());
            dirty.extend(
                inline
                    .iter()
                    .flat_map(|l| l.sources.iter().map(|(_, n)| *n)),
            );
        }
        dirty.retain(|id| base.get_node(*id).is_some());
        let moved = self.moves != Some(base.tree().moves());
        let mut changes = Changes::default();
        let mut touched = HashSet::new();
        // Naming one thing can name another; a label that names a control inside
        // of another label is as deep as it goes.
        for _ in 0..4 {
            if dirty.is_empty() {
                break;
            }
            let more = self.again(doc, dirty, &mut touched, &mut changes);
            dirty = more;
        }
        if moved && extent == Extent::Places {
            self.places(doc, &mut touched);
        } else {
            self.places_of(doc, &mut touched);
        }
        let to = self.focus_in(base);
        changes.focus = to != self.focus;
        self.focus = to;
        changes.removed.retain(|id| !self.entries.contains_key(id));
        touched.retain(|id| self.entries.contains_key(id));
        changes.nodes = touched.into_iter().collect();
        // Parents first: by how deep they are.
        changes
            .nodes
            .sort_by_cached_key(|id| (self.depth(*id), id.0));
        changes
    }

    fn depth(&self, id: Id) -> usize {
        std::iter::successors(self.parent(id), |p| self.parent(*p)).count()
    }

    /// Looks at the changed nodes again, and what is around them. The result is
    /// what has to be looked at because of it.
    fn again(
        &mut self,
        doc: &Doc,
        mut dirty: HashSet<NodeId>,
        touched: &mut HashSet<Id>,
        changes: &mut Changes,
    ) -> HashSet<NodeId> {
        let base = doc.inner();
        let mut path = HashSet::new();
        let climb = |id: NodeId, path: &mut HashSet<NodeId>| {
            let mut at = base.get_node(id).and_then(|n| n.parent);
            while let Some(up) = at {
                if !path.insert(up) {
                    break;
                }
                at = base.get_node(up).and_then(|n| n.parent);
            }
        };
        // Whether the text of a label is read hangs on its control.
        let told = dirty.iter().filter_map(|id| self.labels.get(id)).flatten();
        let told: Vec<NodeId> = told.copied().collect();
        dirty.extend(told);
        dirty.retain(|id| base.get_node(*id).is_some());
        for id in &dirty {
            climb(*id, &mut path);
        }
        // Those that are named by something that changed.
        let named: Vec<NodeId> = self
            .refs
            .iter()
            .filter(|(of, by)| {
                base.get_node(**of).is_some()
                    && (by.iter().any(|b| dirty.contains(b) || path.contains(b))
                        || references(base, **of) != **by)
            })
            .map(|(of, _)| *of)
            .collect();
        for of in named {
            dirty.insert(of);
            climb(of, &mut path);
        }
        for (owned, owner) in &self.owners {
            if dirty.contains(owned) || path.contains(owned) {
                path.insert(*owner);
                climb(*owner, &mut path);
            }
        }
        let relabel = dirty.iter().any(|id| {
            let kind = tag(base, *id);
            kind == "label"
                || has_attr(base, *id, "aria-owns")
                || !self.entries.contains_key(&Id::of(*id))
        }) || !self.owners.is_empty();
        let mut pass = Pass::new(doc, self);
        pass.dirty = dirty;
        pass.path = path;
        pass.visit(pass.tree.root, None, false);
        changes.looked += pass.looked;
        changes.removed.extend(pass.removed);
        let structure = pass.structure;
        touched.extend(pass.touched);
        if !relabel && !structure {
            return HashSet::new();
        }
        // Labels came, went or name something else now.
        let all = in_order(base);
        let labels = labels(base, &all);
        let owners = owners(base, &all);
        let mut more = HashSet::new();
        for control in self.labels.keys().chain(labels.keys()) {
            let (was, is) = (self.labels.get(control), labels.get(control));
            if was != is {
                more.insert(*control);
                more.extend(was.into_iter().chain(is).flatten());
            }
        }
        for owned in self.owners.keys().chain(owners.keys()) {
            let (was, is) = (self.owners.get(owned), owners.get(owned));
            if was != is {
                more.extend(was.into_iter().chain(is).copied());
                more.extend(base.get_node(*owned).and_then(|n| n.parent));
                more.insert(*owned);
            }
        }
        self.labels = labels;
        self.owners = owners;
        more.retain(|id| base.get_node(*id).is_some());
        more
    }

    fn focus_in(&self, base: &BaseDocument) -> Id {
        // A date field has it in one of its segments.
        let part = self.focused.and_then(|id| base.date_focus(id));
        if let Some(part) = part.filter(|p| self.entries.contains_key(&Id::of(*p))) {
            return Id::of(part);
        }
        let mut at = self.focused;
        while let Some(id) = at {
            if self.entries.contains_key(&Id::of(id)) {
                return Id::of(id);
            }
            at = base.get_node(id).and_then(|n| n.parent);
        }
        self.root
    }

    /// Forgets something and what is in it.
    fn forget(&mut self, id: Id, removed: &mut Vec<Id>) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if let Some(entry) = self.entries.remove(&id) {
                self.refs.remove(&id.node());
                removed.push(id);
                let own = |c: &Id| self.entries.get(c).is_some_and(|e| e.parent == Some(id));
                stack.extend(entry.node.children.iter().copied().filter(own));
            }
        }
    }

    // Places.

    /// Where everything is now.
    fn places(&mut self, doc: &Doc, touched: &mut HashSet<Id>) {
        self.moves = Some(doc.inner().tree().moves());
        let layouts = Layouts::default();
        let mut stack = vec![(self.root, (0.0, 0.0))];
        while let Some((id, from)) = stack.pop() {
            let Some(here) = self.put(doc, &layouts, id, from, touched) else {
                continue;
            };
            let Some(entry) = self.entries.get(&id) else {
                continue;
            };
            stack.extend(entry.node.children.iter().map(|c| (*c, here)));
        }
        self.relaid.clear();
    }

    /// Where those are that changed.
    fn places_of(&mut self, doc: &Doc, touched: &mut HashSet<Id>) {
        let layouts = Layouts::default();
        for id in touched.iter().copied().collect::<Vec<_>>() {
            let Some(parent) = self.entries.get(&id).map(|e| e.parent) else {
                continue;
            };
            let from = parent.map_or((0.0, 0.0), |p| self.inside(doc, p));
            self.put(doc, &layouts, id, from, touched);
        }
    }

    /// The corner of the content of something, on the page.
    fn inside(&self, doc: &Doc, id: Id) -> (f64, f64) {
        if id == self.root {
            return (0.0, 0.0);
        }
        let mut at = Some(id);
        while let Some(id) = at {
            let Some(entry) = self.entries.get(&id) else {
                break;
            };
            if let Some(r) = box_of(doc, id) {
                let [sx, sy, ..] = entry.node.place.scroll.unwrap_or_default();
                return (r[0] - sx, r[1] - sy);
            }
            at = entry.parent;
        }
        (0.0, 0.0)
    }

    /// Notes where one thing is, inside of something whose content starts at `from`.
    /// The result is where its own content starts.
    fn put(
        &mut self,
        doc: &Doc,
        layouts: &Layouts,
        id: Id,
        from: (f64, f64),
        touched: &mut HashSet<Id>,
    ) -> Option<(f64, f64)> {
        let base = doc.inner();
        let root = id == self.root;
        let entry = self.entries.get_mut(&id)?;
        let node = base.get_node(id.node())?;
        let mut place = Place::default();
        let mut here = from;
        let mut text = None;
        if entry.node.role == Role::StaticText {
            let by = layouts
                .place(base, id.node())
                .and_then(|p| signature(base, p.root));
            let same = entry.laid.filter(|laid| {
                Some(laid.by) == by
                    && !touched.contains(&id)
                    && !self.relaid.contains(&owner_of(base, laid.by.0))
            });
            if same.is_none() {
                entry.laid = by.and_then(|by| {
                    let (_, mut lines) = layouts.laid_out(base, id.node())?;
                    let at = gather(&mut lines)?;
                    text = Some(lines);
                    Some(Laid { by, at })
                });
            }
            if let Some((laid, r)) = entry.laid.and_then(|l| Some((l, doc.rect(l.by.0)?))) {
                let [x, y, width, height] = laid.at;
                place = Place {
                    x: r[0] - from.0 + x,
                    y: r[1] - from.1 + y,
                    width,
                    height,
                    scroll: None,
                    known: true,
                };
            }
        } else if root {
            let (w, h) = doc.viewport();
            let (x, y) = doc.viewport_scroll();
            let (pw, ph) = doc.page_size();
            let (w, h) = (f64::from(w), f64::from(h));
            place = Place {
                x: 0.0,
                y: 0.0,
                width: w,
                height: h,
                scroll: Some([
                    x,
                    y,
                    (f64::from(pw) - w).max(0.0),
                    (f64::from(ph) - h).max(0.0),
                ]),
                known: true,
            };
            here = (0.0, 0.0);
        } else if let Some(r) = box_of(doc, id) {
            let scrolls = node.is_scroll_container() && !id.is_marker();
            let scroll = scrolls.then(|| {
                let (x, y) = doc.scroll_offset(id.node());
                let (w, h) = doc.scroll_size(id.node());
                let (cw, ch) = doc.client_size(id.node());
                [x, y, f64::from(w - cw).max(0.0), f64::from(h - ch).max(0.0)]
            });
            place = Place {
                x: r[0] - from.0,
                y: r[1] - from.1,
                width: r[2],
                height: r[3],
                scroll,
                known: true,
            };
            let [sx, sy, ..] = scroll.unwrap_or_default();
            here = (r[0] - sx, r[1] - sy);
        }
        // Sums of offsets differ in their last bits when something scrolls.
        for v in [
            &mut place.x,
            &mut place.y,
            &mut place.width,
            &mut place.height,
        ] {
            *v = (*v * 64.0).round() / 64.0;
        }
        if entry.node.place != place {
            entry.node.place = place;
            touched.insert(id);
        }
        if let Some(text) = text {
            if entry.node.text.as_ref() != Some(&text) {
                entry.node.text = Some(text);
                touched.insert(id);
            }
        }
        Some(here)
    }
}

/// The element of the page an anonymous box is made for.
fn owner_of(base: &BaseDocument, root: NodeId) -> NodeId {
    let node = base.get_node(root).filter(|n| n.is_anonymous());
    node.and_then(|n| n.parent).unwrap_or(root)
}

/// Changes when a paragraph is laid out in another way.
fn signature(base: &BaseDocument, root: NodeId) -> Option<(NodeId, [u32; 3])> {
    let node = base.get_node(root)?;
    let inline = node.element_data()?.inline_layout_data.as_ref()?;
    let size = node.unrounded_layout().size;
    let lines = inline.layout.len() as u32;
    Some((root, [size.width.to_bits(), size.height.to_bits(), lines]))
}

/// The box around the lines of a text, and the lines from its corner.
fn gather(text: &mut Text) -> Option<[f64; 4]> {
    let runs = &mut text.runs;
    let first = runs.first()?;
    let mut b = [
        first.x,
        first.y,
        first.x + first.width,
        first.y + first.height,
    ];
    for r in runs.iter() {
        b[0] = b[0].min(r.x);
        b[1] = b[1].min(r.y);
        b[2] = b[2].max(r.x + r.width);
        b[3] = b[3].max(r.y + r.height);
    }
    for r in runs.iter_mut() {
        r.x -= b[0];
        r.y -= b[1];
    }
    Some([b[0], b[1], b[2] - b[0], b[3] - b[1]].map(f64::from))
}

fn box_of(doc: &Doc, id: Id) -> Option<[f64; 4]> {
    let base = doc.inner();
    let node = base.get_node(id.node())?;
    if id.is_marker() {
        // Its glyphs hang to the left of the first line.
        let r = doc.rect(id.node())?;
        let size = f64::from(marker_size(base, id.node())?);
        return Some([r[0] - size * 1.5, r[1], size, size * 1.2]);
    }
    if !node.has_boxes() {
        return None;
    }
    doc.rect(id.node())
}

fn marker_size(base: &BaseDocument, item: NodeId) -> Option<f32> {
    let node = base.get_node(item)?;
    let style = node.primary_styles()?;
    Some(style.get_font().font_size.used_size().px())
}

/// Every element in the document, in its order.
fn in_order(base: &BaseDocument) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![base.root_element().id];
    while let Some(id) = stack.pop() {
        out.push(id);
        let from = stack.len();
        stack.extend(elements(base, id));
        stack[from..].reverse();
    }
    out
}

/// The control of a `label`.
fn control_of(base: &BaseDocument, label: NodeId) -> Option<NodeId> {
    let labelable = |id: NodeId| {
        matches!(
            tag(base, id),
            "button" | "meter" | "output" | "progress" | "select" | "textarea"
        ) || (tag(base, id) == "input" && attr(base, id, "type") != Some("hidden"))
    };
    if let Some(name) = attr(base, label, "for") {
        return base.get_element_by_id(name).filter(|c| labelable(*c));
    }
    let mut stack: Vec<NodeId> = elements(base, label).collect();
    stack.reverse();
    while let Some(id) = stack.pop() {
        if labelable(id) {
            return Some(id);
        }
        let from = stack.len();
        stack.extend(elements(base, id));
        stack[from..].reverse();
    }
    None
}

fn labels(base: &BaseDocument, all: &[NodeId]) -> HashMap<NodeId, Vec<NodeId>> {
    let mut out: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    for label in all.iter().filter(|id| tag(base, **id) == "label") {
        if let Some(control) = control_of(base, *label) {
            out.entry(control).or_default().push(*label);
        }
    }
    out
}

fn owners(base: &BaseDocument, all: &[NodeId]) -> HashMap<NodeId, NodeId> {
    let mut out = HashMap::new();
    for owner in all.iter().filter(|id| has_attr(base, **id, "aria-owns")) {
        for owned in by_ids(base, *owner, "aria-owns") {
            // Nothing is in itself, and the first owner has it.
            let around = owned == *owner || ancestors(base, *owner).any(|a| a == owned);
            if !around {
                out.entry(owned).or_insert(*owner);
            }
        }
    }
    out
}

/// The elements the attributes of one name.
fn references(base: &BaseDocument, id: NodeId) -> Vec<NodeId> {
    const NAMES: [&str; 8] = [
        "aria-labelledby",
        "aria-describedby",
        "aria-controls",
        "aria-details",
        "aria-errormessage",
        "aria-flowto",
        "aria-activedescendant",
        "popovertarget",
    ];
    let mut out: Vec<NodeId> = NAMES.iter().flat_map(|a| by_ids(base, id, a)).collect();
    out.dedup();
    out
}

fn has_references(base: &BaseDocument, id: NodeId) -> bool {
    let el = base.get_node(id).and_then(|n| n.element_data());
    el.is_some_and(|el| {
        el.attrs()
            .iter()
            .any(|a| a.name.local.starts_with("aria-") || &*a.name.local == "popovertarget")
    })
}

/// One walk over what changed.
struct Pass<'a> {
    base: &'a BaseDocument,
    tree: &'a mut Tree,
    layouts: Layouts,
    dirty: HashSet<NodeId>,
    path: HashSet<NodeId>,
    touched: HashSet<Id>,
    removed: Vec<Id>,
    /// Something came or went.
    structure: bool,
    looked: usize,
}

impl<'a> Pass<'a> {
    fn new(doc: &'a Doc, tree: &'a mut Tree) -> Self {
        Self {
            base: doc.inner(),
            tree,
            layouts: Layouts::default(),
            dirty: HashSet::new(),
            path: HashSet::new(),
            touched: HashSet::new(),
            removed: Vec::new(),
            structure: false,
            looked: 0,
        }
    }

    /// Whether something has no place in the tree, nor what is in it.
    fn left_out(&self, id: NodeId, within: bool) -> bool {
        let base = self.base;
        let Some(node) = base.get_node(id) else {
            return true;
        };
        if node.text_data().is_some() {
            let Some(parent) = node.parent.filter(|p| visible(base, *p)) else {
                return true;
            };
            let Some(text) = self.layouts.text(base, id) else {
                return true;
            };
            // A line break that is kept, as in `pre`, is read.
            let blank = text.chars().all(char::is_whitespace) && !text.contains('\n');
            return (blank && !dom::joins(base, parent, id)) || self.told_by_box(parent);
        }
        if !node.is_element() && !node.is_anonymous() {
            return true;
        }
        if matches!(
            tag(base, id),
            "head"
                | "script"
                | "style"
                | "template"
                | "noscript"
                | "link"
                | "meta"
                | "title"
                | "source"
                | "track"
                | "param"
                | "datalist"
                | "colgroup"
                | "col"
        ) {
            return true;
        }
        if tag(base, id) == "input"
            && attr(base, id, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"))
        {
            return true;
        }
        // The options of a closed list make no boxes.
        let listed = matches!(tag(base, id), "option" | "optgroup");
        if !rendered(base, id) && !listed {
            return true;
        }
        if is_true(base, id, "aria-hidden") && self.tree.focused != Some(id) {
            return true;
        }
        if has_attr(base, id, "inert") {
            return true;
        }
        // Behind a modal dialog there is nothing but the way to it.
        match self.tree.modal {
            Some(modal) if !within => !ancestors(base, modal).any(|a| a == id) && modal != id,
            _ => false,
        }
    }

    /// Whether a text is in the label of a checkbox or a radio button, which says it
    /// already, and nothing else in the label has to be read.
    fn told_by_box(&self, parent: NodeId) -> bool {
        let base = self.base;
        let around = std::iter::once(parent).chain(ancestors(base, parent));
        let Some(label) = around.into_iter().find(|a| tag(base, *a) == "label") else {
            return false;
        };
        let Some(control) = control_of(base, label) else {
            return false;
        };
        let boxed = tag(base, control) == "input"
            && matches!(role::of(base, control), Role::Checkbox | Role::Radio);
        // One the page hides, or names in another way, says nothing of the label.
        boxed
            && self
                .tree
                .labels
                .get(&control)
                .is_some_and(|l| l.contains(&label))
            && text_attr(base, control, "aria-label").is_none()
            && text_attr(base, control, "aria-labelledby").is_none()
            && shown(base, control)
            && !ancestors(base, control).any(|a| is_true(base, a, "aria-hidden"))
            && !is_true(base, control, "aria-hidden")
    }

    /// Looks at something and what is in it, as far as it changed. False when it
    /// is not in the tree.
    fn visit(&mut self, id: Id, parent: Option<Id>, within: bool) -> bool {
        let dom = id.node();
        let within = within || self.tree.modal == Some(dom);
        let dirty = self.dirty.contains(&dom);
        // A text has no style of its own: it goes with the element it is in.
        let node = self.base.get_node(dom).filter(|n| n.is_text_node());
        let around = node
            .and_then(|n| n.parent)
            .is_some_and(|p| self.dirty.contains(&p));
        if !dirty && !around && !self.path.contains(&dom) {
            if let Some(entry) = self.tree.entries.get(&id) {
                if entry.parent == parent && entry.within == within {
                    return true;
                }
            }
        }
        self.looked += 1;
        if self.left_out(dom, within) {
            return false;
        }
        let mut node = self.make(dom);
        node.children = self.children(dom, id, node.role, within);
        self.count(&mut node, dom);
        let old = self.tree.entries.get(&id);
        let (place, text, laid) = match old {
            Some(old) => {
                let text = old
                    .node
                    .text
                    .clone()
                    .filter(|_| node.role == Role::StaticText);
                (old.node.place, text, old.laid)
            }
            None => (Place::default(), None, None),
        };
        node.place = place;
        if node.role == Role::StaticText {
            node.text = text;
        }
        let new = old.is_none();
        self.structure |= new;
        // A text that changed is laid out again when its place is looked at.
        if new || (dirty && node.role == Role::StaticText) || old.is_some_and(|o| o.node != node) {
            self.touched.insert(id);
        }
        let before = old.map(|o| o.node.children.clone()).unwrap_or_default();
        self.tree.entries.insert(
            id,
            Entry {
                node,
                parent,
                within,
                laid,
            },
        );
        let after: HashSet<Id> = self.tree.entries[&id]
            .node
            .children
            .iter()
            .copied()
            .collect();
        for child in before.into_iter().filter(|c| !after.contains(c)) {
            if self
                .tree
                .entries
                .get(&child)
                .is_some_and(|e| e.parent == Some(id))
            {
                self.structure = true;
                self.tree.forget(child, &mut self.removed);
            }
        }
        true
    }

    fn children(&mut self, dom: NodeId, id: Id, role: Role, within: bool) -> Vec<Id> {
        let base = self.base;
        let mut out = Vec::new();
        if self.marker(dom).is_some() {
            let marker = Id::marker(dom);
            self.put_marker(marker, id, within);
            out.push(marker);
        }
        let date = base.date_focus(dom).is_some();
        let field = base
            .get_node(dom)
            .and_then(|n| n.element_data())
            .is_some_and(|e| e.text_input_data().is_some() && &*e.name.local != "select");
        if !date && (field || (role.is_leaf() && self.plain(dom))) {
            return out;
        }
        for child in content(base, dom) {
            // It is where its owner has it.
            if self.tree.owners.contains_key(&child) {
                continue;
            }
            // White space between options has no layout and no meaning.
            if self.visit(Id::of(child), Some(id), within) {
                out.push(Id::of(child));
            }
        }
        for owned in by_ids(base, dom, "aria-owns") {
            if self.tree.owners.get(&owned) == Some(&dom)
                && self.visit(Id::of(owned), Some(id), within)
            {
                out.push(Id::of(owned));
            }
        }
        out
    }

    /// Whether nothing in an element can have the focus.
    fn plain(&self, dom: NodeId) -> bool {
        let mut stack: Vec<NodeId> = elements(self.base, dom).collect();
        while let Some(id) = stack.pop() {
            if crate::focusable(self.base, id).is_some() {
                return false;
            }
            stack.extend(elements(self.base, id));
        }
        true
    }

    fn marker(&self, dom: NodeId) -> Option<String> {
        use blitz_dom::node::Marker;
        let el = self.base.get_node(dom)?.element_data()?;
        // A `summary` has one that is only its look.
        if &*el.name.local == "summary" || !visible(self.base, dom) {
            return None;
        }
        let text = match &el.list_item_data.as_deref()?.marker {
            Marker::Char(c) => format!("{c} "),
            Marker::String(s) => s.clone(),
        };
        (!text.trim().is_empty()).then_some(text)
    }

    fn put_marker(&mut self, id: Id, parent: Id, within: bool) {
        let mut node = Node::new(Role::ListMarker);
        node.name = self.marker(id.node()).unwrap_or_default();
        let old = self.tree.entries.get(&id);
        if let Some(old) = old {
            node.place = old.node.place;
        }
        if old.is_none_or(|o| o.node != node) {
            self.touched.insert(id);
        }
        let entry = Entry {
            node,
            parent: Some(parent),
            within,
            laid: None,
        };
        self.tree.entries.insert(id, entry);
    }

    /// What there is to tell of one node, but for its children.
    fn make(&mut self, id: NodeId) -> Node {
        let base = self.base;
        let element = base.get_node(id).is_some_and(|n| n.text_data().is_none());
        if !element {
            let mut node = Node::new(Role::StaticText);
            node.name = self.layouts.text(base, id).unwrap_or_default();
            node.name_from = From::Content;
            return node;
        }
        let root = Id::of(id) == self.tree.root;
        let role = if root {
            Role::RootWebArea
        } else {
            role::of(base, id)
        };
        let mut node = Node::new(role);
        node.state = state::of(base, id, role, self.tree.focused);
        if root {
            let title = base.find_title_node().map(|t| t.text_content());
            node.name = squeeze(&title.unwrap_or_default());
            node.name_from = From::Html;
            node.state.focusable = true;
            node.state.url = Some(base.base_url().to_string());
            return node;
        }
        // An element that cannot be seen has no meaning, only what is in it.
        if !visible(base, id) && !matches!(tag(base, id), "option" | "optgroup") {
            node.role = Role::None;
            node.state = State::default();
            return node;
        }
        let labels = &self.tree.labels;
        let of = |id: NodeId| labels.get(&id).cloned().unwrap_or_default();
        let namer = Namer {
            doc: base,
            layouts: &self.layouts,
            labels_of: &of,
        };
        let named = namer.of(id, role);
        let mut refs = if has_references(base, id) {
            references(base, id)
        } else {
            Vec::new()
        };
        let known = !refs.is_empty();
        let ids = |all: Vec<NodeId>| all.into_iter().map(Id::of).collect::<Vec<_>>();
        let from_html = !named.labels.is_empty() && named.from == From::Html;
        node.name = named.name;
        node.name_from = named.from;
        node.description = named.description;
        if from_html || known {
            // A label may change without a word of its own to the control.
            if from_html {
                refs.extend(&named.labels);
            }
            node.controls = ids(by_ids(base, id, "aria-controls"));
            node.details = ids(by_ids(base, id, "aria-details"));
            node.flows_to = ids(by_ids(base, id, "aria-flowto"));
            node.error = by_ids(base, id, "aria-errormessage")
                .first()
                .copied()
                .map(Id::of);
            node.active = by_ids(base, id, "aria-activedescendant")
                .first()
                .copied()
                .map(Id::of);
            self.tree.refs.insert(id, refs);
        } else {
            self.tree.refs.remove(&id);
        }
        node.labelled_by = ids(named.labels);
        node.described_by = ids(named.describers);
        // A field the page made of something else has what is in it.
        let made = matches!(role, Role::ComboBox) || role.is_text_field();
        let made = made && !matches!(tag(base, id), "input" | "select" | "textarea");
        if (made || node.state.editable) && node.state.value.is_none() && node.state.range.is_none()
        {
            node.state.value = Some(namer.whole(id)).filter(|t| !t.is_empty());
        }
        if node.state.editable && !matches!(role, Role::ComboBox if tag(base, id) == "select") {
            node.text = text::of_field(base, id, node.state.secret);
            if node.state.secret {
                node.state.value = node.text.as_ref().map(|t| t.text.clone());
            }
        }
        node
    }

    // Counting: what is the how manieth of how many.

    fn count(&mut self, node: &mut Node, dom: NodeId) {
        if node.role.is_table() {
            self.count_cells(node);
        }
        if matches!(tag(self.base, dom), "select") {
            self.choose_options(node, dom);
        }
        let role = node.role;
        let mut items = Vec::new();
        if role.counts(Role::ListItem)
            || matches!(
                role,
                Role::ListBox
                    | Role::ComboBox
                    | Role::Menu
                    | Role::MenuBar
                    | Role::TabList
                    | Role::Tree
                    | Role::RadioGroup
                    | Role::Feed
            )
        {
            self.items(&node.children, role, &mut items);
        }
        if items.is_empty() {
            return;
        }
        let total = items.len();
        node.state.set_size.get_or_insert(total);
        for (i, id) in items.into_iter().enumerate() {
            let doc = self.base;
            let own = |name| attr(doc, id.node(), name).and_then(|v| v.trim().parse().ok());
            let (at, of) = (own("aria-posinset"), own("aria-setsize"));
            self.change(id, |state| {
                state.position = Some(at.unwrap_or(i + 1));
                state.set_size = Some(of.unwrap_or(total));
            });
        }
    }

    /// The items that belong to a container and not to another one inside of it.
    fn items(&self, among: &[Id], role: Role, out: &mut Vec<Id>) {
        for id in among {
            let Some(node) = self.tree.get(*id) else {
                continue;
            };
            if role.counts(node.role) {
                out.push(*id);
            } else if matches!(
                node.role,
                Role::Generic | Role::None | Role::Group | Role::Label
            ) {
                self.items(&node.children, role, out);
            }
        }
    }

    fn change(&mut self, id: Id, how: impl FnOnce(&mut State)) {
        if let Some(entry) = self.tree.entries.get_mut(&id) {
            let before = entry.node.state.clone();
            how(&mut entry.node.state);
            if entry.node.state != before {
                self.touched.insert(id);
            }
        }
    }

    fn choose_options(&mut self, node: &mut Node, dom: NodeId) {
        let Some(model) = crate::select::model(self.base, dom) else {
            return;
        };
        for option in &model.options {
            self.change(Id::of(option.node), |state| {
                state.selected = Some(option.selected);
                state.disabled |= option.disabled;
            });
        }
        node.state.multiselectable = model.multiple;
    }

    fn count_cells(&mut self, table: &mut Node) {
        let mut rows = Vec::new();
        self.rows(&table.children, &mut rows);
        // How many rows each column is still taken for by a cell above.
        let mut taken: Vec<usize> = Vec::new();
        let mut columns = 0;
        for (r, row) in rows.iter().enumerate() {
            let mut cells = Vec::new();
            if let Some(node) = self.tree.get(*row) {
                self.cells(&node.children, &mut cells);
            }
            let doc = self.base;
            let own = |id: Id, name| {
                let v = attr(doc, id.node(), name).and_then(|v| v.trim().parse::<usize>().ok());
                v.filter(|n| *n > 0)
            };
            let at_row = own(*row, "aria-rowindex").unwrap_or(r + 1);
            self.change(*row, |s| s.row = Some(at_row));
            let mut c = 0;
            for cell in cells {
                while taken.get(c).is_some_and(|n| *n > 0) {
                    c += 1;
                }
                let span = |a, b| own(cell, a).or_else(|| own(cell, b)).unwrap_or(1).min(1000);
                let (wide, tall) = (
                    span("aria-colspan", "colspan"),
                    span("aria-rowspan", "rowspan"),
                );
                if taken.len() < c + wide {
                    taken.resize(c + wide, 0);
                }
                taken[c..c + wide].fill(tall);
                let (row, column) = (own(cell, "aria-rowindex"), own(cell, "aria-colindex"));
                self.change(cell, |s| {
                    s.row = Some(row.unwrap_or(at_row));
                    s.column = Some(column.unwrap_or(c + 1));
                    s.row_span = (tall > 1).then_some(tall);
                    s.column_span = (wide > 1).then_some(wide);
                });
                c += wide;
            }
            columns = columns.max(taken.len());
            for n in &mut taken {
                *n = n.saturating_sub(1);
            }
        }
        table.state.rows.get_or_insert(rows.len());
        table.state.columns.get_or_insert(columns);
    }

    fn rows(&self, among: &[Id], out: &mut Vec<Id>) {
        for id in among {
            match self.tree.get(*id) {
                Some(node) if node.role == Role::Row => out.push(*id),
                Some(node) if matches!(node.role, Role::RowGroup | Role::Generic | Role::None) => {
                    self.rows(&node.children, out);
                }
                _ => {}
            }
        }
    }

    fn cells(&self, among: &[Id], out: &mut Vec<Id>) {
        for id in among {
            match self.tree.get(*id) {
                Some(node) if node.role.is_cell() => out.push(*id),
                Some(node) if matches!(node.role, Role::Generic | Role::None) => {
                    self.cells(&node.children, out);
                }
                _ => {}
            }
        }
    }
}
