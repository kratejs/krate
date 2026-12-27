//! The text of a part of the document as its reader sees it: characters in their order,
//! each with its place in the DOM and in the layout, breaks between blocks, and one
//! character for each image or control. The caret stands between two of them.

use super::words;
use blitz_dom::live::Place;
use blitz_dom::node::{Columns, TextBrush};
use blitz_dom::{local_name, BaseDocument, CopyStyleGetters, Node, NodeId};
use parley::{Affinity, Cursor, Layout};
use std::collections::HashMap;
use style::computed_values::visibility::T as Visibility;
use style::values::computed::UserSelect;
use style::values::specified::box_::{DisplayInside, DisplayOutside};

/// Joins the edges of boxes to their text, see the engine's `strut`.
const JOINER: char = '\u{2060}';
/// Where an inline box is.
pub const BOX: char = '\u{fffc}';
const NO_ROOT: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// A `br`.
    Break,
    /// Something that is selected as a whole.
    Object,
    /// Between two blocks. `node` is the first block that ends here, or the one that
    /// starts.
    Gap,
    /// Between two cells of a table.
    Cell,
}

#[derive(Clone, Copy, Debug)]
pub struct Char {
    pub c: char,
    pub kind: Kind,
    /// Selected, but not told and not painted.
    pub quiet: bool,
    /// Breaks in plain text: more than one where a paragraph ends.
    pub lines: u8,
    pub node: NodeId,
    /// UTF-16 units before it in its text, or the place among its siblings.
    pub offset: u32,
    /// How many of them it is.
    pub units: u16,
    root: u32,
    byte: u32,
    /// Bytes of it in the layout.
    bytes: u16,
}

pub struct Flow {
    pub scope: NodeId,
    pub chars: Vec<Char>,
    roots: Vec<NodeId>,
    /// The characters before and up to the end of each node.
    spans: HashMap<NodeId, (u32, u32)>,
    root_spans: HashMap<NodeId, (u32, u32)>,
}

/// What a double click, a paragraph and the like select.
pub type Span = (usize, usize);

fn style_of(node: &Node) -> Option<impl std::ops::Deref<Target = style::servo_arc::Arc<style::properties::ComputedValues>> + '_> {
    node.primary_styles()
}

/// Whether nothing of an element is in the page.
pub fn hidden(doc: &BaseDocument, node: NodeId) -> bool {
    let Some(node) = doc.get_node(node) else {
        return true;
    };
    match style_of(node) {
        Some(s) => s.get_box().display.is_none(),
        None => node.is_element(),
    }
}

/// Whether an element starts and ends lines.
pub fn is_block(doc: &BaseDocument, node: NodeId) -> bool {
    doc.get_node(node).filter(|n| n.is_element()).is_some_and(|n| {
        style_of(n).is_some_and(|s| {
            let display = s.get_box().display;
            !display.is_none()
                && display.outside() != DisplayOutside::Inline
                && !matches!(display.inside(), DisplayInside::Contents)
        })
    })
}

fn is_cell(doc: &BaseDocument, node: NodeId) -> bool {
    doc.get_node(node)
        .and_then(style_of)
        .is_some_and(|s| matches!(s.get_box().display.inside(), DisplayInside::TableCell))
}

/// Whether the caret passes an element as one character.
pub fn is_object(doc: &BaseDocument, node: NodeId) -> bool {
    let Some(el) = doc.get_node(node).and_then(|n| n.element_data()) else {
        return false;
    };
    let tag = &*el.name.local;
    matches!(
        tag,
        "img" | "input" | "textarea" | "select" | "video" | "audio" | "canvas" | "iframe" | "object"
            | "embed" | "svg" | "hr" | "progress" | "meter"
    )
}

/// What the user can select of an element, with what it takes from its parents.
pub fn user_select(doc: &BaseDocument, node: NodeId) -> UserSelect {
    let mut at = Some(node);
    let mut first = true;
    while let Some(id) = at {
        let Some(n) = doc.get_node(id) else { break };
        if let Some(style) = style_of(n) {
            let own = style.clone_user_select();
            if own != UserSelect::Auto {
                return own;
            }
            // An editor is selected in even when nothing around it is.
            if super::edit_attribute(doc, id) == Some(true) {
                return UserSelect::Text;
            }
        }
        if first && n.is_element() && is_object(doc, id) {
            first = false;
        }
        at = n.parent;
    }
    UserSelect::Auto
}

