//! States and properties of one element, from ARIA attributes or from what HTML
//! itself knows of its controls.

use super::dom::*;
use super::role::{self, Role};
use crate::select;
use blitz_dom::{BaseDocument, NodeId};
use stylo_dom::ElementState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tristate {
    False,
    True,
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Live {
    Polite,
    Assertive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    Menu,
    ListBox,
    Tree,
    Grid,
    Dialog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Current {
    True,
    Page,
    Step,
    Location,
    Date,
    Time,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    True,
    Grammar,
    Spelling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Ascending,
    Descending,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Complete {
    Inline,
    List,
    Both,
}

/// The value of something between two ends.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range {
    pub now: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub focusable: bool,
    pub disabled: bool,
    pub read_only: bool,
    pub required: bool,
    pub multiselectable: bool,
    pub multiline: bool,
    /// Its text is not to be shown.
    pub secret: bool,
    pub editable: bool,
    pub modal: bool,
    pub busy: bool,
    pub atomic: bool,
    /// Something happens when it is clicked.
    pub clickable: bool,
    pub visited: bool,
    pub checked: Option<Tristate>,
    pub pressed: Option<Tristate>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub invalid: Option<Invalid>,
    pub live: Option<Live>,
    pub popup: Option<Popup>,
    pub current: Option<Current>,
    pub sort: Option<Sort>,
    pub complete: Option<Complete>,
    pub vertical: Option<bool>,
    pub level: Option<usize>,
    /// Counted from 1, as in ARIA. A size of -1 is one nobody knows.
    pub position: Option<usize>,
    pub set_size: Option<usize>,
    /// Counted from 1.
    pub row: Option<usize>,
    pub column: Option<usize>,
    pub row_span: Option<usize>,
    pub column_span: Option<usize>,
    pub rows: Option<usize>,
    pub columns: Option<usize>,
    pub range: Option<Range>,
    /// The value in words.
    pub value: Option<String>,
    pub url: Option<String>,
    pub placeholder: Option<String>,
    pub role_description: Option<String>,
    pub shortcut: Option<String>,
    pub access_key: Option<String>,
    pub language: Option<String>,
    pub html_id: Option<String>,
}

/// An attribute of ARIA that is true, false or mixed.
fn tristate(doc: &BaseDocument, id: NodeId, name: &str) -> Option<Tristate> {
    match &*attr(doc, id, name)?.trim().to_ascii_lowercase() {
        "true" => Some(Tristate::True),
        "false" => Some(Tristate::False),
        "mixed" => Some(Tristate::Mixed),
        _ => None,
    }
}

/// One that is true or false, and undefined without a value.
fn flag(doc: &BaseDocument, id: NodeId, name: &str) -> Option<bool> {
    match tristate(doc, id, name)? {
        Tristate::True => Some(true),
        Tristate::False => Some(false),
        Tristate::Mixed => None,
    }
}

fn number<T: std::str::FromStr>(doc: &BaseDocument, id: NodeId, name: &str) -> Option<T> {
    attr(doc, id, name)?.trim().parse().ok()
}

fn count(doc: &BaseDocument, id: NodeId, name: &str) -> Option<usize> {
    number::<usize>(doc, id, name).filter(|n| *n > 0)
}

fn is_control(name: &str) -> bool {
    matches!(
        name,
        "button" | "fieldset" | "input" | "optgroup" | "option" | "select" | "textarea"
    )
}

/// Disabled as HTML has it: it cannot have the focus.
fn switched_off(doc: &BaseDocument, id: NodeId) -> bool {
    let name = tag(doc, id);
    if is_control(name) {
        if has_attr(doc, id, "disabled") {
            return true;
        }
        let mut inside = id;
        for a in ancestors(doc, id) {
            let around = match tag(doc, a) {
                // The first legend of a fieldset stays usable.
                "fieldset" => {
                    let legend = elements(doc, a).find(|c| tag(doc, *c) == "legend");
                    legend != Some(inside) || tag(doc, inside) != "legend"
                }
                "optgroup" | "select" => name == "option",
                _ => false,
            };
            if around && has_attr(doc, a, "disabled") {
                return true;
            }
            inside = a;
        }
    }
    false
}

/// Disabled itself or by what is around it.
fn disabled(doc: &BaseDocument, id: NodeId) -> bool {
    if switched_off(doc, id) {
        return true;
    }
    match flag(doc, id, "aria-disabled") {
        Some(on) => on,
        None => ancestors(doc, id).any(|a| is_true(doc, a, "aria-disabled")),
    }
}

pub fn editable(doc: &BaseDocument, id: NodeId) -> bool {
    std::iter::once(id)
        .chain(ancestors(doc, id))
        .find_map(|a| attr(doc, a, "contenteditable"))
        .is_some_and(|v| !v.eq_ignore_ascii_case("false"))
}

fn has_state(doc: &BaseDocument, id: NodeId, state: ElementState) -> bool {
    let el = doc.get_node(id).and_then(|n| n.element_data());
    el.is_some_and(|el| el.element_state.contains(state))
}

fn checked(doc: &BaseDocument, id: NodeId, role: Role) -> Option<Tristate> {
    if !matches!(
        role,
        Role::Checkbox
            | Role::Radio
            | Role::Switch
            | Role::MenuItemCheckbox
            | Role::MenuItemRadio
            | Role::Option
            | Role::TreeItem
    ) {
        return None;
    }
    let native =
        tag(doc, id) == "input" && matches!(attr(doc, id, "type"), Some("checkbox" | "radio"));
    if native {
        if has_state(doc, id, ElementState::INDETERMINATE) && role == Role::Checkbox {
            return Some(Tristate::Mixed);
        }
        let on = crate::dom::checked(doc, id).unwrap_or_else(|| has_attr(doc, id, "checked"));
        return Some(if on { Tristate::True } else { Tristate::False });
    }
    let asked = tristate(doc, id, "aria-checked");
    match role {
        Role::Option | Role::TreeItem => asked,
        // Only some of them can be half on.
        Role::Checkbox | Role::MenuItemCheckbox => Some(asked.unwrap_or(Tristate::False)),
        _ => Some(
            asked
                .filter(|a| *a == Tristate::True)
                .unwrap_or(Tristate::False),
        ),
    }
}

fn selected(doc: &BaseDocument, id: NodeId, role: Role, focus: Option<NodeId>) -> Option<bool> {
    if tag(doc, id) == "option" {
        // The tree asks the select once for all of them.
        return None;
    }
    if !matches!(
        role,
        Role::Option
            | Role::Tab
            | Role::GridCell
            | Role::Row
            | Role::ColumnHeader
            | Role::RowHeader
            | Role::TreeItem
    ) {
        return None;
    }
    let asked = flag(doc, id, "aria-selected");
    match role {
        // One that has the focus is chosen unless the page says no.
        Role::Option | Role::Tab | Role::TreeItem => {
            Some(asked.unwrap_or(focus == Some(id) && role != Role::TreeItem))
        }
        _ => asked,
    }
}

fn expanded(doc: &BaseDocument, id: NodeId, role: Role) -> Option<bool> {
    if let Some(details) = role::summary_of(doc, id) {
        return Some(has_attr(doc, details, "open"));
    }
    if let Some(open) = flag(doc, id, "aria-expanded") {
        return Some(open);
    }
    if tag(doc, id) == "select" && role == Role::ComboBox {
        return Some(false);
    }
    // A button that shows a popover.
    let target = attr(doc, id, "popovertarget").and_then(|t| doc.get_element_by_id(t))?;
    crate::toplayer::popover_kind(doc, target)?;
    Some(crate::toplayer::popover_open(doc, target))
}

fn range(doc: &BaseDocument, id: NodeId, role: Role) -> Option<Range> {
    if !role.is_range() && !(role == Role::Separator && has_attr(doc, id, "aria-valuenow")) {
        return None;
    }
    let name = tag(doc, id);
    let kind = attr(doc, id, "type").unwrap_or("");
    let aria = Range {
        now: number(doc, id, "aria-valuenow"),
        min: number(doc, id, "aria-valuemin"),
        max: number(doc, id, "aria-valuemax"),
        step: None,
    };
    let own = |now: Option<f64>, min: Option<f64>, max: Option<f64>| Range {
        now,
        min: number(doc, id, "min").or(min),
        max: number(doc, id, "max").or(max),
        step: number(doc, id, "step"),
    };
    let value = || crate::dom::value(doc, id).and_then(|v| v.trim().parse::<f64>().ok());
    Some(match (name, kind) {
        ("input", kind) if kind.eq_ignore_ascii_case("range") => {
            let mut r = own(None, Some(0.0), Some(100.0));
            let (min, max) = (r.min.unwrap_or(0.0), r.max.unwrap_or(100.0));
            let middle = min + (max - min).max(0.0) / 2.0;
            r.now = Some(value().unwrap_or(middle).clamp(min, max.max(min)));
            r.step = r.step.or(Some(1.0));
            r
        }
        ("input", "number") => own(value(), None, None),
        ("progress", _) => {
            let max = number(doc, id, "max").filter(|m| *m > 0.0).unwrap_or(1.0);
            Range {
                now: number::<f64>(doc, id, "value").map(|v| v.clamp(0.0, max)),
                min: Some(0.0),
                max: Some(max),
                step: None,
            }
        }
        ("meter", _) => {
            let mut r = own(None, Some(0.0), Some(1.0));
            let (min, max) = (r.min.unwrap_or(0.0), r.max.unwrap_or(1.0));
            let now = number::<f64>(doc, id, "value").unwrap_or(0.0);
            r.now = Some(now.clamp(min, max.max(min)));
            r.step = None;
            r
        }
        _ => {
            // The values ARIA gives the roles.
            let (min, max) = match role {
                Role::SpinButton => (None, None),
                _ => (Some(0.0), Some(100.0)),
            };
            let min = aria.min.or(min);
            let max = aria.max.or(max);
            let middle = min.zip(max).map(|(a, b)| a + (b - a).max(0.0) / 2.0);
            let now = match role {
                Role::Slider | Role::ScrollBar => aria.now.or(middle),
                _ => aria.now,
            };
            Range {
                now,
                min,
                max,
                step: None,
            }
        }
    })
}

fn live(doc: &BaseDocument, id: NodeId, role: Role) -> Option<Live> {
    match attr(doc, id, "aria-live")
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("polite") => return Some(Live::Polite),
        Some("assertive") => return Some(Live::Assertive),
        Some("off") => return None,
        _ => {}
    }
    match role {
        Role::Alert => Some(Live::Assertive),
        Role::Log | Role::Status => Some(Live::Polite),
        _ => None,
    }
}

fn value(doc: &BaseDocument, id: NodeId, role: Role) -> Option<String> {
    let text = |name| text_attr(doc, id, name).map(str::to_owned);
    if role.is_range() {
        if let Some(words) = text("aria-valuetext") {
            return Some(words);
        }
    }
    match tag(doc, id) {
        "select" => {
            let model = select::model(doc, id)?;
            let shown = model.options.into_iter().find(|o| o.selected)?;
            (role == Role::ComboBox).then_some(shown.label)
        }
        "input" | "textarea" if role.is_text_field() || role == Role::ComboBox => {
            crate::dom::value(doc, id)
        }
        "input" if matches!(role, Role::ColorWell | Role::InputTime) => crate::dom::value(doc, id),
        _ => None,
    }
}

pub fn of(doc: &BaseDocument, id: NodeId, role: Role, focus: Option<NodeId>) -> State {
    let name = tag(doc, id);
    let kind = attr(doc, id, "type").unwrap_or("");
    let text = |name| text_attr(doc, id, name).map(str::to_owned);
    let field = matches!(name, "input" | "textarea");
    let writes = role.is_text_field() || role == Role::ComboBox;
    let editable = writes && (field || editable(doc, id));
    let word = |name| attr(doc, id, name).map(|v| v.trim().to_ascii_lowercase());
    let positive = matches!(
        role,
        Role::Heading | Role::ListItem | Role::Row | Role::TreeItem
    );
    // How deep a list is in others.
    let nested = || {
        let list = |a: &NodeId| matches!(role::of(doc, *a), Role::List | Role::Directory);
        (role == Role::ListItem).then(|| ancestors(doc, id).filter(list).count().max(1))
    };
    let heading = || name.strip_prefix('h').and_then(|n| n.parse::<usize>().ok());
    let level = (positive || has_attr(doc, id, "aria-level"))
        .then(|| count(doc, id, "aria-level"))
        .flatten()
        .or_else(heading)
        .or_else(nested)
        .or((role == Role::Heading).then_some(2));
    let on_click = matches!(
        role,
        Role::Button
            | Role::Checkbox
            | Role::Disclosure
            | Role::Link
            | Role::MenuItem
            | Role::MenuItemCheckbox
            | Role::MenuItemRadio
            | Role::Option
            | Role::Radio
            | Role::Switch
            | Role::Tab
            | Role::TreeItem
            | Role::ColorWell
    ) || (role == Role::ComboBox && name == "select")
        || name == "label"
        || has_attr(doc, id, "onclick");
    State {
        focusable: crate::focusable(doc, id).is_some() && !switched_off(doc, id),
        disabled: disabled(doc, id),
        read_only: (field && has_attr(doc, id, "readonly")) || is_true(doc, id, "aria-readonly"),
        required: (matches!(name, "input" | "select" | "textarea")
            && has_attr(doc, id, "required"))
            || is_true(doc, id, "aria-required"),
        multiselectable: is_true(doc, id, "aria-multiselectable")
            || (name == "select" && has_attr(doc, id, "multiple")),
        multiline: name == "textarea"
            || is_true(doc, id, "aria-multiline")
            || (role == Role::TextBox && !field && editable && !has_attr(doc, id, "role")),
        secret: name == "input" && kind.eq_ignore_ascii_case("password"),
        editable,
        modal: is_true(doc, id, "aria-modal") || crate::toplayer::is_modal(doc, id),
        busy: is_true(doc, id, "aria-busy"),
        atomic: flag(doc, id, "aria-atomic").unwrap_or(matches!(role, Role::Alert | Role::Status)),
        clickable: on_click,
        visited: false,
        checked: checked(doc, id, role),
        pressed: (role == Role::Button)
            .then(|| tristate(doc, id, "aria-pressed"))
            .flatten(),
        selected: selected(doc, id, role, focus),
        expanded: expanded(doc, id, role),
        invalid: match word("aria-invalid").as_deref() {
            None | Some("" | "false" | "undefined") => None,
            Some("grammar") => Some(Invalid::Grammar),
            Some("spelling") => Some(Invalid::Spelling),
            Some(_) => Some(Invalid::True),
        },
        live: live(doc, id, role),
        popup: match word("aria-haspopup").as_deref() {
            Some("true" | "menu") => Some(Popup::Menu),
            Some("listbox") => Some(Popup::ListBox),
            Some("tree") => Some(Popup::Tree),
            Some("grid") => Some(Popup::Grid),
            Some("dialog") => Some(Popup::Dialog),
            Some(_) => None,
            None if role == Role::ComboBox => Some(Popup::ListBox),
            None => None,
        },
        current: match word("aria-current").as_deref() {
            None | Some("" | "false" | "undefined") => None,
            Some("page") => Some(Current::Page),
            Some("step") => Some(Current::Step),
            Some("location") => Some(Current::Location),
            Some("date") => Some(Current::Date),
            Some("time") => Some(Current::Time),
            Some(_) => Some(Current::True),
        },
        sort: match word("aria-sort").as_deref() {
            Some("ascending") => Some(Sort::Ascending),
            Some("descending") => Some(Sort::Descending),
            Some("other") => Some(Sort::Other),
            _ => None,
        },
        complete: match word("aria-autocomplete").as_deref() {
            Some("inline") => Some(Complete::Inline),
            Some("list") => Some(Complete::List),
            Some("both") => Some(Complete::Both),
            _ => (name == "input" && has_attr(doc, id, "list")).then_some(Complete::List),
        },
        vertical: match word("aria-orientation").as_deref() {
            Some("vertical") => Some(true),
            Some("horizontal") => Some(false),
            _ => match role {
                Role::ListBox | Role::Menu | Role::ScrollBar | Role::Tree => Some(true),
                Role::MenuBar | Role::Separator | Role::Slider | Role::TabList | Role::Toolbar => {
                    Some(false)
                }
                _ => None,
            },
        },
        level,
        position: count(doc, id, "aria-posinset"),
        set_size: count(doc, id, "aria-setsize"),
        row: count(doc, id, "aria-rowindex"),
        column: count(doc, id, "aria-colindex"),
        row_span: count(doc, id, "aria-rowspan"),
        column_span: count(doc, id, "aria-colspan"),
        rows: count(doc, id, "aria-rowcount"),
        columns: count(doc, id, "aria-colcount"),
        range: range(doc, id, role),
        value: value(doc, id, role),
        url: (role == Role::Link)
            .then(|| attr(doc, id, "href"))
            .flatten()
            .map(|href| {
                let joined = doc.base_url().join(href);
                joined.map_or_else(|_| href.to_owned(), |u| u.to_string())
            }),
        placeholder: writes
            .then(|| text("placeholder").or_else(|| text("aria-placeholder")))
            .flatten(),
        role_description: text("aria-roledescription"),
        shortcut: text("aria-keyshortcuts"),
        access_key: text("accesskey"),
        language: text("lang"),
        html_id: text("id"),
    }
}
