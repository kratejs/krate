//! Krate patch: CSS counters in `content`. The values depend on everything
//! before an element, so they are counted over the whole tree after styles,
//! only for documents whose sheets name `counter()`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use blitz_traits::node_id::NodeId;
use style::counter_style::CounterStyle;
use style::properties::ComputedValues;
use style::values::computed::Content;
use style::values::generics::counters::ContentItem;

use crate::layout::damage::ALL_DAMAGE;
use crate::{BaseDocument, local_name};

static COUNTERS_NAMED: AtomicBool = AtomicBool::new(false);

/// Looks for counters in the text of a style sheet.
pub(crate) fn note_css(css: &str) {
    if css.contains("counter(") || css.contains("counters(") {
        COUNTERS_NAMED.store(true, Ordering::Relaxed);
    }
}

/// The resolved `content` of the `::before` (true) or `::after` of a node.
pub(crate) type CounterTexts = HashMap<(NodeId, bool), String>;

/// The counters in scope: for each name the instances from the outermost, with
/// the depth of the element that made each.
#[derive(Default)]
struct Scope {
    counters: HashMap<String, Vec<(usize, i32)>>,
}

impl Scope {
    fn reset(&mut self, name: &str, value: i32, depth: usize) {
        let instances = self.counters.entry(name.to_string()).or_default();
        // A sibling's instance of the same name is replaced, not nested.
        if instances.last().is_some_and(|&(at, _)| at == depth) {
            instances.pop();
        }
        instances.push((depth, value));
    }

    fn value(&mut self, name: &str, depth: usize) -> &mut i32 {
        let instances = self.counters.entry(name.to_string()).or_default();
        if instances.is_empty() {
            instances.push((depth, 0));
        }
        &mut instances.last_mut().unwrap().1
    }

    /// Ends the instances that the children of an element at `depth` made.
    fn leave(&mut self, depth: usize) {
        for instances in self.counters.values_mut() {
            while instances.last().is_some_and(|&(at, _)| at > depth) {
                instances.pop();
            }
        }
    }

    fn apply(&mut self, style: &ComputedValues, list_item: bool, depth: usize) {
        let counters = style.get_counters();
        for pair in counters.counter_reset.0.0.iter() {
            self.reset(&pair.name.0, pair.value, depth);
        }
        let mut incremented_items = false;
        for pair in counters.counter_increment.0.0.iter() {
            incremented_items |= &*pair.name.0 == "list-item";
            *self.value(&pair.name.0, depth) += pair.value;
        }
        if list_item && !incremented_items {
            *self.value("list-item", depth) += 1;
        }
        for pair in counters.counter_set.0.0.iter() {
            *self.value(&pair.name.0, depth) = pair.value;
        }
    }

    fn text(&self, style: &ComputedValues) -> Option<String> {
        let Content::Items(data) = &style.get_counters().content else {
            return None;
        };
        let items = &data.items[0..data.alt_start];
        if !items
            .iter()
            .any(|i| matches!(i, ContentItem::Counter(..) | ContentItem::Counters(..)))
        {
            return None;
        }
        let mut text = String::new();
        for item in items {
            match item {
                ContentItem::String(string) => text.push_str(string),
                ContentItem::Counter(name, kind) => {
                    let value = self
                        .counters
                        .get(&*name.0)
                        .and_then(|i| i.last())
                        .map_or(0, |&(_, v)| v);
                    format(value, kind, &mut text);
                }
                ContentItem::Counters(name, separator, kind) => {
                    let instances = self.counters.get(&*name.0).map_or(&[][..], |i| &i[..]);
                    if instances.is_empty() {
                        format(0, kind, &mut text);
                    }
                    for (n, &(_, value)) in instances.iter().enumerate() {
                        if n > 0 {
                            text.push_str(separator);
                        }
                        format(value, kind, &mut text);
                    }
                }
                _ => {}
            }
        }
        Some(text)
    }
}

