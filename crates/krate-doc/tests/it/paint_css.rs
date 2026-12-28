//! Pixels from static CSS probes in Chromium. Sample the interiors on
//! either side of each edge, away from differences in antialiasing.
use krate_doc::{Doc, Image, Options};

const WHITE: [u8; 3] = [255; 3];
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

fn paint(style: &str, scale: f32) -> Image {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (160, 100);
    opts.scale = scale;
    let html = format!(
        "<!doctype html><style>body{{margin:0;background:white}} \
         div{{position:absolute;left:20px;top:20px;box-sizing:border-box;\
         width:120px;height:60px;background:red;{style}}}</style><div></div>"
    );
    let mut doc = Doc::load(&html, &opts);
    doc.resolve();
    doc.render_viewport()
}

fn pixel(image: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * image.width + x) * 4) as usize;
    image.rgba[i..i + 3].try_into().unwrap()
}

#[test]
fn circle_percentage_and_ellipse_keywords() {
    let circle = paint("clip-path:circle(25%)", 1.0);
    // 25% of the normalized diagonal is 23.7px.
    assert_eq!(pixel(&circle, 100, 50), RED);
    assert_eq!(pixel(&circle, 106, 50), WHITE);
    let ellipse = paint("clip-path:ellipse()", 1.0);
    assert_eq!(pixel(&ellipse, 130, 50), RED);
    assert_eq!(pixel(&ellipse, 130, 26), WHITE);
    let offset = paint(
        "clip-path:ellipse(closest-side farthest-side at 30% 20%)",
        1.0,
    );
    assert_eq!(pixel(&offset, 86, 32), RED);
    assert_eq!(pixel(&offset, 55, 74), RED);
    assert_eq!(pixel(&offset, 98, 32), WHITE);
}

#[test]
fn inset_and_box_clips_follow_their_own_radii() {
    for scale in [1u32, 2] {
        let px = |image: &Image, x: u32, y: u32| pixel(image, x * scale, y * scale);
        let rounded = paint("clip-path:inset(4px round 24px 0 / 16px 0)", scale as f32);
        assert_eq!(px(&rounded, 26, 26), WHITE);
        assert_eq!(px(&rounded, 48, 26), RED);
        assert_eq!(px(&rounded, 133, 26), RED);
        assert_eq!(px(&rounded, 133, 73), WHITE);
        let content = paint(
            "clip-path:content-box;border-radius:24px;padding:6px",
            scale as f32,
        );
        assert_eq!(px(&content, 28, 28), WHITE);
        assert_eq!(px(&content, 50, 28), RED);
        assert_eq!(px(&content, 50, 24), WHITE);
    }
}

#[test]
fn arcs_and_even_odd_holes_clip_the_paint() {
    let arc = paint("clip-path:path('M20 32A32 32 0 1 1 84 32 Z')", 1.0);
    assert_eq!(pixel(&arc, 72, 33), RED);
    assert_eq!(pixel(&arc, 72, 60), WHITE);
    let line = paint("clip-path:path('M10 10 A0 20 0 0 1 80 10 L40 50 Z')", 1.0);
    assert_eq!(pixel(&line, 60, 41), RED);
    assert_eq!(pixel(&line, 125, 41), WHITE);
    for shape in [
        "path(evenodd,'M0 0H120V60H0Z M30 15H90V45H30Z')",
        "polygon(evenodd,0 0,100% 0,100% 100%,0 100%,0 0,25% 25%,75% 25%,75% 75%,25% 75%,25% 25%)",
    ] {
        let ring = paint(&format!("clip-path:{shape}"), 1.0);
        assert_eq!(pixel(&ring, 80, 50), WHITE, "{shape}");
        assert_eq!(pixel(&ring, 32, 50), RED, "{shape}");
    }
}

#[test]
fn clip_and_opacity_include_the_outline_and_shadow() {
    let clip = paint(
        "clip-path:inset(4px);outline:3px solid blue;box-shadow:0 0 0 8px blue",
        1.0,
    );
    assert_eq!(pixel(&clip, 80, 13), WHITE);
    assert_eq!(pixel(&clip, 80, 18), WHITE);
    assert_eq!(pixel(&clip, 80, 25), RED);
    let alpha = paint(
        "opacity:.5;outline:4px solid blue;box-shadow:0 0 0 8px red",
        1.0,
    );
    for (y, channel) in [(13, 0), (18, 2)] {
        let rgb = pixel(&alpha, 80, y);
        assert_eq!(rgb[channel], 255, "{rgb:?}");
        assert!((126..=129).contains(&rgb[1]), "{rgb:?}");
    }
}

