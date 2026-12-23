//! Scrollbars as the platform has them. The numbers of the classic boxes are
//! what Chromium 156 with its bars shown gives for the same page.

use krate_doc::tiles::{compose, TileCache};
use krate_doc::{Button, CursorIcon, Doc, Options, ScrollbarPlatform, Scheme, MOD_SHIFT};
use std::cell::Cell;
use std::rc::Rc;

fn load(body: &str, platform: ScrollbarPlatform) -> Doc {
    let html = format!(
        "<!doctype html><html><head><style>body{{margin:0;font:16px/20px sans-serif}}\
         .b{{width:200px;height:100px;padding:5px;border:2px solid #000}}.t{{height:500px}}\
         </style></head><body>{body}</body></html>"
    );
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    opts.scrollbars = platform;
    Doc::load(&html, &opts)
}

fn classic(body: &str) -> Doc {
    load(body, ScrollbarPlatform::Classic)
}

fn client(doc: &Doc, selector: &str) -> (f32, f32) {
    doc.client_size(doc.select(selector).unwrap())
}

fn rect(doc: &Doc, selector: &str) -> [f64; 4] {
    doc.rect(doc.select(selector).unwrap()).unwrap()
}

fn offset(doc: &Doc, selector: &str) -> (f64, f64) {
    doc.scroll_offset(doc.select(selector).unwrap())
}

fn pixel(doc: &mut Doc, x: u32, y: u32) -> [u8; 3] {
    let image = doc.render_viewport();
    let at = ((y * image.width + x) * 4) as usize;
    [image.rgba[at], image.rgba[at + 1], image.rgba[at + 2]]
}

const BOXES: &str = r#"<style>
#a{overflow:auto}#s{overflow:scroll}#n{overflow:auto;scrollbar-width:none}
#th{overflow:auto;scrollbar-width:thin}#g{overflow:auto;scrollbar-gutter:stable}
#gb{overflow:hidden;scrollbar-gutter:stable}#rtl{overflow:auto;direction:rtl}
#w::-webkit-scrollbar{width:8px;height:12px}#w::-webkit-scrollbar-thumb{background:red}#w{overflow:auto}
#ws::-webkit-scrollbar{width:8px}#ws{overflow:auto;scrollbar-width:thin}
#x,#both{overflow:auto}#x>div{width:600px;height:20px}#both>div{width:600px;height:500px}
#fit{overflow:auto;height:100px;width:200px}#fit>div{width:100%;height:100px}
</style>
<div id=a class=b><div class=t></div></div><div id=s class=b></div><div id=n class=b><div class=t></div></div>
<div id=th class=b><div class=t></div></div><div id=g class=b></div><div id=gb class=b><div id=gbi>x</div></div>
<div id=rtl class=b><div id=rtli class=t></div></div><div id=w class=b><div class=t></div></div>
<div id=ws class=b><div class=t></div></div><div id=x class=b><div></div></div><div id=both class=b><div></div></div>
<div id=fit><div></div></div>
<div id=fx style="position:fixed;right:0;bottom:0;width:10px;height:10px"></div>
<div id=vw style="width:100vw;height:5px"></div>"#;

#[test]
fn classic_bars_take_the_room_chromium_gives_them() {
    let doc = classic(BOXES);
    for (selector, size) in [
        ("#a", (195.0, 110.0)),
        ("#s", (195.0, 95.0)),
        ("#n", (210.0, 110.0)),
        ("#th", (200.0, 110.0)),
        ("#g", (195.0, 110.0)),
        ("#gb", (195.0, 110.0)),
        ("#rtl", (195.0, 110.0)),
        ("#w", (202.0, 110.0)),
        ("#ws", (200.0, 110.0)),
        ("#x", (210.0, 95.0)),
        ("#both", (195.0, 95.0)),
        ("#fit", (200.0, 100.0)),
    ] {
        assert_eq!(client(&doc, selector), size, "{selector}");
    }
    assert_eq!(rect(&doc, "#gbi")[0], 7.0);
    assert_eq!(rect(&doc, "#gbi")[2], 185.0);
    assert_eq!(rect(&doc, "#rtli")[0], 22.0);
    assert_eq!(rect(&doc, "#rtli")[2], 185.0);
    assert_eq!(rect(&doc, "#a")[2], 214.0);
    assert_eq!(doc.scroll_size(doc.select("#both").unwrap()), (610.0, 510.0));
    // The page's own bar: fixed boxes and percentages are beside it, `vw` is
    // not.
    assert_eq!(rect(&doc, "#fx")[0], 775.0);
    assert_eq!(rect(&doc, "#vw")[2], 800.0);
    // The 100vw box is wider than what is left, as in Chromium.
    assert_eq!(doc.inner().viewport_client_size(), (785.0, 585.0));
}

