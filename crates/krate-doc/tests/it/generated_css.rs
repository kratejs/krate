//! Text of generated boxes as observed in a Chromium DOM snapshot. Compare
//! strings so these checks also work with different system fonts.

use blitz_dom::node::Marker;
use krate_doc::{Doc, Options};

fn load(body: &str) -> Doc {
    Doc::load(
        &format!("<!doctype html><body>{body}"),
        &Options::new("/nonexistent", "index.html"),
    )
}

fn content<'a>(doc: &'a Doc, selector: &str, before: bool) -> &'a str {
    let node = doc.inner().get_node(doc.select(selector).unwrap()).unwrap();
    let id = if before { node.before() } else { node.after() };
    id.and_then(|id| doc.inner().get_node(id))
        .and_then(|pseudo| pseudo.children.first())
        .and_then(|id| doc.inner().get_node(*id))
        .and_then(|node| node.text_data())
        .map_or("", |text| &text.content)
}

fn markers(doc: &Doc) -> Vec<&str> {
    doc.inner()
        .query_selector_all("li")
        .unwrap()
        .into_iter()
        .map(|id| {
            let el = doc.inner().get_node(id).unwrap().element_data().unwrap();
            match el.list_item_data.as_ref().map(|data| &data.marker) {
                None => "",
                Some(Marker::String(text)) => text.as_str(),
                Some(Marker::Char(_)) => "bullet",
            }
        })
        .collect()
}

#[test]
fn default_quotes_follow_the_surrounding_language() {
    let mut doc = load("<p id=p><q id=a lang=de>Hello <q id=b>Welt</q></q>");
    assert_eq!(content(&doc, "#a", true), "“");
    assert_eq!(content(&doc, "#a", false), "”");
    assert_eq!(content(&doc, "#b", true), "‚");
    assert_eq!(content(&doc, "#b", false), "‘");
    let p = doc.select("#p").unwrap();
    doc.set_attribute(p, "lang", "fr");
    doc.resolve();
    assert_eq!(content(&doc, "#a", true), "«");
    assert_eq!(content(&doc, "#a", false), "»");
}

#[test]
fn quote_depth_crosses_boxes_and_reuses_the_last_pair() {
    let mut doc = load(
        "<style>body{quotes:'[' ']' '<<' '>>';counter-reset:n 3}
        #skip::before{display:none;content:open-quote}
        #unmatched::before{content:close-quote 'x'}
        #start::before{content:no-open-quote}
        #stop::after{content:no-close-quote}
        #c::before{content:open-quote counter(n) close-quote}
        </style><span id=skip></span><span id=unmatched></span><span id=start></span>
        <q id=a>A<q id=b>B</q></q><span id=stop></span><span id=c></span>",
    );
    assert_eq!(content(&doc, "#unmatched", true), "x");
    assert_eq!(content(&doc, "#a", true), "<<");
    assert_eq!(content(&doc, "#b", false), ">>");
    assert_eq!(content(&doc, "#c", true), "[3]");
    let start = doc.select("#start").unwrap();
    doc.remove(start);
    doc.resolve();
    assert_eq!(content(&doc, "#a", true), "[");
    assert_eq!(content(&doc, "#a", false), "]");
    assert_eq!(content(&doc, "#b", true), "<<");
    let a = doc.select("#a").unwrap();
    doc.set_attribute(a, "style", "quotes:none");
    doc.resolve();
    assert_eq!(content(&doc, "#a", true), "");
    assert_eq!(content(&doc, "#b", false), "");
}

#[test]
fn signed_ordinals_and_marker_styles() {
    let doc = load(
        "<ol start=0><li>A<li>B</ol>
        <ol start=-2 type=i><li>A<li>B<li>C<li>D<li type=A value=27>E<li>F</ol>
        <ol type=I start=9><li>A<li style='list-style-type:decimal-leading-zero' value=4>B</ol>
        <ol start=-2147483648><li>A<li>B</ol><ol start=2147483647><li>C<li>D</ol>",
    );
    assert_eq!(
        markers(&doc),
        [
            "0. ",
            "1. ",
            "-2. ",
            "-1. ",
            "0. ",
            "i. ",
            "AA. ",
            "xxviii. ",
            "IX. ",
            "04. ",
            "-2147483648. ",
            "-2147483647. ",
            "2147483647. ",
            "2147483647. "
        ]
    );
}

