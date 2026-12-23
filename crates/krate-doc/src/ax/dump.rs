//! The tree as JSON, for comparisons with that of a browser: without what is only
//! there to hold other things, and with the names the DevTools protocol of Chromium
//! gives roles and properties.

use super::{Id, Node, Role, Tree, Tristate};
use crate::json_str;

fn text(out: &mut String, key: &str, value: &str) {
    if !value.is_empty() {
        out.push_str(&format!(",\"{key}\":"));
        json_str(value, out);
    }
}

fn properties(node: &Node, focused: bool, out: &mut String) {
    let s = &node.state;
    let flags = [
        ("focusable", s.focusable),
        ("focused", focused),
        ("disabled", s.disabled),
        ("readonly", s.read_only),
        ("required", s.required),
        ("multiselectable", s.multiselectable),
        ("multiline", s.multiline),
        ("modal", s.modal),
        ("busy", s.busy),
        ("atomic", s.atomic && s.live.is_some()),
    ];
    for (name, _) in flags.iter().filter(|(_, on)| *on) {
        text(out, name, "true");
    }
    for (name, value) in [("checked", s.checked), ("pressed", s.pressed)] {
        if let Some(value) = value {
            let word = match value {
                Tristate::False => "false",
                Tristate::True => "true",
                Tristate::Mixed => "mixed",
            };
            text(out, name, word);
        }
    }
    for (name, value) in [("selected", s.selected), ("expanded", s.expanded)] {
        if let Some(on) = value {
            text(out, name, if on { "true" } else { "false" });
        }
    }
    let counts = [
        ("level", s.level),
        ("posinset", s.position),
        ("setsize", s.set_size),
        ("row", s.row),
        ("column", s.column),
    ];
    for (name, value) in counts {
        if let Some(value) = value {
            text(out, name, &value.to_string());
        }
    }
    if let Some(range) = s.range {
        let ends = [
            ("valuenow", range.now),
            ("valuemin", range.min),
            ("valuemax", range.max),
        ];
        for (name, value) in ends {
            if let Some(value) = value {
                text(out, name, &value.to_string());
            }
        }
    }
    text(out, "value", s.value.as_deref().unwrap_or_default());
    text(out, "url", s.url.as_deref().unwrap_or_default());
    let word = |v: Option<String>| v.unwrap_or_default().to_lowercase();
    text(out, "live", &word(s.live.map(|v| format!("{v:?}"))));
    text(out, "invalid", &word(s.invalid.map(|v| format!("{v:?}"))));
    text(out, "haspopup", &word(s.popup.map(|v| format!("{v:?}"))));
    text(
        out,
        "roledescription",
        s.role_description.as_deref().unwrap_or_default(),
    );
}

impl Tree {
    /// All of the tree.
    pub fn json(&self) -> String {
        let mut out = String::new();
        self.write(self.root(), &mut out);
        out
    }

    fn write(&self, id: Id, out: &mut String) {
        let Some(node) = self.get(id) else { return };
        out.push_str("{\"role\":");
        json_str(node.role.name(), out);
        text(out, "name", &node.name);
        text(out, "description", &node.description);
        properties(node, self.focus() == id, out);
        let [x, y, w, h] = self.on_page(id);
        if w > 0.0 || h > 0.0 {
            out.push_str(&format!(",\"box\":[{x},{y},{w},{h}]"));
        }
        let mut children = Vec::new();
        self.told_children(id, &mut children);
        if !children.is_empty() {
            out.push_str(",\"children\":[");
            for (i, child) in children.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                self.write(child, out);
            }
            out.push(']');
        }
        out.push('}');
    }

    /// The children, with those of what is ignored in its place.
    fn told_children(&self, id: Id, out: &mut Vec<Id>) {
        for child in self.get(id).into_iter().flat_map(|n| &n.children) {
            match self.get(*child) {
                Some(node) if node.ignored() => self.told_children(*child, out),
                Some(node) if node.role == Role::LineBreak => {}
                Some(_) => out.push(*child),
                None => {}
            }
        }
    }

    /// Where something is on the page: x, y, width and height.
    pub fn on_page(&self, id: Id) -> [f64; 4] {
        let Some(place) = self.get(id).map(|n| n.place) else {
            return [0.0; 4];
        };
        let (mut x, mut y) = (place.x, place.y);
        let mut at = self.parent(id);
        while let Some(up) = at {
            // The root scrolls with the page.
            if let Some(node) = self.get(up).filter(|_| up != self.root()) {
                let [sx, sy, ..] = node.place.scroll.unwrap_or_default();
                x += node.place.x - sx;
                y += node.place.y - sy;
            }
            at = self.parent(up);
        }
        [x, y, place.width, place.height]
    }
}
