//! Chromium decoration geometry. Transparent letters isolate the ink of
//! the decoration. Derive the row from a solid line in the same font.

use krate_doc::{Doc, Image, Options};

fn draw(style: &str) -> Image {
    draw_at(style, 1.0)
}

fn draw_at(style: &str, scale: f32) -> Image {
    draw_text(style, scale, "HHHHHHHHHHHHHHHHHH")
}

fn draw_text(style: &str, scale: f32, text: &str) -> Image {
    draw_css(style, scale, text, "")
}

fn draw_css(style: &str, scale: f32, text: &str, css: &str) -> Image {
    let mut opts = Options::new("", "index.html");
    opts.scale = scale;
    opts.viewport = (320, 96);
    Doc::load(
        &format!(
            "<!doctype html><style>body{{margin:0;background:white;color:transparent;
             font:16px/96px sans-serif;text-decoration:{style} blue;{css}}}
             </style>{text}"
        ),
        &opts,
    )
    .render_viewport()
}

fn ink(image: &Image, x: usize, y: usize) -> u8 {
    let i = 4 * (x + image.width as usize * y);
    image.rgba[i + 2].saturating_sub(image.rgba[i])
}

fn rows(image: &Image) -> Vec<usize> {
    (0..image.height as usize)
        .filter(|&y| (0..48).any(|x| ink(image, x, y) > 16))
        .collect()
}

#[test]
fn double_strokes_are_pixel_aligned_on_both_sides_and_across_text() {
    for (line, delta) in [("underline", 3), ("overline", -3), ("line-through", 3)] {
        let solid = rows(&draw(&format!("{line} solid 1.5px")));
        let top = solid[0];
        let other = top.checked_add_signed(delta).unwrap();
        assert_eq!(solid, [top, top + 1]);
        let double = draw(&format!("{line} double 1.5px"));
        let mut expected = [top, top + 1, other, other + 1];
        expected.sort_unstable();
        assert_eq!(rows(&double), expected);
        for y in expected {
            assert_eq!(ink(&double, 4, y), 255);
        }
    }
}

#[test]
fn dotted_and_dashed_patterns_use_whole_units() {
    for unit in 1..=3 {
        let image = draw(&format!("underline dotted {unit}px"));
        let lines = rows(&image);
        assert_eq!(lines.len(), unit);
        for y in lines {
            for x in 0..36 {
                let expected = if x / unit % 2 == 0 { 255 } else { 0 };
                assert_eq!(ink(&image, x, y), expected);
            }
        }
    }
    let image = draw("underline dashed 3px");
    let lines = rows(&image);
    assert_eq!(lines.len(), 3);
    for y in lines {
        assert_eq!(ink(&image, 0, y), 255);
        assert_eq!(ink(&image, 5, y), 255);
        assert_eq!(ink(&image, 7, y), 0);
    }
}

#[test]
fn a_wave_extends_away_from_the_text_and_keeps_its_period() {
    for (line, offset) in [("underline", 4), ("overline", -4), ("line-through", 0)] {
        let top = rows(&draw(&format!("{line} solid 3px")))[0];
        let centre = top.checked_add_signed(offset).unwrap();
        let wave = draw(&format!("{line} wavy 3px"));
        let lines = rows(&wave);
        assert!((8..=11).contains(&lines.len()), "{line}: {lines:?}");
        // Chromium 161 paints a period of 15 pixels for a 3px wave.
        for start in [0, 15, 30] {
            assert!(ink(&wave, start + 3, centre + 3) > 200);
            assert!(ink(&wave, start + 3, centre - 3) < 16);
            assert!(ink(&wave, start + 11, centre - 3) > 200);
        }
    }
}

#[test]
fn decoration_geometry_is_resolved_before_device_scaling() {
    for (width, thickness, delta) in [("auto", 2, 6), ("1.5px", 4, 6), ("3px", 6, 8)] {
        let image = draw_at(&format!("underline double {width}"), 2.0);
        let lines = rows(&image);
        let top = lines[0];
        let first = top..top + thickness;
        let second = top + delta..top + delta + thickness;
        assert_eq!(lines, first.chain(second).collect::<Vec<_>>(), "{width}");
    }
    let image = draw_at("underline dotted 2px", 2.0);
    let lines = rows(&image);
    assert_eq!(lines.len(), 4);
    for y in lines {
        for x in 0..48 {
            let expected = if x / 4 % 2 == 0 { 255 } else { 0 };
            assert_eq!(ink(&image, x, y), expected);
        }
    }
}