#[test]
fn outline_edges_and_negative_offsets() {
    let double = paint("outline:4px double blue;outline-offset:3px", 1.0);
    for (y, color) in [
        (12, WHITE),
        (13, BLUE),
        (14, WHITE),
        (16, BLUE),
        (18, WHITE),
        (20, RED),
    ] {
        assert_eq!(pixel(&double, 80, y), color, "y={y}");
    }
    let inner = paint("outline:4px solid blue;outline-offset:-7px", 1.0);
    assert_eq!(pixel(&inner, 80, 18), WHITE);
    assert_eq!(pixel(&inner, 80, 21), RED);
    assert_eq!(pixel(&inner, 80, 24), BLUE);
    assert_eq!(pixel(&inner, 80, 28), RED);
    let clamped = paint("outline:4px solid blue;outline-offset:-80px", 1.0);
    assert_eq!(pixel(&clamped, 80, 50), BLUE);
    assert_eq!(pixel(&clamped, 90, 50), RED);
}

#[test]
fn segmented_edges_and_bevels() {
    for style in ["dotted", "dashed"] {
        let image = paint(&format!("outline:4px {style} blue;outline-offset:2px"), 1.0);
        let edge: Vec<_> = (22..138).map(|x| pixel(&image, x, 16)).collect();
        assert!(edge.contains(&BLUE) && edge.contains(&WHITE), "{style}");
    }
    let raised = paint("border:4px outset black", 1.0);
    assert_eq!(pixel(&raised, 80, 21), [168; 3]);
    assert_eq!(pixel(&raised, 80, 78), [84; 3]);
    let groove = paint("outline:6px groove #808080", 1.0);
    assert_eq!(pixel(&groove, 80, 15), [44; 3]);
    assert_eq!(pixel(&groove, 80, 18), [212; 3]);
}

