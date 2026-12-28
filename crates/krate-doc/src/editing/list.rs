//! List boxes (`select` with `multiple` or `size`) and the other controls a key or a drag
//! changes: sliders and fields with numbers.

use super::pointer::ancestor;
use super::{dates, sel, state, Edit, Editor};
use crate::events::{UserEvent, UserKind, MOD_ALT, MOD_META, MOD_SHIFT};
use crate::select::{self, SelectModel};
use blitz_dom::{local_name, BaseDocument, CopyStyleGetters, NodeId};
use std::time::Instant;

use super::commands::ACTION;

/// What is known of the list boxes that were used.
#[derive(Default)]
pub(crate) struct Lists {
    all: Vec<List>,
    typed: (String, Option<Instant>),
    /// A slider that was moved by the press that is going on.
    slid: Option<NodeId>,
}

#[derive(Clone, Debug)]
struct List {
    select: NodeId,
    /// The option the keys start from.
    active: Option<usize>,
    /// Where a range with Shift starts.
    anchor: Option<usize>,
    /// What was selected when the press began, and whether a drag selects or not.
    before: Vec<bool>,
    on: bool,
    /// What was told last.
    told: Vec<bool>,
}

pub(crate) fn is_slider(doc: &BaseDocument, node: NodeId) -> bool {
    let el = doc.get_node(node).and_then(|n| n.element_data());
    el.is_some_and(|e| {
        e.name.local == local_name!("input")
            && e.attr(local_name!("type")).is_some_and(|t| t.eq_ignore_ascii_case("range"))
            && !e.has_attr(local_name!("disabled"))
    })
}

fn chosen(model: &SelectModel) -> Vec<bool> {
    model.options.iter().map(|o| o.selected).collect()
}

/// `min`, `max` and `step` of a control.
struct Scale {
    min: f64,
    max: f64,
    step: Option<f64>,
    base: f64,
}

fn kind(doc: &BaseDocument, node: NodeId) -> String {
    crate::dom::attribute(doc, node, "type").unwrap_or_default().to_ascii_lowercase()
}

/// The number a value of a control stands for.
fn parsed(kind: &str, text: &str) -> Option<f64> {
    if dates::is_date(kind) {
        return dates::number(kind, text.trim());
    }
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn number(doc: &BaseDocument, node: NodeId, name: &str) -> Option<f64> {
    parsed(&kind(doc, node), &crate::dom::attribute(doc, node, name)?)
}

impl Scale {
    fn of(doc: &BaseDocument, node: NodeId, slider: bool) -> Self {
        let min = number(doc, node, "min");
        let max = number(doc, node, "max");
        let step = crate::dom::attribute(doc, node, "step");
        let any = step.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("any"));
        let kind = kind(doc, node);
        let (unit, usual) = if dates::is_date(&kind) { dates::step(&kind) } else { (1.0, 1.0) };
        let step = step.and_then(|s| s.trim().parse::<f64>().ok()).filter(|s| *s > 0.0 && s.is_finite());
        let step = step.unwrap_or(usual) * unit;
        let (low, high) = if slider {
            let low = min.unwrap_or(0.0);
            (low, max.unwrap_or(100.0).max(low))
        } else {
            (min.unwrap_or(f64::NEG_INFINITY), max.unwrap_or(f64::INFINITY))
        };
        Self {
            min: low,
            max: high,
            step: (!any).then_some(step),
            base: min.or_else(|| number(doc, node, "value").filter(|_| !slider)).unwrap_or({
                // Weeks start on Mondays.
                if kind == "week" { -259_200_000.0 } else { 0.0 }
            }),
        }
    }

    /// The nearest value there can be.
    fn fit(&self, value: f64) -> f64 {
        let mut value = value.clamp(self.min, self.max.max(self.min));
        if let Some(step) = self.step {
            let steps = ((value - self.base) / step + 1e-9).round();
            value = self.base + steps * step;
            if value > self.max {
                value -= step;
            }
            if value < self.min {
                value += step;
            }
        }
        value
    }
}

/// A number as scripts write it, without what adding fractions leaves behind.
pub fn shown(value: f64) -> String {
    let rounded = (value * 1e10).round() / 1e10;
    let value = if (rounded - value).abs() < 1e-9 { rounded } else { value };
    if value == 0.0 { "0".into() } else { format!("{value}") }
}

/// The value a slider has: one that fits, or its middle.
pub fn slider_value(doc: &BaseDocument, node: NodeId, text: &str) -> String {
    let scale = Scale::of(doc, node, true);
    let value = text.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let value = value.unwrap_or(scale.min + (scale.max - scale.min) / 2.0);
    shown(scale.fit(value))
}

