//! What an input method composes, and the events of the DOM about it, in the order
//! of Chromium:
//!
//! ```text
//! compositionstart                       the first text
//! compositionupdate beforeinput input    each text, and the result
//! compositionend                         after the result, or without one
//! ```
//!
//! The specification has the first two of each text the other way round.
//! `krate-doc/tools/axdiff/compose.mjs` asks Chromium.

use krate_doc::{Doc, NodeId};

use crate::window::Ime;

/// A composition that is going on.
struct Composing {
    field: NodeId,
    text: String,
}

/// What an event of a composition is told with. It answers whether a listener
/// prevented what comes next.
pub type Tell<'a> = &'a mut dyn FnMut(&mut Doc, NodeId, &'static str, &str) -> bool;

#[derive(Default)]
pub struct Composer(Option<Composing>);

/// The field that takes what is typed now.
fn field(doc: &mut Doc) -> Option<NodeId> {
    doc.focused().filter(|_| doc.caret().is_some())
}

impl Composer {
    pub fn active(&self) -> bool {
        self.0.is_some()
    }

    pub fn ime(&mut self, doc: &mut Doc, ime: &Ime, tell: Tell<'_>) {
        self.check(doc, tell);
        match ime {
            Ime::Select(range) => {
                if self.0.is_none() {
                    doc.select_around(range.clone());
                }
            }
            Ime::Preedit(text, at) if !text.is_empty() => {
                if self.0.is_none() {
                    let Some(field) = field(doc) else { return };
                    self.0 = Some(Composing {
                        field,
                        text: String::new(),
                    });
                    tell(doc, field, "compositionstart", "");
                }
                self.put(doc, text, tell, &|doc| doc.compose(text, *at));
            }
            Ime::Preedit(..) => {
                self.put(doc, "", tell, &|doc| doc.compose("", None));
                self.end(doc, tell);
            }
            Ime::Commit(text) if self.0.is_some() => {
                self.put(doc, text, tell, &|doc| doc.commit(text));
                self.end(doc, tell);
            }
            // Text from a panel or a dead key, without a composition.
            Ime::Commit(text) => {
                let Some(field) = field(doc) else { return };
                if !tell(doc, field, "beforeinput", text) && doc.focused() == Some(field) {
                    doc.commit(text);
                    tell(doc, field, "input", text);
                }
            }
        }
    }

    /// Puts a text in the place of what was composed so far.
    fn put(&mut self, doc: &mut Doc, text: &str, tell: Tell<'_>, change: &dyn Fn(&mut Doc)) {
        for event in ["compositionupdate", "beforeinput"] {
            let Some(now) = &self.0 else { return };
            tell(doc, now.field, event, text);
            // A listener may have moved the focus.
            self.check(doc, tell);
        }
        let Some(now) = &mut self.0 else { return };
        change(doc);
        now.text = text.to_owned();
        tell(doc, now.field, "input", text);
        self.check(doc, tell);
    }

    fn end(&mut self, doc: &mut Doc, tell: Tell<'_>) {
        if let Some(done) = self.0.take() {
            tell(doc, done.field, "compositionend", &done.text);
        }
    }

    /// Ends a composition whose field lost the focus: what is there stays. True when
    /// it did, and the input method has to forget it too.
    pub fn check(&mut self, doc: &mut Doc, tell: Tell<'_>) -> bool {
        let lost = self
            .0
            .as_ref()
            .is_some_and(|c| doc.focused() != Some(c.field));
        if lost {
            self.finish(doc, tell);
        }
        lost
    }

    /// Ends a composition where it is, as a click does.
    pub fn finish(&mut self, doc: &mut Doc, tell: Tell<'_>) {
        if let Some(now) = &self.0 {
            doc.finish_composing(now.field);
            self.end(doc, tell);
        }
    }
}
