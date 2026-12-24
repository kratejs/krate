//! What a page that is loaded keeps.

use crate::work::load;
use krate_doc::{Doc, NodeId};

/// The nodes whose text layout has room that nothing is in, of all with one.
fn roomy(doc: &Doc) -> (Vec<NodeId>, usize) {
    let (mut roomy, mut all) = (Vec::new(), 0);
    for (id, node) in doc.inner().tree().iter() {
        let element = node.data.downcast_element();
        if let Some(text) = element.and_then(|el| el.inline_layout_data.as_deref()) {
            all += 1;
            if text.layout.has_spare_room() {
                roomy.push(id);
            }
        }
    }
    (roomy, all)
}

#[test]
fn text_layouts_keep_no_spare_room() {
    let words = "several words that need a few lines in a narrow column ".repeat(9);
    let mut doc = load(&format!(
        "<style>div {{ width: 200px }}</style><p id=one>Word</p>
         <div id=many>{words}<b>bold <i>both</i></b> e\u{301}\u{302} <img width=9> end</div>
         <div style='text-align: justify; line-height: 2'>{words}</div><input value=typed>"
    ));
    let (left, all) = roomy(&doc);
    assert!(all >= 3 && left.is_empty(), "{left:?} of {all}");

    // A shorter text does not keep the room of the longer one.
    for selector in ["#many", "#one"] {
        let node = doc.select(selector).unwrap();
        let text = doc.inner().get_node(node).unwrap().children[0];
        doc.set_text(text, "short");
        doc.resolve();
        assert_eq!(roomy(&doc).0, [], "{selector}");
    }
}

/// More characters in one cluster than its count of them has bits for.
#[test]
fn a_cluster_of_very_many_marks_keeps_its_text() {
    let marks = "\u{301}".repeat(40_000);
    let doc = load(&format!("<p id=p>a{marks}b <b>c</b></p>"));
    let p = doc.select("#p").unwrap();
    let node = doc.inner().get_node(p).unwrap();
    let text = node
        .data
        .downcast_element()
        .unwrap()
        .inline_layout_data
        .as_deref()
        .unwrap();
    let mut end = 0;
    for line in text.layout.lines() {
        for run in line.runs() {
            for cluster in run.clusters() {
                assert_eq!(
                    cluster.text_range().start,
                    end,
                    "no text between two clusters"
                );
                end = cluster.text_range().end;
            }
        }
    }
    assert_eq!(end, text.text.len());
}

#[test]
fn packed_texts_come_back() {
    let page = "<style>p { width: 200px } b { letter-spacing: 1px }</style>
        <p>Words that wrap, <b>AVAVA To</b> and <i>more</i>\u{a0}of <img width=9> them.<br>next line</p>
        <p>e\u{301} \u{5d0}\u{5d1}\u{5d2} abc \u{1f600} ffi</p><p></p><p>gr\u{f6}\u{df}er \u{20ac} \u{4e2d}</p>";
    let texts = |doc: &Doc| -> Vec<String> {
        let all = doc.inner().tree().iter();
        let all =
            all.filter_map(|(_, node)| node.data.downcast_element()?.inline_layout_data.as_deref());
        all.map(|text| {
            let runs = text
                .layout
                .lines()
                .flat_map(|line| line.runs().collect::<Vec<_>>());
            let clusters = runs.flat_map(|run| run.clusters().collect::<Vec<_>>());
            let of = |c: parley::Cluster<'_, _>| {
                let glyphs: Vec<_> = c.glyphs().collect();
                format!(
                    "{:?} {glyphs:?} {} {}",
                    c.text_range(),
                    c.advance(),
                    c.is_word_boundary()
                )
            };
            clusters.map(of).collect::<Vec<_>>().join("\n")
        })
        .collect()
    };
    let packed = |doc: &Doc| {
        let all = doc.inner().tree().iter();
        let all =
            all.filter_map(|(_, node)| node.data.downcast_element()?.inline_layout_data.as_deref());
        all.filter(|text| text.layout.is_packed()).count()
    };
    let mut doc = load(page);
    let (before, picture) = (texts(&doc), doc.render_viewport().rgba);
    doc.rest();
    assert!(packed(&doc) >= 2);
    assert_eq!(texts(&doc), before);
    assert_eq!(packed(&doc), 0);
    doc.rest();
    assert!(doc.render_viewport().rgba == picture);
    // Read by a new layout, and packed again after it.
    doc.rest();
    let p = doc.select("p").unwrap();
    doc.set_attribute(p, "style", "width: 90px");
    doc.resolve();
    let mut fresh = load(&page.replacen("<p>", "<p style='width: 90px'>", 1));
    assert_eq!(texts(&doc), texts(&fresh));
    assert_eq!(doc.boxes()[3].rect, fresh.boxes()[3].rect);
}