/// Whether a text is a number, as a field for one has it.
pub fn is_number(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    let mut parts = body.splitn(2, ['e', 'E']);
    let (Some(base), power) = (parts.next(), parts.next()) else { return false };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let base_ok = match base.split_once('.') {
        Some((a, b)) => (a.is_empty() || digits(a)) && digits(b),
        None => digits(base),
    };
    base_ok && power.is_none_or(|p| digits(p.strip_prefix(['+', '-']).unwrap_or(p)))
}

/// `stepUp` and `stepDown`. `None` when nothing changes.
pub fn stepped(doc: &BaseDocument, node: NodeId, text: &str, by: f64) -> Option<String> {
    let slider = is_slider(doc, node);
    let scale = Scale::of(doc, node, slider);
    let step = scale.step.unwrap_or(1.0);
    let kind = kind(doc, node);
    let shown = |v: f64| if dates::is_date(&kind) { dates::text(&kind, v) } else { shown(v) };
    let now = parsed(&kind, text).unwrap_or(0.0);
    let steps = (now - scale.base) / step;
    let even = (steps - steps.round()).abs() < 1e-7;
    let to = if even {
        now + by * step
    } else {
        // To the next one that fits.
        let next = if by > 0.0 { steps.ceil() } else { steps.floor() };
        scale.base + (next + by - by.signum()) * step
    };
    let to = if to > scale.max {
        if scale.max.is_infinite() { to } else { scale.base + ((scale.max - scale.base) / step + 1e-9).floor() * step }
    } else if to < scale.min {
        scale.base + ((scale.min - scale.base) / step - 1e-9).ceil() * step
    } else {
        to
    };
    let forward = by > 0.0;
    if (forward && to < now) || (!forward && to > now) || shown(to) == shown(now) && !text.trim().is_empty() {
        return None;
    }
    Some(shown(to))
}

/// The value of a control as its type has it: empty, or the middle of a slider, when it
/// is none.
pub fn sanitized(doc: &BaseDocument, node: NodeId, kind: &str, text: &str) -> String {
    match kind {
        "number" => if is_number(text) { text.to_owned() } else { String::new() },
        "range" => slider_value(doc, node, text),
        "color" => color(text).unwrap_or_else(|| "#000000".into()),
        kind if dates::is_date(kind) => match dates::number(kind, text) {
            Some(n) if kind == "datetime-local" => dates::text(kind, n),
            Some(_) => text.to_owned(),
            None => String::new(),
        },
        _ => text.to_owned(),
    }
}

/// A CSS color as `#rrggbb`.
fn color(text: &str) -> Option<String> {
    use cssparser::color::parse_named_color;
    let text = text.trim().to_ascii_lowercase();
    if let Some(hex) = text.strip_prefix('#') {
        let whole = match hex.len() {
            3 | 4 => hex.chars().take(3).flat_map(|c| [c, c]).collect(),
            6 | 8 => hex[..6].to_owned(),
            _ => return None,
        };
        return whole.bytes().all(|b| b.is_ascii_hexdigit()).then(|| format!("#{whole}"));
    }
    if let Ok((r, g, b)) = parse_named_color(&text) {
        return Some(format!("#{r:02x}{g:02x}{b:02x}"));
    }
    let inner = text.strip_prefix("rgb(").or_else(|| text.strip_prefix("rgba("))?.strip_suffix(')')?;
    let parts: Vec<u8> = inner
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .take(3)
        .filter_map(|p| p.parse::<f64>().ok())
        .map(|v| v.round().clamp(0.0, 255.0) as u8)
        .collect();
    (parts.len() == 3).then(|| format!("#{:02x}{:02x}{:02x}", parts[0], parts[1], parts[2]))
}

/// What is wrong with a value: below the least, above the most, between the steps, or none
/// at all.
pub fn faults(doc: &BaseDocument, node: NodeId, kind: &str, text: &str) -> [bool; 4] {
    let raw = crate::dom::value(doc, node).unwrap_or_default();
    let bad = !raw.is_empty() && text.is_empty() && kind != "range" && kind != "color";
    let Some(value) = parsed(kind, text) else {
        return [false, false, false, bad];
    };
    let scale = Scale::of(doc, node, kind == "range");
    let off = scale.step.is_some_and(|step| {
        let steps = (value - scale.base) / step;
        (steps - steps.round()).abs() > 1e-7 * steps.abs().max(1.0)
    });
    [value < scale.min, value > scale.max, off, bad]
}

