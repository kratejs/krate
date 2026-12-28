//! Small cases behind the boxdiff comparisons. Use relative distances
//! for system fonts and sample gradient colors away from hard edges.
use krate_doc::{Button, Doc, Image, Options};

fn load(html: &str, scale: f32) -> Doc {
    let mut options = Options::new("/nonexistent", "index.html");
    options.viewport = (400, 240);
    options.scale = scale;
    Doc::load(html, &options)
}

#[test]
fn grid_stretches_controls_and_their_click_targets() {
    for scale in [1., 2.] {
        let mut doc = load(
            "<!doctype html><style>body{margin:0}label{display:grid;width:300px;grid-auto-rows:50px}\
             #start{justify-self:start;align-self:start}</style>\
             <label><input type=number><input type=range id=wide><input type=range id=start></label>",
            scale,
        );
        let number = doc.select("input").unwrap();
        let wide = doc.select("#wide").unwrap();
        let start = doc.select("#start").unwrap();
        assert_eq!(doc.rect(number).unwrap(), [0., 0., 300., 50.]);
        assert_eq!(doc.rect(wide).unwrap(), [2., 52., 296., 46.]);
        assert_eq!(doc.rect(start).unwrap(), [2., 102., 129., 16.]);
        doc.click_at(268., 25.);
        assert_eq!(doc.focused(), Some(number));
        doc.click_at(280., 75.);
        assert!(doc.value(wide).unwrap().parse::<f32>().unwrap() > 90.);
        // A second press can arrive before the new value is painted.
        doc.click_at(18., 75.);
        assert!(doc.value(wide).unwrap().parse::<f32>().unwrap() < 10.);
    }
}

#[test]
fn range_type_is_ascii_case_insensitive() {
    for scale in [1., 2.] {
        let page = |kind: &str| {
            load(
                &format!(
                    "<!doctype html><style>body{{margin:0}}input{{display:block}}\
                     div{{display:grid;width:300px;height:50px}}</style>\
                     <input type={kind}><input type={kind} disabled>\
                     <input type={kind} style='appearance:none;background:red'>\
                     <div><input type={kind} id=wide></div>"
                ),
                scale,
            )
        };
        let expected = page("range").render_viewport().rgba;
        for kind in ["Range", "RANGE"] {
            let mut doc = page(kind);
            let slider = doc.select("input").unwrap();
            let wide = doc.select("#wide").unwrap();
            assert_eq!(doc.rect(slider).unwrap(), [2., 2., 129., 16.]);
            assert_eq!(doc.rect(wide).unwrap()[2..], [296., 46.]);
            assert!(doc.render_viewport().rgba == expected, "{kind} at {scale}x");

            doc.pointer_down(5., 10., Button::Main, 0);
            assert_eq!(doc.value(slider).as_deref(), Some("0"));
            doc.pointer_move(128., 10., 0);
            doc.pointer_up(128., 10., Button::Main, 0);
            assert_eq!(doc.value(slider).as_deref(), Some("100"));
            doc.key_down("ArrowLeft", 0, false);
            doc.key_up("ArrowLeft", 0);
            assert_eq!(doc.value(slider).as_deref(), Some("99"));

            let y = doc.rect(wide).unwrap()[1] as f32 + 10.;
            doc.click_at(295., y);
            assert_eq!(doc.value(wide).as_deref(), Some("100"));
            doc.click_at(4., y);
            assert_eq!(doc.value(wide).as_deref(), Some("0"));
        }
    }
}

#[test]
fn small_caps_preserve_the_text_and_respect_synthesis() {
    for scale in [1., 2.] {
        let draw = |css: &str, text: &str| {
            let mut doc = load(
                &format!(
                    "<!doctype html><style>body{{margin:0;font:16px/30px Arial,Liberation Sans,DejaVu Sans,sans-serif}}\
                     span{{{css}}}</style><span>{text}</span>"
                ),
                scale,
            );
            let node = doc.select("span").unwrap();
            let image = doc.render_viewport();
            assert_eq!(doc.text_content(node), text);
            image.rgba
        };
        let small = draw("font-variant:small-caps", "two");
        let normal = draw("", "two");
        assert!(small != normal);
        let feature = draw("font-feature-settings:'smcp' 1", "two");
        assert!(draw("font-variant:small-caps;font-synthesis:none", "two") == feature);
        if feature == normal {
            assert!(small == draw("font-variant-caps:all-small-caps", "TWO"));
            assert!(small != draw("", "TWO"));
            assert!(draw("font-variant:small-caps", "TWO") == draw("", "TWO"));
            assert!(draw("font-variant:small-caps", "straße") != draw("", "straße"));
        }
    }
}