#[test]
fn overlay_bars_take_no_room_but_webkit_bars_do() {
    let doc = load(BOXES, ScrollbarPlatform::Overlay);
    for selector in ["#a", "#s", "#th", "#g", "#gb", "#rtl", "#ws", "#both"] {
        assert_eq!(client(&doc, selector), (210.0, 110.0), "{selector}");
    }
    assert_eq!(client(&doc, "#w"), (202.0, 110.0));
    assert_eq!(rect(&doc, "#fx")[0], 790.0);
}

#[test]
fn the_page_bar_narrows_the_containing_block_and_not_media_queries() {
    let mut doc = classic(
        r#"<style>#w{height:10px}@media (width:800px){#w{height:30px}}
        #stick{position:sticky;bottom:0;height:10px}#tall{height:2000px}#wide{width:100%;height:1px}</style>
        <div id=w></div><div id=wide></div><div id=tall></div><div id=stick></div>"#,
    );
    assert_eq!(rect(&doc, "#w")[3], 30.0);
    assert_eq!(rect(&doc, "#wide")[2], 785.0);
    assert_eq!(rect(&doc, "#stick")[1], 590.0);
    // It goes with the content that called for it.
    let tall = doc.select("#tall").unwrap();
    doc.set_attribute(tall, "style", "height:10px");
    doc.resolve();
    assert_eq!(rect(&doc, "#wide")[2], 800.0);
}

#[test]
fn a_bar_that_narrows_its_content_to_fit_does_not_come_and_go() {
    // Twice as high as half the width it has: it overflows without the bar
    // and fits beside it.
    let mut doc = classic(
        r#"<div id=a style="overflow:auto;width:200px;height:98px"><div id=i style="aspect-ratio:2;width:100%"></div></div>"#,
    );
    let first = client(&doc, "#a");
    assert_eq!(first, (185.0, 98.0));
    for n in 0..3 {
        let inner = doc.select("#i").unwrap();
        doc.set_attribute(inner, "data-n", &n.to_string());
        doc.set_attribute(inner, "style", "aspect-ratio:2;width:100%");
        doc.resolve();
        assert_eq!(client(&doc, "#a"), first);
    }
}

#[test]
fn root_and_body_say_what_the_page_bar_is() {
    let doc = classic("<style>html{overflow-y:scroll}</style><p>x</p>");
    assert_eq!(doc.inner().viewport_client_size(), (785.0, 600.0));
    let doc = classic("<style>body{overflow:hidden}</style><div style='height:2000px'></div>");
    assert_eq!(doc.inner().viewport_client_size(), (800.0, 600.0));
    let doc = classic("<style>html{scrollbar-gutter:stable}</style><p>x</p>");
    assert_eq!(doc.inner().viewport_client_size(), (785.0, 600.0));
    let doc = classic("<style>html{scrollbar-width:thin}</style><div style='height:2000px'></div>");
    assert_eq!(doc.inner().viewport_client_size(), (790.0, 600.0));
    let doc = classic("<div style='width:2000px;height:10px'></div>");
    assert_eq!(doc.inner().viewport_client_size(), (800.0, 585.0));
}

const SCROLLER: &str = r#"<style>#a{overflow:auto;width:100px;height:100px;cursor:pointer}
#a>div{height:500px}</style><div id=a><div></div></div><div style="height:2000px"></div>"#;

#[test]
fn the_thumb_drags_and_the_page_hears_no_click() {
    let mut doc = classic(SCROLLER);
    let clicks = Rc::new(Cell::new(0));
    let count = clicks.clone();
    let node = doc.select("#a").unwrap();
    doc.add_listener(node, "click", false, move |_, _| count.set(count.get() + 1));
    doc.click_at(20.0, 20.0);
    assert_eq!(clicks.replace(0), 1, "before");
    // The track is 64 px, the thumb 17.
    doc.pointer_move(92.0, 25.0, 0);
    assert_eq!(doc.take_effects().cursor, Some(CursorIcon::Default));
    doc.pointer_down(92.0, 25.0, Button::Main, 0);
    doc.pointer_move(92.0, 48.5, 0);
    doc.resolve();
    assert_eq!(offset(&doc, "#a").1, 200.0);
    // The pointer keeps the thumb outside the bar and the box.
    doc.pointer_move(400.0, 300.0, 0);
    doc.resolve();
    assert_eq!(offset(&doc, "#a").1, 400.0);
    doc.pointer_up(400.0, 300.0, Button::Main, 0);
    assert_eq!(clicks.get(), 0, "after the drag");
    doc.click_at(92.0, 50.0);
    assert_eq!(clicks.get(), 0, "after a press in the track");
    // Dragging past the end leaves the page where it is.
    assert_eq!(doc.viewport_scroll(), (0.0, 0.0));
    doc.click_at(20.0, 20.0);
    assert_eq!(clicks.get(), 1);
}

