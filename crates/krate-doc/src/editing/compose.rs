//! What an input method composes, in a field or an editor. Its events are up to whoever
//! talks to the input method.

use super::rich::Rich;
use super::undo::{snap, Join, Patch, Snap, What};
use super::{field, focused_field, sel, Editor};
use blitz_dom::live::Place;
use blitz_dom::NodeId;

/// A composition that is going on.
pub(crate) enum Composing {
    /// Where it starts in the field, what was there, and how much of it is composed now.
    Field {
        field: NodeId,
        at: usize,
        old: String,
        before: Snap,
    },
    /// The text it is in, where, and the units it has now.
    Rich {
        host: NodeId,
        node: NodeId,
        at: usize,
        units: usize,
        before: Snap,
        fixes: Vec<super::rich::Fix>,
    },
}

impl Editor<'_> {
    pub fn compose(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        self.flush();
        if let Some(f) = focused_field(self.doc) {
            if !field::writable(self.doc, f) {
                return;
            }
            if self.state().composing.is_none() && !text.is_empty() {
                let Some(s) = field::selection(self.doc, f) else { return };
                let old = field::text(self.doc, f).get(s.range()).unwrap_or_default().to_owned();
                let before = snap(self.doc);
                self.state().composing = Some(Composing::Field {
                    field: f,
                    at: s.range().start,
                    old,
                    before,
                });
            }
            self.doc.with_text_input(f, |mut d| {
                if text.is_empty() {
                    d.clear_compose();
                } else {
                    d.set_compose(text, cursor);
                }
            });
            self.doc.clamp_text_input_scroll(f);
            if let Some(node) = self.doc.get_node_mut(f) {
                node.mark_ancestors_dirty();
            }
            self.redraw();
            if text.is_empty() {
                self.end_composing(None);
            }
            return;
        }
        let Some(host) = sel::typing_host(self.doc) else { return };
        if self.state().composing.is_none() {
            if text.is_empty() {
                return;
            }
            let before = snap(self.doc);
            let Some((from, to)) = sel::ordered(self.doc) else { return };
            let mut rich = Rich::new(self, host);
            let at = if from == to { from } else { rich.delete(from, to) };
            // A text of its own to grow in.
            let at = rich.insert_text(at, "\u{200b}");
            let start = at.offset - 1;
            rich.text(at.node, start, 1, "");
            let fixes = rich.take_fixes();
            self.state().composing = Some(Composing::Rich {
                host,
                node: at.node,
                at: start,
                units: 0,
                before,
                fixes,
            });
        }
        let Some(Composing::Rich { host, node, at, units, before, fixes }) = self.state().composing.take() else {
            return;
        };
        let mut rich = Rich::new(self, host);
        rich.text(node, at, units, text);
        let now = text.encode_utf16().count();
        let mut fixes = fixes;
        fixes.extend(rich.take_fixes());
        let end = cursor.map_or(now, |(_, b)| super::words::units(text, b));
        let caret = Place { node, offset: at + end };
        sel::set(self.doc, caret, caret);
        self.state().composing = Some(Composing::Rich {
            host,
            node,
            at,
            units: now,
            before,
            fixes,
        });
        self.flush();
        self.redraw();
        if text.is_empty() {
            self.end_composing(None);
        }
    }

    /// Ends a composition: with a result in its place, or with what is there. Text without
    /// a composition is typed.
    pub fn end_composing(&mut self, result: Option<&str>) {
        let composing = self.state().composing.take();
        match composing {
            None => {
                let Some(text) = result else { return };
                let quiet = std::mem::replace(&mut self.silent, true);
                self.type_text(text);
                self.silent = quiet;
            }
            Some(Composing::Field { field: f, at, old, before }) => {
                let mut new = String::new();
                self.doc.with_text_input(f, |mut d| {
                    if let Some(range) = d.editor.raw_compose().clone() {
                        new = d.editor.raw_text().get(range).unwrap_or_default().to_owned();
                    }
                    match result {
                        Some(text) => {
                            d.clear_compose();
                            d.insert_or_replace_selection(text);
                            new = text.to_owned();
                        }
                        None => d.finish_compose(),
                    }
                });
                self.doc.clamp_text_input_scroll(f);
                if let Some(node) = self.doc.get_node_mut(f) {
                    node.mark_ancestors_dirty();
                }
                self.redraw();
                if old != new {
                    self.note(What::Field(f, vec![Patch { at, old, new }]), before, Join::Typing);
                }
            }
            Some(Composing::Rich { host, node, at, units, before, fixes }) => {
                if self.doc.get_node(node).is_none() {
                    return;
                }
                let mut rich = Rich::new(self, host);
                let text = result.map(str::to_owned);
                if let Some(text) = &text {
                    rich.text(node, at, units, text);
                }
                let mut fixes = fixes;
                fixes.extend(rich.take_fixes());
                if let Some(text) = text {
                    let caret = Place {
                        node,
                        offset: at + text.encode_utf16().count(),
                    };
                    sel::set(self.doc, caret, caret);
                }
                self.note(What::Rich(host, fixes), before, Join::Typing);
                self.flush();
                self.redraw();
            }
        }
    }
}