#[test]
fn a_slug_on_the_doctype_line_cannot_switch_the_parser_to_xml() {
    let doc = load(
        "<!DOCTYPE html><html><head><style>body{margin:0}p{margin:0;height:50px}</style>\
         <title>Doc</title></head><body><p id=content>Test</p><a href='#replace-indexhtml'>Link</a>\
         <template><b>Inert</b></template></body></html>",
        1.0,
    );
    let rect = doc.rect(doc.select("#content").unwrap()).unwrap();
    assert_eq!(rect, [0.0, 0.0, 400.0, 50.0]);
    assert!(doc.select("b").is_none());
}

#[test]
fn balancing_preserves_the_width_for_alignment_and_tracks_restyles() {
    let mut doc = load(
        "<!doctype html><style>body{margin:0;font:16px/24px monospace}\
         div{width:16.5ch} .balanced{text-wrap:balance} .pretty{text-wrap:pretty}\
         .center{text-align:center} .right{text-align:right}</style>\
         <div id=p>aaaa bbbb <span id=c>cccc</span> dddd</div>",
        1.0,
    );
    let p = doc.select("#p").unwrap();
    let c = doc.select("#c").unwrap();
    let ch = doc.rect(c).unwrap()[2] / 4.0;
    let width = doc.rect(p).unwrap()[2];
    let top = doc.rect(c).unwrap()[1];
    assert!((doc.rect(c).unwrap()[0] - ch * 10.0).abs() < 0.2);
    for (classes, x, y) in [
        ("balanced", 0.0, top + 24.0),
        ("balanced center", (width - 9.0 * ch) / 2.0, top + 24.0),
        ("balanced right", width - 9.0 * ch, top + 24.0),
        ("pretty", 0.0, top + 24.0),
        ("", ch * 10.0, top),
    ] {
        doc.set_attribute(p, "class", classes);
        doc.resolve();
        let r = doc.rect(c).unwrap();
        assert!(
            (r[0] - x).abs() < 0.2 && (r[1] - y).abs() < 0.2,
            "{classes}: {r:?}"
        );
        assert_eq!(doc.rect(p).unwrap()[2..], [width, 48.0]);
    }
}

#[test]
fn balancing_skips_a_forced_break_and_nowrap() {
    let doc = load(
        "<!doctype html><style>body{margin:0;font:16px/24px monospace}\
         div{width:16.5ch;text-wrap:balance}</style>\
         <div style='white-space:nowrap'>aaaa bbbb <span id=a>cccc</span> dddd</div>\
         <div>aaaa bbbb <span id=b>cccc</span><br>dddd</div>",
        1.0,
    );
    let rect = |id| doc.rect(doc.select(id).unwrap()).unwrap();
    assert!((rect("#a")[0] - rect("#b")[0]).abs() < 0.1);
    assert!((rect("#b")[1] - rect("#a")[1] - 24.0).abs() < 0.1);
}

fn image(style: &str, scale: f32) -> Image {
    load(
        &format!("<!doctype html><style>body{{margin:0}}div{{width:128px;height:64px;{style}}}</style><div></div>"),
        scale,
    )
    .render_viewport()
}

fn check(img: &Image, x: u32, y: u32, expected: [u8; 3], tolerance: u8) {
    let start = ((img.width * y + x) * 4) as usize;
    let pixel = &img.rgba[start..start + 3];
    assert!(
        pixel
            .iter()
            .zip(expected)
            .all(|(a, b)| a.abs_diff(b) <= tolerance),
        "{x},{y}: expected {expected:?}, got {pixel:?}"
    );
}

