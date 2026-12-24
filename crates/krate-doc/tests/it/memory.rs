//! What a page that is loaded keeps.

use crate::work::load;
use blitz_dom::node::LayoutData;
use krate_doc::{Doc, NodeId};
use taffy::{
    AvailableSpace, LayoutInput, LayoutOutput, Line, RequestedAxis, RunMode, Size, SizingMode,
};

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

/// Both caches answer the same through many stores, reads and clears.
#[test]
fn as_the_cache_of_taffy() {
    let (mut ours, mut theirs) = (LayoutData::new().cache, taffy::Cache::new());
    let mut seed = 7u32;
    let mut pick = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % n
    };
    let mut found = [0; 2];
    for step in 0..200_000 {
        let mut side = |known: u32| match pick(known) {
            0 => None,
            n => Some(n as f32 * 10.0),
        };
        let known_dimensions = Size {
            width: side(5),
            height: side(3),
        };
        let parent_size = Size {
            width: side(3),
            height: side(3),
        };
        let mut space = || match pick(4) {
            0 => AvailableSpace::MinContent,
            1 => AvailableSpace::MaxContent,
            n => AvailableSpace::Definite(n as f32 * 20.0),
        };
        let input = LayoutInput {
            run_mode: if space() == AvailableSpace::MinContent {
                RunMode::PerformLayout
            } else {
                RunMode::ComputeSize
            },
            known_dimensions,
            parent_size,
            available_space: Size {
                width: space(),
                height: space(),
            },
            axis: [
                RequestedAxis::Horizontal,
                RequestedAxis::Vertical,
                RequestedAxis::Both,
            ][pick(3) as usize],
            known_dimensions_are_definite: Size {
                width: pick(2) == 0,
                height: true,
            },
            sizing_mode: [SizingMode::ContentSize, SizingMode::InherentSize]
                [(pick(40) == 0) as usize],
            vertical_margins_are_collapsible: Line::FALSE,
        };
        let (a, b) = (ours.get(&input), theirs.get(&input));
        assert_eq!(a, b, "step {step}");
        let at = matches!(input.run_mode, RunMode::ComputeSize) as usize;
        found[at] += a.is_some() as u32;
        if a.is_none() || pick(9) == 0 {
            let output = LayoutOutput::from_outer_size(Size {
                width: step as f32,
                height: 1.0,
            });
            ours.store(&input, output.clone());
            theirs.store(&input, output);
        }
        if pick(500) == 0 {
            ours.clear();
            theirs.clear();
        }
    }
    assert!(found[0] > 20 && found[1] > 1000, "{found:?}");
}

/// Widths that are kept are forgotten when a box in the text or the indent changes.
#[test]
fn content_widths_follow_what_changes() {
    let page = |indent: &str, code: &str, chip: &str| {
        format!(
            "<style>.f {{ display: flex }} .f > * {{ flex: none; max-width: 300px }}
             td {{ border: 1px solid }}</style>
             <div class=f><p id=in style='text-indent: {indent}'>some text to indent</p><p>next</p></div>
             <table style='width: 10px'><tr><td>see <code id=co style='padding: 0 {code}'>one two</code> and more</td><td>x y</td></tr></table>
             <div class=f><p>a <span id=ch style='display: inline-block; width: {chip}'>b</span> c</p><p>next</p></div>"
        )
    };
    let boxes = |doc: &mut Doc| {
        let all = doc.boxes();
        all.iter()
            .map(|b| (b.tag.clone(), b.id.clone(), b.rect))
            .collect::<Vec<_>>()
    };
    let mut doc = load(&page("0", "2px", "10px"));
    for (indent, code, chip) in [
        ("0", "9px", "10px"),
        ("40px", "9px", "10px"),
        ("40px", "0", "90px"),
        ("0", "2px", "10px"),
    ] {
        for (at, style) in [
            ("#in", format!("text-indent: {indent}")),
            ("#co", format!("padding: 0 {code}")),
            ("#ch", format!("display: inline-block; width: {chip}")),
        ] {
            let node = doc.select(at).unwrap();
            doc.set_attribute(node, "style", &style);
        }
        doc.resolve();
        let mut fresh = load(&page(indent, code, chip));
        assert_eq!(boxes(&mut doc), boxes(&mut fresh), "{indent} {code} {chip}");
    }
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