/// The predefined counter styles; others count in decimal.
fn format(value: i32, kind: &CounterStyle, out: &mut String) {
    let name = match kind {
        CounterStyle::None => return,
        CounterStyle::Name(name) => &*name.0,
        CounterStyle::String(string) => return out.push_str(string),
        CounterStyle::Symbols { .. } => "decimal",
    };
    let alpha = |first: u8, mut n: i32| {
        let mut letters = Vec::new();
        while n > 0 {
            n -= 1;
            letters.push((first + (n % 26) as u8) as char);
            n /= 26;
        }
        letters.iter().rev().collect::<String>()
    };
    let roman = |mut n: i32| {
        const PARTS: [(i32, &str); 13] = [
            (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"),
            (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
        ];
        let mut text = String::new();
        for (size, part) in PARTS {
            while n >= size {
                text.push_str(part);
                n -= size;
            }
        }
        text
    };
    match name {
        "disc" => out.push('\u{2022}'),
        "circle" => out.push('\u{25e6}'),
        "square" => out.push('\u{25aa}'),
        "lower-alpha" | "lower-latin" if value > 0 => out.push_str(&alpha(b'a', value)),
        "upper-alpha" | "upper-latin" if value > 0 => out.push_str(&alpha(b'A', value)),
        "lower-roman" if (1..4000).contains(&value) => out.push_str(&roman(value)),
        "upper-roman" if (1..4000).contains(&value) => {
            out.push_str(&roman(value).to_ascii_uppercase())
        }
        "decimal-leading-zero" if (0..10).contains(&value) => {
            out.push('0');
            out.push_str(&value.to_string());
        }
        _ => out.push_str(&value.to_string()),
    }
}

impl BaseDocument {
    /// Counts, and marks what shows another number than before for
    /// construction.
    pub(crate) fn resolve_counters(&mut self) {
        if !COUNTERS_NAMED.load(Ordering::Relaxed) {
            return;
        }
        let Some(root) = self.try_root_element().map(|n| n.id) else {
            return;
        };
        let mut texts = CounterTexts::new();
        self.count(root, 0, &mut Scope::default(), &mut texts);
        let changed: Vec<NodeId> = texts
            .iter()
            .filter(|(key, text)| self.counter_texts.get(key) != Some(text))
            .map(|(key, _)| key.0)
            .collect();
        self.counter_texts = texts;
        for id in changed {
            let mut at = Some(id);
            if let Some(node) = self.nodes.get_mut(id) {
                node.insert_damage(ALL_DAMAGE);
            }
            while let Some(node) = at.and_then(|id| self.nodes.get(id)) {
                node.set_dirty_descendants();
                at = node.parent;
            }
        }
    }

    fn count(&self, id: NodeId, depth: usize, scope: &mut Scope, texts: &mut CounterTexts) {
        let node = &self.nodes[id];
        let Some(style) = node.primary_styles() else {
            return;
        };
        let display = style.get_box().display;
        if display.is_none() {
            return;
        }
        let list_item = display.is_list_item();
        scope.apply(&style, list_item, depth);
        // `ol`, `ul` and `menu` start a list's count, `ol start` where it says.
        if node.data.downcast_element().is_some_and(|el| {
            [local_name!("ol"), local_name!("ul"), local_name!("menu")].contains(&el.name.local)
        }) {
            let resets = style.get_counters().counter_reset.0.0.iter();
            if !resets.into_iter().any(|pair| &*pair.name.0 == "list-item") {
                scope.reset("list-item", 0, depth);
            }
            if let Some(start) = node.attr(local_name!("start")).and_then(|s| s.parse::<i32>().ok())
            {
                *scope.value("list-item", depth) = start - 1;
            }
        }
        let data = node.try_stylo_element_data().and_then(|s| s.get());
        let pseudo = |index: usize| {
            data.as_ref()
                .and_then(|d| d.styles.pseudos.as_array()[index].clone())
        };
        let (before, after) = (pseudo(1), pseudo(0));
        drop(data);
        if let Some(before) = before {
            scope.apply(&before, false, depth + 1);
            if let Some(text) = scope.text(&before) {
                texts.insert((id, true), text);
            }
        }
        for &child in node.flat_children() {
            if self.nodes[child].is_element() {
                self.count(child, depth + 1, scope, texts);
            }
        }
        if let Some(after) = after {
            scope.apply(&after, false, depth + 1);
            if let Some(text) = scope.text(&after) {
                texts.insert((id, false), text);
            }
        }
        scope.leave(depth);
    }
}
