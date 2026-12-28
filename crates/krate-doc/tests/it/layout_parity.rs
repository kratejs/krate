//! Layout and paint order that differed from Chromium.

use krate_doc::{Doc, Options};

fn load(body: &str) -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (400, 300);
    Doc::load(
        &format!("<!doctype html><body style='margin:0'>{body}"),
        &opts,
    )
}

fn pixel(doc: &mut Doc, x: u32, y: u32) -> [u8; 3] {
    let image = doc.render_viewport();
    let at = ((y * image.width + x) * 4) as usize;
    [image.rgba[at], image.rgba[at + 1], image.rgba[at + 2]]
}

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// Positioned boxes without a `z-index` paint in the order of the tree. Not
/// yet: a `fixed` box inside a positioned or clipping one still paints after
/// what that one lists itself.
#[test]
fn positioned_boxes_without_a_z_index_paint_in_tree_order() {
    let fixed = "<div style='position:fixed;left:0;top:0;width:50px;height:50px;background:#f00'></div>";
    let under = |kind: &str| {
        format!("<div style='position:{kind};top:0;width:50px;height:50px;background:#00f'></div>")
    };
    for kind in ["relative", "sticky"] {
        let boxed = under(kind);
        for later in [
            format!("{fixed}{boxed}"),
            format!("{fixed}<div><div>{boxed}</div></div>"),
            format!("<main>{fixed}<div>{boxed}</div></main>"),
            format!("<div style='display:flex'><div>{fixed}</div><div>{boxed}</div></div>"),
            format!("<div style='display:flex'>{fixed}{boxed}</div>"),
        ] {
            assert_eq!(pixel(&mut load(&later), 10, 10), BLUE, "{kind}: {later}");
        }
        for earlier in [
            format!("{boxed}{fixed}"),
            format!("<div><div>{boxed}</div></div>{fixed}"),
            format!("<div><div>{boxed}</div></div><div>{fixed}</div>"),
            format!("<div style='position:relative'><div>{boxed}</div>{fixed}</div>"),
        ] {
            assert_eq!(pixel(&mut load(&earlier), 10, 10), RED, "{kind}: {earlier}");
        }
    }
}

fn text_of(doc: &mut Doc, selector: &str) -> f64 {
    let id = doc.select(selector).unwrap();
    doc.rect(id).unwrap()[2]
}

/// CSS counters in `content`, seen through the width of monospace text.
#[test]
fn counters_are_drawn() {
    let mut doc = load(
        "<style>body{font:10px/20px monospace;counter-reset:s}\
         p,span.w{display:inline-block;margin:0}br{}\
         h2{counter-increment:s;counter-reset:sub;margin:0}h2::before{content:counter(s) '. '}\
         h3{counter-increment:sub;margin:0}h3::before{content:counters(sub,'.') ' ' counter(s,upper-roman) ' '}\
         h2 span,h3 span{display:inline-block}li::before{content:counter(list-item,lower-alpha) ')'}\
         li{list-style:none;width:max-content}h2,h3{width:max-content}</style>\
         <h2 id=a></h2><h2 id=b></h2><h3 id=c></h3><ol start=27><li id=d></li></ol>",
    );
    // `ch` is what one character takes.
    let ch = {
        let one = load("<span id=x style='font:10px/20px monospace'>0000000000</span>");
        one.rect(one.select("#x").unwrap()).unwrap()[2] / 10.0
    };
    let body = |n: f64| ch * n;
    assert!((text_of(&mut doc, "#d") - body(3.0)).abs() < 1.0, "aa) {} {ch}", text_of(&mut doc, "#d"));
    assert!(text_of(&mut doc, "#a") > 0.0);
    let (a, b) = (text_of(&mut doc, "#a"), text_of(&mut doc, "#b"));
    assert!((a - b).abs() < 1.0 && a > 0.0);
    let c = text_of(&mut doc, "#c");
    assert!(c > 0.0);
    // Another heading before them changes what they show.
    let first = doc.select("#a").unwrap();
    doc.set_attribute(first, "style", "counter-increment:s 100");
    doc.resolve();
    assert!(text_of(&mut doc, "#b") > b * 1.2, "102. is wider than 2.");
}

/// Chromium 156 gives these min-content widths, in the width of one
/// character: a word in the middle of a padded inline counts the end side.
#[test]
fn min_content_of_a_padded_inline_is_chromiums() {
    let doc = load(
        "<style>body{font:16px monospace}div{width:min-content}span{padding:0 4px}</style>\
         <div id=plain>bbbbbbbbb</div><div id=a><span>a bbbbbbbbb c</span></div>\
         <div id=w style='overflow-wrap:break-word'><span>a bbbbbbbbb c</span></div>\
         <div id=c><span>bbbbbbbbb c</span></div><div id=f><span style='padding:0 0 0 4px'>a bbbbbbbbb c</span></div>",
    );
    let width = |s: &str| doc.rect(doc.select(s).unwrap()).unwrap()[2];
    let word = width("#plain");
    assert!((width("#a") - word - 4.0).abs() < 0.1, "{}", width("#a") - word);
    assert!((width("#w") - word - 4.0).abs() < 0.1, "{}", width("#w") - word);
    assert!((width("#c") - word - 4.0).abs() < 0.1);
    assert!((width("#f") - word).abs() < 0.1);
}

/// `display: flex` on a table row lays out its cells beside each other.
#[test]
fn a_flex_table_row_lays_out_its_cells() {
    let doc = load(
        "<style>body{font:10px/20px monospace}tr{display:flex;width:300px}td{flex:1;padding:0}</style>\
         <table style='border-spacing:0'><tbody><tr id=r><td id=a>one</td><td id=b>two</td></tr></tbody></table>",
    );
    let rect = |s: &str| doc.rect(doc.select(s).unwrap()).unwrap();
    assert_eq!(rect("#r")[2], 300.0);
    assert_eq!(rect("#a")[2], 150.0);
    assert_eq!(rect("#b")[0], 150.0);
    assert_eq!(rect("#a")[3], 20.0);
}
