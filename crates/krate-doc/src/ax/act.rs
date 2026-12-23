//! What an assistive technology can ask of the page. All of it goes the way of the
//! input of a user, so the listeners of the page run and can prevent it.

use super::dom::*;
use super::text::{layout_offset, Layouts};
use super::{role, Id, Node, Role, Tree};
use crate::{Doc, NodeId, ScrollBehavior, ScrollLogicalPosition};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scroll {
    /// As little as needed to see it.
    #[default]
    Nearest,
    Start,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A click on it.
    Press,
    Focus,
    Blur,
    Expand,
    Collapse,
    /// The value of a field, or of something between two ends as a number.
    SetValue(String),
    /// Puts text in place of what is selected in a field.
    Replace(String),
    Increment,
    Decrement,
    /// Selects text, from one byte to another of the text of one thing or of two.
    Select {
        from: (Id, usize),
        to: (Id, usize),
    },
    ScrollIntoView(Scroll),
    /// Scrolls its content by this many screens of it.
    ScrollBy(f64, f64),
    ScrollTo(f64, f64),
    ContextMenu,
}

/// Something in a tree that is asked to do something, as it was there. It does not
/// keep the tree: what is asked may take long, and the tree goes on meanwhile.
#[derive(Clone, Debug)]
pub struct Target {
    id: Id,
    node: Node,
    root: bool,
}

impl Tree {
    pub fn target(&self, id: Id) -> Option<Target> {
        Some(Target {
            id,
            node: self.get(id)?.clone(),
            root: id == self.root(),
        })
    }
}

impl Doc {
    /// Does what was asked for something in a tree of this document. False when it
    /// is not there any more or cannot do it.
    pub fn act(&mut self, target: &Target, action: &Action) -> bool {
        let (node, known) = (target.id.node(), &target.node);
        if self.inner().get_node(node).is_none() || crate::toplayer::inert(self.inner(), node) {
            return false;
        }
        let element = if is_element(self.inner(), node) {
            node
        } else {
            let Some(parent) = ancestors(self.inner(), node).next() else {
                return false;
            };
            parent
        };
        let disabled = known.state.disabled;
        match action {
            Action::Press if disabled => false,
            Action::Press => self.press_on(element),
            Action::Focus => self.focus_on(element),
            Action::Blur => {
                self.blur();
                self.request_redraw();
                true
            }
            Action::Expand | Action::Collapse => {
                let open = known.state.expanded;
                let wanted = *action == Action::Expand;
                open.is_some_and(|open| open != wanted) && !disabled && self.press_on(element)
            }
            Action::SetValue(text) if !disabled => self.set_by_user(element, known.role, text),
            Action::Replace(text) if !disabled && !known.state.read_only => {
                self.focus_on(element) && self.focus_takes_text() && {
                    self.insert_text(text);
                    true
                }
            }
            Action::Increment | Action::Decrement if !disabled => {
                let up = *action == Action::Increment;
                self.step(element, known, up)
            }
            Action::SetValue(_) | Action::Replace(_) | Action::Increment | Action::Decrement => {
                false
            }
            Action::Select { from, to } => self.select_text(*from, *to),
            Action::ScrollIntoView(how) => {
                self.bring_into_view(element, *how);
                true
            }
            Action::ScrollBy(x, y) => {
                let (w, h) = (known.place.width, known.place.height);
                let [sx, sy, ..] = known.place.scroll.unwrap_or_default();
                self.scroll_content(target, sx + x * w, sy + y * h)
            }
            Action::ScrollTo(x, y) => self.scroll_content(target, *x, *y),
            Action::ContextMenu => {
                self.context_menu_at(element);
                true
            }
        }
    }

    /// A click with the main button, with all of the events of one. The pointer is
    /// put back where it was: it never moved.
    fn press_on(&mut self, id: NodeId) -> bool {
        if role::implicit(self.inner(), id) == Role::Option {
            return self.choose(id);
        }
        // A closed list opens on a press, not on a click.
        if tag(self.inner(), id) == "select" && self.focus_on(id) && self.open_select(id) {
            return true;
        }
        self.click(id);
        self.flush_events();
        true
    }

    fn choose(&mut self, option: NodeId) -> bool {
        let base = self.inner();
        let Some(select) = crate::select::owner(base, option) else {
            return false;
        };
        let Some(model) = crate::select::model(base, select) else {
            return false;
        };
        let at = model
            .options
            .iter()
            .position(|o| o.node == option && !o.disabled);
        at.is_some_and(|at| {
            self.select_choose(select, at);
            true
        })
    }

    fn focus_on(&mut self, id: NodeId) -> bool {
        if self.focused() == Some(id) {
            return true;
        }
        if crate::focusable(self.inner(), id).is_none() {
            return false;
        }
        self.focus(id);
        self.flush_events();
        self.bring_into_view(id, Scroll::Nearest);
        self.focused() == Some(id)
    }

    /// The value of a field as if the user had typed it: over all of the old one.
    fn set_by_user(&mut self, id: NodeId, role: Role, text: &str) -> bool {
        let base = self.inner();
        if has_attr(base, id, "readonly") || is_true(base, id, "aria-readonly") {
            return false;
        }
        if tag(base, id) == "select" {
            let Some(model) = crate::select::model(base, id) else {
                return false;
            };
            let named = |o: &crate::SelectOption| o.label == text || o.value == text;
            let at = model.options.iter().position(|o| named(o) && !o.disabled);
            return at.is_some_and(|at| {
                self.select_choose(id, at);
                true
            });
        }
        if tag(base, id) == "input" && role == Role::Slider {
            return self.set_slider(id, text);
        }
        if self.is_text_field(id) {
            if !self.focus_on(id) {
                return false;
            }
            self.edit_command(crate::EditCommand::SelectAll, "");
            if text.is_empty() {
                self.edit_command(crate::EditCommand::Delete, "");
            } else {
                self.insert_text(text);
            }
            return true;
        }
        false
    }