#[test]
fn gradients_use_the_tile_and_the_css_corner_line() {
    let tile = image(
        "background:linear-gradient(45deg,red,blue) 0 0/32px 32px",
        1.0,
    );
    for x in [0, 32, 64, 96] {
        check(&tile, x, 0, [127, 0, 127], 2);
    }
    let offset = image(
        "background:linear-gradient(90deg,red,blue) 80% 20%/64px 40px no-repeat",
        1.0,
    );
    check(&offset, 51, 4, [255, 255, 255], 0);
    check(&offset, 51, 5, [253, 0, 2], 2);
    check(&offset, 115, 44, [255, 255, 255], 0);
    let g = image("background:linear-gradient(to bottom right,red,blue)", 1.0);
    check(&g, 20, 46, [142, 0, 113], 2);
    let g = image(
        "background:radial-gradient(circle closest-corner at 40% 10%,red,blue)",
        1.0,
    );
    check(&g, 64, 32, [110, 0, 144], 2);
    for scale in [1, 2] {
        let g = image(
            "background:radial-gradient(circle 20px at 15px 30px,red 50%,blue 50%)",
            scale as f32,
        );
        check(&g, 23 * scale, 30 * scale, [255, 0, 0], 0);
        check(&g, 26 * scale, 30 * scale, [0, 0, 255], 0);
    }
}

#[test]
fn color_stops_and_interpolation_spaces() {
    for (stops, expected) in [
        ("red 40%,lime,blue 80%", [122, 132, 0]),
        ("red 60%,lime 30%,blue", [255, 0, 0]),
        ("red -10%,lime,blue 150%", [62, 192, 0]),
        ("red,blue 150%", [169, 0, 85]),
        ("red,0%,blue", [0, 0, 255]),
        ("red,100%,blue", [255, 0, 0]),
    ] {
        let g = image(&format!("background:linear-gradient(90deg,{stops})"), 1.0);
        check(&g, 64, 32, expected, 3);
    }
    for (space, expected) in [
        ("oklab", [139, 83, 163]),
        ("hsl", [253, 0, 255]),
        ("hsl longer hue", [0, 255, 4]),
        ("srgb-linear", [186, 0, 188]),
    ] {
        let g = image(
            &format!("background:linear-gradient(90deg in {space},red,blue)"),
            1.0,
        );
        check(&g, 64, 32, expected, 4);
    }
}

#[test]
fn repeated_radial_phase_and_degenerate_gradients() {
    let g = image(
        "background:repeating-radial-gradient(circle,red 5px,blue 20px)",
        1.0,
    );
    check(&g, 64, 32, [73, 0, 182], 3);
    for gradient in [
        "repeating-linear-gradient(90deg,red 25%,blue 25%)",
        "radial-gradient(circle 0px,red,blue)",
    ] {
        let g = image(&format!("background:{gradient}"), 1.0);
        check(&g, 64, 32, [0, 0, 255], 0);
    }
}

#[test]
fn backgrounds_blend_locally_and_shadows_inherit_current_color() {
    let g = image(
        "background:linear-gradient(red,red),blue;background-blend-mode:multiply",
        1.0,
    );
    check(&g, 40, 30, [0, 0, 0], 0);
    let g = image(
        "background:linear-gradient(red,red);background-blend-mode:multiply",
        1.0,
    );
    check(&g, 40, 30, [255, 0, 0], 0);
    let g = image(
        "background:blue;color:#a50120;filter:drop-shadow(8px 6px)",
        1.0,
    );
    check(&g, 130, 20, [165, 1, 32], 0);
}

#[test]
fn luminance_masks_apply_premultiplied_coverage_across_tiles() {
    let g = image(
        "width:360px;background:black;mask-image:linear-gradient(90deg,#000 25%,#fff 25% 50%,#fff8 50% 75%,red 75%);mask-mode:luminance",
        1.0,
    );
    for (x, value) in [(40, 255), (120, 0), (255, 119), (256, 119), (300, 201)] {
        check(&g, x, 24, [value; 3], 1);
    }
}

