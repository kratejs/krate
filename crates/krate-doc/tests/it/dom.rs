//! The document work of compiled page logic: slots, branch swaps, list
//! rows and the patch between two renderings of a row.

use krate_doc::dom::{self, Live, Slots};
use krate_doc::{Doc, Options};

const PAGE: &str = r#"<!doctype html><html><head><title>t</title></head><body><div id="root">
<p>n: <!--k:1-->0<!--/k:1--></p><p id="e"><!--k:2-->old<b>x</b><!--/k:2--></p>
<!--k:c--><i id="yes">yes</i><!--/k:c--><template data-kc="c" data-kb="a"><u id="no">no</u></template>
<ul id="l"><!--k:l--><!--k:l:$a--><li data-k="k:9" class="x">a <input id="ia"></li><!--/k:l:$a--><!--k:l:$b--><li>b</li><!--/k:l:$b--><!--/k:l--></ul>
</div></body></html>"#;

fn doc() -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    opts.fonts.system = true;
    Doc::load(PAGE, &opts)
}

fn html(doc: &Doc, selector: &str) -> String {
    let mut out = String::new();
    dom::inner_html(
        doc.inner(),
        doc.select(selector).expect("element"),
        &mut out,
    );
    out
}

#[test]
fn slots_text_and_content() {
    let mut doc = doc();
    let slots = Slots::build(doc.inner());
    assert!(slots.elements.contains_key("9"));
    assert!(slots.templates.contains_key("c"));
    // A row marker is not a slot.
    assert!(!slots.ranges.contains_key("l:$a"));
    let d = doc.inner_mut();
    dom::text_after(d, slots.ranges["1"], "7");
    dom::range_text(d, slots.ranges["2"], "new & <shiny>");
    assert!(html(&doc, "#root").contains("n: <!--k:1-->7<!--/k:1-->"));
    assert_eq!(
        html(&doc, "#e"),
        "<!--k:2-->new &amp; &lt;shiny&gt;<!--/k:2-->"
    );
}

#[test]
fn branches_swap_and_keep_their_nodes() {
    let mut doc = doc();
    let slots = Slots::build(doc.inner());
    let (marker, tpl) = (slots.ranges["c"], slots.templates["c"]);
    let yes = doc.select("#yes").expect("the shown branch");
    let mut live = Live::default();
    live.cond_show(doc.inner_mut(), marker, Some(tpl), true);
    assert!(
        doc.select("#yes").is_some(),
        "showing what is shown changes nothing"
    );
    live.cond_show(doc.inner_mut(), marker, Some(tpl), false);
    assert!(doc.select("#no").is_some() && doc.select("#yes").is_none());
    live.cond_show(doc.inner_mut(), marker, Some(tpl), true);
    assert_eq!(
        doc.select("#yes"),
        Some(yes),
        "the branch came back with its own nodes"
    );
    assert!(doc.select("#no").is_none());
}