    fn set_slider(&mut self, id: NodeId, text: &str) -> bool {
        let Ok(asked) = text.trim().parse::<f64>() else {
            return false;
        };
        let base = self.inner();
        let number = |name: &str, or: f64| {
            let v = attr(base, id, name).and_then(|v| v.trim().parse().ok());
            v.unwrap_or(or)
        };
        let (min, max) = (number("min", 0.0), number("max", 100.0));
        let step = number("step", 1.0);
        let mut to = asked;
        if step > 0.0 {
            to = min + ((to - min) / step).round() * step;
        }
        // As few decimals as the step has.
        let to = to.clamp(min, max.max(min));
        let places = attr(base, id, "step").and_then(|s| Some(s.split_once('.')?.1.len()));
        let to = format!("{to:.*}", places.unwrap_or(0));
        if crate::dom::value(base, id).as_deref() == Some(&*to) {
            return true;
        }
        crate::dom::set_value(self.inner_mut(), id, &to);
        // `input` and `change` are due, as after a choice in a select.
        self.shell.select_changed(id);
        true
    }

    /// One step of a slider or a number. One the page made itself hears the keys that
    /// do it.
    fn step(&mut self, id: NodeId, known: &Node, up: bool) -> bool {
        let Some(range) = known.state.range else {
            return false;
        };
        if tag(self.inner(), id) == "input" && known.role == Role::Slider {
            let step = range.step.filter(|s| *s > 0.0).unwrap_or(1.0);
            let now = range.now.unwrap_or_default();
            let to = if up { now + step } else { now - step };
            return self.set_slider(id, &to.to_string());
        }
        if tag(self.inner(), id) == "input" {
            let step = range.step.filter(|s| *s > 0.0).unwrap_or(1.0);
            let to = range.now.unwrap_or_default() + if up { step } else { -step };
            let to = to
                .max(range.min.unwrap_or(f64::MIN))
                .min(range.max.unwrap_or(f64::MAX));
            return self.set_by_user(id, known.role, &to.to_string());
        }
        self.focus_on(id) && {
            let key = if up { "ArrowUp" } else { "ArrowDown" };
            self.key_down(key, 0, false);
            self.key_up(key, 0);
            true
        }
    }

    fn select_text(&mut self, from: (Id, usize), to: (Id, usize)) -> bool {
        let field = from.0.node();
        if self.is_text_field(field) {
            if from.0 != to.0 || !self.focus_on(field) {
                return false;
            }
            let secret = attr(self.inner(), field, "type") == Some("password");
            let value = crate::dom::value(self.inner(), field).unwrap_or_default();
            // The tree has a dot for each character of a password.
            let real = |at: usize| {
                let at = if secret {
                    let nth = at / '\u{2022}'.len_utf8();
                    value
                        .char_indices()
                        .nth(nth)
                        .map_or(value.len(), |(i, _)| i)
                } else {
                    at.min(value.len())
                };
                (0..=at)
                    .rev()
                    .find(|i| value.is_char_boundary(*i))
                    .unwrap_or(0)
            };
            let (a, b) = (real(from.1), real(to.1));
            self.inner_mut().with_text_input(field, |mut driver| {
                driver.move_to_byte(a);
                if a != b {
                    driver.extend_selection_to_byte(b);
                }
            });
            self.request_redraw();
            return true;
        }
        let scope = crate::editing::sel::scope_of(self.inner(), field);
        let Some(scope) = scope else { return false };
        let flow = crate::editing::sel::flow(self.inner_mut(), scope);
        let layouts = Layouts::default();
        let find = |(id, at): (Id, usize), before: bool| {
            let placed = layouts.place(self.inner(), id.node())?;
            let at = flow.from_layout(placed.root, layout_offset(&placed, at))?;
            flow.place(self.inner(), at, before)
        };
        let (Some(a), Some(b)) = (find(from, from == to), find(to, true)) else {
            return false;
        };
        self.resolve();
        self.edit(|ed| ed.select(a, b));
        // What is selected is read from what is painted: bring that up to date.
        self.resolve();
        true
    }

    fn bring_into_view(&mut self, id: NodeId, how: Scroll) {
        self.resolve();
        let to = match how {
            Scroll::Nearest => {
                self.scroll_into_view(id);
                self.request_redraw();
                return;
            }
            Scroll::Start => ScrollLogicalPosition::Start,
            Scroll::End => ScrollLogicalPosition::End,
        };
        let (at_once, across) = (ScrollBehavior::Instant, ScrollLogicalPosition::Nearest);
        self.inner_mut().scroll_into_view(id, at_once, to, across);
        self.request_redraw();
    }

    fn scroll_content(&mut self, target: &Target, x: f64, y: f64) -> bool {
        if target.root {
            self.scroll_viewport_to(x, y);
        } else if target.node.place.scroll.is_some() {
            self.scroll_to(target.id.node(), x, y);
        } else {
            return false;
        }
        self.request_redraw();
        true
    }

    fn context_menu_at(&mut self, id: NodeId) {
        self.bring_into_view(id, Scroll::Nearest);
        let Some(r) = self.rect(id) else { return };
        let (sx, sy) = self.viewport_scroll();
        let at = (
            (r[0] + r[2] / 2.0 - sx) as f32,
            (r[1] + r[3] / 2.0 - sy) as f32,
        );
        self.pointer_move(at.0, at.1, 0);
        self.pointer_down(at.0, at.1, crate::Button::Secondary, 0);
        self.pointer_up(at.0, at.1, crate::Button::Secondary, 0);
    }
}
