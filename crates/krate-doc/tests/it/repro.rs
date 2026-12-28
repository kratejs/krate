//! The reproductions of `tools/boxdiff/repro`, each a gap that was found
//! against Chromium and closed. Expected values are Chromium 156's, taken
//! with `tools/boxdiff/capture.mjs` on a machine where sans-serif is
//! Liberation Sans, serif Liberation Serif and monospace Noto Mono. A test is
//! skipped when those fonts are not installed.

use krate_doc::{Doc, Generic, Options};
use std::path::PathBuf;

fn fonts_installed() -> bool {
    let Ok(out) = std::process::Command::new("fc-list")
        .arg(":")
        .arg("family")
        .output()
    else {
        return false;
    };
    let list = String::from_utf8_lossy(&out.stdout);
    ["Liberation Sans", "Liberation Serif", "Noto Mono"]
        .iter()
        .all(|family| {
            list.lines()
                .any(|l| l.split(',').any(|f| f.trim() == *family))
        })
}

fn open(page: &str) -> Option<Doc> {
    open_at(page, (1280, 800))
}

fn open_at(page: &str, viewport: (u32, u32)) -> Option<Doc> {
    if !fonts_installed() {
        eprintln!("skipped: the reference fonts are not installed");
        return None;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/boxdiff/repro");
    let mut opts = Options::new(root, page);
    opts.viewport = viewport;
    opts.fonts.system = true;
    opts.fonts.generics = vec![
        (Generic::SansSerif, "Liberation Sans".into()),
        (Generic::Serif, "Liberation Serif".into()),
        (Generic::Monospace, "Noto Mono".into()),
    ];
    let mut doc = Doc::open(&opts).expect("repro page");
    doc.settle();
    Some(doc)
}

fn rect(doc: &Doc, sel: &str) -> [f64; 4] {
    doc.rect(doc.select(sel).unwrap_or_else(|| panic!("no {sel}")))
        .unwrap_or_else(|| panic!("no box for {sel}"))
}

/// x and width of an inline box; its height is the line box here and the
/// content area in a browser.
#[track_caller]
fn assert_span(doc: &Doc, sel: &str, x: f64, width: f64) {
    let r = rect(doc, sel);
    assert!(
        (r[0] - x).abs() <= 0.6 && (r[2] - width).abs() <= 0.6,
        "{sel}: x {} width {}, expected x {x} width {width}",
        r[0],
        r[2]
    );
}

#[track_caller]
fn assert_rect(doc: &Doc, sel: &str, expected: [f64; 4]) {
    let r = rect(doc, sel);
    assert!(
        r.iter().zip(expected).all(|(a, b)| (a - b).abs() <= 0.6),
        "{sel}: {r:?}, expected {expected:?}"
    );
}

#[test]
fn inline_padding() {
    let Some(d) = open("inline-padding.html") else {
        return;
    };
    // Padding and border reserve space on both sides.
    assert_span(&d, "#c", 51.6, 55.6);
    assert_span(&d, "#after", 107.2, 32.0);
    assert_span(&d, "#b", 143.7, 8.9);
    // A box that wraps: the union of its fragments, without the space that
    // hangs at the end of a line, and no change to the line height.
    assert_span(&d, "#w", 0.0, 187.7);
    assert_rect(&d, "#p3", [0.0, 120.0, 200.0, 72.0]);
    // White space after a box edge collapses with the start of the line.
    assert_span(&d, "#sep", 4.0, 8.9);
    assert_span(&d, "#cur", 16.9, 53.4);
    // No line break between a bracket and the box it touches.
    assert_span(&d, "#g", 5.3, 38.8);
    assert_rect(&d, "#p5", [0.0, 248.0, 150.0, 48.0]);
    // Margins reserve space outside the border box.
    assert_span(&d, "#m", 11.0, 60.9);
    assert_span(&d, "#n", 77.9, 30.3);
}

#[test]
fn geometry_with_transforms() {
    let Some(d) = open("geometry.html") else {
        return;
    };
    assert_rect(&d, "#rot", [47.6, 117.6, 84.9, 84.9]);
    assert_rect(&d, "#moved", [30.0, 210.0, 100.0, 20.0]);
}

#[test]
fn table_collapsed_borders() {
    let Some(d) = open("table.html") else {
        return;
    };
    // Collapsed borders are shared: half of each is in the cell, and half of
    // the outer ones in the table. Rows and row groups have boxes.
    assert_rect(&d, "#t", [0.0, 0.0, 600.0, 91.0]);
    assert_rect(&d, "#head", [0.5, 0.5, 599.0, 33.0]);
    assert_rect(&d, "#row", [0.5, 33.5, 599.0, 57.0]);
    assert_rect(&d, "#a1", [0.5, 0.5, 74.6, 33.0]);
    assert_rect(&d, "#a2", [75.1, 0.5, 453.2, 33.0]);
    assert_rect(&d, "#b3", [528.3, 33.5, 71.2, 57.0]);
}

#[test]
fn table_auto_layout() {
    let Some(d) = open("table-auto.html") else {
        return;
    };
    // Two columns that can both shrink share the width in proportion to
    // what they can give up; only the bottom borders collapse.
    assert_rect(&d, "#d", [0.0, 8.0, 700.0, 230.0]);
    assert_rect(&d, "#dh", [0.0, 8.0, 700.0, 44.5]);
    assert_rect(&d, "#d00", [0.0, 8.0, 156.8, 44.5]);
    assert_rect(&d, "#d11", [156.8, 52.5, 226.7, 93.0]);
    assert_rect(&d, "#d22", [383.5, 145.5, 316.5, 92.5]);
    assert_rect(&d, "#dr2", [0.0, 145.5, 700.0, 92.5]);
    // Separate borders with spacing, a cell spanning columns and one
    // spanning rows.
    assert_rect(&d, "#s", [0.0, 246.0, 234.8, 112.0]);
    assert_rect(&d, "#s01", [53.7, 253.0, 172.1, 30.0]);
    assert_rect(&d, "#s10", [9.0, 287.0, 38.7, 64.0]);
    assert_rect(&d, "#s11", [53.7, 287.0, 50.1, 30.0]);
    assert_rect(&d, "#s22", [109.8, 321.0, 116.0, 30.0]);
    assert_rect(&d, "#sr2", [9.0, 321.0, 216.8, 30.0]);
    // A table wider than its content: columns with a width keep it, the
    // percentage column takes its share, the rest goes to the auto columns
    // in proportion to their content.
    assert_rect(&d, "#w0", [0.5, 366.5, 62.9, 33.0]);
    assert_rect(&d, "#w1", [63.4, 366.5, 447.3, 33.0]);
    assert_rect(&d, "#w2", [510.7, 366.5, 209.0, 33.0]);
    assert_rect(&d, "#w3", [719.7, 366.5, 179.8, 33.0]);
    // A border on a row takes part in collapsing.
    assert_rect(&d, "#rr0", [0.0, 408.0, 147.6, 31.0]);
    assert_rect(&d, "#rr1", [0.0, 439.0, 147.6, 32.0]);
}

#[test]
fn line_height_in_layout_units() {
    let Some(d) = open("line-height.html") else {
        return;
    };
    // Four lines each; a browser's line height is a whole number of 1/64 px.
    for (sel, height) in [("#a", 89.3125), ("#b", 115.5625), ("#c", 82.8125)] {
        let r = rect(&d, sel);
        assert!((r[3] - height).abs() < 0.01, "{sel}: {} not {height}", r[3]);
    }
}

#[test]
fn font_size_in_fixed_point() {
    let Some(d) = open("font-size-fixed-point.html") else {
        return;
    };
    // 11.7px monospace text is shaped at 11.6875px (26.6 fixed point): 40
    // characters are 280.55px wide, not 280.84.
    for (sel, width) in [("#m20", 140.28), ("#m40", 280.55)] {
        let r = rect(&d, sel);
        assert!((r[2] - width).abs() < 0.05, "{sel}: {} not {width}", r[2]);
    }
}

#[test]
fn text_field_and_text_area_sizes() {
    let Some(d) = open("text-field-size.html") else {
        return;
    };
    // `size` average characters plus the font's widest; a normal line tall.
    assert_rect(&d, "#sans_16_1", [0.0, 27.0, 30.0, 18.0]);
    assert_rect(&d, "#sans_16_21", [70.0, 27.0, 216.0, 18.0]);
    assert_rect(&d, "#mono_20_21", [45.0, 194.0, 257.0, 24.0]);
    assert_rect(&d, "#d20", [0.0, 307.0, 185.0, 21.0]);
    assert_rect(&d, "#num", [185.0, 307.0, 185.0, 21.0]);
    // `cols` characters and a scrollbar wide, `rows` lines tall.
    assert_rect(&d, "#ta", [370.0, 286.0, 181.0, 36.0]);
    assert_rect(&d, "#ta2", [551.0, 256.0, 261.0, 66.0]);
    // A line height taller than the font applies, a shorter one does not.
    assert_rect(&d, "#lh", [0.0, 329.0, 215.0, 54.0]);
    assert_rect(&d, "#lh2", [215.0, 344.0, 215.0, 24.0]);
    // Default labels of reset and submit buttons.
    assert_rect(&d, "#rs", [430.0, 346.0, 50.8, 21.0]);
    assert_rect(&d, "#sb", [480.8, 346.0, 57.5, 21.0]);
    // The intrinsic width does not shrink to the space there is.
    assert_rect(&d, "#w1", [0.0, 385.0, 185.0, 21.0]);
    assert_rect(&d, "#w2", [0.0, 409.0, 108.0, 21.0]);
}

#[test]
fn closed_select_sizes() {
    let Some(d) = open("select-closed.html") else {
        return;
    };
    assert_rect(&d, "#sans_13", [82.0, 17.0, 88.0, 19.0]);
    assert_rect(&d, "#seri_32", [385.0, 40.0, 176.0, 40.0]);
    assert_rect(&d, "#two", [0.0, 90.5, 88.0, 19.0]);
    assert_rect(&d, "#empty", [88.0, 90.5, 22.0, 19.0]);
    assert_rect(&d, "#pad", [110.0, 82.5, 104.0, 35.0]);
    assert_rect(&d, "#lh", [214.0, 90.5, 88.0, 19.0]);
    assert_rect(&d, "#h", [302.0, 80.0, 200.0, 40.0]);
    assert_rect(&d, "#ap", [598.0, 91.5, 68.0, 17.0]);
}

#[test]
fn control_baselines_and_native_checkboxes() {
    let Some(d) = open("control-baselines.html") else {
        return;
    };
    // The bottom of a checkbox or radio button is on the baseline whatever
    // its margins.
    assert_rect(&d, "#a", [8.0, 10.0, 13.0, 13.0]);
    assert_rect(&d, "#c", [38.0, 10.0, 13.0, 13.0]);
    assert_rect(&d, "#e", [75.0, 10.0, 13.0, 13.0]);
    assert_rect(&d, "#r2", [137.0, 60.0, 129.0, 16.0]);
    assert_rect(&d, "#p", [266.0, 63.2, 160.0, 16.0]);
    assert_rect(&d, "#m", [426.0, 63.2, 80.0, 16.0]);
    assert_rect(&d, "#s", [506.0, 62.0, 30.0, 19.0]);
    assert_rect(&d, "#i", [717.0, 61.0, 185.0, 21.0]);

    let Some(d) = open("checkbox-appearance.html") else {
        return;
    };
    // A native checkbox or radio button drops author padding and borders.
    assert_rect(&d, "#c", [-1.0, 79.0, 1280.0, 1.0]);
    assert_rect(&d, "#d", [5.0, 123.0, 1280.0, 13.0]);
}

#[test]
fn ch_unit_follows_the_font_weight() {
    if !fonts_installed() {
        return;
    }
    // 10ch at 40px in a variable font: the `0` of weight 800 is wider.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/base-docs-theme/src");
    let mut opts = Options::new(root, "index.html");
    opts.fonts.system = true;
    let html = r#"<!doctype html><html><head><style>
@font-face{font-family:"V";src:url(/fonts/inter.woff2) format("woff2");font-weight:100 900}
body{margin:0;font:40px/1.5 "V",sans-serif}
div{height:10px;width:10ch}
#w400{font-weight:400}
#w800{font-weight:800}
</style></head><body><div id=w400></div><div id=w800></div></body></html>"#;
    let mut d = Doc::load(html, &opts);
    d.settle();
    let (w400, w800) = (rect(&d, "#w400")[2], rect(&d, "#w800")[2]);
    assert!((w400 - 252.3).abs() < 0.6, "weight 400: {w400}");
    assert!((w800 - 276.8).abs() < 0.6, "weight 800: {w800}");
}

#[test]
fn inline_box_in_a_measured_flex_item() {
    let Some(d) = open("inline-box-in-flex-item.html") else {
        return;
    };
    // The flex item is as tall as its content: the line with the inline-flex
    // box has the same height when measured as when laid out.
    let (main, inner) = (rect(&d, "#main"), rect(&d, "#box"));
    assert!((main[3] - inner[3]).abs() < 0.1, "{main:?} {inner:?}");
    assert_rect(&d, "#foot", [0.0, 644.0, 1280.0, 300.0]);
}

#[test]
fn container_queries() {
    let Some(mut d) = open("container-query.html") else {
        return;
    };
    // A size query, a named container that matches and one that does not,
    // and a container whose own width a query on an outer container sets.
    assert_rect(&d, "#p", [0.0, 0.0, 150.0, 10.0]);
    assert_rect(&d, "#t1", [0.0, 10.0, 320.0, 14.0]);
    assert_rect(&d, "#t2", [0.0, 24.0, 40.0, 10.0]);
    assert_rect(&d, "#inner", [0.0, 34.0, 260.0, 6.0]);
    assert_rect(&d, "#leaf", [0.0, 34.0, 90.0, 6.0]);

    // The query follows the container when its size changes.
    let container = d.select(".cq").unwrap();
    d.set_attribute(container, "style", "width: 120px");
    d.resolve();
    assert_rect(&d, "#p", [0.0, 0.0, 50.0, 10.0]);
    d.set_attribute(container, "style", "width: 220px");
    d.resolve();
    assert_rect(&d, "#p", [0.0, 0.0, 150.0, 10.0]);
}

#[test]
fn webkit_line_clamp() {
    let Some(d) = open("line-clamp.html") else {
        return;
    };
    // Two of four lines; unprefixed `line-clamp` does nothing (as in
    // Chromium 156); a clamp longer than the text changes nothing.
    assert_rect(&d, "#clamp", [0.0, 0.0, 200.0, 48.0]);
    assert_rect(&d, "#std", [0.0, 56.0, 200.0, 96.0]);
    assert_rect(&d, "#short", [0.0, 160.0, 200.0, 48.0]);
    assert_rect(&d, "#after", [0.0, 216.0, 200.0, 24.0]);
}

#[test]
fn overflow_scrolling_and_sticky() {
    let Some(mut d) = open("overflow-scroll.html") else {
        return;
    };
    let id = |d: &Doc, sel: &str| d.select(sel).unwrap();
    // Layout: the content keeps its size, the container its own.
    assert_rect(&d, "#auto", [10.0, 10.0, 204.0, 104.0]);
    assert_rect(&d, "#a1", [12.0, 32.0, 200.0, 300.0]);
    assert_rect(&d, "#x2", [12.0, 281.0, 364.7, 17.0]);
    assert_rect(&d, "#after", [0.0, 518.0, 1280.0, 20.0]);
    // scrollWidth, scrollHeight, clientWidth, clientHeight
    for (sel, scroll, client) in [
        ("#auto", (200.0, 372.0), (200.0, 100.0)),
        ("#scroll", (200.0, 300.0), (200.0, 100.0)),
        ("#x", (500.0, 100.0), (200.0, 100.0)),
        ("#hidden", (200.0, 300.0), (200.0, 100.0)),
        ("#pre", (576.0, 40.0), (200.0, 40.0)),
    ] {
        let node = id(&d, sel);
        let (sw, sh) = d.scroll_size(node);
        assert!(
            (sw - scroll.0).abs() <= 1.0 && (sh - scroll.1).abs() <= 1.0,
            "{sel}: scroll size {sw} x {sh}, expected {scroll:?}"
        );
        assert_eq!(d.client_size(node), client, "{sel}");
    }
    // Scrolling moves the content; a sticky box stays at the top of its
    // scroll container.
    let (auto, x) = (id(&d, "#auto"), id(&d, "#x"));
    d.scroll_to(auto, 0.0, 50.0);
    d.scroll_to(x, 120.0, 0.0);
    d.resolve();
    assert_eq!(d.scroll_offset(auto), (0.0, 50.0));
    assert_rect(&d, "#a1", [12.0, -18.0, 200.0, 300.0]);
    assert_rect(&d, "#a2", [12.0, 298.0, 200.0, 20.0]);
    assert_rect(&d, "#st", [12.0, 12.0, 200.0, 20.0]);
    assert_rect(&d, "#x1", [-108.0, 240.0, 500.0, 40.0]);
    assert_rect(&d, "#x2", [-108.0, 281.0, 364.7, 17.0]);
    // The offset is clamped to the scrollable range.
    d.scroll_to(auto, 0.0, 9999.0);
    d.resolve();
    assert_eq!(d.scroll_offset(auto), (0.0, 272.0));
    assert_rect(&d, "#a2", [12.0, 76.0, 200.0, 20.0]);
    assert_rect(&d, "#st", [12.0, 12.0, 200.0, 20.0]);
}

#[test]
fn sticky_in_the_viewport() {
    let Some(mut d) = open("sticky-viewport.html") else {
        return;
    };
    let root = d.select("html").unwrap();
    // Page coordinates of the boxes at each scroll offset, from Chromium: a
    // header stuck to the top, a box that sticks 50px down until its section
    // ends, and a footer stuck to the bottom until it reaches its place.
    for (scroll, head, inner, low) in [
        (0.0, 0.0, 505.0, 776.0),
        (300.0, 300.0, 505.0, 1076.0),
        (480.0, 480.0, 530.0, 1256.0),
        (600.0, 600.0, 650.0, 1376.0),
        (690.0, 690.0, 675.0, 1466.0),
        (1500.0, 1500.0, 675.0, 2276.0),
    ] {
        d.scroll_to(root, 0.0, scroll);
        d.resolve();
        assert_rect(&d, "#head", [0.0, head, 1280.0, 40.0]);
        assert_rect(&d, "#in", [5.0, inner, 1270.0, 30.0]);
        assert_rect(&d, "#low", [0.0, low, 1280.0, 24.0]);
    }
}

#[test]
fn generated_content() {
    let Some(d) = open("generated-content.html") else {
        return;
    };
    // Strings and `attr()` in `::before` and `::after`, and pseudo-elements
    // that are blocks or inline blocks. (Counters and quotes are still open.)
    assert_span(&d, "#a", 0.0, 112.1);
    assert_span(&d, "#a2", 116.5, 30.3);
    assert_span(&d, "#b", 0.0, 89.8);
    assert_rect(&d, "#c", [0.0, 96.0, 1280.0, 34.0]);
    assert_span(&d, "#d", 0.0, 75.4);
    assert_span(&d, "#d2", 79.8, 30.3);
}

#[test]
fn empty_button_baseline() {
    let Some(d) = open("button-baseline.html") else {
        return;
    };
    // A button without content sits with the bottom of its content box on
    // the baseline; a button is a border box.
    assert_rect(&d, "#e1", [0.0, 40.8, 38.4, 19.2]);
    assert_rect(&d, "#t", [76.8, 20.8, 86.3, 47.3]);
    assert_rect(&d, "#h", [163.1, 0.0, 38.4, 60.0]);
    assert_rect(&d, "#d", [0.0, 0.0, 1280.0, 68.1]);
}

#[test]
fn table_captions_and_anonymous_cells() {
    let Some(d) = open("table-caption.html") else {
        return;
    };
    // A caption above a table with collapsed borders: the table's box
    // covers both, the rows start below the caption.
    assert_rect(&d, "#c", [0.0, 8.0, 400.0, 101.0]);
    assert_rect(&d, "#cc", [0.0, 8.0, 400.0, 34.0]);
    assert_rect(&d, "#c1", [0.5, 42.5, 177.0, 33.0]);
    assert_rect(&d, "#c4", [177.5, 75.5, 222.0, 33.0]);
    // `caption-side: bottom` with separate borders and border spacing.
    assert_rect(&d, "#s", [0.0, 117.0, 99.6, 63.5]);
    assert_rect(&d, "#sc", [0.0, 161.0, 99.6, 19.5]);
    assert_rect(&d, "#s1", [9.0, 124.0, 38.7, 30.0]);
    // A block directly inside a `display: table` box.
    assert_rect(&d, "#t1", [0.0, 188.5, 300.0, 34.0]);
    assert_rect(&d, "#after", [0.0, 222.5, 1280.0, 24.0]);
}

#[test]
fn lengths_in_layout_units() {
    let Some(d) = open("layout-units.html") else {
        return;
    };
    // Fifty boxes of 10px with 0.3px padding and a 6.4px margin: 834.375px
    // in a browser (lengths are whole 1/64 px), 835px in exact arithmetic.
    let r = rect(&d, "#box");
    assert!((r[3] - 834.375).abs() < 0.02, "{}", r[3]);
}

#[test]
fn svg_without_size_or_view_box() {
    let Some(doc) = open("svg-default-size.html") else {
        return;
    };
    // No size and no viewBox: the default object size, and no ratio.
    assert_eq!(rect(&doc, "#bare"), [0.0, 0.0, 300.0, 150.0]);
    assert_eq!(rect(&doc, "#narrow"), [0.0, 150.0, 32.0, 150.0]);
    // A viewBox gives the ratio.
    assert_eq!(rect(&doc, "#boxed"), [0.0, 300.0, 68.0, 34.0]);
}

#[test]
fn fixed_positioning() {
    let Some(mut d) = open("fixed.html") else {
        return;
    };
    let root = d.select("html").unwrap();
    let sc = d.select("#sc").unwrap();
    let hit = |d: &Doc, x: f32, y: f32| {
        d.inner()
            .element_from_point(x, y)
            .and_then(|n| d.inner().get_node(n))
            .and_then(|n| n.attr(blitz_dom::local_name!("id")))
            .unwrap_or("")
            .to_string()
    };
    // Viewport rectangles (`getBoundingClientRect`) from Chromium at each
    // scroll offset of the viewport and of the `#sc` container. A box fixed
    // to the viewport never moves; one inside a transform, a filter,
    // `contain: paint` or `will-change: transform` scrolls with that box.
    for (y, inner, moved, st, under) in [
        (0.0, 0.0, [455.0, 670.0, 740.0, 890.0], 1120.0, "wrap"),
        (300.0, 0.0, [155.0, 370.0, 440.0, 590.0], 820.0, "tf"),
        (300.0, 50.0, [155.0, 370.0, 440.0, 590.0], 820.0, "tf"),
        (1000.0, 0.0, [-545.0, -330.0, -260.0, -110.0], 120.0, "st"),
        (
            2000.0,
            80.0,
            [-1545.0, -1330.0, -1260.0, -1110.0],
            50.0,
            "rest",
        ),
    ] {
        d.scroll_to(root, 0.0, y);
        d.scroll_to(sc, 0.0, inner);
        d.resolve();
        let client = |sel: &str| {
            let r = rect(&d, sel);
            [r[0], r[1] - y, r[2], r[3]]
        };
        #[track_caller]
        fn close(got: [f64; 4], want: [f64; 4], what: &str, y: f64) {
            assert!(
                got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 0.5),
                "{what} at scroll {y}: {got:?}, expected {want:?}"
            );
        }
        close(client("#bar"), [0.0, 0.0, 1280.0, 40.0], "#bar", y);
        close(client("#btn"), [8.0, 8.0, 24.9, 21.0], "#btn", y);
        close(client("#deep"), [1190.0, 60.0, 60.0, 20.0], "#deep", y);
        close(client("#static"), [30.0, 162.0, 60.0, 20.0], "#static", y);
        close(client("#insc"), [500.0, 200.0, 60.0, 20.0], "#insc", y);
        close(client("#inst"), [700.0, 300.0, 60.0, 20.0], "#inst", y);
        close(client("#corner"), [1204.0, 764.0, 60.0, 20.0], "#corner", y);
        close(client("#intf"), [40.0, moved[0], 60.0, 20.0], "#intf", y);
        close(client("#infl"), [60.0, moved[1], 60.0, 20.0], "#infl", y);
        close(client("#inct"), [1180.0, moved[2], 60.0, 20.0], "#inct", y);
        close(client("#inwc"), [50.0, moved[3], 60.0, 20.0], "#inwc", y);
        close(client("#st"), [20.0, st, 1240.0, 40.0], "#st", y);
        // `elementFromPoint`: the fixed boxes are hit where they are shown,
        // also the one inside a scroll container that does not clip it.
        assert_eq!(hit(&d, 5.0, 5.0), "bar", "scroll {y}");
        assert_eq!(hit(&d, 20.0, 15.0), "btn", "scroll {y}");
        assert_eq!(hit(&d, 1250.0, 775.0), "corner", "scroll {y}");
        assert_eq!(hit(&d, 530.0, 210.0), "insc", "scroll {y}");
        assert_eq!(hit(&d, 730.0, 310.0), "inst", "scroll {y}");
        assert_eq!(hit(&d, 30.0, 150.0), under, "scroll {y}");
        // And painted there.
        let img = d.render_viewport();
        let px = |x: u32, y: u32| {
            let i = ((y * img.width + x) * 4) as usize;
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
        };
        assert_eq!(px(640, 30), [0x33, 0x66, 0x99], "#bar, scroll {y}");
        // The sticky box comes later in the tree: where it sticks it is over
        // the fixed `#deep`, as in Chromium.
        let covered = st <= 78.0 && st + 40.0 > 78.0;
        let deep: [u8; 3] = if covered {
            [0xcc, 0x99, 0x99]
        } else {
            [0xff, 0xcc, 0x00]
        };
        assert_eq!(px(1240, 78), deep, "#deep, scroll {y}");
        assert_eq!(
            hit(&d, 1240.0, 78.0),
            if covered { "st" } else { "deep" },
            "scroll {y}"
        );
        for (x, py, what) in [
            (1260, 782, "#corner"),
            (555, 218, "#insc"),
        ] {
            assert_eq!(px(x, py), [0xff, 0xcc, 0x00], "{what}, scroll {y}");
        }
    }
}