#[test]
fn hidden_contents_keep_the_box_and_rebuild_after_a_restyle() {
    for (display, font) in [
        ("block", ""),
        ("inline-block", ""),
        ("inline-block", "font:32px/56px serif"),
        ("flex", ""),
        ("grid", ""),
    ] {
        let mut doc = load(
            &format!(
                "<!doctype html><style>body{{margin:0;{font}}}main{{display:{display};width:100px;background:blue;padding:4px}}\
             .hide{{content-visibility:hidden}}div{{background:red;width:40px;height:22px}}\
             main::after{{content:'test'}}</style><main><div></div></main>"
            ),
            1.0,
        );
        let host = doc.select("main").unwrap();
        let child = doc.select("div").unwrap();
        let before = doc.rect(child).unwrap();
        let orig = doc.rect(host).unwrap();
        for _ in 0..2 {
            doc.set_attribute(host, "class", "hide");
            doc.resolve();
            let hidden = doc.rect(host).unwrap();
            assert_eq!(hidden[2..], [108.0, 8.0], "{display}");
            assert!(
                doc.rect(child).unwrap_or_default() == [0.0; 4],
                "{display} {:?}",
                doc.rect(child)
            );
            // An empty inline-block sits on the line baseline, which depends
            // on the font. Sample inside its padding, even when it moves.
            check(
                &doc.render_viewport(),
                hidden[0] as u32 + 6,
                hidden[1] as u32 + 6,
                [0, 0, 255],
                0,
            );
            doc.set_attribute(host, "class", "");
            doc.resolve();
            assert_eq!(doc.rect(child).unwrap(), before);
            assert_eq!(doc.rect(host).unwrap(), orig);
            check(
                &doc.render_viewport(),
                before[0] as u32 + 2,
                before[1] as u32 + 2,
                [255, 0, 0],
                0,
            );
        }
    }
}

#[test]
fn unknown_input_types_use_the_text_field_size() {
    let doc = load(
        "<!doctype html><style>input{display:block;max-width:128px}</style>\
        <input type=text id=a><input type='' id=b><input type=invalid id=c><input type=TEXT id=d>",
        1.0,
    );
    let rect = |sel| doc.rect(doc.select(sel).unwrap()).unwrap();
    for sel in ["#b", "#c", "#d"] {
        assert_eq!(rect(sel)[2..], rect("#a")[2..], "{sel}");
    }
}

#[cfg(target_os = "macos")]
fn glyph_page() -> Doc {
    let mut options = Options::new("/nonexistent", "index.html");
    options.viewport = (260, 48);
    options.fonts.system = true;
    Doc::load(
        "<!doctype html><style>body{margin:0;background:white;font:18px/32px Arial}\
         div{padding-left:8px}</style><div><span>Text at a quarter pixel</span></div>",
        &options,
    )
}

#[cfg(target_os = "macos")]
#[test]
fn fractional_content_origins_survive_relayout_of_an_ancestor() {
    let mut doc = glyph_page();
    let body = doc.select("body").unwrap();
    let first = doc.render_viewport().rgba;
    doc.set_attribute(body, "style", "padding-left:0.25px");
    doc.resolve();
    let moved = doc.render_viewport().rgba;
    assert!(
        moved != first,
        "the rounded border box lost the glyph phase"
    );
    doc.set_attribute(body, "style", "padding-left:0");
    doc.resolve();
    assert!(first == doc.render_viewport().rgba);
}

#[cfg(target_os = "macos")]
#[test]
fn inherited_smoothing_changes_the_mask_and_can_be_overridden() {
    let mut doc = glyph_page();
    let body = doc.select("body").unwrap();
    let child = doc.select("span").unwrap();
    let first = doc.render_viewport().rgba;
    doc.set_attribute(body, "style", "-webkit-font-smoothing:antialiased");
    doc.resolve();
    let gray = doc.render_viewport().rgba;
    assert!(gray != first, "the new smoothing mode reused the old masks");
    doc.set_attribute(child, "style", "-webkit-font-smoothing:auto");
    doc.resolve();
    assert!(first == doc.render_viewport().rgba);
}