#[test]
fn thin_dots_and_odd_width_grooves_land_on_whole_pixels() {
    let dots = paint("border:2px dotted blue", 1.0);
    let row: Vec<_> = (20..30).map(|x| pixel(&dots, x, 20)).collect();
    assert_eq!(
        row,
        [BLUE, BLUE, RED, BLUE, BLUE, RED, RED, BLUE, BLUE, RED]
    );
    let groove = paint("border:3px groove #3264c8", 1.0);
    for y in [20, 21, 77, 78] {
        assert_eq!(pixel(&groove, 80, y), [29, 58, 116], "y={y}");
    }
    for y in [22, 79] {
        assert_eq!(pixel(&groove, 80, y), [63, 127, 255], "y={y}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_fractional_web_font_sizes_preserve_line_breaks() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/base-docs-theme/src");
    let mut opts = Options::new(root, "index.html");
    opts.viewport = (900, 200);
    let words = "abcdefghi ".repeat(9) + "abcdefghij";
    let html = format!(
        "<!doctype html><style>\
         @font-face{{font-family:Mono;src:url(/fonts/jetbrains-mono.woff2);font-weight:100 900}}\
         @font-face{{font-family:Sans;src:url(/fonts/inter.woff2);font-weight:100 900}}\
         body{{margin:0;font:11.7px/20px Mono}}\
         #narrow{{width:701.4px}} #sans{{font:14.4px Sans}}\
         #large,#small{{font-size:.875em}}\
         </style><span id=mono>abcdefghijklmnopqrst</span>\
         <div id=narrow>{words}</div><span id=sans>abcdefghijklmnopqrst</span>\
         <div style='font-size:17px'><span id=large>abcdefghijklmnopqrst</span></div>\
         <div style='font-size:13px'><span id=small>abcdefghijklmnopqrst</span></div>"
    );
    let mut doc = Doc::load(&html, &opts);
    doc.settle();
    let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
    // Chromium 161 on macOS: 100 characters at 11.7px occupy 702px.
    // Rounding down to FreeType's 26.6 unit shrinks that to 701.25px.
    assert!((rect("#mono")[2] - 140.40625).abs() < 0.02);
    assert!((rect("#sans")[2] - 148.09375).abs() < 0.02);
    assert_eq!(rect("#narrow")[3], 40.0);
    // Preserve 14.875px and 11.375px through CSS computation. Snapping
    // to 1/60px before shaping adds about 0.12px over twenty characters.
    assert!((rect("#large")[2] - 178.4375).abs() < 0.02);
    assert!((rect("#small")[2] - 136.453125).abs() < 0.02);
}

#[test]
fn line_break_tolerates_one_layout_unit_only() {
    // Twenty characters occupy exactly 150px. A line one 1/64px unit
    // narrower still fits in Chromium. Two units narrower must wrap.
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/base-docs-theme/src");
    let mut opts = Options::new(root, "index.html");
    opts.viewport = (400, 200);
    for scale in [1.0, 2.0] {
        opts.scale = scale;
        let html = "<!doctype html><style>\
            @font-face{font-family:Mono;src:url(/fonts/jetbrains-mono.woff2);font-weight:100 900}\
            body{margin:0;font:12.5px/24px Mono}\
            #one{width:149.984375px} #two{width:149.96875px}\
            </style><div id=one>abcdefghi abcdefghij</div>\
            <div id=two>abcdefghi abcdefghij</div>";
        let mut doc = Doc::load(html, &opts);
        doc.settle();
        let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
        assert_eq!(rect("#one")[2..], [149.984375, 24.0], "scale={scale}");
        assert_eq!(rect("#two")[2..], [149.96875, 48.0], "scale={scale}");
    }
}

#[test]
fn letter_spacing_skips_inline_boxes_and_padding() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/base-docs-theme/src");
    let mut opts = Options::new(root, "index.html");
    opts.viewport = (400, 200);
    let html = "<!doctype html><style>\
        @font-face{font-family:Mono;src:url(/fonts/jetbrains-mono.woff2);font-weight:100 900}\
        body{margin:0;font:20px/28px Mono;letter-spacing:3px}\
        i{display:inline-block;width:50px;height:10px}\
        span{padding-inline:10px}\
        #tight{width:max-content;letter-spacing:-1px}\
        </style><div>a<i></i><b id=after>x</b></div>\
        <div><span id=pad>a</span><b id=next>x</b></div>\
        <div id=tight><span>aa</span></div>";
    let mut doc = Doc::load(html, &opts);
    doc.settle();
    let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
    // The 12px glyph takes 3px of spacing. The inline block and padding
    // keep their declared widths, including during intrinsic measurement.
    assert_eq!(rect("#after")[0], 65.0);
    assert_eq!(rect("#pad")[2], 35.0);
    assert_eq!(rect("#next")[0], 35.0);
    assert_eq!(rect("#tight")[2], 42.0);
}

fn mono_probe(style: &str, body: &str, scale: f32) -> Doc {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/base-docs-theme/src");
    let mut opts = Options::new(root, "index.html");
    opts.viewport = (400, 400);
    opts.scale = scale;
    let html = format!(
        "<!doctype html><style>\
        @font-face{{font-family:Mono;src:url(/fonts/jetbrains-mono.woff2);font-weight:100 900}}\
        body{{margin:0;font:20px/28px Mono}}{style}</style>{body}"
    );
    let mut doc = Doc::load(&html, &opts);
    doc.settle();
    doc
}

#[test]
fn wrapping_preserves_padded_inline_edges_and_skips_absolute_anchors() {
    let doc = mono_probe(
        "div{width:204px}span{padding-inline:6px}i{position:absolute}",
        "<div style='text-wrap:pretty'>one two three <span id=a>four</span></div>\
         <div style='text-wrap:balance'><span id=b>one two three four</span><i>anchor</i></div>",
        1.0,
    );
    let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
    // Pretty carries "three " to the last line. Balance splits after "two",
    // keeping 6px of padding on each outer edge of the fragmented span.
    assert_eq!(rect("#a")[0], 72.0);
    assert_eq!(rect("#b")[2], 126.0);
}