#[test]
fn reversed_lists_count_only_items_even_when_their_marker_is_hidden() {
    let mut doc = load(
        "<ol id=ol reversed><li>A<li style='list-style:none'>B<li style='display:none'>C<li id=last>D</ol>
        <ol reversed=false start=3><li>A<li id=b value=9>B<li>C</ol>",
    );
    assert_eq!(markers(&doc), ["3. ", "", "", "1. ", "3. ", "9. ", "8. "]);
    let b = doc.select("#b").unwrap();
    doc.set_attribute(b, "value", "-4");
    let ol = doc.select("#ol").unwrap();
    doc.append_html(ol, "<li>E</li>");
    doc.resolve();
    assert_eq!(
        markers(&doc),
        ["4. ", "", "", "2. ", "1. ", "3. ", "-4. ", "-5. "]
    );
}

#[test]
fn list_item_counters_in_markers_and_generated_content() {
    let mut doc = load(
        "<style>li::before{content:counters(list-item,':')}</style>
        <ol reversed start=3><li id=a>A<li id=b>B<ol start=4><li id=c>C</ol><li id=d>D</ol>",
    );
    assert_eq!(markers(&doc), ["3. ", "2. ", "4. ", "1. "]);
    assert_eq!(content(&doc, "#b", true), "2");
    assert_eq!(content(&doc, "#c", true), "2:4");
    assert_eq!(content(&doc, "#d", true), "1");
    let a = doc.select("#a").unwrap();
    let b = doc.select("#b").unwrap();
    doc.set_attribute(a, "style", "counter-set:list-item 11");
    doc.set_attribute(b, "style", "counter-increment:list-item 2");
    doc.resolve();
    assert_eq!(markers(&doc), ["11. ", "13. ", "4. ", "12. "]);
    assert_eq!(content(&doc, "#c", true), "13:4");
    assert_eq!(content(&doc, "#d", true), "12");
}

#[test]
fn hidden_pseudos_do_not_change_counters_and_overflow_is_bounded() {
    let doc = load(
        "<style>body{counter-reset:n 2147483646}
        p::before{counter-increment:n 100;display:none;content:counter(n)}
        p::after{content:counter(n)}
        div::before{counter-increment:n;content:counter(n)}</style>
        <p id=a style='counter-increment:n 3'></p><div></div><div id=b></div>",
    );
    assert_eq!(content(&doc, "#a", false), "2147483646");
    assert_eq!(content(&doc, "#b", true), "2147483647");
}

#[test]
fn changing_from_literal_to_counted_content_and_back() {
    let mut doc = load(
        "<style>body{counter-reset:n 4} #x::before{content:var(--text,'start')}</style><p id=x>text</p>",
    );
    let id = doc.select("#x").unwrap();
    assert_eq!(content(&doc, "#x", true), "start");
    for (style, expected) in [
        ("--text:open-quote COUNTER(n) close-quote", "“4”"),
        ("--text:'end'", "end"),
        ("", "start"),
    ] {
        doc.set_attribute(id, "style", style);
        doc.resolve();
        assert_eq!(content(&doc, "#x", true), expected);
    }
}

#[test]
fn nested_resets_restore_the_outer_counter_for_siblings() {
    let doc = load(
        "<style>li::before{content:counters(list-item,':')}</style>
        <ol start=9 style='counter-reset:list-item 0'>
        <li id=a style='counter-reset:list-item 10'>A<li id=b>B</ol>
        <ol reversed><li id=c>C<li id=d>D</ol>
        <ol start=12 style='counter-increment:list-item 3'><li id=e>E</ol>",
    );
    assert_eq!(markers(&doc), ["9. ", "10. ", "2. ", "1. ", "12. "]);
    assert_eq!(content(&doc, "#a", true), "0:10");
    assert_eq!(content(&doc, "#b", true), "1");
    assert_eq!(content(&doc, "#c", true), "0");
    assert_eq!(content(&doc, "#d", true), "-1");
    assert_eq!(content(&doc, "#e", true), "3");
}

