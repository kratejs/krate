//! A change must come to the boxes that a document of the result would have.
//! Each was found by `box_lists` or by reading what construction relies on.

use krate_doc::{dom, Doc, Options};

fn load(body: &str) -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (400, 300);
    Doc::load(&format!("<!doctype html><body>{body}"), &opts)
}

fn at(doc: &Doc, selector: &str) -> krate_doc::NodeId {
    doc.select(selector).unwrap()
}

/// Changes the document and compares where its elements with an id are with
/// where they are in a document loaded with the result.
fn check(body: &str, change: impl FnOnce(&mut Doc)) {
    let mut doc = load(body);
    change(&mut doc);
    doc.resolve();
    let mut html = String::new();
    dom::outer_html(doc.inner(), at(&doc, "body"), &mut html);
    let whole = load(&html);
    let ids: Vec<&str> = html.split("id=\"").skip(1).map(|rest| rest.split('"').next().unwrap()).collect();
    assert!(!ids.is_empty());
    for id in ids {
        let selector = format!("#{id}");
        assert_eq!(doc.rect(at(&doc, &selector)), whole.rect(at(&whole, &selector)), "{selector} in {html}");
    }
}

fn style(selector: &'static str, value: &'static str) -> impl FnOnce(&mut Doc) {
    move |doc| {
        let node = at(doc, selector);
        doc.set_attribute(node, "style", value);
    }
}

#[test]
fn rows_of_a_group_with_display_contents_are_laid_out() {
    let body = "<table><tbody id=g><tr><td><div id=d>one</div></td></tr></tbody></table><p id=p>after</p>";
    check(body, style("#g", "display:contents"));
    let mut doc = load(body);
    doc.set_attribute(at(&doc, "#g"), "style", "display:contents");
    doc.resolve();
    let cell = at(&doc, "td");
    doc.append_html(cell, "<div id=n>two</div>");
    doc.resolve();
    assert!(doc.rect(at(&doc, "#n")).unwrap()[3] > 0.0);
}

#[test]
fn a_row_moved_out_of_its_table_is_built() {
    let body = "<div style='display:table'><div id=r style='display:table-row'>\
        <div id=c style='display:table-cell'>cell</div></div></div><div id=to></div>";
    check(body, |doc| {
        let (row, to) = (at(doc, "#r"), at(doc, "#to"));
        doc.inner_mut().mutate().append_children(to, &[row]);
    });
}

#[test]
fn a_pseudo_element_of_a_contents_box_counts_from_the_first() {
    check(
        "<style>#c{display:contents}#c::after{content:'a';display:block}</style><div id=o></div>",
        |doc| {
            let to = at(doc, "#o");
            doc.append_html(to, "<div id=c><b id=b>bold</b></div>");
        },
    );
}

#[test]
fn a_pseudo_element_deep_in_a_line_is_made() {
    let doc = load("<style>b::before{content:'before the word '}</style><p><i><b id=b>word</b></i></p>");
    let plain = load("<p><i><b id=b>word</b></i></p>");
    let width = |doc: &Doc| doc.rect(at(doc, "#b")).unwrap()[2];
    assert!(width(&doc) > width(&plain) * 2.0, "{} {}", width(&doc), width(&plain));
}

#[test]
fn order_counts_in_a_box_with_display_contents() {
    check(
        "<div style='display:flex'><div style='display:contents'><div id=a>a</div><div id=b>b</div></div></div>",
        style("#a", "order:1"),
    );
}

#[test]
fn a_table_reads_what_is_no_cell_anew() {
    let body = "<div style='display:table'><div id=a>a</div><div id=b>b</div></div>";
    check(body, style("#a", "width:200px"));
    check(body, style("#a", "padding:20px"));
    check("<table><caption id=c>cap</caption><tr><td id=d>d</table>", style("#c", "padding:9px"));
}

#[test]
fn a_table_reads_its_spacing_anew() {
    check("<table id=t><tr><td id=a>a<td id=b>b</table>", style("#t", "border-spacing:20px"));
}