impl Editor<'_> {
    fn list(&mut self, select: NodeId) -> &mut List {
        let told = select::model(self.doc, select).map(|m| chosen(&m)).unwrap_or_default();
        let lists = &mut self.state().list.all;
        let at = lists.iter().position(|l| l.select == select).unwrap_or_else(|| {
            let first = told.iter().position(|s| *s);
            lists.push(List {
                select,
                active: first,
                anchor: first,
                before: Vec::new(),
                on: true,
                told: told.clone(),
            });
            lists.len() - 1
        });
        if lists[at].told.len() != told.len() {
            // Its options are others now.
            lists[at].told.clone_from(&told);
            lists[at].active = lists[at].active.filter(|a| *a < told.len());
            lists[at].anchor = lists[at].anchor.filter(|a| *a < told.len());
        }
        &mut lists[at]
    }

    fn set_options(&mut self, model: &SelectModel, on: impl Fn(usize) -> bool) {
        for (i, option) in model.options.iter().enumerate() {
            let to = on(i) && !option.disabled;
            if option.selected != to {
                select::set_option_selected(self.doc, option.node, to);
            }
        }
        self.redraw();
    }

    fn tell_list(&mut self, select: NodeId) {
        let Some(now) = select::model(self.doc, select).map(|m| chosen(&m)) else {
            return;
        };
        let list = self.list(select);
        if list.told != now {
            list.told = now;
            self.changed(select);
        }
    }

    /// `input` and `change` of a control the user changed.
    fn changed(&mut self, control: NodeId) {
        for name in ["input", "change"] {
            self.plain(control, name);
        }
    }

    fn plain(&mut self, control: NodeId, name: &'static str) {
        self.tell(&UserEvent {
            target: control,
            name,
            bubbles: true,
            cancelable: false,
            kind: UserKind::Plain,
        });
    }

    fn option_at(&self, select: NodeId, y: f32) -> Option<usize> {
        let model = select::model(self.doc, select)?;
        let y = f64::from(y);
        let mut near: Option<(f64, usize)> = None;
        for (i, o) in model.options.iter().enumerate() {
            let Some(r) = self.doc.get_client_bounding_rect(o.node) else { continue };
            let away = if y < r.y { r.y - y } else { (y - r.y - r.height).max(0.0) };
            if near.is_none_or(|(d, _)| away < d) {
                near = Some((away, i));
            }
        }
        near.map(|(_, i)| i)
    }

    /// A press on a list box. True when its options follow the pointer now.
    pub(super) fn press_list(&mut self, select: NodeId, node: Option<NodeId>, _x: f32, _y: f32, mods: u32) -> bool {
        let Some(model) = select::model(self.doc, select).filter(|m| m.is_list() && !m.disabled) else {
            return false;
        };
        let option = node.and_then(|n| ancestor(self.doc, n, |d, id| super::rich::tag(d, id) == "option"));
        let at = option.and_then(|o| model.options.iter().position(|m| m.node == o));
        let Some(at) = at.filter(|a| !model.options[*a].disabled) else {
            return false;
        };
        let before = chosen(&model);
        let (shift, action) = (mods & MOD_SHIFT != 0, mods & ACTION != 0);
        let list = self.list(select);
        list.active = Some(at);
        list.before.clone_from(&before);
        list.on = true;
        let anchor = list.anchor;
        if model.multiple && shift {
            let from = anchor.unwrap_or(at);
            list.anchor = Some(from);
            let (a, b) = (from.min(at), from.max(at));
            if !action {
                list.before = vec![false; before.len()];
            }
            let keep = list.before.clone();
            self.set_options(&model, |i| (a..=b).contains(&i) || keep[i]);
        } else if model.multiple && action {
            list.anchor = Some(at);
            list.on = !before[at];
            let on = list.on;
            self.set_options(&model, |i| if i == at { on } else { before[i] });
        } else {
            list.anchor = Some(at);
            list.before = vec![false; before.len()];
            self.set_options(&model, |i| i == at);
        }
        true
    }

    pub(super) fn drag_list(&mut self, select: NodeId, _x: f32, y: f32) {
        self.flush();
        let (Some(model), Some(at)) = (select::model(self.doc, select), self.option_at(select, y)) else {
            return;
        };
        if model.options[at].disabled {
            return;
        }
        let list = self.list(select);
        list.active = Some(at);
        let (from, on, before) = (list.anchor.unwrap_or(at), list.on, list.before.clone());
        if model.multiple {
            let (a, b) = (from.min(at), from.max(at));
            self.set_options(&model, |i| if (a..=b).contains(&i) { on } else { before.get(i).copied().unwrap_or(false) });
        } else {
            self.list(select).anchor = Some(at);
            self.set_options(&model, |i| i == at);
        }
        self.show_option(&model, at);
    }

    /// Scrolls a list whose options the pointer selects from above or below it.
    pub(super) fn scroll_list(&mut self, select: NodeId, y: f32) -> bool {
        let Some(r) = self.doc.get_client_bounding_rect(select) else { return false };
        let y = f64::from(y);
        if y >= r.y && y <= r.y + r.height {
            return false;
        }
        let Some(model) = select::model(self.doc, select) else { return false };
        let active = self.list(select).active;
        let Some(next) = model.step(active, y > r.y) else { return false };
        let node = model.options[next].node;
        let Some(row) = self.doc.get_client_bounding_rect(node) else { return false };
        self.drag_list(select, 0.0, (row.y + row.height / 2.0) as f32);
        true
    }

    pub(super) fn release_list(&mut self, select: NodeId) {
        self.tell_list(select);
    }

    fn show_option(&mut self, model: &SelectModel, at: usize) {
        self.flush();
        let node = model.options[at].node;
        if let Some(r) = self.doc.get_client_bounding_rect(node) {
            sel::reveal(self.doc, node, [r.x, r.y, 1.0, r.height]);
            self.redraw();
        }
    }

    /// The options of a list that fit on it at once.
    fn page_of(&self, select: NodeId, model: &SelectModel) -> usize {
        let row = model.options.first().and_then(|o| self.doc.get_client_bounding_rect(o.node));
        let height = self.doc.get_node(select).map_or(0.0, |n| f64::from(n.client_height()));
        row.map_or(1, |r| (height / r.height.max(1.0)) as usize).saturating_sub(1).max(1)
    }

    /// A key at a list box. True when it was one for it.
    pub fn list_key(&mut self, select: NodeId, key: &str, mods: u32) -> bool {
        let Some(model) = select::model(self.doc, select).filter(|m| m.is_list() && !m.disabled) else {
            return false;
        };
        if model.options.is_empty() || mods & MOD_ALT != 0 {
            return false;
        }
        self.flush();
        let (shift, action) = (mods & MOD_SHIFT != 0, mods & ACTION != 0);
        let now = chosen(&model);
        let active = self.list(select).active;
        let far = |forward: bool, by: usize| {
            let mut at = active;
            for _ in 0..by {
                match model.step(at, forward) {
                    Some(next) => at = Some(next),
                    None => break,
                }
            }
            at
        };
        let to = match key {
            "a" if action && model.multiple => {
                self.set_options(&model, |_| true);
                // The keys go on from the last one.
                let last = model.step(None, false);
                let list = self.list(select);
                list.active = last;
                list.anchor = model.step(None, true);
                self.tell_list(select);
                return true;
            }
            "ArrowDown" | "ArrowRight" => match active {
                Some(_) => model.step(active, true).or(active),
                None => model.step(None, true),
            },
            "ArrowUp" | "ArrowLeft" => match active {
                Some(_) => model.step(active, false).or(active),
                None => model.step(None, false),
            },
            "Home" => model.step(None, true),
            "End" => model.step(None, false),
            "PageDown" => far(true, self.page_of(select, &model)),
            "PageUp" => far(false, self.page_of(select, &model)),
            " " if model.multiple => {
                if let Some(at) = active {
                    self.set_options(&model, |i| if i == at { !now[i] } else { now[i] });
                    self.list(select).anchor = Some(at);
                    self.tell_list(select);
                }
                return true;
            }
            _ if key.chars().count() == 1 && mods & (ACTION | MOD_META) == 0 => {
                let fresh = self.state().list.typed.1.is_none_or(|t| t.elapsed().as_millis() > 1000);
                let typed = &mut self.state().list.typed;
                if fresh {
                    typed.0.clear();
                }
                let grew = !typed.0.is_empty();
                typed.0.push_str(key);
                typed.1 = Some(Instant::now());
                let text = typed.0.clone();
                let first = text.chars().next();
                if grew && text.chars().all(|c| Some(c) == first) {
                    model.type_ahead(active, &text[..first.map_or(0, char::len_utf8)], false)
                } else {
                    model.type_ahead(active, &text, grew)
                }
            }
            _ => return false,
        };
        let Some(to) = to else { return true };
        let list = self.list(select);
        list.active = Some(to);
        if model.multiple && action && !shift {
            // Only the place of the keys moves.
            self.show_option(&model, to);
            return true;
        }
        if model.multiple && shift {
            let from = *list.anchor.get_or_insert(to);
            let (a, b) = (from.min(to), from.max(to));
            self.set_options(&model, |i| (a..=b).contains(&i));
        } else {
            list.anchor = Some(to);
            self.set_options(&model, |i| i == to);
        }
        self.show_option(&model, to);
        self.tell_list(select);
        true
    }

    /// A key at a slider or a field with a number. True when it was one for it.
    pub fn number_key(&mut self, node: NodeId, key: &str, mods: u32) -> bool {
        if mods & !MOD_SHIFT != 0 {
            return false;
        }
        let text = crate::dom::value(self.doc, node).or_else(|| crate::dom::attribute(self.doc, node, "value"));
        let text = text.unwrap_or_default();
        if is_slider(self.doc, node) {
            let scale = Scale::of(self.doc, node, true);
            let text = slider_value(self.doc, node, &text);
            let now = text.parse::<f64>().unwrap_or(scale.min);
            let step = scale.step.unwrap_or((scale.max - scale.min) / 100.0);
            let page = ((scale.max - scale.min) / 10.0).max(step);
            let to = match key {
                "ArrowRight" | "ArrowUp" => now + step,
                "ArrowLeft" | "ArrowDown" => now - step,
                "PageUp" => now + page,
                "PageDown" => now - page,
                "Home" => scale.min,
                "End" => scale.max,
                _ => return false,
            };
            let to = shown(scale.fit(to));
            if to != text {
                self.set_slider(node, &to);
                self.changed(node);
            }
            return true;
        }
        if super::field::kind(self.doc, node) != "number" || !matches!(key, "ArrowUp" | "ArrowDown") {
            return false;
        }
        if !super::field::writable(self.doc, node) {
            return true;
        }
        let by = if key == "ArrowUp" { 1.0 } else { -1.0 };
        let to = stepped(self.doc, node, &text, by);
        let edit = Edit::text("insertText", to.as_deref().unwrap_or(&text));
        if !self.before_input(node, &edit) {
            return true;
        }
        if let Some(to) = to {
            let len = super::field::text(self.doc, node).len();
            super::field::replace(self.doc, node, 0..len, &to);
            super::field::select(self.doc, node, 0, to.len(), false);
            self.state().moved = true;
            self.changed(node);
        }
        true
    }

    /// A key at a date or time field. True when it was one for it.
    pub fn date_key(&mut self, node: NodeId, key: &str, mods: u32) -> bool {
        if mods & !MOD_SHIFT != 0 {
            return false;
        }
        let Some(changed) = self.doc.date_key(node, key, mods & MOD_SHIFT != 0) else {
            return false;
        };
        if changed {
            self.changed(node);
        } else if matches!(key, "ArrowLeft" | "ArrowRight" | "Tab") {
            self.state().moved = true;
        }
        true
    }

    fn set_slider(&mut self, node: NodeId, value: &str) {
        crate::dom::set_value(self.doc, node, value);
        self.redraw();
    }

    /// The thumb of a slider goes to the pointer.
    pub(super) fn slide(&mut self, node: NodeId, x: f32) {
        let Some(r) = self.doc.get_client_bounding_rect(node) else { return };
        let scale = Scale::of(self.doc, node, true);
        // The thumb is 16 pixels wide, and its middle does not reach the ends.
        const THUMB: f64 = 16.0;
        let part = ((f64::from(x) - r.x - THUMB / 2.0) / (r.width - THUMB).max(1.0)).clamp(0.0, 1.0);
        let rtl = self.doc.get_node(node).and_then(|n| n.primary_styles().map(|s| s.clone_direction()));
        let rtl = rtl == Some(style::computed_values::direction::T::Rtl);
        let part = if rtl { 1.0 - part } else { part };
        let to = shown(scale.fit(scale.min + part * (scale.max - scale.min)));
        let now = crate::dom::value(self.doc, node).unwrap_or_default();
        if slider_value(self.doc, node, &now) != to {
            self.set_slider(node, &to);
            self.state().list.slid = Some(node);
            self.plain(node, "input");
        }
    }

    pub(super) fn release_slider(&mut self, node: NodeId) {
        if self.state().list.slid.take() == Some(node) {
            self.plain(node, "change");
        }
    }
}

/// Whether the user used this list box, so that its options are not those of the markup.
pub fn used(doc: &BaseDocument, select: NodeId) -> bool {
    state(doc).is_some_and(|s| s.list.all.iter().any(|l| l.select == select))
}