/// The place of each character of a text in what is shown of it: units before it, its
/// units, its byte and bytes there. White space that is collapsed is left out.
fn align(source: &str, shown: &str, mut tell: impl FnMut(char, u32, u16, u32, u16)) {
    let mut places = shown.char_indices().filter(|(_, c)| *c != JOINER && *c != BOX).peekable();
    let mut units = 0u32;
    for c in source.chars() {
        let len = c.len_utf16() as u16;
        let Some(&(at, s)) = places.peek() else {
            break;
        };
        let space = |c: char| matches!(c, ' ' | '\n' | '\t' | '\r' | '\u{c}');
        if c == s || (space(c) && space(s)) {
            places.next();
            tell(s, units, len, at as u32, s.len_utf8() as u16);
        } else if space(c) {
            // Collapsed.
        } else {
            // Another case. A letter may have become several.
            places.next();
            let mut bytes = s.len_utf8();
            let upper = c.to_uppercase().count();
            for _ in 1..upper {
                let more = c.to_uppercase().any(|u| places.peek().is_some_and(|(_, p)| *p == u));
                if s.is_uppercase() && more {
                    bytes += places.next().map_or(0, |(_, p)| p.len_utf8());
                }
            }
            tell(s, units, len, at as u32, bytes as u16);
        }
        units += u32::from(len);
    }
}

struct Builder<'a> {
    doc: &'a BaseDocument,
    flow: Flow,
    /// A break that comes before the next character.
    gap: Option<(Kind, NodeId, u8)>,
    root_ids: HashMap<NodeId, u32>,
    /// Where the texts of the last root were looked for last.
    hint: (NodeId, usize),
    any: bool,
    /// Something that is not seen has a line of its own since the last break.
    hollow: bool,
}

