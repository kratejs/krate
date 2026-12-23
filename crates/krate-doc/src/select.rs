//! The state of a `<select>`: which options it has, which are chosen, and
//! what a choice changes.
//!
//! Selectedness is state of each option. Until a script or the user chose,
//! the `selected` attribute says it; afterwards the option carries it (the
//! engine keeps it where a checkbox keeps its checkedness, and draws the
//! closed control from it). A select that shows one option shows the last
//! selected one, or the first that is not disabled.

use crate::dom;
use blitz_dom::node::SpecialElementData;
use blitz_dom::{local_name, BaseDocument, NodeId};
use stylo_dom::ElementState;

#[derive(Clone, Debug, PartialEq)]
pub struct SelectOption {
    pub node: NodeId,
    pub label: String,
    pub value: String,
    /// Its own `disabled`, or that of its group.
    pub disabled: bool,
    pub selected: bool,
    /// The index of its `optgroup` in [`SelectModel::groups`].
    pub group: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectGroup {
    pub label: String,
    pub disabled: bool,
}

/// A select as its user sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectModel {
    pub options: Vec<SelectOption>,
    pub groups: Vec<SelectGroup>,
    pub multiple: bool,
    /// The `size` attribute; 0 without one.
    pub size: u32,
    pub disabled: bool,
}

impl SelectModel {
    /// Whether the control is a list box in the page, not a closed control
    /// with a popup.
    pub fn is_list(&self) -> bool {
        self.multiple || self.size > 1
    }

    /// The first selected option.
    pub fn selected_index(&self) -> Option<usize> {
        self.options.iter().position(|o| o.selected)
    }

    /// The next option that can be chosen from `from` in a direction, or
    /// the nearest to an end (`from` is `None`).
    pub fn step(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let n = self.options.len() as isize;
        let mut at = match from {
            Some(i) => i as isize + if forward { 1 } else { -1 },
            None if forward => 0,
            None => n - 1,
        };
        while at >= 0 && at < n {
            if !self.options[at as usize].disabled {
                return Some(at as usize);
            }
            at += if forward { 1 } else { -1 };
        }
        None
    }

    /// The option type-ahead goes to: the next after `from` whose label
    /// starts with `text`, wrapping around; `from` itself when the text
    /// grew and it still matches.
    pub fn type_ahead(&self, from: Option<usize>, text: &str, grew: bool) -> Option<usize> {
        let needle = text.to_lowercase();
        if needle.is_empty() || self.options.is_empty() {
            return None;
        }
        let n = self.options.len();
        let hit = |i: usize| {
            let o = &self.options[i];
            !o.disabled && o.label.to_lowercase().starts_with(&needle)
        };
        let start = match from {
            Some(i) if grew && hit(i) => return Some(i),
            Some(i) => i + 1,
            None => 0,
        };
        (0..n).map(|k| (start + k) % n).find(|i| hit(*i))
    }
}