#[cfg(target_os = "macos")]
#[test]
fn fluid_type_keeps_the_viewport_fraction_until_shaping() {
    let mut options = Options::new("/nonexistent", "index.html");
    options.viewport = (390, 844);
    let doc = Doc::load(
        "<!doctype html><p style='font-size:calc(16px + .35vw)'>Fluid type</p>",
        &options,
    );
    let value = doc.style(doc.select("p").unwrap(), "font-size");
    let size = value.trim_end_matches("px").parse::<f32>().unwrap();
    assert!((size - 17.365).abs() < 0.001, "{value}");
}

#[test]
fn gradient_border_preserves_the_source_and_optional_middle_slice() {
    for scale in [1., 2.] {
        let border = |slice: &str| {
            image(
                &format!(
                    "background:blue;border:4px solid transparent;box-sizing:border-box;\
             border-image:linear-gradient(to right,red 50%,lime 50%) {slice}"
                ),
                scale,
            )
        };
        let px = |v: u32| v * scale as u32;
        let frame = border("1");
        check(&frame, px(2), px(32), [255, 0, 0], 0);
        check(&frame, px(125), px(32), [0, 255, 0], 0);
        check(&frame, px(20), px(2), [255, 0, 0], 0);
        check(&frame, px(20), px(32), [0, 0, 255], 0);
        let filled = border("1 fill");
        check(&filled, px(20), px(32), [255, 0, 0], 0);
        check(&filled, px(100), px(32), [0, 255, 0], 0);
        let auto = border("12 / auto");
        check(&auto, px(10), px(32), [255, 0, 0], 0);
        check(&auto, px(13), px(32), [0, 0, 255], 0);
    }
}

#[test]
fn flat_transforms_compose_depth_before_projection() {
    let y = image("background:red;transform:rotateY(60deg)", 1.);
    let x = image("background:red;rotate:x 60deg", 1.);
    for (a, b, c) in [
        (31, 15, [255; 3]),
        (32, 16, [255, 0, 0]),
        (95, 47, [255, 0, 0]),
        (96, 48, [255; 3]),
    ] {
        check(&y, a, 32, c, 0);
        check(&x, 64, b, c, 0);
    }
    let undo = image(
        "background:red;transform:rotateX(90deg) rotateX(-90deg)",
        1.,
    );
    assert!(undo.rgba == image("background:red", 1.).rgba);
    let empty = image("", 1.);
    for transform in [
        "perspective(100px) translateZ(120px)",
        "scaleZ(0)",
        "scaleX(0)",
    ] {
        let hidden = image(&format!("background:red;transform:{transform}"), 1.);
        assert!(hidden.rgba == empty.rgba, "{transform}");
    }
}

#[test]
fn gradient_border_outsets_survive_culling_and_opacity() {
    for (left, x) in [(20, 14), (-130, 4)] {
        let out = image(
            &format!(
                "position:absolute;top:20px;left:{left}px;box-sizing:border-box;opacity:.5;\
             border:4px solid transparent;border-image:linear-gradient(red,red) 1 / 4px / 8px"
            ),
            1.,
        );
        check(&out, x, 36, [255, 128, 128], 1);
    }
}

#[test]
fn collapsed_row_rules_stay_one_pixel_thick_at_fractional_origins() {
    for top in ["0", "0.25", "0.75"] {
        let img = load(&format!(
            "<!doctype html><style>body{{margin:0}}table{{position:absolute;top:{top}px;border-collapse:collapse}}\
             td{{width:80px;height:30px;padding:0;border-bottom:1px solid red}}</style>\
             <table><tr><td></td></tr><tr><td></td></tr></table>"
        ),1.).render_viewport();
        let red = img
            .rgba
            .chunks_exact(img.width as usize * 4)
            .filter(|row| row[48..51] == [255, 0, 0])
            .count();
        assert_eq!(red, 2, "top: {top}px");
    }
}

