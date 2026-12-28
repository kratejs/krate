//! Krate patch: CSS counters and quotes in `content`. The values depend on
//! earlier elements, so count in tree order after styles, and only for
//! documents with a pseudo-element whose computed content needs it.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use blitz_traits::node_id::NodeId;
use style::counter_style::{CounterStyle, Symbol, SymbolsType};
use style::properties::ComputedValues;
use style::values::computed::{Content, Quotes};
use style::values::generics::counters::ContentItem;

use crate::layout::damage::ALL_DAMAGE;
use crate::{BaseDocument, Node, NodeTree, local_name};

fn counted(style: &ComputedValues) -> bool {
    let Content::Items(data) = &style.get_counters().content else {
        return false;
    };
    data.items[..data.alt_start].iter().any(|item| {
        !matches!(item, ContentItem::String(_) | ContentItem::Image(_))
    })
}

/// Inspect the computed values, including those from the user-agent sheet
/// (notably `q`), variables, and rules inserted by scripts.
pub(crate) fn note_pseudos(tree: &NodeTree, pseudos: &style::data::EagerPseudoStyles) {
    if !tree.has_counted_content.load(Ordering::Relaxed)
        && pseudos.as_array()[..2].iter().flatten().any(|style| counted(style))
    {
        tree.has_counted_content.store(true, Ordering::Relaxed);
    }
}

/// The resolved `content` of the `::before` (true) or `::after` of a node.
pub(crate) type CounterTexts = HashMap<(NodeId, bool), String>;

/// The counters in scope: for each name the instances from the outermost, with
/// the depth of the element that made each.
#[derive(Default)]
struct Scope {
    counters: HashMap<String, Vec<(usize, i32)>>,
    quote_depth: usize,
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

    /// A new name also covers following siblings. A reset shadowing a
    /// counter of an ancestor ends with the element that created it.
    fn leave(&mut self, depth: usize) {
        for instances in self.counters.values_mut() {
            while instances.last().is_some_and(|&(at, _)| {
                at > depth || (at == depth && instances.len() > 1)
            }) {
                instances.pop();
            }
        }
    }

    fn apply(&mut self, style: &ComputedValues, list_step: i32, depth: usize) {
        let counters = style.get_counters();
        let mut implicit = list_step != 0;
        for pair in counters.counter_reset.0.0.iter() {
            implicit &= &*pair.name.0 != "list-item";
            self.reset(&pair.name.0, pair.value, depth);
        }
        for pair in counters.counter_increment.0.0.iter() {
            implicit &= &*pair.name.0 != "list-item";
            let value = self.value(&pair.name.0, depth);
            // Chromium ignores a CSS increment that would overflow.
            *value = value.checked_add(pair.value).unwrap_or(*value);
        }
        if implicit {
            let value = self.value("list-item", depth);
            *value = value.saturating_add(list_step);
        }
        for pair in counters.counter_set.0.0.iter() {
            *self.value(&pair.name.0, depth) = pair.value;
        }
    }

    fn text(&mut self, node: &Node, style: &ComputedValues) -> Option<String> {
        let Content::Items(data) = &style.get_counters().content else {
            return None;
        };
        let items = &data.items[0..data.alt_start];
        if !counted(style) {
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
                ContentItem::OpenQuote | ContentItem::NoOpenQuote => {
                    if matches!(item, ContentItem::OpenQuote) {
                        quote(node, style, self.quote_depth, true, &mut text);
                    }
                    self.quote_depth += 1;
                }
                ContentItem::CloseQuote | ContentItem::NoCloseQuote => {
                    if self.quote_depth > 0 {
                        self.quote_depth -= 1;
                        if matches!(item, ContentItem::CloseQuote) {
                            quote(node, style, self.quote_depth, false, &mut text);
                        }
                    }
                }
                ContentItem::Image(_) => {}
            }
        }
        Some(text)
    }
}

