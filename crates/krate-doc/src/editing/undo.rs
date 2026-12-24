//! What was edited, step by step, to take it back. The document has one history for all
//! its fields and editors, as in Chromium: undoing goes to where the edit was.

use super::rich::{Fix, Rich};
use super::{field, sel, state, state_mut, Edit, Editor};
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, NodeId};

/// As many as Chromium keeps.
const MOST: usize = 1000;

/// What was selected.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Snap {
    Field(NodeId, usize, usize),
    Page(Place, Place),
    Nothing,
}

/// A part of a field that became another. Places are bytes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Patch {
    pub at: usize,
    pub old: String,
    pub new: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum What {
    Field(NodeId, Vec<Patch>),
    Rich(NodeId, Vec<Fix>),
}

/// How edits join to one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Join {
    /// Typed text goes on with whatever typing is open.
    Typing,
    /// Deleting by keys goes on with deleting only.
    Deleting,
    /// A field insertion whose starting selection was in non-editable page text.
    PageDrop,
    /// A step of its own.
    No,
}

#[derive(Debug)]
pub(crate) struct Entry {
    what: What,
    before: Snap,
    after: Snap,
    join: Join,
    /// It was undone without effect, because the text was another one.
    stale: bool,
}

#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    /// The last entry takes more of the same.
    open: bool,
    /// The last edit broke a line: the text typed next joins it and ends the step.
    broke: bool,
}

pub(crate) fn snap(doc: &BaseDocument) -> Snap {
    if let Some(f) = super::focused_field(doc)
        && let Some(s) = field::selection(doc, f)
    {
        return Snap::Field(f, s.anchor, s.focus);
    }
    sel::selection(doc).map_or(Snap::Nothing, |(a, f)| Snap::Page(a, f))
}

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Whether an edit needs a tree that is not in the document any more.
    pub fn holds(&self, doc: &BaseDocument, root: NodeId) -> bool {
        self.undo.iter().chain(&self.redo).any(|e| match &e.what {
            What::Rich(_, fixes) => fixes.iter().any(|f| f.node().is_some_and(|n| doc.is_inside(n, root))),
            What::Field(f, _) => doc.is_inside(*f, root),
        })
    }

    /// Ends the typing that is going on: what is typed next is another step.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// The edit that was noted last broke a line.
    pub fn broke(&mut self) {
        self.broke = true;
    }

    /// Notes an edit. It joins the one before when that is still open and nothing was
    /// selected in between.
    pub fn note(&mut self, what: What, before: Snap, after: Snap, join: Join) {
        self.redo.clear();
        let ends = std::mem::take(&mut self.broke) && join == Join::Typing;
        let last = self.undo.last_mut().filter(|e| {
            self.open
                && e.after == before
                && match join {
                    Join::Typing => e.join != Join::No,
                    Join::Deleting => e.join == Join::Deleting,
                    Join::No | Join::PageDrop => false,
                }
        });
        if let Some(last) = last {
            match (&mut last.what, what) {
                (What::Field(f, all), What::Field(g, more)) if *f == g => {
                    all.extend(more);
                    last.after = after;
                    self.open &= !ends;
                    return;
                }
                (What::Rich(h, all), What::Rich(g, more)) if *h == g => {
                    all.extend(more);
                    last.after = after;
                    self.open &= !ends;
                    return;
                }
                (_, what) => self.undo.push(Entry { what, before, after, join, stale: false }),
            }
        } else {
            self.undo.push(Entry { what, before, after, join, stale: false });
        }
        self.open = matches!(join, Join::Typing | Join::Deleting);
        if self.undo.len() > MOST {
            self.undo.remove(0);
        }
    }

    /// The last edit was a step of another one: they are undone together.
    pub fn merge_last(&mut self) {
        let n = self.undo.len();
        if n < 2 {
            return;
        }
        let same = match (&self.undo[n - 2].what, &self.undo[n - 1].what) {
            (What::Field(a, _), What::Field(b, _)) | (What::Rich(a, _), What::Rich(b, _)) => a == b,
            _ => false,
        };
        if !same {
            return;
        }
        let Some(last) = self.undo.pop() else { return };
        let Some(first) = self.undo.last_mut() else { return };
        first.after = last.after;
        match (&mut first.what, last.what) {
            (What::Field(_, all), What::Field(_, more)) => all.extend(more),
            (What::Rich(_, all), What::Rich(_, more)) => all.extend(more),
            _ => {}
        }
    }
}