#[test]
fn a_short_run_too_small_for_two_dashes_gets_one_full_stroke() {
    let solid = draw_text("underline solid 8px", 1.0, "HH");
    let dashed = draw_text("underline dashed 8px", 1.0, "HH");
    let lines = rows(&solid);
    assert_eq!(lines.len(), 8);
    assert_eq!(rows(&dashed), lines);
    for y in lines {
        let width = (0..48).take_while(|&x| ink(&solid, x, y) > 0).count();
        // A dash is 16px. The final fractional column can differ,
        // but the part beyond the first dash must remain solid.
        assert!((1..=32).contains(&width));
        for x in 0..width - 1 {
            assert_eq!(ink(&dashed, x, y), 255);
        }
    }
}

#[test]
fn ink_skipping_uses_descender_outlines_and_can_be_disabled_per_span() {
    let text = "HHpgqyjHH";
    let wrapped = "HH<span style='text-decoration-skip-ink:none'>pgqyj</span>HH";
    for style in ["solid", "double", "wavy"] {
        let line = format!("underline {style} 2px");
        let render = |body, extra| draw_css(&line, 1.0, body, &format!("font-size:32px;{extra}"));
        let skipped = render(text, "");
        let full = render(text, "text-decoration-skip-ink:none");
        let child = render(wrapped, "");
        let mut removed = 0;
        for y in 0..96 {
            for x in 0..320 {
                let (a, b) = (ink(&skipped, x, y), ink(&full, x, y));
                if b > 180 && a < 16 {
                    removed += 1;
                }
                // The gap must not restart the pattern or shift another stroke.
                assert!(a.abs_diff(b) <= 2 || a < 16, "{style} at {x},{y}");
                assert!(ink(&child, x, y).abs_diff(b) <= 2, "{style} at {x},{y}");
            }
        }
        assert!(removed > 10, "{style} should skip ink");
    }
}

#[test]
fn skip_ink_leaves_strikethroughs_and_distant_underlines_alone() {
    for (line, offset) in [
        ("line-through 3px", ""),
        ("underline 2px", "text-underline-offset:24px"),
    ] {
        let full = draw_css(
            line,
            1.0,
            "HpgqyjH",
            &format!("{offset};text-decoration-skip-ink:none"),
        );
        let normal = draw_css(line, 1.0, "HpgqyjH", offset);
        assert!(!rows(&normal).is_empty());
        assert!(normal.rgba == full.rgba);
    }
}

#[test]
fn automatic_dash_thickness_matches_pixel_coverage_at_12_and_32px() {
    for (font_size, width) in [(12, 1), (32, 3)] {
        for line in ["underline", "overline"] {
            let render = |thickness| {
                draw_css(
                    &format!("{line} dashed {thickness}"),
                    1.0,
                    "HHHHHHHH",
                    &format!("font-size:{font_size}px"),
                )
            };
            let automatic = render("auto");
            let explicit = render(&format!("{width}px"));
            assert_eq!(rows(&automatic).len(), width);
            assert!(automatic.rgba == explicit.rgba);
        }
    }
}

#[test]
fn a_one_device_pixel_wave_keeps_hairline_coverage() {
    // At 1x Chromium rasterizes a 1px wave as a hairline, covering
    // about one row per column. At 2x it strokes the full curve.
    for scale in [1, 2] {
        let wave = draw_at("underline wavy 1px", scale as f32);
        let columns = 70 * scale;
        let mut coverage = 0;
        for y in rows(&wave) {
            for x in 0..columns {
                coverage += usize::from(ink(&wave, x, y));
            }
        }
        let straight = columns * scale * 255;
        if scale == 1 {
            assert!(coverage * 10 > straight * 8 && coverage < straight * 11 / 10);
        } else {
            assert!(coverage > straight * 11 / 10);
        }
    }
}

#[test]
fn automatic_skip_ink_keeps_underlines_continuous_under_ideographs() {
    let text = "漢字かな";
    let line = "underline solid 1px";
    let offset = "text-underline-offset:-1px";
    let normal = draw_css(line, 1.0, text, offset);
    let full = draw_css(
        line,
        1.0,
        text,
        &format!("{offset};text-decoration-skip-ink:none"),
    );
    assert!(normal.rgba == full.rgba);
}

#[test]
fn changing_inherited_skip_ink_repaints_the_decoration() {
    let mut opts = Options::new("", "index.html");
    opts.viewport = (320, 96);
    let mut doc = Doc::load(
        "<!doctype html><style>body{margin:0;font:32px/96px sans-serif;background:white}
         span{color:transparent;text-decoration:underline solid blue 2px}</style>
         <body><span>HHpgqyHH</span>",
        &opts,
    );
    let body = doc.select("body").unwrap();
    let normal = doc.render_viewport();
    doc.set_attribute(body, "style", "text-decoration-skip-ink:none");
    doc.resolve();
    let full = doc.render_viewport();
    assert!(normal.rgba != full.rgba);
    doc.set_attribute(body, "style", "text-decoration-skip-ink:all");
    doc.resolve();
    assert!(normal.rgba == doc.render_viewport().rgba);
}

