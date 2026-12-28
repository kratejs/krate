//! Fields of text: `input` and `textarea`. Their text and caret are in the editor of the
//! engine; what a key or a command changes in them is here.

use super::undo::{snap, Join, Patch, What};
use super::{words, Edit, Editor};
use blitz_dom::{local_name, BaseDocument, NodeId};
use std::ops::Range;

/// Bytes of the text of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selected {
    pub anchor: usize,
    pub focus: usize,
}

impl Selected {
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.focus)..self.anchor.max(self.focus)
    }
}

pub fn selection(doc: &BaseDocument, field: NodeId) -> Option<Selected> {
    let input = doc.get_node(field)?.element_data()?.text_input_data()?;
    let s = input.editor.raw_selection();
    let len = input.editor.raw_text().len();
    if input.caret_waits {
        return Some(Selected { anchor: len, focus: len });
    }
    Some(Selected {
        anchor: s.anchor().index().min(len),
        focus: s.focus().index().min(len),
    })
}

pub fn text(doc: &BaseDocument, field: NodeId) -> &str {
    let input = doc.get_node(field).and_then(|n| n.element_data()?.text_input_data());
    input.map_or("", |i| i.editor.raw_text())
}

pub fn is_multiline(doc: &BaseDocument, field: NodeId) -> bool {
    let input = doc.get_node(field).and_then(|n| n.element_data()?.text_input_data());
    input.is_some_and(|i| i.is_multiline)
}

/// The kind of an `input`; `textarea` for that.
pub fn kind(doc: &BaseDocument, field: NodeId) -> String {
    let Some(el) = doc.get_node(field).and_then(|n| n.element_data()) else {
        return String::new();
    };
    if el.name.local == local_name!("textarea") {
        return "textarea".into();
    }
    el.attr(local_name!("type")).unwrap_or("text").to_ascii_lowercase()
}

/// Whether the user can change it.
pub fn writable(doc: &BaseDocument, field: NodeId) -> bool {
    let el = doc.get_node(field).and_then(|n| n.element_data());
    el.is_some_and(|e| !e.has_attr(local_name!("readonly")) && !e.has_attr(local_name!("disabled")))
}

/// Puts the caret, or selects. Places after the end are the end.
pub fn select(doc: &mut BaseDocument, field: NodeId, anchor: usize, focus: usize, show: bool) {
    let text = text(doc, field);
    let (a, f) = (words::floor(text, anchor), words::floor(text, focus));
    doc.with_text_input(field, |mut d| {
        d.move_to_byte(a);
        if f != a {
            d.extend_selection_to_byte(f);
        }
    });
    if show {
        doc.clamp_text_input_scroll(field);
    }
    doc.shell_provider.request_redraw();
}

/// Replaces a part of the text and puts the caret after it. No event tells of it.
pub fn replace(doc: &mut BaseDocument, field: NodeId, range: Range<usize>, new: &str) {
    doc.with_text_input(field, |mut d| {
        d.select_byte_range(range.start, range.end);
        d.insert_or_replace_selection(new);
        d.move_to_byte(range.start + new.len());
    });
    doc.clamp_text_input_scroll(field);
    if let Some(node) = doc.get_node_mut(field) {
        node.mark_ancestors_dirty();
    }
    doc.shell_provider.request_redraw();
}

/// How much more text a field takes when `gone` of it goes, in UTF-16 units.
fn room(doc: &BaseDocument, field: NodeId, gone: &str) -> usize {
    let el = doc.get_node(field).and_then(|n| n.element_data());
    let most = el.and_then(|e| e.attr(local_name!("maxlength"))?.trim().parse::<usize>().ok());
    let units = |t: &str| t.encode_utf16().count();
    most.map_or(usize::MAX, |most| (most + units(gone)).saturating_sub(units(text(doc, field))))
}