#[test]
fn preserved_tabs_use_line_relative_stops_and_keep_their_text() {
    for scale in [1.0, 2.0] {
        let mut doc = mono_probe(
            "div{white-space:pre;tab-size:4}#row{width:max-content}",
            "<div id=row>ab\t<span id=a>x</span>\t<span id=b>y</span></div>\
             <div>abcd\n<span style='font-size:10px;tab-size:3'>\t</span><span id=c>z</span></div>\
             <div style='tab-size:25px'>ab\t<span id=d>x</span></div>\
             <div style='white-space:pre-wrap;width:60px'>abcdef g\t<span id=e>x</span></div>\
             <div style='white-space:normal'>a\t<span id=f>x</span></div>",
            scale,
        );
        let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
        // The block's space and zero both advance 12px. With 25px stops,
        // only 1px remains after "ab", so Chromium advances to the next stop.
        for (sel, x) in [
            ("#a", 48.),
            ("#b", 96.),
            ("#c", 36.),
            ("#d", 50.),
            ("#e", 48.),
            ("#f", 24.),
        ] {
            assert_eq!(rect(sel)[0], x, "{sel}, scale={scale}");
        }
        assert_eq!(rect("#row")[2], 108.0);
        let row = doc.select("#row").unwrap();
        doc.set_attribute(row, "style", "tab-size:0");
        doc.resolve();
        assert_eq!(doc.rect(row).unwrap()[2], 48.0);
        assert!(doc.edit_command(krate_doc::EditCommand::SelectAll, ""));
        assert!(doc.selected_text().contains("ab\tx\ty"));
    }
}

#[test]
fn pretty_scores_earlier_breaks_and_keeps_a_reasonable_last_line() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "div{text-wrap:pretty}",
            "<div style='width:348px'>alpha x one something <span id=a>alpha</span> \
             bravo seventh twelve <span id=b>summer</span> end</div>\
             <div style='width:384px'>abcdef abcd <span id=c>abcdefghijklmnopqrst</span> abcdefghi</div>\
             <div style='width:192px'>word word <span id=d>word</span> example</div>",
            scale,
        );
        let x = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap()[0];
        // At 29 columns Chromium chooses 21, 26 and 10 characters, moving
        // both breaks. A 20-character word would leave a large gap, and
        // a final word filling over a third of a line can stand alone.
        assert_eq!(x("#a"), 0.0);
        assert_eq!(x("#b"), 0.0);
        assert_eq!(x("#c"), 144.0);
        assert_eq!(x("#d"), 120.0);
    }
}

#[test]
fn inline_ancestors_use_their_own_font_metrics() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "small{font-size:10px}i{display:inline-block;width:12px;height:12px}",
            "<div><span id=reference>x</span><a id=parent><small id=child>x</small></a>\
             <a id=link><i></i></a></div>",
            scale,
        );
        let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
        let reference = rect("#reference");
        // The child supplies the width. The parent uses its own ascent
        // and descent even when it has no glyphs of its own.
        for (selector, width) in [("#parent", 6.0), ("#link", 12.0)] {
            assert_eq!(rect(selector)[1..], [reference[1], width, reference[3]]);
        }
        assert!(rect("#child")[3] < reference[3]);
    }
}

#[test]
fn pretty_wraps_text_around_inline_blocks() {
    let doc = mono_probe(
        "div{width:204px;text-wrap:pretty}i{display:inline-block;width:12px;height:12px}",
        "<div>one<i></i> two three <span id=last>four</span></div>",
        1.0,
    );
    // Chromium carries "three " to the final line even with a 12px inline block.
    assert_eq!(doc.rect(doc.select("#last").unwrap()).unwrap()[0], 72.0);
}

#[cfg(target_os = "macos")]
#[test]
fn fractional_tabs_respect_the_half_character_boundary() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "div{white-space:pre;tab-size:1.5}",
            "<div>a\t<span id=number>x</span></div>\
             <div style='tab-size:1.5ch'>a\t<span id=ch>x</span></div>\
             <div style='tab-size:18px'>a\t<span id=px>x</span></div>\
             <div style='font-size:45px;tab-size:40.5px'>a\t<span id=large>x</span></div>",
            scale,
        );
        let x = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap()[0];
        // At 20px the text advances by 12px. The CSS metrics for the space
        // and zero fall just below 12px, so only the 18px stop is far enough.
        assert_eq!(x("#number"), 36.0);
        assert_eq!(x("#ch"), 36.0);
        assert_eq!(x("#px"), 18.0);
        // At 45px the shaper can report a position one float above 27px.
        // It still reaches the 40.5px stop.
        assert_eq!(x("#large"), 40.5);
    }
}

