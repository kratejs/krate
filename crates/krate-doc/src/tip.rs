//! The text of the `title` attribute, which the window shows as a tooltip.

use blitz_dom::local_name;

use crate::Doc;

impl Doc {
    /// What a tooltip says for the element under the pointer: the `title` of it
    /// or of the nearest element above it that has one. An empty one means none.
    pub fn title_at_hover(&self) -> Option<String> {
        let mut at = self.hovered();
        while let Some(id) = at {
            let node = self.doc.get_node(id)?;
            if let Some(title) = node.element_data().and_then(|e| e.attr(local_name!("title"))) {
                return Some(title.to_owned()).filter(|t| !t.is_empty());
            }
            at = node.parent;
        }
        None
    }
}
