//! Editing commands without a key: what a context menu or a menu item
//! does to the focused text field or the selection of the page.

use crate::editing::field::{self, Over};
use crate::{editing, Doc};
use blitz_dom::{local_name, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditCommand {
    Cut,
    Copy,
    Paste,
    SelectAll,
    Delete,
    InsertText,
    /// The text of the clipboard, without its look.
    PastePlain,
    Undo,
    Redo,
}

/// What the editing commands could do now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditState {
    /// A text field has the focus.
    pub editable: bool,
    /// It has selected text.
    pub field_selection: bool,
    /// It has any text.
    pub field_text: bool,
    /// The text selected in the page or in the field.
    pub selection: String,
    pub undo: bool,
    pub redo: bool,
}

impl Doc {
    /// The state for a context menu at `target`: the field counts only
    /// when the menu was asked for inside it.
    pub fn edit_state_at(&mut self, target: NodeId) -> EditState {
        let doc = &self.doc;
        let taker = editing::focused_field(doc).or_else(|| editing::sel::typing_host(doc));
        if taker.is_some_and(|t| doc.is_inside(target, t)) {
            return self.edit_state();
        }
        EditState {
            selection: self.selected_text(),
            ..EditState::default()
        }
    }

    /// The text that is selected in the page.
    pub fn selected_text(&mut self) -> String {
        if editing::state(&self.doc).is_none() {
            return self.doc.get_selected_text().unwrap_or_default();
        }
        editing::sel::text(&mut self.doc)
    }

    pub fn edit_state(&mut self) -> EditState {
        let (undo, redo) = self.can_undo();
        let field = editing::focused_field(&self.doc);
        let host = editing::sel::typing_host(&self.doc);
        let selection = match field {
            Some(f) => {
                let range = field::selection(&self.doc, f).map(|s| s.range());
                let text = range.and_then(|r| field::text(&self.doc, f).get(r));
                text.unwrap_or_default().to_owned()
            }
            None => self.selected_text(),
        };
        if field.is_none() && host.is_none() {
            return EditState {
                selection,
                ..EditState::default()
            };
        }
        let text = match (field, host) {
            (Some(f), _) => !field::text(&self.doc, f).is_empty(),
            (None, Some(h)) => !self.text_content(h).trim().is_empty(),
            _ => false,
        };
        EditState {
            editable: field.is_none_or(|f| field::writable(&self.doc, f)),
            field_selection: !selection.is_empty(),
            field_text: text,
            selection,
            undo,
            redo,
        }
    }

    /// Whether there is something to undo and to redo.
    pub fn can_undo(&self) -> (bool, bool) {
        editing::state(&self.doc).map_or((false, false), |s| (s.undo.can_undo(), s.undo.can_redo()))
    }

    /// The link an element is in, as an absolute URL.
    pub fn link_of(&self, node: NodeId) -> Option<String> {
        let mut at = Some(node);
        while let Some(id) = at {
            let n = self.doc.get_node(id)?;
            if let Some(el) = n.element_data() {
                if el.name.local == local_name!("a") {
                    if let Some(href) = el.attr(local_name!("href")) {
                        return Some(
                            self.doc
                                .base_url()
                                .join(href)
                                .map_or_else(|_| href.to_string(), |u| u.to_string()),
                        );
                    }
                }
            }
            at = n.parent;
        }
        None
    }

    /// The source of an image element, as an absolute URL.
    pub fn image_of(&self, node: NodeId) -> Option<String> {
        let el = self.doc.get_node(node)?.element_data()?;
        if el.name.local != local_name!("img") {
            return None;
        }
        let src = el.attr(local_name!("src"))?;
        Some(
            self.doc
                .base_url()
                .join(src)
                .map_or_else(|_| src.to_string(), |u| u.to_string()),
        )
    }

    /// Runs a command. False when it does not apply (nothing is selected,
    /// no field has the focus). `Paste` only asks for the clipboard
    /// (`Effects::clipboard_read`); the answer is `Doc::paste_formats`.
    pub fn edit_command(&mut self, command: EditCommand, argument: &str) -> bool {
        let takes = self.focus_takes_text();
        self.edit(|ed| match command {
            EditCommand::Copy => ed.copy(false),
            EditCommand::Cut => takes && ed.copy(true),
            EditCommand::Paste => takes && ed.ask_paste(false),
            EditCommand::PastePlain => takes && ed.ask_paste(true),
            EditCommand::SelectAll => ed.select_all(),
            EditCommand::Delete => takes && !ed.selected().is_empty() && ed.delete(true, Over::Character),
            EditCommand::InsertText => takes && ed.put_text(argument, "insertReplacementText", None, false),
            EditCommand::Undo => ed.undo(),
            EditCommand::Redo => ed.redo(),
        })
    }
}