impl Builder<'_> {
    fn push(&mut self, c: Char) {
        if let Some((kind, node, lines)) = self.gap.take()
            && self.any
        {
            let c = if kind == Kind::Cell { '\t' } else { '\n' };
            self.flow.chars.push(Char {
                c,
                kind,
                quiet: false,
                lines,
                node,
                offset: 0,
                units: 0,
                root: NO_ROOT,
                byte: 0,
                bytes: 0,
            });
        }
        self.any = true;
        self.flow.chars.push(c);
    }

    fn at(&self) -> u32 {
        self.flow.chars.len() as u32
    }

    /// The position of what comes next, after the break before it.
    fn next(&self) -> u32 {
        self.at() + u32::from(self.gap.is_some() && self.any)
    }

    fn break_here(&mut self, kind: Kind, node: NodeId, lines: u8) {
        match &mut self.gap {
            Some((now, _, l)) => {
                *l = if std::mem::take(&mut self.hollow) { *l + 1 } else { lines.max(*l) };
                if kind == Kind::Gap {
                    *now = Kind::Gap;
                }
            }
            None => self.gap = Some((kind, node, lines)),
        }
    }

    fn root(&mut self, id: NodeId) -> u32 {
        let next = self.flow.roots.len() as u32;
        let roots = &mut self.flow.roots;
        *self.root_ids.entry(id).or_insert_with(|| {
            roots.push(id);
            next
        })
    }

    fn text(&mut self, id: NodeId, node: &Node, parent: Option<&Node>, quiet: bool) {
        let shown = parent
            .and_then(style_of)
            .is_none_or(|s| s.clone_visibility() == Visibility::Visible);
        let root = node.inline_root_ancestor().or_else(|| parent?.inline_root_ancestor());
        self.hollow |= !shown && !node.is_whitespace_node();
        let (Some(root), Some(data)) = (root.filter(|_| shown), node.text_data()) else {
            return;
        };
        let Some(inline) = root.element_data().and_then(|e| e.inline_layout_data.as_ref()) else {
            return;
        };
        let from = if self.hint.0 == root.id { self.hint.1 } else { 0 };
        let sources = &inline.sources;
        let found = sources[from..].iter().position(|(_, n)| *n == id).map(|i| i + from);
        let Some(i) = found.or_else(|| sources.iter().position(|(_, n)| *n == id)) else {
            return;
        };
        self.hint = (root.id, i);
        let end = inline.text.len();
        let start = (sources[i].0 as usize).min(end);
        let stop = sources.get(i + 1).map_or(end, |(at, _)| (*at as usize).min(end));
        let Some(part) = inline.text.get(start..stop) else {
            return;
        };
        let root = self.root(root.id);
        let content = data.content.as_str();
        align(content, part, |c, offset, units, byte, bytes| {
            self.push(Char {
                c,
                kind: Kind::Text,
                quiet,
                lines: 0,
                node: id,
                offset,
                units,
                root,
                byte: start as u32 + byte,
                bytes,
            });
        });
    }

    fn object(&mut self, id: NodeId, node: &Node, c: char, kind: Kind, quiet: bool) {
        let offset = super::index_of(self.doc, id) as u32;
        let root = node.parent.and_then(|p| self.doc.get_node(p)?.inline_root_ancestor());
        let inline = root.and_then(|r| r.element_data()?.inline_layout_data.as_ref());
        let byte = match kind {
            Kind::Object => inline.and_then(|l| l.inline_box_char_index(id)),
            // The break is the first one after what was before it.
            _ => inline.and_then(|l| {
                let root = root?;
                let last = self.flow.chars.last().filter(|c| c.root != NO_ROOT);
                let last = last.filter(|c| self.flow.roots[c.root as usize] == root.id);
                let from = last.map_or(0, |c| c.byte as usize + usize::from(c.bytes));
                l.text.get(from..)?.find('\n').map(|i| from + i)
            }),
        };
        let root = match (root, byte) {
            (Some(r), Some(_)) => self.root(r.id),
            _ => NO_ROOT,
        };
        self.push(Char {
            c,
            kind,
            quiet,
            lines: 0,
            node: id,
            offset,
            units: 1,
            root,
            byte: byte.unwrap_or(0) as u32,
            bytes: if kind == Kind::Object { 3 } else { 1 },
        });
    }

    fn visit(&mut self, id: NodeId, parent: Option<NodeId>, quiet: bool) {
        let doc = self.doc;
        let Some(node) = doc.get_node(id) else { return };
        doc.tree().work.count_read();
        let element = node.is_element();
        let start = self.next();
        if !element {
            self.text(id, node, parent.and_then(|p| doc.get_node(p)), quiet);
        } else if !hidden(doc, id) {
            let quiet = quiet_of(doc, id, quiet);
            let tag = node.element_data().map(|e| &*e.name.local).unwrap_or_default();
            if tag == "br" {
                self.object(id, node, '\n', Kind::Break, quiet);
            } else if id != self.flow.scope && (is_object(doc, id) || super::edit_attribute(doc, id) == Some(false) && node.parent.is_some_and(|p| super::is_editable(doc, p))) {
                let block = is_block(doc, id);
                if block {
                    self.break_here(Kind::Gap, id, 1);
                }
                let start = self.next();
                self.object(id, node, BOX, Kind::Object, quiet);
                self.flow.spans.insert(id, (start, self.at()));
                if block {
                    self.break_here(Kind::Gap, id, 1);
                }
                return;
            } else {
                let cell = is_cell(doc, id);
                let block = !cell && is_block(doc, id) && id != self.flow.scope;
                let lines = match block {
                    true if aside(node) => 0,
                    _ => 1,
                };
                // Space after a paragraph is an empty line.
                let after = if lines == 1 && block && tag == "p" && spaced(node) { 2 } else { lines };
                if cell && self.gap.is_none() {
                    self.break_here(Kind::Cell, id, 1);
                } else if block {
                    self.break_here(Kind::Gap, id, lines);
                }
                let start = self.next();
                for &child in &node.children {
                    self.visit(child, Some(id), quiet);
                }
                let end = self.at().max(start);
                self.flow.spans.insert(id, (start, end));
                if cell {
                    self.break_here(Kind::Cell, id, 1);
                } else if block {
                    self.break_here(Kind::Gap, id, after);
                }
                return;
            }
        }
        let end = self.at().max(start);
        self.flow.spans.insert(id, (start, end));
    }
}

