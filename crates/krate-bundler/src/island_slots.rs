//! The markup of a static page inside a package's component.
//!
//! A layout that wraps `{children}` in a provider of an npm package makes
//! the provider an island and the page its content. The page is Krate code:
//! the island gets it as an element among its props, and the browser places
//! that element's nodes where the provider renders its children (`Slot` in
//! `js/island-preact.js`). The build does the same. The renderer writes the
//! markup of each element after the island's placeholder
//! ([`krate_renderer::html::HtmlOptions::island_slots`]), the island renders
//! with a reference in its place, and [`fill`] puts the markup there between
//! `<!--krate-slot:ID-->` and `<!--/krate-slot:ID-->`, as an island of a
//! server component has it. The browser hydrates both in place.

use std::collections::BTreeMap;

const ISLAND: &str = "<!--krate:island:";

/// The placeholder of the island use `key`.
pub(crate) fn placeholder(key: &str) -> String {
    format!("{ISLAND}{key}-->")
}

/// The slot markup at the start of `s` (as the renderer writes it): its id,
/// the markup and what follows it.
fn next_slot(s: &str) -> Option<(&str, &str, &str)> {
    let (n, rest) = s
        .strip_prefix(krate_renderer::html::SLOT_OPEN)?
        .split_once(':')?;
    let (id, rest) = rest.split_once("-->")?;
    let (markup, rest) = rest.split_once(&krate_renderer::html::slot_close(n))?;
    Some((id, markup, rest))
}

/// Takes the island `key` out of `body` with the slot markup after it: what
/// is before and after it, and the markup by slot id.
fn split<'b>(body: &'b str, key: &str) -> Option<(&'b str, Vec<(&'b str, &'b str)>, &'b str)> {
    let (before, mut rest) = body.split_once(&placeholder(key))?;
    let mut slots = Vec::new();
    while let Some((id, markup, after)) = next_slot(rest) {
        slots.push((id, markup));
        rest = after;
    }
    Some((before, slots, rest))
}

/// Replaces the placeholder of the island use `key` in `body`: `host` makes
/// the host element of its content. `html` is its server render, whose
/// slot references get their markup; without one the content is `waiting`
/// and the browser renders the slots.
pub(crate) fn fill(
    body: &mut String,
    key: &str,
    html: Option<String>,
    waiting: impl FnOnce() -> String,
    host: impl FnOnce(&str) -> String,
) {
    let Some((before, slots, after)) = split(body, key) else {
        return;
    };
    let content = match html {
        None => waiting(),
        Some(mut html) => {
            for (id, markup) in slots {
                // Rendered twice, it is one set of nodes and its copies.
                html = html.replace(
                    &format!("<krate-slot data-id=\"{id}\"></krate-slot>"),
                    &format!("<!--krate-slot:{id}-->{markup}<!--/krate-slot:{id}-->"),
                );
            }
            html
        }
    };
    *body = format!("{before}{}{after}", host(&content));
}

/// The island uses inside the slot markup of others: the key of the
/// innermost island around each, and the id of the slot.
pub(crate) fn nesting(body: &str) -> BTreeMap<String, (String, String)> {
    fn scan(s: &str, outer: Option<(&str, &str)>, out: &mut BTreeMap<String, (String, String)>) {
        let mut rest = s;
        while let Some((_, after)) = rest.split_once(ISLAND) {
            let Some((key, after)) = after.split_once("-->") else {
                return;
            };
            if let Some((k, id)) = outer {
                out.insert(key.to_owned(), (k.to_owned(), id.to_owned()));
            }
            rest = after;
            while let Some((id, markup, after)) = next_slot(rest) {
                scan(markup, Some((key, id)), out);
                rest = after;
            }
        }
    }
    let mut out = BTreeMap::new();
    if body.contains(krate_renderer::html::SLOT_OPEN) {
        scan(body, None, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "<a/><!--krate:island:p-0--><!--krate:slot:0:$children--><h1>Hi</h1><!--krate:island:p-1--><!--krate:slot:1:$children--><b>in</b><!--/krate:slot:1--><!--/krate:slot:0--><!--krate:slot:2:$side--><i/><!--/krate:slot:2--><!--krate:island:p-2-->";

    #[test]
    fn nested_islands_know_their_slot() {
        let of = nesting(BODY);
        assert_eq!(of.len(), 1);
        assert_eq!(of["p-1"], ("p-0".to_owned(), "$children".to_owned()));
    }

    #[test]
    fn slots_go_where_the_island_renders_them() {
        let mut body = BODY.to_owned();
        let html = "<div><krate-slot data-id=\"$children\"></krate-slot></div>".to_owned();
        let none = String::new;
        fill(&mut body, "p-0", Some(html), none, |c| {
            format!("<x>{c}</x>")
        });
        fill(
            &mut body,
            "p-1",
            None,
            || "wait".into(),
            |c| format!("<y>{c}</y>"),
        );
        fill(&mut body, "p-2", None, none, |c| format!("<z>{c}</z>"));
        assert_eq!(
            body,
            "<a/><x><div><!--krate-slot:$children--><h1>Hi</h1><y>wait</y><!--/krate-slot:$children--></div></x><z></z>"
        );
    }
}