#[test]
fn rows_are_adopted_patched_moved_and_removed() {
    let mut doc = doc();
    let slots = Slots::build(doc.inner());
    let list = slots.ranges["l"];
    let mut live = Live::default();
    let rows = live.list_rows(doc.inner_mut(), list);
    assert_eq!(
        rows.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
        ["$a", "$b"]
    );
    let (a, b) = (rows[0].0, rows[1].0);
    let input = doc.select("#ia").expect("the field of row a");

    // Adoption sets the rendering's props and keeps what the page has.
    let first = r#"<li class="x" krate:h="0">a <input id="ia"></li>"#;
    live.row_update(doc.inner_mut(), list, a, "", first);
    assert!(html(&doc, "#l").contains(r#"<li data-k="k:9" class="x">a <input id="ia"></li>"#));
    let li = doc.select("#l li").expect("row a");
    assert_eq!(live.sites.get(&li).map(String::as_str), Some("0"));

    // A patch changes what differs and leaves the nodes in place.
    dom::set_value(doc.inner_mut(), input, "typed");
    let second = r#"<li class="y" title="t" krate:h="0">A! <input id="ia"><em>new</em></li>"#;
    live.row_update(doc.inner_mut(), list, a, first, second);
    assert_eq!(doc.select("#ia"), Some(input), "the field is the same node");
    assert_eq!(dom::value(doc.inner(), input).as_deref(), Some("typed"));
    let text = html(&doc, "#l");
    assert!(
        text.contains(r#"class="y""#) && text.contains(r#"title="t""#),
        "{text}"
    );
    assert!(
        text.contains("A! <input id=\"ia\"><em>new</em></li>"),
        "{text}"
    );
    assert!(
        text.contains("data-k=\"k:9\""),
        "what the page carried stays: {text}"
    );
    assert!(
        !text.contains("krate:"),
        "private attributes never reach the document: {text}"
    );

    // A new row sits between empty comments; a move keeps the nodes.
    let c = live
        .row_insert(doc.inner_mut(), list, Some(a), "<li>c</li>")
        .expect("a new row");
    assert!(html(&doc, "#l").starts_with("<!--k:l--><!----><li>c</li><!---->"));
    assert_eq!(live.row_of(doc.inner(), list, input), Some(a));
    live.row_move(doc.inner_mut(), list, a, None);
    let text = html(&doc, "#l");
    assert!(
        text.find("<li>b</li>").unwrap() < text.find("A!").unwrap(),
        "{text}"
    );
    assert_eq!(doc.select("#ia"), Some(input));

    live.row_remove(doc.inner_mut(), list, b);
    live.row_remove(doc.inner_mut(), list, c);
    dom::free_removed(doc.inner_mut());
    let text = html(&doc, "#l");
    assert!(
        !text.contains("<li>b</li>") && !text.contains("<li>c</li>"),
        "{text}"
    );
    assert!(text.ends_with("<!--/k:l:$a--><!--/k:l-->"), "{text}");
}

#[test]
fn snapshot_sorts_attributes() {
    let doc = doc();
    let text = dom::snapshot_html(doc.inner());
    assert!(text.contains(r#"<li class="x" data-k="k:9">"#), "{text}");
    assert!(text.contains(r#"<template data-kb="a" data-kc="c"><u id="no">no</u></template>"#));
}

#[test]
fn selectors_are_kept_by_their_text() {
    let doc = doc();
    let first = doc.inner().query_selector("li").unwrap();
    assert!(first.is_some());
    // More than are kept, and the wrong ones among them stay wrong.
    for i in 0..300 {
        let made = format!("#none-{i}");
        assert_eq!(doc.inner().query_selector(&made).unwrap(), None);
        assert!(doc.inner().query_selector("li:nope(").is_err());
        assert_eq!(doc.inner().query_selector("li").unwrap(), first);
    }
    assert!(blitz_dom::BaseDocument::kept_selectors() <= 128);
}

/// The quick answers are those of the computed style as text, also for what is
/// inside something hidden and for what left the document.
#[test]
fn display_and_overflow_are_what_the_computed_style_says() {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    let page = r#"<style>.c{overflow:clip} .h{overflow:hidden} .x{overflow-x:auto}</style>
<div class=c><p class=h>a<b hidden>b<i class=x>c</i></b></p></div><div style="display:contents"><u>d</u></div>
<details><summary>s</summary><p class=x id=in>t</p></details><input><textarea class=h></textarea><table class=c><tr><td>1</table>"#;
    let mut doc = Doc::load(page, &opts);
    let check = |doc: &Doc| {
        let doc = doc.inner();
        let all = doc.query_selector_all("*").expect("elements");
        assert!(all.len() > 15);
        for id in all {
            let text = |name| doc.resolved_style_value(id, name);
            assert_eq!(dom::undisplayed(doc, id), text("display") == "none");
            let clips = (text("overflow-x") != "visible", text("overflow-y") != "visible");
            assert_eq!(dom::clips(doc, id), clips, "{}", dom::tag(doc, id));
        }
    };
    doc.resolve();
    check(&doc);
    let shown = doc.select("b").expect("b");
    dom::set_attribute(doc.inner_mut(), shown, "style", "display:block");
    let hidden = doc.select("div").expect("div");
    dom::set_attribute(doc.inner_mut(), hidden, "style", "display:none");
    doc.resolve();
    check(&doc);
}