#[test]
fn pretty_scores_text_separately_from_trailing_inline_padding() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "div{text-wrap:pretty}code{font:inherit}\
             #a{padding-inline:6px}#b{padding-inline:9px}",
            "<div style='width:204px'>xxxxxxx <code id=a>xxxxxx</code> xx xxxx xxxxxxx xxxx</div>\
             <div style='width:180px'>xxxx xxxx <span id=last>xxxxx</span> xxxxxxx x x \
             <code id=b>xx</code> xxxxxxx xxx</div>",
            scale,
        );
        let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
        // The first span starts line two, with both pads intact. The second
        // paragraph would lose a line if its end padding could hang, so it
        // retains the greedy breaks and "xxxxx" finishes line one.
        assert_eq!(rect("#a")[0], 0.0);
        assert_eq!(rect("#a")[2], 84.0);
        assert_eq!(rect("#last")[0], 120.0);
    }
}

#[test]
fn min_content_includes_the_trailing_edge_of_a_final_inline() {
    let doc = mono_probe(
        "div{width:min-content;overflow-wrap:break-word}code{font:inherit;padding-inline:6px}",
        "<div id=final><code>x xxxxxxx x</code></div>\
         <div id=space><code>x xxxxxxx x</code> </div>\
         <div id=more><code>x xxxxxxx x</code> text</div>",
        1.0,
    );
    let width = |s: &str| doc.rect(doc.select(s).unwrap()).unwrap()[2];
    assert_eq!(width("#final"), 90.0);
    assert_eq!(width("#space"), 90.0);
    assert_eq!(width("#more"), 84.0);
}

#[test]
fn positioned_table_groups_follow_top_captions_and_fit_their_cells() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "table{width:300px;border-collapse:collapse;position:relative}\
             caption{height:30px;margin:4px}\
             thead{position:absolute;width:1px;height:1px;overflow:hidden}\
             td,th{padding:0;font-weight:normal}",
            "<table><caption>Cap</caption>\
             <thead id=group><tr id=row><th>xxx</th><th>yyy yyyy</th></tr></thead>\
             <tbody><tr><td>cell</td></tr></tbody></table>",
            scale,
        );
        let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
        assert_eq!(rect("#group"), [0., 38., 1., 1.]);
        // The positioned group is just one pixel wide. Its anonymous table
        // still reserves at least three and four columns of text.
        assert_eq!(rect("#row"), [0., 38., 84., 56.]);
    }
}

#[test]
fn balance_scores_the_whole_paragraph() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "div{width:266px;text-wrap:balance}",
            "<div>xxxxxx xxxxxxxx <span id=a>xx</span> xx xxxxxxxxxxx \
             <span id=b>xxxxxxxx</span> xxxxxxx xxx</div>",
            scale,
        );
        let x = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap()[0];
        // Chromium balances the three lines at 15, 17 and 20 characters.
        // Minimizing the longest line alone would also permit 18, 14, 20.
        assert_eq!(x("#a"), 0.0);
        assert_eq!(x("#b"), 0.0);
    }
}

#[test]
fn emergency_wrap_keeps_the_last_character_with_inline_padding() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "div{width:70px;overflow-wrap:anywhere}code{font:inherit;padding-inline:6px}",
            "<div><code id=padded>xxxxx</code><span id=after>!</span></div>",
            scale,
        );
        let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
        // Five 12px characters fit after the opening padding. The fifth
        // needs to move down with the closing padding.
        assert_eq!(rect("#padded")[2], 54.0);
        assert_eq!(rect("#after")[0], 18.0);
    }
}

#[test]
fn isolated_row_inherits_separate_border_spacing() {
    for scale in [1.0, 2.0] {
        let doc = mono_probe(
            "table{position:relative;width:300px;border-collapse:separate;border-spacing:5px}\
             thead{position:absolute;width:1px;height:1px;overflow:hidden}\
             td,th{padding:0;font-weight:normal}",
            "<table><thead id=group><tr id=row><th>xxx</th><th>yyy yyyy</th></tr></thead>\
             <tbody><tr><td>cell</td></tr></tbody></table>",
            scale,
        );
        let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
        // Both the outer table and the anonymous inner table reserve the
        // edge spacing. The row includes one further gap between its cells.
        assert_eq!(rect("#group"), [5., 5., 1., 1.]);
        assert_eq!(rect("#row"), [10., 10., 89., 56.]);
    }
}