#[test]
fn numeric_and_alphabetic_marker_systems() {
    let doc = load(
        "<ol style='list-style:lower-greek' start=24><li>A<li>B</ol>
        <ol style='list-style:cjk-decimal' start=12><li>C</ol>
        <ol style='list-style:arabic-indic' start=-5><li>D</ol>",
    );
    assert_eq!(markers(&doc), ["ω. ", "αα. ", "一二、", "-٥. "]);
}

#[test]
fn symbols_functions_use_the_selected_numbering_system() {
    let doc = load(
        "<style>li::before{content:counter(list-item,symbols(alphabetic 'x' 'y'))}</style>
        <ol start=3 style='list-style:symbols(cyclic &quot;x&quot; &quot;y&quot;)'><li id=a>A</ol>
        <ol start=3 style='list-style:symbols(fixed &quot;x&quot; &quot;y&quot;)'><li>B</ol>
        <ol start=3 style='list-style:symbols(&quot;x&quot; &quot;y&quot;)'><li>C<li value=241>D</ol>
        <ol start=-3 style='list-style:symbols(numeric &quot;x&quot; &quot;y&quot;)'><li>E</ol>",
    );
    assert_eq!(markers(&doc), ["x ", "3 ", "xx ", "241 ", "-yy "]);
    assert_eq!(content(&doc, "#a", true), "xx");
}

#[test]
fn vertical_columns_follow_block_direction_and_reflow_when_resized() {
    let mut doc = load(
        "<style>body{margin:0}div{writing-mode:vertical-rl;width:100px;height:80px}
         i{display:block;inline-size:22px;block-size:30px}i+i{margin-block-start:4px}</style>
         <div><i id=a></i><i id=b></i></div>",
    );
    let host = doc.select("div").unwrap();
    let a = doc.select("#a").unwrap();
    let b = doc.select("#b").unwrap();
    assert_eq!(doc.rect(a).unwrap(), [70.0, 0.0, 30.0, 22.0]);
    assert_eq!(doc.rect(b).unwrap(), [36.0, 0.0, 30.0, 22.0]);
    doc.set_attribute(host, "style", "width:120px");
    doc.resolve();
    assert_eq!(doc.rect(b).unwrap(), [56.0, 0.0, 30.0, 22.0]);
    doc.set_attribute(host, "style", "writing-mode:vertical-lr");
    doc.resolve();
    assert_eq!(doc.rect(a).unwrap(), [0.0, 0.0, 30.0, 22.0]);
    assert_eq!(doc.rect(b).unwrap(), [34.0, 0.0, 30.0, 22.0]);
}

#[test]
fn flex_rows_run_down_a_vertical_box_and_respect_padding() {
    let doc = load(
        "<style>body{margin:0}div{display:flex;writing-mode:vertical-rl;gap:4px;
         width:100px;height:80px;padding:5px 8px}i{width:30px;height:20px}</style>
         <div><i id=a></i><i id=b></i></div>",
    );
    assert_eq!(
        doc.rect(doc.select("#a").unwrap()).unwrap(),
        [78.0, 5.0, 30.0, 20.0]
    );
    assert_eq!(
        doc.rect(doc.select("#b").unwrap()).unwrap(),
        [78.0, 29.0, 30.0, 20.0]
    );
}

#[test]
fn upright_glyphs_advance_downwards_in_both_vertical_modes() {
    for mode in ["vertical-rl", "vertical-lr"] {
        let mut doc = load(&format!(
            "<style>body{{margin:0}}div{{width:96px;height:160px;writing-mode:{mode};
             text-orientation:upright;font:16px/24px sans-serif}}</style>
             <div><span>IIII</span></div>"
        ));
        let span = doc.select("span").unwrap();
        let [x, y, width, height] = doc.rect(span).unwrap();
        assert_eq!(y, 0.0);
        assert!(height > width * 3.5, "{mode} {width} × {height}");
        let image = doc.render_viewport();
        let has_ink = |from: usize, to: usize| {
            (from..to).any(|row| {
                (x as usize..(x + width).ceil() as usize)
                    .any(|col| image.rgba[(row * image.width as usize + col) * 4] < 200)
            })
        };
        assert!(has_ink(0, width.ceil() as usize));
        assert!(has_ink((height - width) as usize, height.ceil() as usize));
        let host = doc.select("div").unwrap();
        doc.set_attribute(host, "style", "text-orientation:sideways");
        doc.resolve();
        assert!(doc.rect(span).unwrap()[3] < height);
    }
}