#[test]
fn a_press_in_the_track_pages_and_repeats_and_arrows_step() {
    let mut doc = classic(SCROLLER);
    doc.pointer_move(92.0, 70.0, 0);
    doc.pointer_down(92.0, 70.0, Button::Main, 0);
    doc.resolve();
    assert_eq!(offset(&doc, "#a").1, 87.5);
    std::thread::sleep(std::time::Duration::from_millis(270));
    doc.resolve();
    assert_eq!(offset(&doc, "#a").1, 175.0);
    // Until the thumb is under the pointer.
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(60));
        doc.resolve();
    }
    let stopped = offset(&doc, "#a").1;
    assert!(stopped > 175.0 && stopped < 400.0, "{stopped}");
    doc.pointer_up(92.0, 70.0, Button::Main, 0);

    let before = offset(&doc, "#a").1;
    doc.pointer_down(92.0, 90.0, Button::Main, 0);
    doc.pointer_up(92.0, 90.0, Button::Main, 0);
    assert_eq!(offset(&doc, "#a").1, before + 40.0);
    doc.pointer_down(92.0, 8.0, Button::Main, 0);
    doc.pointer_up(92.0, 8.0, Button::Main, 0);
    assert_eq!(offset(&doc, "#a").1, before);
    // With shift the thumb comes to the pointer.
    doc.pointer_down(92.0, 80.0, Button::Main, MOD_SHIFT);
    doc.pointer_up(92.0, 80.0, Button::Main, MOD_SHIFT);
    doc.resolve();
    assert_eq!(offset(&doc, "#a").1, 400.0);
    // The wheel over the bar scrolls its box.
    doc.wheel(92.0, 50.0, 0.0, -50.0, false, true, 0);
    doc.settle();
    assert!(offset(&doc, "#a").1 < 400.0);
}

#[test]
fn the_page_bar_drags() {
    let mut doc = classic("<div style='height:2400px'></div>");
    doc.pointer_move(792.0, 40.0, 0);
    doc.pointer_down(792.0, 40.0, Button::Main, 0);
    doc.pointer_move(792.0, 140.0, 0);
    doc.resolve();
    let y = doc.viewport_scroll().1;
    assert!(y > 400.0 && y < 450.0, "{y}");
    doc.pointer_up(792.0, 140.0, Button::Main, 0);
}

#[test]
fn bars_are_painted_in_the_colors_of_the_box() {
    let mut doc = classic(
        r#"<style>body>div{width:100px;height:100px;overflow:scroll;float:left}div>p{height:500px;width:300px;margin:0}</style>
        <div><p></p></div><div style="color-scheme:dark;background:#111"><p></p></div>
        <div style="scrollbar-color:#f00 #00f"><p></p></div><div id=w><p></p></div>
        <style>#w::-webkit-scrollbar{width:10px}#w::-webkit-scrollbar-track{background:#0f0}
        #w::-webkit-scrollbar-thumb{background:#000}#w::-webkit-scrollbar-thumb:hover{background:#f0f}</style>"#,
    );
    // Thumb, track and corner of the four boxes.
    assert_eq!(pixel(&mut doc, 92, 25), [139, 139, 139]);
    assert_eq!(pixel(&mut doc, 92, 60), [252, 252, 252]);
    assert_eq!(pixel(&mut doc, 92, 92), [252, 252, 252]);
    assert_eq!(pixel(&mut doc, 192, 25), [159, 159, 159]);
    assert_eq!(pixel(&mut doc, 192, 60), [44, 44, 44]);
    assert_eq!(pixel(&mut doc, 292, 25), [255, 0, 0]);
    assert_eq!(pixel(&mut doc, 292, 60), [0, 0, 255]);
    assert_eq!(pixel(&mut doc, 395, 5), [0, 0, 0]);
    assert_eq!(pixel(&mut doc, 395, 60), [0, 255, 0]);
    doc.pointer_move(92.0, 25.0, 0);
    doc.resolve();
    assert_eq!(pixel(&mut doc, 92, 25), [99, 99, 99]);
    doc.pointer_move(395.0, 5.0, 0);
    doc.resolve();
    assert_eq!(pixel(&mut doc, 395, 5), [255, 0, 255]);
}

