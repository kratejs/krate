//! Text fields and input methods: where the caret is, and the text that is
//! composed and not entered yet.

use crate::Doc;
use blitz_dom::{local_name, NodeId};

impl Doc {
    /// Where the caret of the text field that has the focus is in the viewport: x,
    /// y, width and height. `None` when typed text goes nowhere, and for passwords,
    /// which no input method may read.
    pub fn caret(&self) -> Option<[f32; 4]> {
        let field = self.focused().filter(|id| self.is_text_field(*id))?;
        let node = self.doc.get_node(field)?;
        let el = node.element_data()?;
        let secret = el
            .attr(local_name!("type"))
            .is_some_and(|t| t.eq_ignore_ascii_case("password"));
        if secret || el.has_attr(local_name!("readonly")) || el.has_attr(local_name!("disabled")) {
            return None;
        }
        let input = el.text_input_data()?;
        let scale = input.editor.try_layout()?.scale();
        let area = input.editor.ime_cursor_area();
        let [x0, y0, x1, y1] = [area.x0, area.y0, area.x1, area.y1].map(|v| v as f32 / scale);
        let r = self.rect(field)?;
        let l = node.unrounded_layout();
        let (sx, sy) = self.viewport_scroll();
        let mut x = (r[0] - sx) as f32 + l.padding.left + l.border.left + x0;
        let mut y = (r[1] - sy) as f32 + l.padding.top + l.border.top + y0;
        y += node.text_input_v_centering_offset(f64::from(scale)) as f32;
        if input.is_multiline {
            y -= input.scroll_offset;
        } else {
            x -= input.scroll_offset;
        }
        Some([x, y, x1 - x0, y1 - y0])
    }

    /// Enters the result of a composition in its place, without an `input` event.
    pub fn commit(&mut self, text: &str) {
        let Some(field) = self.focused().filter(|id| self.is_text_field(*id)) else {
            return;
        };
        self.doc.with_text_input(field, |mut driver| {
            driver.clear_compose();
            driver.insert_or_replace_selection(text);
        });
        self.field_edited(field);
    }

    /// Makes what a field is composing its text.
    pub fn finish_composing(&mut self, field: NodeId) {
        self.doc
            .with_text_input(field, |mut driver| driver.finish_compose());
        self.field_edited(field);
    }

    /// Runs the Rust listeners of an event about a composition. The text is that of
    /// its [`Payload`](crate::Payload). True when one prevented it.
    pub fn tell_composition(&mut self, field: NodeId, event: &str, text: &str) -> bool {
        if self.listeners.is_empty() {
            return false;
        }
        let stoppable = event != "input";
        let dispatcher = self.dispatcher();
        dispatcher.fire(&mut self.doc, field, event, true, stoppable, text)
    }

    fn field_edited(&mut self, field: NodeId) {
        if let Some(node) = self.doc.get_node_mut(field) {
            node.mark_ancestors_dirty();
        }
        self.request_redraw();
    }
}
