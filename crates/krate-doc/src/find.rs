//! Find in page: the matches of a text in what the page shows, one of them
//! highlighted as the selection and scrolled into view.

use crate::Doc;
use blitz_dom::NodeId;
use style::computed_values::visibility::T as Visibility;

/// A search that is running.
#[derive(Default)]
pub(crate) struct FindState {
    text: String,
    match_case: bool,
    /// The highlighted match, counted from 1; 0 for none.
    active: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    /// Towards the start of the page.
    pub backward: bool,
    pub match_case: bool,
    /// Stop at the last match instead of starting over at the first.
    pub no_wrap: bool,
    /// Move on from the highlighted match of the search for the same text.
    pub continue_search: bool,
}

/// How a search went: the number of matches and which one is highlighted,
/// counted from 1 (0 without matches).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub matches: u32,
    pub active: u32,
}

/// The byte ranges of `needle` in `hay`, one after the other (matches do
/// not overlap). Without `match_case` letters are compared in lower case,
/// character by character, so the ranges are of `hay` as it is.
pub fn occurrences(hay: &str, needle: &str, match_case: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    if match_case {
        let mut from = 0;
        while let Some(at) = hay[from..].find(needle) {
            out.push((from + at, from + at + needle.len()));
            from += at + needle.len();
        }
        return out;
    }
    let want: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let mut start = 0;
    while start < hay.len() {
        let mut have = hay[start..]
            .char_indices()
            .flat_map(|(i, c)| c.to_lowercase().map(move |l| (start + i + c.len_utf8(), l)));
        let mut end = None;
        let mut matched = 0;
        for w in &want {
            match have.next() {
                Some((after, l)) if l == *w => {
                    matched += 1;
                    end = Some(after);
                }
                _ => break,
            }
        }
        match end {
            Some(end) if matched == want.len() => {
                out.push((start, end));
                start = end;
            }
            _ => {
                start += hay[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    out
}

impl Doc {
    /// Every match of a text in the laid out text of the page, in layout
    /// order: the inline root it is in and the byte range in that root's
    /// text. Text that is not rendered (it is not in the layout tree) or
    /// not visible is not searched.
    fn matches(&self, text: &str, match_case: bool) -> Vec<(NodeId, usize, usize)> {
        let mut out = Vec::new();
        let Some(root) = self.doc.try_root_element() else {
            return out;
        };
        let mut stack = vec![root.id];
        while let Some(id) = stack.pop() {
            let Some(node) = self.doc.get_node(id) else {
                continue;
            };
            let hidden = node
                .primary_styles()
                .is_some_and(|s| s.get_inherited_box().visibility != Visibility::Visible);
            if !hidden {
                if let Some(layout) = node
                    .element_data()
                    .filter(|el| el.text_input_data().is_none())
                    .and_then(|el| el.inline_layout_data.as_ref())
                {
                    for (start, end) in occurrences(&layout.text, text, match_case) {
                        out.push((id, start, end));
                    }
                }
            }
            if let Some(children) = node.layout_children.borrow().as_ref() {
                // Pushed in reverse so that they are visited in order.
                stack.extend(children.iter().rev().copied());
            }
        }
        out
    }

    /// Searches the page for a text, highlights a match and scrolls it into
    /// view. A new search highlights the first match (the last one when
    /// searching backward); one that continues moves to the next.
    pub fn find(&mut self, text: &str, options: FindOptions) -> Found {
        self.resolve();
        let matches = self.matches(text, options.match_case);
        let total = matches.len();
        let continuing = options.continue_search
            && self.find.active > 0
            && self.find.text == text
            && self.find.match_case == options.match_case;
        let active = match (total, continuing) {
            (0, _) => 0,
            (_, false) if options.backward => total,
            (_, false) => 1,
            (_, true) => {
                let at = self.find.active.min(total);
                match (options.backward, options.no_wrap) {
                    (false, false) => at % total + 1,
                    (false, true) => (at + 1).min(total),
                    (true, false) => (at + total - 2) % total + 1,
                    (true, true) => at.saturating_sub(1).max(1),
                }
            }
        };
        self.find = FindState {
            text: text.to_string(),
            match_case: options.match_case,
            active,
        };
        match active.checked_sub(1).and_then(|i| matches.get(i)) {
            Some(&(node, start, end)) => {
                self.doc.set_text_selection(node, start, node, end);
                self.show_match(true);
                // The box the text is in: an anonymous block has none of
                // its own to scroll to.
                let shown = self
                    .doc
                    .nearest_non_anonymous_ancestor(node)
                    .unwrap_or(node);
                self.scroll_into_view(shown);
            }
            None => {
                self.doc.clear_text_selection();
                self.show_match(false);
            }
        }
        self.request_redraw();
        Found {
            matches: total as u32,
            active: active as u32,
        }
    }

    /// The match is painted in the place of the selection, or that again.
    fn show_match(&mut self, on: bool) {
        crate::editing::sel::step_aside(&mut self.doc, on);
    }

    /// Ends the search: nothing is highlighted any more.
    pub fn stop_find(&mut self) {
        if self.find.active > 0 {
            self.doc.clear_text_selection();
            self.show_match(false);
            self.request_redraw();
        }
        self.find = FindState::default();
    }
}

#[cfg(test)]
mod tests {
    use super::occurrences;

    #[test]
    fn counts_without_overlap() {
        assert_eq!(
            occurrences("foo bar Foo baz foo", "foo", false),
            [(0, 3), (8, 11), (16, 19)]
        );
        assert_eq!(
            occurrences("foo bar Foo baz foo", "foo", true),
            [(0, 3), (16, 19)]
        );
        assert_eq!(occurrences("aaaa", "aa", false), [(0, 2), (2, 4)]);
        assert!(occurrences("abc", "", false).is_empty());
        // The ranges are bytes of the text as it is, whatever case folding
        // does to lengths.
        assert_eq!(
            occurrences("x \u{c9}t\u{e9} y", "\u{e9}T\u{c9}", false),
            [(2, 7)]
        );
    }
}
