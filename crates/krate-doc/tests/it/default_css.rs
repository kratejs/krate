//! Chromium default styles and the native controls drawn over them.

use krate_doc::{Doc, Options, Scheme};

fn load(body: &str) -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (400, 240);
    Doc::load(
        &format!("<!doctype html><body style='margin:0'>{body}"),
        &opts,
    )
}

#[test]
fn system_colours_follow_the_schemes_the_page_supports() {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.scheme = Scheme::Dark;
    let mut doc = Doc::load(
        "<!doctype html><style>
         @media (prefers-color-scheme:dark) { #media { color: red } }
         #dual { color-scheme:light dark; color:CanvasText; background:Canvas }
         #dark { color-scheme:only dark; color:ButtonText; background:ButtonFace }
         #light { color-scheme:only light; color:FieldText; background:Field }
         #normal { color-scheme:normal; color:light-dark(black,white) }
         </style><h1>Tasks</h1><button>Add</button><input><i id=media></i>
         <div id=dual><input><b id=normal></b></div>
         <div id=dark><span id=light></span></div>",
        &opts,
    );
    let black = "rgb(0, 0, 0)";
    let white = "rgb(255, 255, 255)";
    for scheme in [Scheme::Dark, Scheme::Light, Scheme::Dark] {
        doc.set_scheme(scheme);
        doc.resolve();
        let style = |sel: &str, key: &str| doc.style(doc.select(sel).unwrap(), key);
        let dark = scheme == Scheme::Dark;
        for sel in ["h1", "button", "body > input", "#light", "#normal"] {
            assert_eq!(style(sel, "color"), black, "{sel}");
        }
        assert_eq!(style("body > input", "background-color"), white);
        assert_eq!(style("button", "background-color"), "rgb(239, 239, 239)");
        assert_eq!(style("#dark", "color"), white);
        assert_eq!(style("#dark", "background-color"), "rgb(107, 107, 107)");
        assert_eq!(style("#light", "background-color"), white);
        assert_eq!(
            style("#media", "color"),
            if dark { "rgb(255, 0, 0)" } else { black }
        );
        assert_eq!(style("#dual", "color"), if dark { white } else { black });
        assert_eq!(
            style("#dual input", "color"),
            if dark { white } else { black }
        );
        assert_eq!(
            style("#dual", "background-color"),
            if dark { "rgb(18, 18, 18)" } else { white }
        );
    }
}

#[test]
fn control_metrics_fall_back_to_the_average_of_a_subset_font() {
    // The bundled Bullet font has space but no x or zero. Its OS/2
    // average is 515 units per 1024, or 8.047px at 16px.
    let d = load(
        "<style>input{display:block;font:16px Bullet}</style>\
         <input id=a size=1><input id=b size=11>",
    );
    let width = |id: &str| d.rect(d.select(id).unwrap()).unwrap()[2];
    assert_eq!(width("#b") - width("#a"), 81.0);
}

#[cfg(target_os = "macos")]
#[test]
fn mac_text_and_form_metrics() {
    // Chromium on macOS uses Arial for controls and adds extra ascent to
    // the three legacy families used by its generic fonts.
    let doc = load(
        "<style>input,select,textarea{display:block}</style>\
         <input id=a><textarea id=t></textarea><select id=s><option>One</option></select>\
         <input id=b size=21 style='font:16px Helvetica;padding:0;border:0'>\
         <div id=x style='font:20px Times'>Text</div>\
         <div id=y style='font:20px Courier'>Text</div>\
         <div id=z style='font:20px Arial'>Text</div>",
    );
    let rect = |sel: &str| doc.rect(doc.select(sel).unwrap()).unwrap();
    assert_eq!(rect("#a")[2..], [153.0, 21.0]);
    assert_eq!(rect("#t")[3], 36.0);
    assert_eq!(rect("#s")[2..], [48.0, 19.0]);
    assert_eq!(rect("#b")[2..], [174.0, 18.0]);
    assert_eq!(rect("#x")[3], 23.0);
    assert_eq!(rect("#y")[3], 23.0);
    assert_eq!(rect("#z")[3], 23.0);
}

fn sample(doc: &mut Doc, x: u32, y: u32) -> [u8; 3] {
    let image = doc.render_viewport();
    let at = ((y * image.width + x) * 4) as usize;
    image.rgba[at..at + 3].try_into().unwrap()
}

#[test]
fn inherited_accent_repaints_the_native_controls() {
    let mut d = load(
        "<style>input,progress{position:absolute;margin:0;top:0}</style>\
         <main style='accent-color:#f00'>\
         <input type=checkbox checked style='color:#0f0;left:0'>\
         <input type=radio checked style='left:20px'>\
         <input type=range value=50 style='left:40px'>\
         <progress value='.5' style='left:180px'></progress></main>",
    );
    let main = d.select("main").unwrap();
    for (css, color) in [
        ("accent-color:red", [255, 0, 0]),
        ("accent-color:lime", [0, 255, 0]),
        ("accent-color:auto", [0, 117, 255]),
    ] {
        d.set_attribute(main, "style", css);
        d.resolve();
        for (x, y) in [(3, 3), (26, 6), (65, 8), (200, 8)] {
            assert_eq!(sample(&mut d, x, y), color, "{css} at {x} {y}");
        }
    }
}

#[test]
fn disabled_controls_and_contrasting_checkmarks() {
    let mut d = load(
        "<style>input{position:absolute;margin:0;top:0;color:lime;accent-color:currentColor}</style>\
         <input type=checkbox checked style='left:0'>\
         <input type=checkbox checked disabled style='left:20px'>\
         <input type=radio checked style='left:40px;color-scheme:dark;accent-color:auto'>\
         <input type=checkbox style='left:60px;color-scheme:dark'>",
    );
    assert_eq!(sample(&mut d, 3, 3), [0, 255, 0]);
    assert_eq!(sample(&mut d, 4, 8), [59, 59, 59]);
    assert_eq!(sample(&mut d, 23, 3), [209, 209, 209]);
    assert_eq!(sample(&mut d, 46, 6), [153, 200, 255]);
    assert_eq!(sample(&mut d, 66, 6), [59, 59, 59]);
}

#[test]
fn disabled_fieldset_spares_only_its_first_legend() {
    let mut d = load(
        "<style>fieldset{margin:0;padding:0;border:0} \
         input{position:absolute;top:0;margin:0;accent-color:red}</style>\
         <fieldset id=outer disabled>\
         <legend><span><input type=checkbox checked style='left:0'></span></legend>\
         <legend><input type=checkbox checked style='left:20px'></legend>\
         <fieldset disabled><legend><input type=checkbox checked style='left:40px'></legend>\
         <input type=checkbox checked style='left:60px'></fieldset></fieldset>",
    );
    let enabled = [255, 0, 0];
    let disabled = [209, 209, 209];
    assert_eq!(sample(&mut d, 3, 3), enabled);
    for x in [23, 43, 63] {
        assert_eq!(sample(&mut d, x, 3), disabled, "at {x}");
    }
    let outer = d.select("#outer").unwrap();
    d.remove_attribute(outer, "disabled");
    d.resolve();
    assert_eq!(sample(&mut d, 23, 3), enabled);
    assert_eq!(sample(&mut d, 43, 3), enabled);
    assert_eq!(sample(&mut d, 63, 3), disabled);
}

#[test]
fn a_legend_occupies_the_fieldset_border_and_leaves_a_gap_in_it() {
    let mut d = load(
        "<style>fieldset{margin:0;border:4px solid red;padding:6px;background:lime}\
         legend{font:16px/24px sans-serif}div{height:12px}</style>\
         <fieldset><div></div><legend>Label</legend></fieldset>",
    );
    let field = d.select("fieldset").unwrap();
    let legend = d.select("legend").unwrap();
    let child = d.select("div").unwrap();
    let r = d.rect(legend).unwrap();
    assert_eq!(r[0..2], [10.0, 0.0]);
    assert!(r[2] < 100.0 && r[3] == 24.0, "{r:?}");
    assert_eq!(d.rect(child).unwrap()[1], 30.0);
    assert_eq!(d.rect(field).unwrap()[3], 52.0);
    assert_eq!(sample(&mut d, 180, 8), [255; 3]);
    assert_eq!(sample(&mut d, 180, 11), [255, 0, 0]);
    assert_eq!(sample(&mut d, 10, 11), [0, 255, 0]);
    d.set_attribute(legend, "style", "height:32px;width:90px;margin-bottom:4px");
    d.resolve();
    assert_eq!(d.rect(legend).unwrap()[2..], [94.0, 32.0]);
    assert_eq!(d.rect(child).unwrap()[1], 42.0);
    assert_eq!(sample(&mut d, 180, 15), [255, 0, 0]);
    d.set_attribute(legend, "style", "display:none");
    d.resolve();
    assert_eq!(d.rect(child).unwrap()[1], 10.0);
    assert_eq!(d.rect(field).unwrap()[3], 32.0);
    assert_eq!(sample(&mut d, 180, 1), [255, 0, 0]);
}

#[test]
fn nested_fieldsets_keep_independent_legend_offsets() {
    let d = load(
        "<style>fieldset{margin:0;padding:6px;border:4px solid red}legend{line-height:24px}</style>\
         <fieldset id=a><legend>Outer</legend><fieldset id=b><legend id=l>Inner</legend>\
         <div style='height:12px'></div></fieldset></fieldset>",
    );
    let rect = |id| d.rect(d.select(id).unwrap()).unwrap();
    assert_eq!(rect("#a")[3], 92.0);
    assert_eq!(rect("#b")[1], 30.0);
    assert_eq!(rect("#l")[1], 30.0);
    assert_eq!(rect("div")[1], 60.0);
}

#[test]
fn disclosure_markers_preserve_the_line_height_and_reserve_a_gap() {
    let mut d = load(
        "<style>summary{font:16px/24px sans-serif}</style>\
         <details><summary><span>More</span></summary><div style='height:20px'></div></details>",
    );
    let details = d.select("details").unwrap();
    let summary = d.select("summary").unwrap();
    let span = d.select("span").unwrap();
    assert_eq!(d.rect(details).unwrap()[3], 24.0);
    for (font, height, start) in [(16, 24, 16.9375), (20, 32, 21.1875)] {
        d.set_attribute(details, "open", "");
        d.set_attribute(summary, "style", &format!("font:{font}px/{height}px serif"));
        d.resolve();
        assert_eq!(d.rect(details).unwrap()[3], f64::from(height) + 20.0);
        assert!((d.rect(span).unwrap()[0] - start).abs() < 0.025);
        d.remove_attribute(details, "open");
        d.resolve();
        assert_eq!(d.rect(details).unwrap()[3], f64::from(height));
        assert!((d.rect(span).unwrap()[0] - start).abs() < 0.025);
    }
}

#[test]
fn closed_details_excludes_text_nodes_next_to_its_summary() {
    let mut d = load(
        "<details style='font:16px/24px sans-serif'><summary>More</summary>Contents</details>",
    );
    let details = d.select("details").unwrap();
    assert_eq!(d.rect(details).unwrap()[3], 24.0);
    d.set_attribute(details, "open", "");
    d.resolve();
    assert_eq!(d.rect(details).unwrap()[3], 48.0);
    d.remove_attribute(details, "open");
    d.resolve();
    assert_eq!(d.rect(details).unwrap()[3], 24.0);
}

#[test]
fn an_empty_summary_still_has_a_marker_line() {
    let mut d = load(
        "<style>summary{font:16px/24px sans-serif}</style>\
         <details><summary></summary></details>",
    );
    let summary = d.select("summary").unwrap();
    assert_eq!(d.rect(summary).unwrap()[3], 24.0);
    d.set_attribute(summary, "style", "list-style:none");
    d.resolve();
    assert_eq!(d.rect(summary).unwrap()[3], 0.0);
}

#[test]
fn light_disabled_frames_blend_with_the_page() {
    let mut d = load(
        "<style>input,button,select{position:absolute;width:60px;height:26px;top:0}</style>\
         <button disabled style='left:0'></button><input disabled style='left:80px'>\
         <select disabled style='left:160px'></select>",
    );
    let body = d.select("body").unwrap();
    for (background, expected) in [
        ("white", [208, 238, 208, 248, 222, 250]),
        ("black", [70, 95, 47, 166, 33, 116]),
    ] {
        d.set_attribute(body, "style", &format!("margin:0;background:{background}"));
        d.resolve();
        for (x, value) in [0, 4, 80, 84, 160, 164].into_iter().zip(expected) {
            let rgb = sample(&mut d, x, 12);
            assert!(rgb.iter().all(|v| v.abs_diff(value) <= 1), "{x}: {rgb:?}");
        }
    }
}

#[test]
fn appearance_and_author_style_control_the_frame() {
    let mut d = load(
        "<style>input,button{position:absolute;margin:0;top:0} \
         #custom{appearance:none;background:#f0f;width:20px;height:20px;border:2px solid red} \
         button{background:#ff0;border:2px solid blue;width:40px;height:20px;left:60px}</style>\
         <input id=custom type=checkbox checked style='left:0'>\
         <input id=plain type=radio checked style='left:30px'>\
         <button></button><input id=field style='left:120px;width:80px'>",
    );
    assert_eq!(sample(&mut d, 0, 8), [255, 0, 0]);
    assert_eq!(sample(&mut d, 8, 8), [255, 0, 255]);
    assert_eq!(sample(&mut d, 60, 8), [0, 0, 255]);
    assert_eq!(sample(&mut d, 75, 8), [255, 255, 0]);
    assert_eq!(sample(&mut d, 120, 8), [118, 118, 118]);
    assert_eq!(sample(&mut d, 121, 8), [255, 255, 255]);
    let radio = d.select("#plain").unwrap();
    assert_eq!(d.rect(radio).unwrap()[2..], [13.0, 13.0]);
    d.set_attribute(radio, "style", "left:30px;appearance:none");
    d.resolve();
    assert_eq!(d.rect(radio).unwrap()[2..], [0.0, 0.0]);
    assert_eq!(sample(&mut d, 36, 6), [255, 255, 255]);
}

#[test]
fn invalid_input_types_paint_like_text_fields() {
    let mut d = load(
        "<style>input{position:absolute;top:0;width:80px;height:20px}</style>\
         <input type=input style='left:0'><input type=TEXT style='left:100px'>\
         <input type='' style='left:200px;border:2px solid red'>",
    );
    for x in [0, 100] {
        assert_eq!(sample(&mut d, x, 10), [118, 118, 118]);
        assert_eq!(sample(&mut d, x + 1, 10), [255; 3]);
    }
    assert_eq!(sample(&mut d, 201, 10), [255, 0, 0]);
}

#[test]
fn color_swatch_tracks_the_value_inside_native_and_custom_frames() {
    let mut d = load(
        "<style>input{position:absolute;top:0}</style>\
         <input type=color id=c style='left:0;accent-color:red'>\
         <input type=color value='#F3a' style='left:60px;appearance:none;\
         background:#a5ddee;border:2px solid teal'>\
         <input type=color value=lime disabled style='left:120px;color-scheme:dark'>\
         <input type=color value='#012345' style='left:180px;appearance:none'>",
    );
    let c = d.select("#c").unwrap();
    assert_eq!(d.rect(c).unwrap()[2..], [50.0, 27.0]);
    assert_eq!(sample(&mut d, 0, 13), [118; 3]);
    assert_eq!(sample(&mut d, 4, 13), [239; 3]);
    assert_eq!(sample(&mut d, 5, 13), [119; 3]);
    assert_eq!(sample(&mut d, 6, 7), [0; 3]);
    assert_eq!(sample(&mut d, 60, 13), [0, 128, 128]);
    assert_eq!(sample(&mut d, 65, 13), [165, 221, 238]);
    assert_eq!(sample(&mut d, 66, 13), [119; 3]);
    assert_eq!(sample(&mut d, 67, 8), [255, 51, 170]);
    assert_eq!(sample(&mut d, 122, 13), [54; 3]);
    assert_eq!(sample(&mut d, 145, 13), [0, 255, 0]);
    assert_eq!(sample(&mut d, 180, 13), [0; 3]);
    assert_eq!(sample(&mut d, 205, 13), [1, 35, 69]);
    for (value, fill) in [("#123456", [18, 52, 86]), ("invalid", [0; 3])] {
        d.set_attribute(c, "value", value);
        d.resolve();
        assert_eq!(sample(&mut d, 25, 13), fill);
    }
}

#[test]
fn the_color_swatch_aligns_with_the_baseline() {
    let d = load(
        "<style>input{margin:0}</style>\
         <input type=checkbox id=b><input type=color id=c>\
         <input type=color id=a style='width:auto;height:auto'>",
    );
    let rect = |id: &str| d.rect(d.select(id).unwrap()).unwrap();
    assert_eq!(rect("#a")[2..], [12.0, 14.0]);
    let bottom = |id| rect(id)[1] + rect(id)[3];
    assert_eq!(bottom("#b") + 6.0, bottom("#c"));
    assert_eq!(bottom("#c"), bottom("#a"));
}

#[test]
fn progress_starts_at_inline_start_and_meter_reflects_the_value_region() {
    let mut d = load(
        "<style>progress,meter{position:absolute;top:0;height:24px;width:80px;accent-color:red}</style>\
         <progress value='.5' style='left:0;direction:rtl'></progress>\
         <meter value='.3' low='.4' high='.6' optimum='.8' style='left:90px'></meter>\
         <meter value='.5' low='.4' high='.6' optimum='.8' style='left:180px'></meter>\
         <progress value='.5' style='left:270px;appearance:none'></progress>",
    );
    assert_eq!(sample(&mut d, 10, 12), [239, 239, 239]);
    assert_eq!(sample(&mut d, 60, 12), [255, 0, 0]);
    assert_eq!(sample(&mut d, 60, 4), [255, 255, 255]);
    assert_eq!(sample(&mut d, 60, 7), [255, 0, 0]);
    assert_eq!(sample(&mut d, 100, 12), [216, 59, 1]);
    assert_eq!(sample(&mut d, 190, 12), [255, 185, 0]);
    assert_eq!(sample(&mut d, 280, 2), [0, 128, 0]);
    assert_eq!(sample(&mut d, 340, 2), [128, 128, 128]);
}

#[test]
fn closed_select_exposes_option_styles_without_drawing_a_second_box() {
    let d = load("<select><option>Apple</option><option>Orange</option></select>");
    let option = d.select("option").unwrap();
    assert_eq!(d.style(option, "display"), "block");
    assert_eq!(d.rect(option).unwrap_or_default(), [0.0; 4]);
}

#[test]
fn a_slider_aligns_its_border_box_with_the_baseline() {
    let d = load(
        "<input type=range style='margin:0 0 12px' id=range>\
         <input type=checkbox style='margin:0' id=check>",
    );
    let bottom = |selector: &str| {
        let r = d.rect(d.select(selector).unwrap()).unwrap();
        r[1] + r[3]
    };
    assert_eq!(bottom("#range"), bottom("#check"));
}

#[test]
fn only_a_native_select_ignores_the_authors_line_height() {
    let mut d = load(
        "<style>select{position:absolute;left:0;width:100px}</style>\
         <select id=a style='top:0'><option>Text</option></select>\
         <select id=b style='top:60px;line-height:48px'><option>Text</option></select>\
         <select id=c style='top:120px;line-height:48px;appearance:none'><option>Text</option></select>",
    );
    let height = |id: &str| d.rect(d.select(id).unwrap()).unwrap()[3];
    assert_eq!(height("#a"), height("#b"));
    assert_eq!(height("#c"), 50.0);
    let image = d.render_viewport();
    let stride = image.width as usize * 4;
    for y in 0..50 {
        let row = |n: usize| &image.rgba[n * stride..n * stride + 400];
        assert_eq!(row(y), row(y + 60));
    }
}

#[test]
fn textarea_grip_follows_resize_and_direction() {
    let mut d = load(
        "<style>textarea {display:block;box-sizing:border-box;width:100px;height:50px}</style>\
         <textarea id=a></textarea>",
    );
    let a = d.select("#a").unwrap();
    assert_eq!(sample(&mut d, 96, 44), [102; 3]);
    d.set_attribute(a, "style", "resize:none");
    d.resolve();
    assert_eq!(sample(&mut d, 96, 44), [255; 3]);
    d.set_attribute(a, "style", "resize:vertical;direction:rtl");
    d.resolve();
    assert_eq!(sample(&mut d, 96, 44), [255; 3]);
    assert_eq!(sample(&mut d, 3, 44), [102; 3]);
}

#[test]
fn date_uses_a_native_frame_and_reserves_space_for_the_picker() {
    let mut d =
        load("<input id=a type=date style='display:flex;font:16px/18px monospace;width:180px'>");
    let a = d.select("#a").unwrap();
    assert_eq!(d.rect(a).unwrap()[2..], [185.0, 24.0]);
    assert_eq!(sample(&mut d, 0, 10), [118; 3]);
    assert!(sample(&mut d, 173, 9)[0] < 100);
    d.set_attribute(a, "readonly", "");
    d.resolve();
    assert_eq!(d.rect(a).unwrap()[2..], [185.0, 24.0]);
    assert_eq!(sample(&mut d, 173, 9), [255; 3]);
}

#[cfg(target_os = "macos")]
#[test]
fn date_intrinsic_width_tracks_font_and_valid_max() {
    let mut d = load("<input id=a type=date><input id=b type=date style='font:14px Arial'>");
    let a = d.select("#a").unwrap();
    let b = d.select("#b").unwrap();
    assert_eq!(d.rect(a).unwrap()[2].round(), 124.0);
    assert_eq!(d.rect(b).unwrap()[2..], [123.0, 22.0]);
    d.set_attribute(a, "max", "invalid");
    d.resolve();
    assert_eq!(d.rect(a).unwrap()[2].round(), 124.0);
    d.set_attribute(a, "max", "2030-12-31");
    d.resolve();
    assert_eq!(d.rect(a).unwrap()[2].round(), 108.0);
    d.focus(a);
    d.resolve();
    assert_eq!(d.rect(a).unwrap()[2].round(), 108.0);
}

#[test]
fn focus_ring_is_inside_the_frame_and_can_be_overridden() {
    let mut d = load("<input id=a style='margin:10px'>");
    let a = d.select("#a").unwrap();
    d.focus(a);
    d.resolve();
    assert_eq!(sample(&mut d, 50, 9), [255; 3]);
    assert_eq!(sample(&mut d, 50, 10), [0, 95, 204]);
    assert_eq!(sample(&mut d, 50, 11), [0, 95, 204]);
    d.set_attribute(a, "style", "outline:none;margin:10px");
    d.resolve();
    assert_eq!(sample(&mut d, 50, 10), [118; 3]);
}

#[cfg(target_os = "macos")]
#[test]
fn time_intrinsic_width_includes_localized_segments_and_clock() {
    let mut d = load("<input id=a type=time>");
    let a = d.select("#a").unwrap();
    let with_period = d.rect(a).unwrap()[2];
    d.inner_mut().set_locale("en-GB");
    d.resolve();
    let rect = d.rect(a).unwrap();
    assert!(with_period > rect[2]);
    assert_eq!([rect[2].round(), rect[3].round()], [77.0, 24.0]);
}

#[test]
fn dotted_borders_keep_full_dots_at_square_corners() {
    let mut d = load(
        "<style>div{box-sizing:border-box;width:128px;height:64px;border:6px dotted black}</style>\
         <div></div><div style='border-radius:4px'></div>",
    );
    // The two adjoining dots fill the centre of the corner, without a
    // diagonal seam. An outer radius smaller than the border width still
    // leaves square inner corners and the same spacing down the edge.
    for y in [3, 67] {
        assert_eq!(sample(&mut d, 15, y), [0; 3]);
        assert_eq!(sample(&mut d, 83, y), [255; 3]);
    }
    assert_eq!(sample(&mut d, 3, 3), [0; 3]);
    assert_eq!(sample(&mut d, 124, 60), [0; 3]);
}

#[test]
fn rounded_dashes_and_dots_start_at_the_top_tangent() {
    let mut d = load(
        "<style>div{box-sizing:border-box;width:128px;height:64px;\
         border:6px dashed black;border-radius:20px}</style>\
         <div></div><div style='border-style:dotted'></div>",
    );
    // Check both the start and the opposite side of the continuous pattern.
    for (x, y) in [(28, 3), (63, 60), (32, 67), (82, 124)] {
        assert_eq!(sample(&mut d, x, y), [0; 3], "ink at {x}, {y}");
    }
    for (x, y) in [(92, 3), (95, 60), (61, 67), (66, 124)] {
        assert_eq!(sample(&mut d, x, y), [255; 3], "gap at {x}, {y}");
    }
}

#[test]
fn auto_outline_uses_all_sides_and_a_contrasting_outer_ring() {
    let mut d = load(
        "<style>div{box-sizing:border-box;width:120px;height:60px;position:absolute;\
         left:20px;background:blue;outline:1px auto red}</style>\
         <div style='top:20px;border-top:6px solid green'></div>\
         <div style='top:100px;outline-offset:-3px'></div>",
    );
    // A border on just one side does not move the outline inside the box.
    assert_eq!(sample(&mut d, 80, 19), [255, 0, 0]);
    assert_eq!(sample(&mut d, 80, 21), [0, 128, 0]);
    assert_eq!(sample(&mut d, 80, 100), [0, 0, 255]);
    assert_eq!(sample(&mut d, 80, 101), [255; 3]);
    assert_eq!(sample(&mut d, 80, 102), [255, 0, 0]);
}

fn assert_projected_rect(doc: &Doc, selector: &str, expected: [f64; 4]) {
    let actual = doc.rect(doc.select(selector).unwrap()).unwrap();
    for (a, b) in actual.into_iter().zip(expected) {
        assert!(
            (a - b).abs() < 0.02,
            "{selector}: {actual:?} vs {expected:?}"
        );
    }
}

#[test]
fn perspective_bounds_pixels_and_hits_use_the_same_plane() {
    let mut d = load(
        "<div id=a style='position:absolute;left:32px;top:29px;width:132px;height:70px;\
         transform:perspective(210px) rotateY(42deg);background:#1765da'></div>",
    );
    let a = d.select("#a").unwrap();
    // Chromium's left edge projects above the original top. The far
    // right corner of the bounding rectangle lies outside the quad.
    assert_projected_rect(&d, "#a", [35.891, 19.679, 102.634, 88.641]);
    assert_eq!(sample(&mut d, 40, 24), [23, 101, 218]);
    assert_eq!(sample(&mut d, 135, 24), [255; 3]);
    assert_eq!(d.inner().element_from_point(40., 24.), Some(a));
    assert_ne!(d.inner().element_from_point(135., 24.), Some(a));
    d.set_scale(2.);
    d.resolve();
    assert_projected_rect(&d, "#a", [35.891, 19.679, 102.634, 88.641]);
    assert_eq!(sample(&mut d, 80, 48), [23, 101, 218]);
}

#[test]
fn changing_parent_perspective_updates_the_child_plane() {
    let mut d = load(
        "<style>section{position:relative;width:200px;height:128px}\
         #a{position:absolute;left:32px;top:29px;width:132px;height:70px;\
         transform:rotateY(42deg);background:red}</style>\
         <section id=p style='perspective:260px;perspective-origin:65% 55%'><div id=a></div></section>",
    );
    let parent = d.select("#p").unwrap();
    assert_projected_rect(&d, "#a", [32.369, 20.529, 112.203, 84.323]);
    d.set_attribute(parent, "style", "perspective:none");
    d.resolve();
    assert_projected_rect(&d, "#a", [48.952, 29., 98.095, 70.]);
    d.set_attribute(
        parent,
        "style",
        "perspective:260px;perspective-origin:65% 55%",
    );
    d.resolve();
    assert_projected_rect(&d, "#a", [32.369, 20.529, 112.203, 84.323]);
}

#[test]
fn perspective_composites_the_whole_translucent_subtree() {
    let mut d = load(
        "<div style='position:absolute;left:32px;top:29px;width:132px;height:70px;\
         transform:perspective(210px) rotateY(42deg);background:red;opacity:.5'>\
         <div id=b style='position:absolute;inset:12px 32px;background:blue'></div></div>",
    );
    let b = d.select("#b").unwrap();
    assert_eq!(d.inner().element_from_point(96., 64.), Some(b));
    let center = sample(&mut d, 96, 64);
    assert!(
        center[0].abs_diff(128) <= 1 && center[1].abs_diff(128) <= 1 && center[2] == 255,
        "{center:?}"
    );
    let edge = sample(&mut d, 40, 24);
    assert!(
        edge[0] == 255 && edge[1].abs_diff(128) <= 1 && edge[2].abs_diff(128) <= 1,
        "{edge:?}"
    );
    assert_eq!(sample(&mut d, 135, 24), [255; 3]);
    assert_eq!(d.render_viewport(), d.render_viewport_whole());
}

#[test]
fn perspective_clips_at_the_eye_but_bounds_use_signed_corners() {
    let mut d = load(
        "<style>div{position:absolute;left:32px;top:29px;width:132px;height:70px}</style>\
         <div id=a style='transform:perspective(20px) rotateY(60deg);background:red'></div>\
         <div id=b style='transform:perspective(100px) translateZ(120px);background:blue'></div>",
    );
    assert_projected_rect(&d, "#a", [106.554, 45.161, 9.208, 37.677]);
    assert_projected_rect(&d, "#b", [-232., -111., 660., 350.]);
    assert_eq!(sample(&mut d, 4, 64), [255, 0, 0]);
    assert_eq!(sample(&mut d, 115, 64), [255; 3]);
    let b = d.select("#b").unwrap();
    assert_ne!(d.inner().element_from_point(98., 64.), Some(b));
}