#[test]
fn the_page_bar_is_drawn_over_the_page_and_stays() {
    let mut doc = classic("<div style='height:2400px;background:#00f'></div>");
    assert_eq!(pixel(&mut doc, 792, 25), [139, 139, 139]);
    assert_eq!(pixel(&mut doc, 792, 500), [252, 252, 252]);
    doc.wheel(10.0, 10.0, 0.0, 1800.0, false, true, 0);
    doc.settle();
    assert_eq!(pixel(&mut doc, 792, 560), [139, 139, 139]);
    assert_eq!(pixel(&mut doc, 100, 560), [0, 0, 255]);
}

#[test]
fn the_scheme_of_the_system_alone_does_not_darken_bars() {
    let html = "<div style='width:100px;height:100px;overflow:scroll'></div>";
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (200, 200);
    opts.scheme = Scheme::Dark;
    opts.scrollbars = ScrollbarPlatform::Classic;
    let mut doc = Doc::load(&format!("<body style='margin:0'>{html}"), &opts);
    assert_eq!(pixel(&mut doc, 92, 60), [252, 252, 252]);
}

#[test]
fn text_areas_and_list_boxes_have_bars() {
    let mut doc = classic(
        "<textarea id=t rows=3 cols=20>a\nb\nc\nd\ne\nf</textarea><textarea id=e rows=3 cols=20></textarea>\
         <select id=s size=3><option>a<option>b<option>c<option>d</select>",
    );
    // The same box, with and without the bar in it: Chromium's 144 and 159.
    let (full, empty) = (client(&doc, "#t"), client(&doc, "#e"));
    assert_eq!(empty.0 - full.0, 15.0);
    assert_eq!(rect(&doc, "#t")[2], rect(&doc, "#e")[2]);
    let list = rect(&doc, "#s");
    assert!((list[2] as f32 - client(&doc, "#s").0 - 17.0).abs() < 0.5);
    // Text that grows past its box brings the bar.
    let area = doc.select("#e").unwrap();
    let [x, y, ..] = rect(&doc, "#e");
    doc.click_at(x as f32 + 5.0, y as f32 + 5.0);
    for _ in 0..6 {
        doc.key_down("Enter", 0, false);
    }
    doc.resolve();
    assert_eq!(doc.client_size(area).0, full.0);
}

/// The page's bar is drawn once: a thumb that moves is put elsewhere, and
/// scrolling draws what it draws without a bar.
#[test]
fn scrolling_does_not_draw_the_page_bar_again() {
    let rows: String = (0..400).map(|n| format!("<p>row {n}</p>")).collect();
    let rasterized = |style: &str| {
        let mut doc = classic(&format!("<style>{style}</style>{rows}"));
        let mut cache = TileCache::new();
        cache.page(&doc.record());
        let before = cache.stats().rasterized;
        for n in 1..=50 {
            doc.scroll_viewport_to(0.0, n as f64 * 40.0);
            doc.resolve();
            cache.page(&doc.record());
        }
        let shown = compose(&cache.page(&doc.record()), 800, 600);
        // What the tiles add up to is what the viewport shows.
        let whole = doc.render_viewport_whole().rgba;
        for y in 0..600 {
            let at = (y * 800 + 785) * 4..(y * 800 + 800) * 4;
            // Edges may differ by a rounding, as between any tiles.
            let close = shown[at.clone()].iter().zip(&whole[at]);
            assert!(close.clone().all(|(a, b)| a.abs_diff(*b) <= 2), "row {y}");
        }
        cache.stats().rasterized - before
    };
    let (none, shown) = (rasterized("html{scrollbar-width:none}"), rasterized(""));
    assert!(shown <= none + 8, "{shown} tiles with a bar, {none} without");
}

/// `scrollbar-gutter: stable both-edges` keeps the room on both sides without
/// changing the size of the box.
#[test]
fn a_gutter_on_both_edges() {
    let doc = classic(
        "<style>.b{overflow:auto;scrollbar-gutter:stable both-edges}#c{box-sizing:border-box;width:214px;height:114px}\
         </style><div id=a class=b><div id=i>x</div></div><div id=c class=b><div id=j>x</div></div>\
         <div id=r class=b style='direction:rtl'><div id=k>x</div></div>",
    );
    for (outer, inner) in [("#a", "#i"), ("#c", "#j"), ("#r", "#k")] {
        assert_eq!(rect(&doc, outer)[2], 214.0, "{outer}");
        assert_eq!(client(&doc, outer), (180.0, 110.0), "{outer}");
        assert_eq!(rect(&doc, inner)[0], 22.0, "{inner}");
        assert_eq!(rect(&doc, inner)[2], 170.0, "{inner}");
    }
}

