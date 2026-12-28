//! Names and descriptions, by "Accessible Name and Description Computation 1.2"
//! and what HTML-AAM says for the elements of HTML.

use super::dom::*;
use super::role::{self, Role};
use super::text::Layouts;
use crate::select;
use blitz_dom::{BaseDocument, NodeId};

/// Where a name comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum From {
    #[default]
    Nothing,
    /// `aria-label`, or `aria-labelledby`.
    Author,
    /// An attribute or an element of HTML that names it.
    Html,
    Content,
    Title,
    Placeholder,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Named {
    pub name: String,
    pub from: From,
    pub description: String,
    /// The elements outside of it that name or describe it.
    pub labels: Vec<NodeId>,
    pub describers: Vec<NodeId>,
}

pub struct Namer<'a> {
    pub doc: &'a BaseDocument,
    pub layouts: &'a Layouts,
    /// The labels of a control.
    pub labels_of: &'a dyn Fn(NodeId) -> Vec<NodeId>,
}

/// How a text is asked for.
#[derive(Clone, Copy, PartialEq)]
struct Why {
    /// It is part of the name of something else.
    nested: bool,
    /// It was named by `aria-labelledby` or a label, or is inside of one that is.
    referenced: bool,
    /// The element that was named is hidden, so what is in it counts too.
    hidden: bool,
}

/// A name that goes on forever helps nobody.
const DEPTH: u8 = 60;