fn label_of(doc: &BaseDocument, id: NodeId) -> String {
    let Some(node) = doc.get_node(id) else {
        return String::new();
    };
    let text = match node
        .element_data()
        .and_then(|el| el.attr(local_name!("label")))
    {
        Some(label) if !label.is_empty() => label.to_string(),
        _ => node.text_content(),
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The selectedness an option carries as state; `None` while its attribute
/// still says it.
pub fn option_state(doc: &BaseDocument, option: NodeId) -> Option<bool> {
    doc.get_node(option)?
        .element_data()?
        .checkbox_input_checked()
}

/// The select an option or a group belongs to, or `node` itself.
pub fn owner(doc: &BaseDocument, node: NodeId) -> Option<NodeId> {
    let mut at = Some(node);
    while let Some(id) = at {
        let n = doc.get_node(id)?;
        if n.element_data()
            .is_some_and(|el| el.name.local == local_name!("select"))
        {
            return Some(id);
        }
        at = n.parent;
    }
    None
}

pub fn model(doc: &BaseDocument, select: NodeId) -> Option<SelectModel> {
    let el = doc.get_node(select)?.element_data()?;
    if el.name.local != local_name!("select") {
        return None;
    }
    let mut model = SelectModel {
        multiple: el.has_attr(local_name!("multiple")),
        size: el
            .attr(local_name!("size"))
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0),
        disabled: el.has_attr(local_name!("disabled")),
        ..SelectModel::default()
    };
    fn collect(doc: &BaseDocument, parent: NodeId, group: Option<usize>, model: &mut SelectModel) {
        for child in dom::children(doc, parent) {
            let Some(el) = doc.get_node(child).and_then(|n| n.element_data()) else {
                continue;
            };
            if el.name.local == local_name!("optgroup") && group.is_none() {
                model.groups.push(SelectGroup {
                    label: el
                        .attr(local_name!("label"))
                        .unwrap_or_default()
                        .to_string(),
                    disabled: el.has_attr(local_name!("disabled")),
                });
                collect(doc, child, Some(model.groups.len() - 1), model);
            } else if el.name.local == local_name!("option") {
                let text = label_of(doc, child);
                let value = match el.attr(local_name!("value")) {
                    Some(value) => value.to_string(),
                    None => doc
                        .get_node(child)
                        .map(|n| n.text_content())
                        .unwrap_or_default()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                };
                model.options.push(SelectOption {
                    node: child,
                    label: text,
                    value,
                    disabled: el.has_attr(local_name!("disabled"))
                        || group.is_some_and(|g| model.groups[g].disabled),
                    selected: el
                        .checkbox_input_checked()
                        .unwrap_or_else(|| el.has_attr(local_name!("selected"))),
                    group,
                });
            }
        }
    }
    collect(doc, select, None, &mut model);
    if !model.multiple {
        // One at most: the last, or for a closed control the first that
        // can be chosen.
        let last = model.options.iter().rposition(|o| o.selected);
        let shown = last.or_else(|| {
            (model.size <= 1)
                .then(|| model.options.iter().position(|o| !o.disabled))
                .flatten()
        });
        for (i, option) in model.options.iter_mut().enumerate() {
            option.selected = Some(i) == shown;
        }
    }
    Some(model)
}

/// The `value` of a select: that of its first selected option.
pub fn value(doc: &BaseDocument, select: NodeId) -> String {
    model(doc, select)
        .and_then(|m| m.options.into_iter().find(|o| o.selected))
        .map(|o| o.value)
        .unwrap_or_default()
}

fn set_state(doc: &mut BaseDocument, option: NodeId, on: bool) {
    if option_state(doc, option) == Some(on) {
        return;
    }
    doc.snapshot_node_and(option, ElementState::CHECKED, |node| {
        if let Some(el) = node.element_data_mut() {
            el.special_data = SpecialElementData::CheckboxInput(on);
            el.element_state.set(ElementState::CHECKED, on);
        }
        node.mark_ancestors_dirty();
    });
}

/// The label a closed select draws follows its options.
pub fn refresh(doc: &mut BaseDocument, select: NodeId) {
    let Some(node) = doc.get_node(select) else {
        return;
    };
    let has_editor = node
        .element_data()
        .is_some_and(|el| el.text_input_data().is_some());
    if !has_editor {
        // Made at the first layout, from the same state.
        return;
    }
    let (labels, shown) = node.select_options();
    let label = labels.into_iter().nth(shown).unwrap_or_default();
    let mut changed = false;
    doc.with_text_input(select, |mut driver| {
        if driver.editor.raw_text() != label {
            driver.editor.set_text(&label);
            driver.refresh_layout();
            changed = true;
        }
    });
    if changed {
        if let Some(node) = doc.get_node_mut(select) {
            node.mark_ancestors_dirty();
        }
    }
}

/// Sets the selectedness of one option as a script does (`option.selected
/// = on`), without touching the others.
pub fn set_option_selected(doc: &mut BaseDocument, option: NodeId, on: bool) {
    set_state(doc, option, on);
    if let Some(select) = owner(doc, option) {
        refresh(doc, select);
    }
}

/// Makes the option at `index` the one choice of a select. True when the
/// choice changed.
pub fn choose(doc: &mut BaseDocument, select: NodeId, index: usize) -> bool {
    let Some(model) = model(doc, select) else {
        return false;
    };
    if index >= model.options.len() {
        return false;
    }
    let before = model.selected_index();
    for (i, option) in model.options.iter().enumerate() {
        set_state(doc, option.node, i == index);
    }
    refresh(doc, select);
    before != Some(index) || model.options.iter().filter(|o| o.selected).count() != 1
}

/// Selects or deselects one option of a list box that takes several.
pub fn toggle(doc: &mut BaseDocument, select: NodeId, index: usize) -> bool {
    let Some(model) = model(doc, select) else {
        return false;
    };
    let Some(option) = model.options.get(index) else {
        return false;
    };
    set_state(doc, option.node, !option.selected);
    true
}