/// Each `::-webkit-scrollbar` bar takes its own thickness.
#[test]
fn webkit_bars_of_two_thicknesses() {
    for platform in [ScrollbarPlatform::Classic, ScrollbarPlatform::Overlay] {
        let doc = load(
            "<style>#a{overflow:auto}#a::-webkit-scrollbar{width:8px;height:12px}\
             #a::-webkit-scrollbar-thumb{background:#f00}#b{overflow:auto}\
             #b::-webkit-scrollbar{width:14px;height:6px}#b::-webkit-scrollbar-thumb{background:#f00}\
             .b>div{width:600px;height:500px}</style><div id=a class=b><div></div></div><div id=b class=b><div></div></div>",
            platform,
        );
        assert_eq!(client(&doc, "#a"), (202.0, 98.0));
        assert_eq!(client(&doc, "#b"), (196.0, 104.0));
        for id in ["#a", "#b"] {
            assert_eq!(rect(&doc, id)[2..], [214.0, 114.0]);
            assert_eq!(doc.scroll_size(doc.select(id).unwrap()), (610.0, 510.0), "{id}");
        }
    }
}

/// As on Windows: far off the bar the thumb is where the drag began.
#[test]
fn a_thumb_dragged_far_off_snaps_back() {
    let mut doc = classic(SCROLLER);
    doc.inner_mut().set_scrollbar_snap_back(true);
    doc.pointer_move(92.0, 25.0, 0);
    doc.pointer_down(92.0, 25.0, Button::Main, 0);
    doc.pointer_move(92.0, 48.5, 0);
    assert_eq!(offset(&doc, "#a").1, 200.0);
    doc.pointer_move(300.0, 48.5, 0);
    assert_eq!(offset(&doc, "#a").1, 0.0);
    doc.pointer_move(100.0, 48.5, 0);
    assert_eq!(offset(&doc, "#a").1, 200.0);
    // Past the end and back: the thumb waits for the pointer.
    doc.pointer_move(92.0, 110.0, 0);
    doc.pointer_move(92.0, 48.5, 0);
    assert_eq!(offset(&doc, "#a").1, 200.0);
    doc.pointer_up(92.0, 48.5, Button::Main, 0);
}

/// A `calc()` computed value is a pointer into the style, which Taffy reads
/// later: padding with one, read from a copy of the style, crashed.
#[test]
fn padding_with_calc_keeps_its_size() {
    for platform in [ScrollbarPlatform::Classic, ScrollbarPlatform::Overlay] {
        let doc = load(
            "<style>.p{width:200px;height:100px;padding:max(10px, calc((100% - 680px) / 2))}\
             #b{overflow:auto}</style><div id=a class=p><div>x</div></div>\
             <div id=b class=p><div id=i>x</div></div>",
            platform,
        );
        // Neither box scrolls and the page has no bar.
        let padding = (800.0 - 680.0) / 2.0;
        for id in ["#a", "#b"] {
            assert_eq!(rect(&doc, id)[2], 200.0 + 2.0 * padding, "{id}");
        }
        assert_eq!(rect(&doc, "#i")[0], padding);
    }
}

/// The docs theme pads its header and content with `calc()`.
#[test]
fn a_page_of_the_docs_theme_lays_out() {
    let theme = concat!(
        include_str!("../../../../packages/base-docs-theme/src/theme.css"),
        include_str!("../../../../packages/web/src/styles/site.css"),
    );
    let rows: String = (0..60).map(|n| format!("<a href=#>link {n}</a><br>")).collect();
    let body = format!(
        "<style>{theme}</style><div class=site-shell><nav class=site-navbar><a id=brand>Docs</a></nav>\
         <div class=docs-layout><nav class=sidebar>{rows}</nav><main class=docs-main>{rows}</main></div></div>"
    );
    for platform in [ScrollbarPlatform::Classic, ScrollbarPlatform::Overlay] {
        let mut doc = load(&body, platform);
        // The header's `padding-inline`: `var(--page-gutter)`, which is
        // `max(1.5rem, calc((100% - 1120px) / 2 + 1.5rem))`.
        assert_eq!(rect(&doc, "#brand")[0], 24.0);
        doc.set_viewport(1600, 600);
        doc.resolve();
        let width = doc.inner().viewport_client_size().0;
        let x = rect(&doc, "#brand")[0];
        assert!((x - ((width - 1120.0) / 2.0 + 24.0)).abs() < 1.0, "{x}");
    }
}