#[test]
fn sticky_inside_fixed() {
    let Some(mut d) = open("fixed-sticky.html") else {
        return;
    };
    let root = d.select("html").unwrap();
    // A sticky box in a fixed panel never has to stick: the panel does not
    // move when the viewport scrolls.
    for y in [0.0, 200.0, 900.0] {
        d.scroll_to(root, 0.0, y);
        d.resolve();
        let r = rect(&d, "#s");
        assert_eq!(
            [r[0], r[1] - y, r[2], r[3]],
            [10.0, 150.0, 200.0, 30.0],
            "scroll {y}"
        );
    }
}

/// Style sheets of the page paint an inline SVG: the line beside the table of
/// contents of the docs, `fill: none` by a class, was a black area.
#[test]
fn svg_painted_by_style_sheets() {
    let Some(mut doc) = open("svg-styled.html") else {
        return;
    };
    let picture = doc.render_viewport();
    let px = |x: usize, y: usize| {
        let at = (y * picture.width as usize + x) * 4;
        <[u8; 3]>::try_from(&picture.rgba[at..at + 3]).unwrap()
    };
    let white = [255; 3];
    assert_eq!(px(10, 50), [0, 0, 255], "the stroke of the class");
    assert_eq!(px(30, 70), white, "fill: none");
    assert_eq!(px(125, 25), [0, 255, 0], "inherited from the group");
    assert_eq!(px(165, 25), [255, 0, 0], "the style attribute wins");
    assert_eq!(px(125, 65), white, "opacity: 0");
    assert_eq!(px(165, 65), white, "display: none");
    // One dash, 40 pixels after the start and 20 long.
    let [r, g, b] = px(60, 150);
    assert!(r > 250 && g < 8 && b < 8, "{:?}", px(60, 150));
    assert_eq!([px(30, 150), px(90, 150)], [white; 2]);
    assert_eq!(px(125, 115), [255, 0, 255], "a gradient");
}