/// What is laid out beside a float is not the same without it beside.
#[test]
fn a_box_is_not_kept_as_it_was_beside_a_float() {
    check(
        "<div style='float:left'><div style='float:left'>one two</div><div id=c>x</div></div>",
        |doc| {
            let c = at(doc, "#c");
            doc.insert_html_before(c, "<div id=n>block</div>");
        },
    );
}

#[test]
fn a_select_shows_text_that_changed_deep_in_an_option() {
    let mut doc = load("<select id=s><option><div id=d>a</div></option></select>");
    let was = doc.rect(at(&doc, "#s")).unwrap()[2];
    doc.set_text_content(at(&doc, "#d"), "words that are long enough");
    doc.resolve();
    assert!(doc.rect(at(&doc, "#s")).unwrap()[2] > was * 2.0, "{was}");
}

#[test]
fn an_item_that_is_one_no_more_loses_its_marker_in_a_line() {
    let body = "<div style='display:inline'><span id=s style='display:list-item;list-style-position:inside'>a</span></div>";
    check(body, style("#s", "display:inline-block"));
}

#[test]
fn a_cell_without_a_row_is_built_again() {
    let mut doc = load(
        "<div style='display:table'><div style='display:table-row-group'>\
         <div id=c style='display:table-cell'><div>one</div></div></div></div>",
    );
    let cell = at(&doc, "#c");
    doc.append_html(cell, "<div id=n>two</div>");
    doc.resolve();
    assert!(doc.rect(at(&doc, "#n")).unwrap()[3] > 0.0);
}

/// A line measured again after it was laid out places nothing: the layout that
/// is kept does not run again to put the boxes right.
#[test]
fn a_measurement_places_no_box() {
    let body = "<ul><li>x<li id=r>y</ul>\
        <div style='position:fixed'>a <button id=b>b <div>in</div></button></div>";
    let overflow = |doc: &Doc| {
        let button = doc.inner().get_node(at(doc, "#b")).unwrap();
        format!("{:?}", button.unrounded_layout().scrollable_overflow_rect)
    };
    let mut doc = load(body);
    doc.remove(at(&doc, "#r"));
    doc.resolve();
    assert_eq!(overflow(&doc), overflow(&load(&body.replace("<li id=r>y", ""))));
}

/// What is kept for a box beside floats is that of the floats as they were.
#[test]
fn boxes_beside_floats_follow_them() {
    let body = "<div id=f style='float:left;width:50px;height:40px'></div>\
        <div><p id=a>one two three four five six seven eight nine</p></div>\
        <div><p id=b>one two three four five six seven eight nine</p></div>\
        <div style='margin-top:-60px'><p id=c>pulled up</p></div><p id=d>after</p>";
    for style in [
        "float:left;width:250px;height:40px",
        "float:left;width:50px;height:140px",
        "float:right;width:50px;height:40px",
        "float:left;width:50px;height:0",
        "width:50px;height:40px",
        "display:none",
    ] {
        check(body, |doc| doc.set_attribute(at(doc, "#f"), "style", style));
    }
    check(body, |doc| doc.remove(at(doc, "#f")));
    check(body, |doc| doc.set_text_content(at(doc, "#a"), "short"));
}

/// A table that is in a table and in no cell of it is laid out in one, as
/// browsers wrap it.
#[test]
fn a_table_in_a_table_is_drawn() {
    let body = "<section id=s>d<table><tr><td><button id=b>b</button></table></section>";
    let whole = load(&body.replace("id=s", "id=s style='display:inline-table'"));
    let button = whole.rect(at(&whole, "#b")).unwrap();
    assert!(button[2] > 0.0 && button[3] > 0.0, "{button:?}");
    check(body, |doc| doc.set_attribute(at(doc, "#s"), "style", "display:inline-table"));
}

/// A box that becomes a column is none any more.
#[test]
fn a_column_lists_nothing() {
    let mut doc = load("<div style='display:table'><div id=c><p>text</p></div></div>");
    let column = at(&doc, "#c");
    doc.set_attribute(column, "style", "display:table-column");
    doc.resolve();
    let node = doc.inner().get_node(column).unwrap();
    assert!(node.layout_children.borrow().is_none() && node.paint_children.borrow().is_none());
}

