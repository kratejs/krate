//! Editing commands without a key: what a context menu or a menu item
//! does to the focused text field or the selection of the page.

use crate::Doc;
use blitz_dom::{local_name, NodeId};
use blitz_traits::events::{BlitzInputEvent, DomEventData};
use blitz_traits::shell::ShellProvider;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditCommand {
    Cut,
    Copy,
    Paste,
    SelectAll,
    Delete,
    InsertText,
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
}

impl Doc {
    fn focused_field(&self) -> Option<NodeId> {
        self.focused().filter(|id| self.is_text_field(*id))
    }

    fn field_selection(&self, field: NodeId) -> Option<String> {
        self.doc
            .get_node(field)?
            .element_data()?
            .text_input_data()?
            .editor
            .selected_text()
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    }

    /// The state for a context menu at `target`: the field counts only
    /// when the menu was asked for inside it.
    pub fn edit_state_at(&self, target: NodeId) -> EditState {
        let inside = self.focused_field().is_some_and(|field| {
            let mut at = Some(target);
            while let Some(id) = at {
                if id == field {
                    return true;
                }
                at = self.doc.get_node(id).and_then(|n| n.parent);
            }
            false
        });
        if inside {
            self.edit_state()
        } else {
            EditState {
                selection: self.doc.get_selected_text().unwrap_or_default(),
                ..EditState::default()
            }
        }
    }

    pub fn edit_state(&self) -> EditState {
        let Some(field) = self.focused_field() else {
            return EditState {
                selection: self.doc.get_selected_text().unwrap_or_default(),
                ..EditState::default()
            };
        };
        let selection = self.field_selection(field).unwrap_or_default();
        EditState {
            editable: true,
            field_selection: !selection.is_empty(),
            field_text: self.value(field).is_some_and(|v| !v.is_empty()),
            selection,
        }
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
    /// (`Effects::clipboard_read`); the answer is `Doc::paste`.
    pub fn edit_command(&mut self, command: EditCommand, argument: &str) -> bool {
        let field = self.focused_field();
        match (command, field) {
            (EditCommand::Copy, Some(field)) => {
                let Some(text) = self.field_selection(field) else {
                    return false;
                };
                let _ = self.shell.set_clipboard_text(text);
                true
            }
            (EditCommand::Copy, None) => {
                let Some(text) = self.doc.get_selected_text() else {
                    return false;
                };
                let _ = self.shell.set_clipboard_text(text);
                true
            }
            (EditCommand::Cut | EditCommand::Delete, Some(field)) => {
                let Some(text) = self.field_selection(field) else {
                    return false;
                };
                if command == EditCommand::Cut {
                    let _ = self.shell.set_clipboard_text(text);
                }
                self.doc.with_text_input(field, |mut driver| {
                    driver.delete_selection();
                });
                self.field_changed(field);
                true
            }
            (EditCommand::Paste, Some(_)) => {
                let _ = self.shell.request_clipboard_text();
                true
            }
            (EditCommand::SelectAll, Some(field)) => {
                self.doc
                    .with_text_input(field, |mut driver| driver.select_all());
                self.shell.request_redraw();
                true
            }
            (EditCommand::InsertText, Some(_)) => {
                self.insert_text(argument);
                true
            }
            _ => false,
        }
    }

    /// The `input` event of a field whose text a command changed.
    fn field_changed(&mut self, field: NodeId) {
        let value = self.value(field).unwrap_or_default();
        if let Some(node) = self.doc.get_node_mut(field) {
            node.mark_ancestors_dirty();
        }
        self.dispatch(field, DomEventData::Input(BlitzInputEvent { value }));
        self.shell.request_redraw();
    }
}