/// Quote depth is shared across boxes, including those styled with
/// `quotes: none`. Only the selection of the pair depends on the style.
fn quote(node: &Node, style: &ComputedValues, depth: usize, opening: bool, out: &mut String) {
    match style.get_quotes() {
        Quotes::QuoteList(list) => {
            if let Some(pair) = list.0.get(depth).or_else(|| list.0.last()) {
                out.push_str(if opening { &pair.opening } else { &pair.closing });
            }
        }
        Quotes::Auto => {
            // For HTML q the marks are in the surrounding language. Other
            // generated quotes use the language of their own element.
            let parent = if node.data.is_element_with_tag_name(&local_name!("q")) {
                node.parent_node().and_then(|p| p.primary_styles())
            } else {
                None
            };
            let lang = parent.as_ref().map_or(&style.get_font()._x_lang, |s| &s.get_font()._x_lang);
            let pair = auto_quotes(&lang.0, depth > 0);
            out.push(if opening { pair.0 } else { pair.1 });
        }
    }
}

/// Common language pairs from Chromium. Unlisted languages use its
/// default double/single curly quotes.
fn auto_quotes(lang: &str, inner: bool) -> (char, char) {
    let lang = lang.to_ascii_lowercase();
    let pairs = match lang.as_str() {
        "fr-ch" => [('«', '»'), ('‹', '›')],
        "zh-hant" => [('「', '」'), ('『', '』')],
        _ => match lang.split('-').next().unwrap_or("") {
            "de" | "cs" | "hr" | "sl" | "sk" => [('„', '“'), ('‚', '‘')],
            "fr" => [('«', '»'); 2],
            "it" | "el" | "ca" => [('«', '»'), ('“', '”')],
            "ru" | "uk" => [('«', '»'), ('„', '“')],
            "nl" => [('‘', '’'); 2],
            "sv" | "fi" | "he" => [('”', '”'), ('’', '’')],
            "pl" | "ro" => [('„', '”'), ('«', '»')],
            "hu" => [('„', '”'), ('»', '«')],
            "bg" => [('„', '“'); 2],
            "ar" => [('”', '“'), ('’', '‘')],
            "fa" => [('«', '»'), ('‹', '›')],
            "no" => [('«', '»'), ('‘', '’')],
            "ja" => [('「', '」'), ('『', '』')],
            _ => [('“', '”'), ('‘', '’')],
        },
    };
    pairs[usize::from(inner)]
}

/// Anonymous symbols() styles are shared by marker text and counter().
fn format_symbols(value: i32, ty: SymbolsType, symbols: &[Symbol], out: &mut String) {
    let base = symbols.len();
    let symbol = |index: usize| -> &str {
        match &symbols[index] {
            Symbol::String(s) => s,
            Symbol::Ident(id) => &id.0,
        }
    };
    match ty {
        SymbolsType::Cyclic if base > 0 => {
            let index = (i64::from(value) - 1).rem_euclid(base as i64);
            out.push_str(symbol(index as usize));
        }
        SymbolsType::Fixed if value > 0 && value as usize <= base => {
            out.push_str(symbol(value as usize - 1));
        }
        SymbolsType::Symbolic if value > 0 && base > 0 => {
            let index = value as usize - 1;
            let count = index / base + 1;
            // Chromium falls back to decimal above 120 repetitions.
            if count > 120 {
                out.push_str(&value.to_string());
                return;
            }
            let s = symbol(index % base);
            for _ in 0..count {
                out.push_str(s);
            }
        }
        SymbolsType::Numeric | SymbolsType::Alphabetic
            if base >= 2 && (ty == SymbolsType::Numeric || value > 0) =>
        {
            if value < 0 {
                out.push('-');
            }
            let mut n = value.unsigned_abs() as usize;
            let mut digits = [0; 32];
            let mut length = 0;
            loop {
                if ty == SymbolsType::Alphabetic {
                    n -= 1;
                }
                digits[length] = n % base;
                length += 1;
                n /= base;
                if n == 0 {
                    break;
                }
            }
            for &index in digits[..length].iter().rev() {
                out.push_str(symbol(index));
            }
        }
        _ => out.push_str(&value.to_string()),
    }
}