fn join(out: &mut String, part: &str, apart: bool) {
    if apart && !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
    out.push_str(part);
    if apart && !part.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

impl Namer<'_> {
    pub fn of(&self, id: NodeId, role: Role) -> Named {
        let mut named = Named::default();
        let top = Why {
            nested: false,
            referenced: false,
            hidden: false,
        };
        let by = by_ids(self.doc, id, "aria-labelledby");
        let (name, from) = self.find(id, role, top, &mut vec![id]);
        named.name = squeeze(&name);
        if !named.name.is_empty() {
            named.from = from;
        }
        if from == From::Author && !by.is_empty() {
            named.labels = by;
        } else if from == From::Html {
            named.labels = self.html_labels(id);
        }
        let by = by_ids(self.doc, id, "aria-describedby");
        named.description = self.join_all(&by, &mut vec![id]);
        if !named.description.is_empty() {
            named.describers = by;
        } else if let Some(text) = text_attr(self.doc, id, "aria-description") {
            named.description = squeeze(text);
        } else if role.is_table() && from != From::Html {
            if let Some(caption) = self.child_with(id, "caption") {
                named.description = self.join_all(&[caption], &mut vec![id]);
                named.describers = vec![caption];
            }
        }
        if named.description.is_empty() && !matches!(from, From::Title | From::Placeholder) {
            let title = text_attr(self.doc, id, "title").map(squeeze);
            named.description = title.filter(|t| *t != named.name).unwrap_or_default();
        }
        named
    }

    fn child_with(&self, id: NodeId, name: &str) -> Option<NodeId> {
        elements(self.doc, id).find(|c| tag(self.doc, *c) == name)
    }

    /// The elements of HTML that name an element.
    fn html_labels(&self, id: NodeId) -> Vec<NodeId> {
        match tag(self.doc, id) {
            "input" | "select" | "textarea" | "button" | "meter" | "progress" | "output" => {
                (self.labels_of)(id)
            }
            "fieldset" => self.child_with(id, "legend").into_iter().collect(),
            "table" => self.child_with(id, "caption").into_iter().collect(),
            "figure" => self.child_with(id, "figcaption").into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn join_all(&self, ids: &[NodeId], seen: &mut Vec<NodeId>) -> String {
        let mut out = String::new();
        for id in ids {
            let why = Why {
                nested: true,
                referenced: true,
                hidden: !shown(self.doc, *id),
            };
            let text = self.text(*id, why, seen);
            join(&mut out, &text, true);
        }
        squeeze(&out)
    }

    fn find(&self, id: NodeId, role: Role, why: Why, seen: &mut Vec<NodeId>) -> (String, From) {
        let doc = self.doc;
        let own = !role.takes_no_name() || why.nested;
        if own && !why.referenced {
            let by = by_ids(doc, id, "aria-labelledby");
            let name = self.join_all(&by, seen);
            if !name.is_empty() {
                return (name, From::Author);
            }
        }
        if why.nested {
            // A control inside of a label tells its value.
            if let Some(value) = self.value_in_label(id, role) {
                return (value, From::Content);
            }
        }
        if own {
            if let Some(label) = text_attr(doc, id, "aria-label") {
                return (label.to_owned(), From::Author);
            }
            if let Some(name) = self.html_name(id, why, seen) {
                return (name, From::Html);
            }
        }
        // The cells of a row are read one by one, but for the row of a tree.
        let row = role == Role::Row
            && !ancestors(doc, id).any(|a| attr(doc, a, "role") == Some("treegrid"));
        if (role.named_by_content() && !row) || why.nested {
            let name = self.content(id, why, seen);
            if !name.trim().is_empty() {
                return (name, From::Content);
            }
        }
        if own {
            if let Some(title) = text_attr(doc, id, "title") {
                return (title.to_owned(), From::Title);
            }
            if role.is_text_field() || role == Role::ComboBox {
                let hint = text_attr(doc, id, "placeholder");
                if let Some(hint) = hint.or_else(|| text_attr(doc, id, "aria-placeholder")) {
                    return (hint.to_owned(), From::Placeholder);
                }
            }
        }
        (String::new(), From::Nothing)
    }

    fn value_in_label(&self, id: NodeId, role: Role) -> Option<String> {
        let doc = self.doc;
        if role.is_text_field() {
            let value = crate::dom::value(doc, id);
            return Some(value.unwrap_or_else(|| self.content_plain(id)));
        }
        match role {
            Role::ComboBox | Role::ListBox if tag(doc, id) == "select" => {
                let model = select::model(doc, id)?;
                let chosen = model.options.into_iter().filter(|o| o.selected);
                let labels: Vec<_> = chosen.map(|o| o.label).collect();
                Some(labels.join(" "))
            }
            Role::ComboBox if tag(doc, id) == "input" => crate::dom::value(doc, id),
            _ if role.is_range() => {
                let text = text_attr(doc, id, "aria-valuetext");
                let text = text.or_else(|| text_attr(doc, id, "aria-valuenow"));
                text.map(str::to_owned)
                    .or_else(|| crate::dom::value(doc, id))
            }
            _ => None,
        }
    }

    fn html_name(&self, id: NodeId, why: Why, seen: &mut Vec<NodeId>) -> Option<String> {
        let doc = self.doc;
        let alt = || {
            attr(doc, id, "alt")
                .map(str::to_owned)
                .filter(|a| !a.trim().is_empty())
        };
        let kind = tag(doc, id);
        match kind {
            "img" | "area" => return alt(),
            "optgroup" => return text_attr(doc, id, "label").map(str::to_owned),
            // The options of a closed list have no layout.
            "option" => {
                let label = text_attr(doc, id, "label").map(str::to_owned);
                return label.or_else(|| Some(self.content_plain(id)));
            }
            "svg" => {
                let title = self.child_with(id, "title")?;
                return Some(self.content_plain(title));
            }
            _ => {}
        }
        // What names it is around it here, and would be told twice.
        if !(why.nested && matches!(kind, "fieldset" | "figure" | "table")) {
            let mut labels = self.html_labels(id);
            // Only when all of them are hidden do those count.
            if labels.iter().any(|l| shown(doc, *l)) {
                labels.retain(|l| shown(doc, *l));
            }
            let name = self.join_all(&labels, seen);
            if !name.is_empty() {
                return Some(name);
            }
        }
        if kind != "input" {
            return None;
        }
        let value = || text_attr(doc, id, "value").map(str::to_owned);
        match &*attr(doc, id, "type").unwrap_or("").to_ascii_lowercase() {
            "button" => value(),
            "submit" => Some(value().unwrap_or_else(|| "Submit".into())),
            "reset" => Some(value().unwrap_or_else(|| "Reset".into())),
            "image" => alt().or_else(value).or_else(|| {
                let title = text_attr(doc, id, "title").map(str::to_owned);
                Some(title.unwrap_or_else(|| "Submit".into()))
            }),
            "file" => Some("Choose File".into()),
            _ => None,
        }
    }

    /// The text of a node inside of something that is named.
    fn text(&self, id: NodeId, why: Why, seen: &mut Vec<NodeId>) -> String {
        let doc = self.doc;
        let Some(node) = doc.get_node(id) else {
            return String::new();
        };
        if let Some(text) = node.text_data() {
            // What is hidden has no layout to ask.
            return match self.layouts.text(doc, id) {
                Some(text) => text,
                None if why.hidden => text.content.clone(),
                None => String::new(),
            };
        }
        if !node.is_element() && !node.is_anonymous() {
            return String::new();
        }
        // An element may name itself, once, together with others.
        let itself = why.referenced && seen == &[id];
        if (seen.contains(&id) && !itself) || seen.len() > usize::from(DEPTH) {
            return String::new();
        }
        if matches!(tag(doc, id), "script" | "style" | "template" | "noscript") {
            return String::new();
        }
        if !why.hidden && (!rendered(doc, id) || is_true(doc, id, "aria-hidden")) {
            return String::new();
        }
        if tag(doc, id) == "br" {
            return " ".into();
        }
        seen.push(id);
        let role = role::of(doc, id);
        let (text, _) = self.find(id, role, why, seen);
        seen.pop();
        text
    }

    fn content(&self, id: NodeId, why: Why, seen: &mut Vec<NodeId>) -> String {
        let doc = self.doc;
        // What names something does not follow the references in it.
        let inner = Why {
            nested: true,
            ..why
        };
        if tag(doc, id) == "select" {
            return self
                .value_in_label(id, role::of(doc, id))
                .unwrap_or_default();
        }
        let mut out = String::new();
        let branch = role::of(doc, id) == Role::TreeItem;
        for child in content(doc, id) {
            // What is under an item of a tree does not name it.
            if branch && attr(doc, child, "role") == Some("group") {
                continue;
            }
            let element = is_element(doc, child);
            // Hidden by its style alone, unlike what is not rendered at all.
            if !element && !why.hidden && !visible(doc, id) {
                continue;
            }
            let text = self.text(child, inner, seen);
            join(&mut out, &text, element && is_block(doc, child));
        }
        out
    }

    /// The text of an element, shown or not.
    fn content_plain(&self, id: NodeId) -> String {
        let text = self.doc.get_node(id).map(|n| n.text_content());
        squeeze(&text.unwrap_or_default())
    }

    /// All of the text in an element.
    pub fn whole(&self, id: NodeId) -> String {
        let why = Why {
            nested: true,
            referenced: true,
            hidden: false,
        };
        squeeze(&self.content(id, why, &mut vec![id]))
    }
}