fn stroke_text(style: &str, html: &str) -> Image {
    draw_css(
        "none",
        1.0,
        html,
        &format!("font-size:48px;color:blue;{style}"),
    )
}

fn red_blue(image: &Image) -> (usize, usize) {
    let mut result = (0, 0);
    for pixel in image.rgba.chunks_exact(4) {
        result.0 += usize::from(pixel[0].saturating_sub(pixel[2]) > 100);
        result.1 += usize::from(pixel[2].saturating_sub(pixel[0]) > 100);
    }
    result
}

#[test]
fn text_stroke_follows_glyph_outlines_even_with_a_transparent_fill() {
    let stroke = "-webkit-text-stroke:red 2px;-webkit-text-fill-color:transparent";
    let outlined = stroke_text(stroke, "HHH");
    let (red, blue) = red_blue(&outlined);
    assert!(red > 100 && blue == 0);
    let separate = stroke_text(
        "-webkit-text-stroke-color:red;-webkit-text-stroke-width:2px;color:transparent",
        "HHH",
    );
    assert!(outlined.rgba == separate.rgba);
    let inherited = stroke_text(stroke, "<span>HHH</span>");
    assert!(inherited.rgba == outlined.rgba);
    let reset = stroke_text(
        stroke,
        "<span style='-webkit-text-stroke-width:0'>HHH</span>",
    );
    assert_eq!(red_blue(&reset), (0, 0));
}

#[test]
fn text_paint_order_places_the_stroke_on_either_side_of_the_fill() {
    let image = |order| {
        stroke_text(
            &format!("-webkit-text-stroke:4px red;paint-order:{order}"),
            "HHH",
        )
    };
    let normal = image("normal");
    let behind = image("stroke fill");
    let (red, blue) = red_blue(&normal);
    let (less_red, more_blue) = red_blue(&behind);
    assert!(red > less_red && blue < more_blue);
    assert!(normal.rgba == image("fill stroke").rgba);
    assert!(behind.rgba == image("markers stroke").rgba);
}

#[test]
fn text_stroke_width_keywords_scale_with_the_font() {
    // Chromium computes the three keywords as 1, 3 and 5 times 1/48 em.
    for (name, px) in [("thin", 1), ("medium", 3), ("thick", 5)] {
        let keyword = stroke_text(&format!("-webkit-text-stroke:{name} red"), "HH");
        let explicit = stroke_text(&format!("-webkit-text-stroke:{px}px red"), "HH");
        assert!(keyword.rgba == explicit.rgba, "{name}");
    }
    let medium = stroke_text("font-size:16px;-webkit-text-stroke:medium red", "HH");
    let explicit = stroke_text("font-size:16px;-webkit-text-stroke:1px red", "HH");
    assert!(medium.rgba == explicit.rgba);
}

#[test]
fn wrapped_latin_words_in_rtl_align_without_a_trailing_space() {
    let render = |dir, align, text| {
        let mut opts = Options::new("", "index.html");
        opts.viewport = (128, 120);
        Doc::load(
            &format!(
                "<!doctype html><style>body{{margin:0;background:white;direction:{dir}}}
                 div{{font:16px/20px sans-serif;width:128px;text-align:{align}}}
                 </style><div>{text}</div>"
            ),
            &opts,
        )
        .render_viewport()
    };
    for text in [
        "One two three four five",
        "One <span>two three</span> four five",
        "<span dir=ltr>One two three four five</span>",
    ] {
        for (rtl, ltr) in [("start", "right"), ("end", "left"), ("center", "center")] {
            let actual = render("rtl", rtl, text);
            let expected = render("ltr", ltr, text);
            assert!(actual.rgba == expected.rgba, "{text} with {rtl}");
        }
    }
}

#[test]
fn hanging_rtl_spaces_do_not_shorten_the_wrong_end_of_an_underline() {
    let render = |dir, align| {
        draw_css(
            "underline solid 2px",
            1.0,
            "One two three four five",
            &format!("width:88px;line-height:18px;direction:{dir};text-align:{align}"),
        )
    };
    let ltr = render("ltr", "right");
    let rtl = render("rtl", "start");
    assert!(rows(&rtl).len() >= 4);
    assert!(ltr.rgba == rtl.rgba);
}
