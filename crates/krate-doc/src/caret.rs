//! Text fields and input methods: where the caret is, and the text that is
//! composed and not entered yet.

use std::ops::Range;
use std::rc::Rc;

use crate::{editing, Doc};
use blitz_dom::{local_name, NodeId};

/// How many bytes on each side of the selection an input method is told.
const AROUND: usize = 200;
/// A selection larger than this is not told at all.
const MOST: usize = 4000;

/// The text about the selection of what takes typed text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Around {
    pub text: String,
    /// What of it is selected, in bytes.
    pub selected: Range<usize>,
}

/// Where the text of an [`Around`] begins.
enum Origin {
    Field(NodeId, usize),
    Page(Rc<editing::flow::Flow>, usize, usize),
}

impl Doc {
    /// Where the caret of the text field that has the focus is in the viewport: x,
    /// y, width and height. `None` when typed text goes nowhere, and for passwords,
    /// which no input method may read.
    pub fn caret(&mut self) -> Option<[f32; 4]> {
        if editing::sel::typing_host(&self.doc).is_some() {
            return editing::sel::caret(&mut self.doc).map(|r| r.map(|v| v as f32));
        }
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

    /// The text about the caret, for input methods. `None` where there is no
    /// [`caret`](Self::caret), and so for passwords.
    pub fn text_around(&mut self) -> Option<Around> {
        self.around().map(|(_, around)| around)
    }

    /// Selects bytes of what [`text_around`](Self::text_around) tells now, so
    /// that what an input method sends next takes their place.
    pub fn select_around(&mut self, range: Range<usize>) {
        match self.around() {
            Some((Origin::Field(field, start), around)) => {
                let end = around.text.len();
                let (from, to) = (start + range.start.min(end), start + range.end.min(end));
                editing::field::select(&mut self.doc, field, from, to, true);
                self.shell.mark_redraw();
            }
            Some((Origin::Page(flow, start, end), _)) => {
                let index = |byte: usize| {
                    (start..end)
                        .find(|&i| flow.text(start, i).len() >= byte)
                        .unwrap_or(end)
                };
                let (from, to) = (index(range.start), index(range.end));
                let (Some(from), Some(to)) = (
                    flow.place(&self.doc, from, from == to),
                    flow.place(&self.doc, to, true),
                ) else {
                    return;
                };
                self.edit(|ed| ed.select(from, to));
            }
            None => {}
        }
    }

    fn around(&mut self) -> Option<(Origin, Around)> {
        self.caret()?;
        if let Some(host) = editing::sel::typing_host(&self.doc) {
            let (flow, a, f) = editing::sel::positions(&mut self.doc)?;
            let (low, high) = (a.min(f), a.max(f));
            let (first, last) = flow.span(host).unwrap_or((0, flow.len()));
            if high - low > MOST {
                return None;
            }
            let start = low.saturating_sub(AROUND).max(first.min(low));
            let end = (high + AROUND).min(last.max(high));
            let text = flow.text(start, end);
            let at = |i| editing::words::floor(&text, flow.text(start, i).len());
            let selected = at(low)..at(high);
            return Some((Origin::Page(flow, start, end), Around { text, selected }));
        }
        let field = self.focused()?;
        let all = editing::field::text(&self.doc, field);
        let selected = editing::field::selection(&self.doc, field)?.range();
        if selected.len() > MOST {
            return None;
        }
        let start = editing::words::floor(all, selected.start.saturating_sub(AROUND));
        let end = editing::words::floor(all, selected.end + AROUND);
        let around = Around {
            text: all[start..end].to_owned(),
            selected: selected.start - start..selected.end - start,
        };
        Some((Origin::Field(field, start), around))
    }

    /// Enters the result of a composition in its place, without an `input` event.
    pub fn commit(&mut self, text: &str) {
        self.edit(|ed| ed.end_composing(Some(text)));
    }

    /// Makes what a field is composing its text.
    pub fn finish_composing(&mut self, _field: NodeId) {
        self.edit(|ed| ed.end_composing(None));
    }

    /// The text an input method is composing, in the place of what it composed before;
    /// `cursor` is a byte range in it. An empty text ends the composition.
    pub fn compose(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        self.edit(|ed| ed.compose(text, cursor));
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
}