#[test]
fn invisible_inline_borders_dont_expand_backgrounds() {
    let draw = |border: &str| {
        load(
            &format!(
                "<!doctype html><style>body{{margin:20px;font:16px/24px monospace}}\
         span{{background:red;color:red;border:{border}}}</style><span>sample</span>"
            ),
            1.,
        )
        .render_viewport()
        .rgba
    };
    let reference = draw("0");
    assert!(reference != draw("6px solid red"));
    for hidden in ["none", "6px none", "6px hidden"] {
        assert!(reference == draw(hidden), "{hidden}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn multiline_text_keeps_the_fraction_until_the_last_snap() {
    let page = |markup: &str| {
        let mut options = Options::new("/nonexistent", "index.html");
        options.viewport = (160, 100);
        options.fonts.system = true;
        Doc::load(&format!(
            "<!doctype html><style>body{{margin:0}}div{{position:absolute;font:16px/20.25px Arial}}</style>{markup}"),
            &options).render_viewport().rgba
    };
    let lines = page("<div style='top:.25px'>Hx<br>Hx<br>Hx</div>");
    let individual = page(
        "<div style='top:.25px'>Hx</div><div style='top:20.5px'>Hx</div><div style='top:40.75px'>Hx</div>",
    );
    assert!(lines == individual);
    let zero = page("<div style='top:0'>Hx</div>");
    assert!(zero == page("<div style='top:.484375px'>Hx</div>"));
    assert!(zero != page("<div style='top:.5px'>Hx</div>"));
}

#[test]
fn centering_inline_flex_items_drops_half_a_layout_unit_before_baseline_alignment() {
    let doc = load(
        "<!doctype html><style>body{margin:0;font:16px/20px monospace}\
         span{display:inline-flex;align-items:center;height:30.03125px}\
         b{width:10px;height:26px}#odd span{height:30.046875px}</style>\
         <div id=even><span><b></b></span></div><div id=odd><span><b></b></span></div>",
        1.,
    );
    let height = |id| doc.rect(doc.select(id).unwrap()).unwrap()[3];
    assert!(height("#even") > 30.1);
    assert_eq!(height("#even"), height("#odd"));
}

#[test]
fn backdrop_blur_extends_the_viewport_edge_without_a_white_halo() {
    let img = load(
        "<!doctype html><style>body{margin:0;background:#0a0a0a}\
         div{height:56px;backdrop-filter:blur(14px);background:rgba(10,10,10,.82)}</style><div></div>",
        1.,
    ).render_viewport();
    for (x, y) in [(0, 0), (60, 1), (200, 2), (399, 34), (380, 54)] {
        check(&img, x, y, [10; 3], 1);
    }
}

#[test]
fn opaque_gradients_keep_sub_byte_precision_between_stops() {
    let ramp = image("background:linear-gradient(90deg,red,blue)", 1.0);
    // Blue at this sample is 16.93. Adjacent rows use different
    // thresholds, including at the next repeat of the 8px pattern.
    for y in [0, 8, 56] {
        check(&ramp, 8, y, [238, 0, 16], 0);
        check(&ramp, 8, y + 1, [238, 0, 17], 0);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn inline_text_snaps_relative_to_fractional_padding() {
    let paint = |top: &str, pad: &str| {
        load(
            &format!(
                "<!doctype html><style>body{{margin:0}}div{{position:absolute;top:{top}px;\
                font:16px/24px monospace}}span{{padding-top:{pad}px}}</style><div><span>Hx</span></div>"
            ),
            1.0,
        )
        .render_viewport()
        .rgba
    };
    assert!(paint("0", "0") == paint(".6", ".25"));
    assert!(paint(".6", "0") != paint(".6", ".25"));
    assert!(paint(".9", ".25") == paint("1", "0"));
}

#[test]
fn fractional_text_origins_keep_the_decoration_on_one_row() {
    let rows = |top: &str| {
        let im = load(
            &format!(
                "<!doctype html><style>body{{margin:0;background:white}}div{{position:absolute;\
                 color:transparent;top:{top}px;font:17px/24px monospace;text-decoration:underline blue 1px;\
                 text-underline-offset:3px}}</style><div>HHHH</div>"
            ),
            1.0,
        )
        .render_viewport();
        let rows: Vec<_> = im
            .rgba
            .chunks_exact(4 * im.width as usize)
            .enumerate()
            .filter(|(_, row)| row[4] < 255)
            .map(|(y, row)| (y, row[4]))
            .collect();
        assert_eq!(rows.len(), 1, "top {top}, rows {rows:?}");
        assert_eq!(rows[0].1, 0);
        rows[0].0
    };
    assert_eq!(rows("0"), rows(".25"));
    assert_eq!(rows(".75"), rows("0") + 1);
}

#[cfg(target_os = "macos")]
#[test]
fn variable_font_widths_retain_fractional_design_units() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/base-docs-theme/src");
    let mut options = Options::new(root, "index.html");
    options.viewport = (640, 120);
    let mut doc = Doc::load(
        "<!doctype html><style>@font-face{font-family:Inter;src:url(/fonts/inter.woff2);\
         font-weight:100 900} p{display:inline-block;font:40px/64px Inter;font-kerning:none}\
         </style><p>HHHHHHHHHHHHHHHH</p>",
        &options,
    );
    let word = doc.select("p").unwrap();
    for (weight, reference) in [
        (450, 476.03125),
        (600, 477.203125),
        (700, 478.0),
        (750, 478.46875),
    ] {
        doc.set_attribute(word, "style", &format!("font-weight:{weight}"));
        doc.resolve();
        let width = doc.rect(word).unwrap()[2];
        assert!((width - reference).abs() < 0.02, "{weight}: {width}");
    }
}

#[test]
fn gradient_hints_and_nonlinear_spaces_preserve_the_ends() {
    let hinted = image("background:linear-gradient(90deg,red,25%,blue)", 1.0);
    check(&hinted, 0, 0, [251, 0, 3], 1);
    check(&hinted, 10, 0, [182, 0, 72], 1);
    check(&hinted, 96, 0, [35, 0, 219], 1);
    for space in ["srgb-linear", "xyz"] {
        let ramp = image(
            &format!("background:linear-gradient(90deg in {space},red,blue)"),
            1.0,
        );
        check(&ramp, 0, 0, [254, 0, 12], 1);
        check(&ramp, 127, 0, [13, 0, 255], 1);
    }
}

#[test]
fn gradient_dither_respects_transparency_and_conic_seams() {
    let alpha = image("background:linear-gradient(90deg,red,transparent)", 1.0);
    check(&alpha, 0, 0, [255, 1, 1], 1);
    check(&alpha, 64, 0, [255, 128, 128], 1);
    let sweep = image("background:conic-gradient(red,lime,blue,red)", 1.0);
    check(&sweep, 64, 0, [253, 2, 0], 1);
    check(&sweep, 63, 0, [253, 0, 2], 1);
    check(&sweep, 64, 63, [0, 129, 126], 1);
}

#[test]
fn conic_centres_resolve_lengths_in_css_pixels_before_scaling() {
    for scale in [1., 1.5, 2.] {
        for ramp in ["conic-gradient", "repeating-conic-gradient"] {
            let render = |at: &str| {
                image(
                    &format!("background:{ramp}(at {at},red 0deg 30deg,lime 30deg 90deg)"),
                    scale,
                )
            };
            let percent = render("25% 75%");
            for at in ["32px 48px", "calc(50% - 32px) calc(50% + 16px)"] {
                assert!(
                    render(at).rgba == percent.rgba,
                    "{ramp} at {at} with scale {scale}"
                );
            }
        }
    }
}

#[test]
fn translucent_radial_gradient_over_an_opaque_ramp_keeps_sub_byte_precision() {
    let page = "<!doctype html><style>body{margin:0}div{width:128px;height:64px;\
        background:radial-gradient(circle at 10% 20%,#47e,transparent 75%),\
        linear-gradient(to bottom right,#fa0,#5ae)}</style><div></div>";
    let img = load(page, 2.).render_viewport();
    check(&img, 19, 19, [75, 121, 228], 1);
    check(&img, 8, 19, [85, 124, 217], 1);
    check(&load(page, 1.).render_viewport(), 15, 10, [74, 121, 231], 1);
}

#[test]
fn translucent_gradient_preserves_a_dark_solid_backdrop() {
    let page = "<!doctype html><style>body{margin:0}div{width:128px;height:128px;\
        background:radial-gradient(circle at 32.5px 32.5px,#47e,transparent 75%),#111}</style><div></div>";
    check(&load(page, 1.).render_viewport(), 68, 0, [43, 70, 132], 1);
    check(&load(page, 2.).render_viewport(), 98, 0, [49, 82, 158], 1);
}