impl Editor<'_> {
    pub fn can_undo(&self) -> bool {
        state(self.doc).is_some_and(|s| s.undo.can_undo())
    }

    pub fn can_redo(&self) -> bool {
        state(self.doc).is_some_and(|s| s.undo.can_redo())
    }

    pub fn undo(&mut self) -> bool {
        self.go(false)
    }

    pub fn redo(&mut self) -> bool {
        self.go(true)
    }

    fn go(&mut self, again: bool) -> bool {
        let has = if again { self.can_redo() } else { self.can_undo() };
        if !has {
            return false;
        }
        let edit = Edit::new(if again { "historyRedo" } else { "historyUndo" });
        let history = &mut self.state().undo;
        history.open = false;
        let last = if again { history.redo.last() } else { history.undo.last() };
        // A drop from ordinary page text has no editable starting root to
        // receive beforeinput on undo. The field still receives input.
        let page_drop = !again && last.is_some_and(|e| e.join == Join::PageDrop);
        let Some(target) = last.map(|e| match &e.what {
            What::Field(f, _) => *f,
            What::Rich(h, _) => *h,
        }) else {
            return false;
        };
        if crate::dom::connected(self.doc, target) {
            if super::focused(self.doc).is_some() {
                self.focus(target);
            }
            if !page_drop && !self.before_input(target, &edit) {
                return false;
            }
        }
        let there = crate::dom::connected(self.doc, target);
        let had_focus = super::focused(self.doc) == Some(target);
        let history = &mut self.state().undo;
        let Some(entry) = (if again { history.redo.pop() } else { history.undo.pop() }) else {
            return false;
        };
        if !there {
            // Its element has gone: the edit is forgotten.
            return self.go(again);
        }
        let (what, stale) = (entry.what.clone(), entry.stale);
        let to = if again { entry.after } else { entry.before };
        // It is in the history while the document changes, which keeps its nodes.
        if again {
            history.undo.push(entry);
        } else {
            history.redo.push(entry);
        }
        let mut fits = !stale;
        let mut travels = !had_focus;
        match &what {
            What::Field(f, patches) => {
                let ends = match to {
                    Snap::Field(_, _, focus) => focus,
                    _ => 0,
                };
                let mut one = |p: &Patch, doc: &mut BaseDocument| {
                    let (old, new) = if again { (&p.old, &p.new) } else { (&p.new, &p.old) };
                    let to = p.at + old.len();
                    fits &= field::text(doc, *f).get(p.at..to) == Some(old.as_str());
                    if fits {
                        field::replace(doc, *f, p.at..to, new);
                    }
                    travels |= patches.len() > 1 && p.at != ends && p.at + new.len() != ends;
                };
                if again {
                    patches.iter().for_each(|p| one(p, self.doc));
                } else {
                    patches.iter().rev().for_each(|p| one(p, self.doc));
                }
            }
            What::Rich(h, fixes) => {
                let mut rich = Rich::new(self, *h);
                if again {
                    fixes.iter().for_each(|f| rich.redo(f));
                } else {
                    fixes.iter().rev().for_each(|f| rich.undo(f));
                }
                rich.told();
                travels |= fixes.len() > 1;
            }
        }
        if fits {
            self.restore(to);
            self.state().moved |= travels;
        } else {
            let history = &mut self.state().undo;
            let last = if again { history.undo.last_mut() } else { history.redo.last_mut() };
            if let Some(last) = last {
                last.stale = !again;
            }
        }
        self.input(target, &edit);
        self.redraw();
        true
    }

    /// Selects again what was selected, where it was.
    fn restore(&mut self, to: Snap) {
        match to {
            Snap::Field(f, a, b) => {
                field::select(self.doc, f, a, b, true);
            }
            Snap::Page(a, b) => {
                let there = |p: Place, doc: &BaseDocument| doc.get_node(p.node).is_some() && p.offset <= super::length(doc, p.node);
                if there(a, self.doc) && there(b, self.doc) {
                    sel::set(self.doc, a, b);
                }
            }
            Snap::Nothing => {}
        }
    }

    /// Gives an element the keyboard, with the events of that.
    pub(crate) fn focus(&mut self, node: NodeId) {
        if super::focused(self.doc) == Some(node) {
            return;
        }
        if self.doc.set_focus_to(node) {
            self.out.flush(self.doc);
        }
    }

    pub(crate) fn note(&mut self, what: What, before: Snap, join: Join) {
        let after = snap(self.doc);
        state_mut(self.doc).undo.note(what, before, after, join);
    }
}