fn quiet_of(doc: &BaseDocument, id: NodeId, parent: bool) -> bool {
    let own = doc.get_node(id).and_then(style_of).map(|s| s.clone_user_select());
    match own {
        Some(UserSelect::None) => true,
        Some(UserSelect::Text | UserSelect::All) => false,
        _ if parent && super::edit_attribute(doc, id) == Some(true) => false,
        _ => parent,
    }
}

/// Whether a block is beside the text: it starts no line there.
fn aside(node: &Node) -> bool {
    use style::computed_values::position::T as Position;
    style_of(node).is_some_and(|s| {
        s.get_box().float.is_floating() || matches!(s.clone_position(), Position::Absolute | Position::Fixed)
    })
}

/// Whether a paragraph has enough space around it for an empty line in plain text.
fn spaced(node: &Node) -> bool {
    let size = style_of(node).map_or(16.0, |s| s.get_font().font_size.computed_size().px());
    node.unrounded_layout().margin.bottom * 2.0 >= size
}

impl Flow {
    pub fn new(doc: &BaseDocument, scope: NodeId) -> Self {
        let flow = Self {
            scope,
            chars: Vec::new(),
            roots: Vec::new(),
            spans: HashMap::new(),
            root_spans: HashMap::new(),
        };
        let mut b = Builder {
            doc,
            flow,
            gap: None,
            root_ids: HashMap::new(),
            hint: (scope, 0),
            any: false,
            hollow: false,
        };
        let quiet = user_select(doc, scope) == UserSelect::None;
        b.visit(scope, doc.get_node(scope).and_then(|n| n.parent), quiet);
        let mut flow = b.flow;
        for (i, c) in flow.chars.iter().enumerate() {
            if c.root != NO_ROOT {
                let span = flow.root_spans.entry(flow.roots[c.root as usize]).or_insert((i as u32, 0));
                span.1 = i as u32 + 1;
            }
        }
        flow
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    fn kind(&self, at: usize) -> Option<Kind> {
        self.chars.get(at).map(|c| c.kind)
    }

    fn gap(&self, at: usize) -> bool {
        matches!(self.kind(at), None | Some(Kind::Gap | Kind::Cell))
    }

    /// Whether the character at `at` only keeps a block open: a `br` at its end.
    pub fn filler(&self, at: usize) -> bool {
        self.kind(at) == Some(Kind::Break) && self.gap(at + 1)
    }

    /// Whether the caret can be at `at`.
    fn stands(&self, at: usize) -> bool {
        !(at > 0 && self.filler(at - 1))
    }

    /// The characters of a node.
    pub fn span(&self, node: NodeId) -> Option<Span> {
        let (a, b) = *self.spans.get(&node)?;
        Some((a as usize, b as usize))
    }

    /// The position of a place in the document. `None` when it is not in this part.
    pub fn position(&self, doc: &BaseDocument, place: Place) -> Option<usize> {
        let node = doc.get_node(place.node)?;
        if !node.is_element() {
            let Some((from, to)) = self.span(place.node) else {
                return self.near(doc, place.node);
            };
            let own = &self.chars[from.min(self.len())..to.min(self.len())];
            let i = own.partition_point(|c| c.node == place.node && ((c.offset + u32::from(c.units)) as usize) <= place.offset);
            return Some(from + i);
        }
        if is_object(doc, place.node) && place.node != self.scope {
            return self.span(place.node).map(|s| s.0);
        }
        let Some((from, to)) = self.span(place.node) else {
            return self.near(doc, place.node);
        };
        let children = &node.children;
        for (i, child) in children.iter().enumerate().skip(place.offset) {
            if let Some((a, b)) = self.span(*child) {
                // What is hidden takes the place of what comes next.
                if a < b || i + 1 == children.len() || place.offset == 0 {
                    return Some(a.min(to.max(from)));
                }
            }
        }
        Some(to)
    }

    fn near(&self, doc: &BaseDocument, mut node: NodeId) -> Option<usize> {
        // Hidden: where the next thing is that is not.
        loop {
            let parent = doc.get_node(node)?.parent?;
            let index = super::index_of(doc, node);
            if self.spans.contains_key(&parent) {
                let place = Place { node: parent, offset: index + 1 };
                return self.position(doc, place);
            }
            node = parent;
        }
    }

    /// The place in the document of a position. It belongs to the character before it
    /// when `before`, unless that is in another block.
    /// The place where a selection that takes in a break ends: before all of the next
    /// block.
    pub fn block_front(&self, doc: &BaseDocument, at: usize) -> Option<Place> {
        let i = at.checked_sub(1)?;
        if self.kind(i) != Some(Kind::Gap) {
            return None;
        }
        let first = self.chars.get(at)?;
        let mut node = first.node;
        while !is_block(doc, node) {
            node = doc.get_node(node)?.parent?;
        }
        Some(Place { node, offset: 0 })
    }

    /// The place behind a `br` that is before a position.
    pub fn after_break(&self, doc: &BaseDocument, at: usize) -> Option<Place> {
        let c = at.checked_sub(1).and_then(|i| self.chars.get(i)).filter(|c| c.kind == Kind::Break)?;
        Some(Place {
            node: doc.get_node(c.node)?.parent?,
            offset: c.offset as usize + 1,
        })
    }

    pub fn place(&self, doc: &BaseDocument, at: usize, before: bool) -> Option<Place> {
        let left = at.checked_sub(1).and_then(|i| self.chars.get(i));
        let left = left.filter(|c| !matches!(c.kind, Kind::Gap | Kind::Cell));
        let right = self.chars.get(at).filter(|c| !matches!(c.kind, Kind::Gap | Kind::Cell));
        let after = |c: &Char| match c.kind {
            Kind::Text => Some(Place {
                node: c.node,
                offset: (c.offset + u32::from(c.units)) as usize,
            }),
            _ => Some(Place {
                node: doc.get_node(c.node)?.parent?,
                offset: c.offset as usize + 1,
            }),
        };
        let front = |c: &Char| match c.kind {
            Kind::Text => Some(Place {
                node: c.node,
                offset: c.offset as usize,
            }),
            _ => Some(Place {
                node: doc.get_node(c.node)?.parent?,
                offset: c.offset as usize,
            }),
        };
        let text = |c: &&Char| c.kind == Kind::Text;
        match (left, right) {
            (Some(l), _) if before && l.kind == Kind::Text => after(l),
            (Some(l), Some(r)) if before => {
                if text(&r) {
                    front(r)
                } else {
                    after(l)
                }
            }
            (_, Some(r)) if text(&r) => front(r),
            (Some(l), _) if text(&l) => after(l),
            (_, Some(r)) => front(r),
            (Some(l), None) => after(l),
            (None, None) => Some(Place {
                node: self.scope,
                offset: 0,
            }),
        }
    }

    // Steps of the caret.

    pub fn next(&self, at: usize) -> usize {
        let n = self.len();
        if at >= n {
            return n;
        }
        let mut to = at + 1;
        if self.chars[at].kind == Kind::Text {
            let end = (at + 40).min(n);
            let part = self.chars[at..end].iter().take_while(|c| c.kind == Kind::Text);
            let text: String = part.map(|c| c.c).collect();
            to = at + text[..words::next_char(&text, 0)].chars().count().max(1);
        }
        while to < n && !self.stands(to) {
            to += 1;
        }
        if self.stands(to) { to } else { at }
    }

    pub fn previous(&self, at: usize) -> usize {
        if at == 0 {
            return 0;
        }
        let mut to = at - 1;
        if self.chars[to].kind == Kind::Text {
            let from = at.saturating_sub(40);
            let run = self.chars[from..at].iter().rev().take_while(|c| c.kind == Kind::Text).count();
            let text: String = self.chars[at - run..at].iter().map(|c| c.c).collect();
            let cut = words::previous_char(&text, text.len());
            to = at - text[cut..].chars().count().max(1);
        }
        while to > 0 && !self.stands(to) {
            to -= 1;
        }
        to
    }

    /// The text around a position for looking at words, and where it starts.
    fn window(&self, at: usize) -> (String, usize) {
        let from = at.saturating_sub(400);
        let to = (at + 400).min(self.len());
        // Whole lines, when they are not very long.
        let from = self.chars[..from].iter().rposition(|c| c.kind != Kind::Text).map_or(0, |i| i + 1).max(from.saturating_sub(4000));
        let to = self.chars[to..].iter().position(|c| c.kind != Kind::Text).map_or(self.len(), |i| to + i).min(to + 4000);
        let text = self.chars[from..to].iter().map(|c| if c.kind == Kind::Cell { '\n' } else { c.c });
        (text.collect(), from)
    }

    fn in_window(&self, at: usize, find: impl Fn(&str, usize) -> usize) -> usize {
        let (text, from) = self.window(at);
        let byte = text.char_indices().nth(at - from).map_or(text.len(), |(i, _)| i);
        from + text[..find(&text, byte)].chars().count()
    }

    pub fn next_word(&self, at: usize) -> usize {
        self.in_window(at, words::next_word)
    }

    pub fn previous_word(&self, at: usize) -> usize {
        self.in_window(at, words::previous_word)
    }

    pub fn next_sentence(&self, at: usize) -> usize {
        self.in_window(at, words::next_sentence)
    }

    pub fn previous_sentence(&self, at: usize) -> usize {
        self.in_window(at, words::previous_sentence)
    }

    /// The word or space at a position, as a double click selects it.
    pub fn word(&self, at: usize, before: bool) -> Span {
        let (text, from) = self.window(at);
        let byte = text.char_indices().nth(at - from).map_or(text.len(), |(i, _)| i);
        let (a, b) = words::segment(&text, byte, before);
        let count = |byte: usize| from + text[..byte].chars().count();
        (count(a), count(b))
    }

    /// The paragraph around a position, up to its breaks.
    pub fn paragraph(&self, at: usize) -> Span {
        let ends = |c: &Char| c.kind != Kind::Text && c.kind != Kind::Object || c.c == '\n';
        let from = self.chars[..at.min(self.len())].iter().rposition(ends).map_or(0, |i| i + 1);
        let to = self.chars[at.min(self.len())..].iter().position(ends).map_or(self.len(), |i| at + i);
        (from, to)
    }

    /// The block around a position.
    pub fn block(&self, at: usize) -> Span {
        let ends = |c: &Char| matches!(c.kind, Kind::Gap | Kind::Cell);
        let from = self.chars[..at.min(self.len())].iter().rposition(ends).map_or(0, |i| i + 1);
        let to = self.chars[at.min(self.len())..].iter().position(ends).map_or(self.len(), |i| at + i);
        (from, to)
    }

    // The layout.

    /// Where in a layout a position is: the inline root, the byte, and whether it
    /// belongs to the character before it.
    pub fn laid(&self, at: usize, before: bool) -> Option<(NodeId, usize, bool)> {
        let has = |c: &&Char| c.root != NO_ROOT;
        let left = at.checked_sub(1).and_then(|i| self.chars.get(i)).filter(has);
        let right = self.chars.get(at).filter(has);
        let after = |c: &Char| (self.roots[c.root as usize], c.byte as usize + usize::from(c.bytes), true);
        let front = |c: &Char| (self.roots[c.root as usize], c.byte as usize, false);
        match (left, right) {
            (Some(l), _) if before => Some(after(l)),
            (_, Some(r)) => Some(front(r)),
            (Some(l), None) => Some(after(l)),
            _ => None,
        }
    }

    /// The position at a byte of a layout.
    pub fn from_layout(&self, root: NodeId, byte: usize) -> Option<usize> {
        let (a, b) = *self.root_spans.get(&root)?;
        let own = &self.chars[a as usize..b as usize];
        // Other roots may be inside: those of boxes in the line.
        let i = own
            .iter()
            .position(|c| c.root != NO_ROOT && self.roots[c.root as usize] == root && (c.byte as usize) + usize::from(c.bytes) > byte);
        let mut at = a as usize + i.unwrap_or(own.len());
        if !self.stands(at) {
            at -= 1;
        }
        Some(at)
    }

    /// The parts of the layouts between two positions.
    pub fn painted(&self, from: usize, to: usize) -> Vec<(NodeId, usize, usize)> {
        self.parts(from, to, false)
    }

    fn parts(&self, from: usize, to: usize, quiet: bool) -> Vec<(NodeId, usize, usize)> {
        let mut out: Vec<(NodeId, usize, usize)> = Vec::new();
        for c in &self.chars[from.min(self.len())..to.min(self.len())] {
            if c.root == NO_ROOT || c.quiet && !quiet {
                continue;
            }
            let root = self.roots[c.root as usize];
            let (a, b) = (c.byte as usize, c.byte as usize + usize::from(c.bytes));
            match out.last_mut() {
                // Joiners lie between.
                Some((r, _, end)) if *r == root && a >= *end && a - *end <= 6 => *end = b,
                _ => out.push((root, a, b)),
            }
        }
        out
    }

    /// The same with what cannot be selected.
    pub fn laid_parts(&self, from: usize, to: usize) -> Vec<(NodeId, usize, usize)> {
        self.parts(from, to, true)
    }

    /// Ascent and descent of the font at a character, in whole pixels.
    pub fn font_height(&self, doc: &BaseDocument, at: usize) -> Option<f64> {
        let c = self.chars.get(at).filter(|c| c.root != NO_ROOT)?;
        let layout = layout_of(doc, self.roots[c.root as usize])?;
        let cluster = parley::Cluster::from_byte_index(layout, c.byte as usize)?;
        let scale = layout.scale();
        // A fallback glyph can be taller than the span that selected it.
        // Vertical ranges keep the thickness of the first available font.
        if doc.get_node(self.roots[c.root as usize])?.writing_mode().is_vertical()
            && let Some((_, span)) = cluster.line().span_geometry(cluster.style_index())
        {
            return Some(f64::from((span.ascent / scale).round() + (span.descent / scale).round()));
        }
        let run = cluster.run();
        let m = run.font_metrics();
        Some(f64::from((m.ascent / scale).round() + (m.descent / scale).round()))
    }

    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    /// The line around a position: where it starts and ends.
    pub fn line(&self, doc: &BaseDocument, at: usize, before: bool) -> Span {
        let Some((root, byte, up)) = self.laid(at, before) else {
            return (at, at);
        };
        let Some(layout) = layout_of(doc, root) else {
            return (at, at);
        };
        let affinity = if up { Affinity::Upstream } else { Affinity::Downstream };
        let line = Cursor::from_byte_index(layout, byte, affinity).geometry(layout, 1.0);
        let y = (line.y0 + line.y1) / 2.0;
        let found = layout.lines().find(|l| {
            let m = l.metrics();
            y >= f64::from(m.block_min_coord) && y <= f64::from(m.block_max_coord)
        });
        let Some(range) = found.map(|l| l.text_range()) else {
            return (at, at);
        };
        let from = self.from_layout(root, range.start).unwrap_or(at);
        let mut to = self.from_layout(root, range.end).unwrap_or(at).max(from);
        // The space at the end of a line that wraps, and its break, are after the end.
        let (_, block) = self.block(from);
        to = to.min(block.max(from));
        if to > from && range.end < layout_text_len(doc, root) && to < block {
            let last = &self.chars[to - 1];
            if last.kind == Kind::Break || matches!(last.c, ' ' | '\n') {
                to -= 1;
            }
        } else if to > from && self.filler(to - 1) {
            to -= 1;
        }
        (from, to)
    }

    /// The plain text between two positions, as `Selection.toString` has it.
    pub fn text(&self, from: usize, to: usize) -> String {
        let mut out = String::new();
        let to = to.min(self.len());
        // A line of which nothing is told is still a line.
        let mut quiet = false;
        for i in from..to {
            let c = &self.chars[i];
            match c.kind {
                Kind::Object => {}
                _ if c.quiet => quiet = true,
                Kind::Break if self.filler(i) && i > 0 && !self.gap(i - 1) => {}
                Kind::Gap if quiet && out.ends_with('\n') => {
                    out.push('\n');
                    quiet = false;
                }
                Kind::Gap if quiet && out.is_empty() => {}
                Kind::Gap => {
                    quiet = false;
                    out.extend(std::iter::repeat_n('\n', c.lines.into()));
                }
                _ => {
                    quiet = false;
                    out.push(c.c);
                }
            }
        }
        out
    }
}

fn layout_text_len(doc: &BaseDocument, root: NodeId) -> usize {
    let inline = doc.get_node(root).and_then(|n| n.element_data()?.inline_layout_data.as_ref());
    inline.map_or(0, |l| l.text.len())
}

pub fn layout_of(doc: &BaseDocument, root: NodeId) -> Option<&Layout<TextBrush>> {
    Some(&doc.get_node(root)?.element_data()?.inline_layout_data.as_ref()?.layout)
}

/// The corner of the text of an inline root in the viewport.
pub fn origin(doc: &BaseDocument, root: NodeId) -> Option<(f64, f64)> {
    let r = doc.get_client_bounding_rect(root)?;
    let node = doc.get_node(root)?;
    let l = if node.writing_mode().is_vertical() { node.final_layout() } else { node.unrounded_layout() };
    let block = node.element_data()?.inline_layout_data.as_ref()?.block_offset;
    Some((
        r.x + f64::from(l.padding.left + l.border.left),
        r.y + f64::from(l.padding.top + l.border.top + block),
    ))
}

/// The physical box of a caret, including the horizontal caret of a vertical column.
pub(super) fn caret_rect(
    doc: &BaseDocument,
    (root, byte, up): (NodeId, usize, bool),
    thickness: f64,
) -> Option<[f64; 4]> {
    let layout = layout_of(doc, root)?;
    let scale = f64::from(layout.scale());
    let affinity = if up { Affinity::Upstream } else { Affinity::Downstream };
    let g = Cursor::from_byte_index(layout, byte, affinity).geometry(layout, 0.0);
    let (x, y) = origin(doc, root)?;
    let rect = kurbo::Rect::new(g.x0, g.y0, g.x0 + thickness * scale, g.y1);
    let rect = Columns::for_root(doc, root, scale).map_or(rect, |columns| {
        columns.for_band(g.y0, g.y1).transform_rect_bbox(rect)
    });
    Some([
        x + rect.x0 / scale,
        y + rect.y0 / scale,
        rect.width() / scale,
        rect.height() / scale,
    ])
}

/// Where the caret at a place of a layout is in the viewport: x, y and extent.
pub fn caret_box(doc: &BaseDocument, laid: (NodeId, usize, bool)) -> Option<[f64; 3]> {
    let [x, y, w, h] = caret_rect(doc, laid, 0.0)?;
    Some([x, y, w.max(h)])
}

/// The rectangles of a part of a layout in the viewport, one for each line.
pub fn boxes(doc: &BaseDocument, root: NodeId, from: usize, to: usize) -> Vec<[f64; 4]> {
    let (Some(layout), Some((x, y))) = (layout_of(doc, root), origin(doc, root)) else {
        return Vec::new();
    };
    let scale = f64::from(layout.scale());
    let a = Cursor::from_byte_index(layout, from, Affinity::Downstream);
    let b = Cursor::from_byte_index(layout, to, Affinity::Upstream);
    let columns = Columns::for_root(doc, root, scale);
    let mut out = Vec::new();
    parley::Selection::new(a, b).geometry_with(layout, |r, line| {
        // The space a line wraps at is not part of it.
        let m = layout.get(line).map(|l| (l.text_range().end, *l.metrics()));
        let hangs = m.filter(|(end, _)| *end <= to && line + 1 < layout.len());
        let space = hangs.map_or(0.0, |(_, m)| f64::from(m.hanging_advance));
        let rect = kurbo::Rect::new(r.x0, r.y0, (r.x1 - space).max(r.x0), r.y1);
        let rect = columns
            .and_then(|c| layout.get(line).map(|l| c.transform(&l)))
            .map_or(rect, |t| t.transform_rect_bbox(rect));
        out.push([
            x + rect.x0 / scale,
            y + rect.y0 / scale,
            rect.width() / scale,
            rect.height() / scale,
        ]);
    });
    out
}

/// Whether an element is an `a` with an address.
pub fn is_link(doc: &BaseDocument, node: NodeId) -> bool {
    doc.get_node(node).and_then(|n| n.element_data()).is_some_and(|el| {
        el.name.local == local_name!("a") && el.has_attr(local_name!("href"))
    })
}