/// A box in a table and in no row gets a row and a cell of its own, and keeps
/// the size of that cell: the row's replaced it.
#[test]
fn a_box_with_a_row_of_its_own_keeps_its_column() {
    let doc = load(
        "<div style='display:table'><div id=a>x</div><div style='display:table-row'>\
         <div style='display:table-cell'>1</div>\
         <div style='display:table-cell'>a much longer second column</div></div></div>",
    );
    let width = doc.rect(at(&doc, "#a")).unwrap()[2];
    assert!(width < 50.0, "{width}");
}

/// Nothing answers with the layout a box had before it was hidden.
#[test]
fn what_is_hidden_has_no_place() {
    let body = "<div id=a><div id=b style='width:50px;height:20px'><span id=c>x</span>\
        <table id=t><tr><td id=d>y</table></div></div>";
    check(body, |doc| doc.set_attribute(at(doc, "#a"), "style", "display:none"));
    check(body, |doc| doc.set_attribute(at(doc, "#b"), "style", "display:none"));
}

/// As in Chromium: a scroll container keeps its position while it or what it is
/// in is hidden, and loses it when it is taken out of the document.
#[test]
fn a_hidden_scroll_container_keeps_its_position() {
    let mut doc = load(
        "<div id=p><div id=a style='overflow:auto;height:50px;width:100px'>\
         <div style='height:500px'>a</div></div></div><div id=q></div>",
    );
    let (p, a, q) = (at(&doc, "#p"), at(&doc, "#a"), at(&doc, "#q"));
    doc.scroll_to(a, 0.0, 120.0);
    let own = "overflow:auto;height:50px;width:100px";
    for (node, shown) in [(a, own), (p, "")] {
        doc.set_attribute(node, "style", "display:none");
        doc.resolve();
        assert_eq!(doc.scroll_offset(a), (0.0, 0.0), "hidden");
        doc.scroll_to(a, 0.0, 30.0);
        doc.set_attribute(node, "style", shown);
        doc.resolve();
        assert_eq!(doc.scroll_offset(a), (0.0, 120.0), "shown again {node:?} {a:?}");
    }
    doc.inner_mut().mutate().remove_node(a);
    doc.resolve();
    doc.inner_mut().mutate().append_children(q, &[a]);
    doc.resolve();
    assert_eq!(doc.scroll_offset(a), (0.0, 0.0), "put back");
}

/// An image is drawn as one thing whatever its `display` says, also with what a
/// script put in it, which gets no box. It was built as a table and layout ended
/// the program.
#[test]
fn an_image_with_a_child_is_still_an_image() {
    for display in ["table", "inline-table", "flex", "grid", "block"] {
        let mut doc = load(&format!("<img id=i width=20 height=20 style='display:{display}'>"));
        let image = at(&doc, "#i");
        doc.append_html(image, "<div id=c>in</div>");
        doc.resolve();
        assert_eq!(doc.rect(image).unwrap()[2..], [20.0, 20.0], "{display}");
        assert_eq!(doc.rect(at(&doc, "#c")).unwrap()[2..], [0.0, 0.0], "{display}");
    }
}

/// What a script moves into a column or a group of them is no box.
#[test]
fn what_is_in_a_column_gets_no_box() {
    for into in ["#g", "#c"] {
        let mut doc = load("<div id=m><p>x</p></div><table><colgroup id=g><col id=c></colgroup><tr><td>y</table>");
        let (moved, column) = (at(&doc, "#m"), at(&doc, into));
        doc.inner_mut().mutate().append_children(column, &[moved]);
        doc.resolve();
        let node = doc.inner().get_node(moved).unwrap();
        assert!(node.layout_children.borrow().is_none(), "{into}");
        assert_eq!(doc.rect(moved).unwrap()[2..], [0.0, 0.0], "{into}");
    }
}