/// The predefined counter styles; others count in decimal.
pub(crate) fn format(value: i32, kind: &CounterStyle, out: &mut String) {
    let name = match kind {
        CounterStyle::None => return,
        CounterStyle::Name(name) => &*name.0,
        CounterStyle::String(string) => return out.push_str(string),
        CounterStyle::Symbols { ty, symbols } => return format_symbols(value, *ty, &symbols.0, out),
    };
    fn alpha(value: i32, alphabet: &str, out: &mut String) {
        let base = alphabet.chars().count() as i32;
        let index = value - 1;
        if index >= base {
            alpha(index / base, alphabet, out);
        }
        out.push(alphabet.chars().nth((index % base) as usize).unwrap());
    }
    fn digits(value: i32, symbols: &[char; 10], out: &mut String) {
        if value < 0 {
            out.push('-');
        }
        for digit in value.unsigned_abs().to_string().bytes() {
            out.push(symbols[(digit - b'0') as usize]);
        }
    }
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
        "lower-alpha" | "lower-latin" if value > 0 => alpha(value, "abcdefghijklmnopqrstuvwxyz", out),
        "upper-alpha" | "upper-latin" if value > 0 => alpha(value, "ABCDEFGHIJKLMNOPQRSTUVWXYZ", out),
        "lower-greek" if value > 0 => alpha(value, "αβγδεζηθικλμνξοπρστυφχψω", out),
        "cjk-decimal" if value >= 0 => digits(value, &['〇','一','二','三','四','五','六','七','八','九'], out),
        "arabic-indic" => digits(value, &['٠','١','٢','٣','٤','٥','٦','٧','٨','٩'], out),
        "persian" => digits(value, &['۰','۱','۲','۳','۴','۵','۶','۷','۸','۹'], out),
        "devanagari" => digits(value, &['०','१','२','३','४','५','६','७','८','९'], out),
        "bengali" => digits(value, &['০','১','২','৩','৪','৫','৬','৭','৮','৯'], out),
        "thai" => digits(value, &['๐','๑','๒','๓','๔','๕','๖','๗','๘','๙'], out),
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
    /// Reconstruct boxes whose generated text changed.
    pub(crate) fn resolve_counters(&mut self) {
        if !self.nodes.has_counted_content.load(Ordering::Relaxed) {
            return;
        }
        let Some(root) = self.try_root_element().map(|n| n.id) else {
            return;
        };
        let mut texts = CounterTexts::new();
        self.count(root, 0, 1, &mut Scope::default(), &mut texts);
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

    fn count(
        &self,
        id: NodeId,
        depth: usize,
        mut step: i32,
        scope: &mut Scope,
        texts: &mut CounterTexts,
    ) {
        let node = &self.nodes[id];
        let Some(style) = node.primary_styles() else {
            return;
        };
        let display = style.get_box().display;
        if display.is_none() {
            return;
        }
        let list_item = display.is_list_item();
        // `ol`, `ul` and `menu` start a list's count, `ol start` where it says.
        if node.data.downcast_element().is_some_and(|el| {
            [local_name!("ol"), local_name!("ul"), local_name!("menu")].contains(&el.name.local)
        }) {
            let (start, direction) = crate::layout::list::list_start(node);
            step = direction;
            // Author operations on list-item replace the implicit reset.
            let counters = style.get_counters();
            let explicit = counters.counter_reset.0.0.iter().any(|p| &*p.name.0 == "list-item")
                || counters.counter_increment.0.0.iter().any(|p| &*p.name.0 == "list-item")
                || counters.counter_set.0.0.iter().any(|p| &*p.name.0 == "list-item");
            if !explicit {
                // Chromium counts reversed markers from the number of items,
                // but the generated list-item counter starts at zero without start.
                let first = start.unwrap_or(if step < 0 { 0 } else { 1 });
                scope.reset("list-item", first.saturating_sub(step), depth);
            }
        }
        scope.apply(&style, if list_item { step } else { 0 }, depth);
        let data = node.try_stylo_element_data().and_then(|s| s.get());
        let pseudo = |index: usize| {
            data.as_ref()
                .and_then(|d| d.styles.pseudos.as_array()[index].clone())
        };
        let (before, after) = (pseudo(1), pseudo(0));
        drop(data);
        if let Some(before) = before.filter(|s| !s.get_box().display.is_none()) {
            scope.apply(&before, 0, depth + 1);
            if let Some(text) = scope.text(node, &before) {
                texts.insert((id, true), text);
            }
            scope.leave(depth + 1);
        }
        for &child in node.flat_children() {
            if self.nodes[child].is_element() {
                self.count(child, depth + 1, step, scope, texts);
            }
        }
        if let Some(after) = after.filter(|s| !s.get_box().display.is_none()) {
            scope.apply(&after, 0, depth + 1);
            if let Some(text) = scope.text(node, &after) {
                texts.insert((id, false), text);
            }
        }
        scope.leave(depth);
    }
}