/// What of a text a field takes.
fn fit(doc: &BaseDocument, field: NodeId, gone: &str, new: &str) -> String {
    let mut out = if is_multiline(doc, field) {
        new.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        new.replace("\r\n", " ").replace(['\r', '\n'], " ")
    };
    if kind(doc, field) == "number" {
        out.retain(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'));
    }
    let room = room(doc, field, gone);
    let mut units = 0;
    let fits = out.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > room
    });
    if let Some((end, _)) = fits {
        out.truncate(end);
    }
    out
}

/// What a deletion by a key goes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Character,
    Word,
    /// To the edge of the line or paragraph.
    Line,
}

impl Over {
    /// Characters go together, words one by one.
    pub(super) fn join(self) -> Join {
        if self == Self::Character { Join::Deleting } else { Join::No }
    }
}

impl Editor<'_> {
    /// Replaces a part of a field as the user does, with the events of that.
    pub(crate) fn edit_field(&mut self, field: NodeId, range: Range<usize>, new: &str, edit: &Edit<'_>, join: Join) -> bool {
        if !writable(self.doc, field) {
            // What is typed is told all the same.
            if edit.input_type == "insertText" {
                self.before_input(field, edit);
            }
            return false;
        }
        let before = snap(self.doc);
        let before_text = text(self.doc, field).to_owned();
        if !self.before_input(field, edit) {
            return false;
        }
        // A listener may have changed the text or the selection.
        let range = if text(self.doc, field) == before_text {
            range
        } else {
            match selection(self.doc, field) {
                Some(s) => s.range(),
                None => return false,
            }
        };
        let old = text(self.doc, field).get(range.clone()).unwrap_or_default().to_owned();
        let asked = !new.is_empty();
        let new = fit(self.doc, field, &old, new);
        // What the field does not take leaves the selection alone.
        if new.is_empty() && (asked || old.is_empty()) {
            return false;
        }
        replace(self.doc, field, range.clone(), &new);
        let patch = Patch {
            at: range.start,
            old,
            new: new.clone(),
        };
        self.state().moved |= matches!(before, super::undo::Snap::Field(_, a, f) if a != f);
        self.note(What::Field(field, vec![patch]), before, join);
        let data = edit.data.map(|_| new.as_str());
        self.input(field, &Edit { data, ..*edit });
        true
    }

    /// Types or puts text at the caret of a field.
    pub fn insert_in_field(&mut self, field: NodeId, new: &str, edit: &Edit<'_>, join: bool) -> bool {
        let Some(s) = selection(self.doc, field) else {
            return false;
        };
        let join = if join { Join::Typing } else { Join::No };
        self.edit_field(field, s.range(), new, edit, join)
    }

    /// Backspace, Delete and the like.
    pub fn delete_in_field(&mut self, field: NodeId, forward: bool, over: Over) -> bool {
        let Some(s) = selection(self.doc, field) else {
            return false;
        };
        let mut range = s.range();
        let text = text(self.doc, field);
        let selected = !range.is_empty();
        if !selected {
            let at = s.focus;
            let to = match (over, forward) {
                (Over::Character, true) => words::next_char(text, at),
                (Over::Character, false) => words::backspace(text, at),
                (Over::Word, true) => words::next_word(text, at),
                (Over::Word, false) => words::previous_word(text, at),
                (Over::Line, true) => text[at..].find('\n').map_or(text.len(), |i| at + i.max(1)),
                (Over::Line, false) => text[..at].rfind('\n').map_or(0, |i| if i + 1 == at { i } else { i + 1 }),
            };
            range = at.min(to)..at.max(to);
        }
        if range.is_empty() {
            return false;
        }
        let edit = Edit::new(delete_type(forward, over, selected));
        self.edit_field(field, range, "", &edit, over.join())
    }

    /// A key that moves the caret of a field or changes its text. False when it is for
    /// something else.
    pub(super) fn field_key(&mut self, field: NodeId, key: &str, shift: bool, ctrl: bool) -> bool {
        let several = is_multiline(self.doc, field);
        let before = selection(self.doc, field);
        match key {
            "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End" | "PageUp" | "PageDown" => {
                self.move_in_field(field, key, shift, ctrl, several);
            }
            "Backspace" => {
                let over = if ctrl { Over::Word } else { Over::Character };
                self.delete_in_field(field, false, over);
                return true;
            }
            "Delete" => {
                let over = if ctrl { Over::Word } else { Over::Character };
                self.delete_in_field(field, true, over);
                return true;
            }
            _ => return false,
        }
        let now = selection(self.doc, field);
        if now != before {
            self.state().undo.close();
            if shift {
                self.tell_select(field);
            }
        }
        self.redraw();
        true
    }

    fn move_in_field(&mut self, field: NodeId, key: &str, shift: bool, ctrl: bool, several: bool) {
        let Some(s) = selection(self.doc, field) else { return };
        let all = text(self.doc, field);
        let end = all.len();
        // The keys of a line of one field, and words, are found in the text.
        let to = match key {
            "ArrowUp" | "PageUp" if !several => Some(0),
            "ArrowDown" | "PageDown" if !several => Some(end),
            "ArrowLeft" | "ArrowRight" if ctrl => {
                let rtl = all.chars().find(|c| c.is_alphabetic()).is_some_and(|c| matches!(u32::from(c), 0x590..=0x8ff));
                let forward = (key == "ArrowRight") != rtl;
                Some(if forward { words::next_word(all, s.focus) } else { words::previous_word(all, s.focus) })
            }
            "Home" if ctrl => Some(0),
            "End" if ctrl => Some(end),
            "ArrowUp" if ctrl => Some(all[..s.focus.saturating_sub(1)].rfind('\n').map_or(0, |i| i + 1)),
            "ArrowDown" if ctrl => Some(all[s.focus..].find('\n').map_or(end, |i| s.focus + i + 1)),
            _ => None,
        };
        if let Some(to) = to {
            select(self.doc, field, if shift { s.anchor } else { to }, to, true);
            return;
        }
        let page = self.lines_of_page(field);
        self.doc.with_text_input(field, |mut d| match (key, shift) {
            ("ArrowLeft", false) => d.move_left(),
            ("ArrowLeft", true) => d.select_left(),
            ("ArrowRight", false) => d.move_right(),
            ("ArrowRight", true) => d.select_right(),
            ("ArrowUp", false) => d.move_up(),
            ("ArrowUp", true) => d.select_up(),
            ("ArrowDown", false) => d.move_down(),
            ("ArrowDown", true) => d.select_down(),
            ("Home", false) => d.move_to_line_start(),
            ("Home", true) => d.select_to_line_start(),
            ("End", false) => d.move_to_line_end(),
            ("End", true) => d.select_to_line_end(),
            (key, _) => {
                for _ in 0..page {
                    match (key, shift) {
                        ("PageUp", false) => d.move_up(),
                        ("PageUp", true) => d.select_up(),
                        (_, false) => d.move_down(),
                        (_, true) => d.select_down(),
                    }
                }
            }
        });
        self.doc.clamp_text_input_scroll(field);
    }

    fn lines_of_page(&self, field: NodeId) -> usize {
        let node = self.doc.get_node(field);
        let height = node.map_or(0.0, |n| n.final_layout().content_box_height());
        let line = node.and_then(|n| {
            let layout = n.element_data()?.text_input_data()?.editor.try_layout()?;
            Some(layout.height() / layout.scale() / layout.len().max(1) as f32)
        });
        ((height / line.unwrap_or(20.0).max(1.0)) as usize).saturating_sub(1).max(1)
    }
}

/// The `inputType` of a deletion.
pub(super) fn delete_type(forward: bool, over: Over, selected: bool) -> &'static str {
    match (over, forward) {
        _ if selected && forward => "deleteContentForward",
        _ if selected => "deleteContentBackward",
        (Over::Character, true) => "deleteContentForward",
        (Over::Character, false) => "deleteContentBackward",
        (Over::Word, true) => "deleteWordForward",
        (Over::Word, false) => "deleteWordBackward",
        (Over::Line, true) => "deleteSoftLineForward",
        (Over::Line, false) => "deleteSoftLineBackward",
    }
}
