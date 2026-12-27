//! Inline SVG inherits the page's font size when copied into usvg.
use krate_doc::{Doc, Image, Options};

fn paint(css: &str, attr: &str, inside: &str, scale: f32) -> Image {
    let mut options = Options::new("", "index.html");
    options.viewport = (180, 60);
    options.scale = scale;
    let html = format!(
        "<!doctype html><style>body{{margin:0}}svg{{display:block}}{css}</style>\
         <svg width='180' height='60' viewBox='0 0 180 60' {attr}>{inside}</svg>"
    );
    let mut doc = Doc::load(&html, &options);
    doc.settle();
    doc.render_viewport()
}

const TICKS: &str = "<g><text x='4' y='32' font-family='Arial, Liberation Sans, DejaVu Sans'>\
                     A<tspan>018</tspan></text></g>";

#[test]
fn svg_ticks_inherit_css_pixels_once_at_both_display_scales() {
    for scale in [1., 2.] {
        let labels = |css: &str, attr: &str| paint(css, attr, TICKS, scale).rgba;
        let small = labels("", "font-size='12'");
        let normal = labels("", "font-size='16'");
        let large = labels("", "font-size='20'");
        assert!(small != normal && normal != large, "distinct tick sizes");
        assert!(labels("", "") == normal, "the page default");
        assert!(labels("body{font-size:20px}", "") == large, "inherited");
        assert!(labels("body{font-size:20px}", "font-size='12'") == small);
        assert!(labels("", "font-size='125%'") == large, "relative size");
    }
}

#[test]
fn svg_text_and_tspan_follow_the_page_cascade() {
    let labels = |css: &str, attr: &str| paint(css, "", attr, 1.).rgba;
    let control = labels("", &TICKS.replace("<g>", "<g font-size='19'>"));
    let explicit = TICKS.replace("<text ", "<text font-size='12' ");
    assert!(labels("text{font-size:19px}", &explicit) == control);
    let span = TICKS.replace("A<tspan>", "<tspan>A");
    assert!(labels("tspan{font-size:19px}", &span) == labels("text{font-size:19px}", &span));
    assert!(labels("tspan{font-size:19px}", &span) != labels("", &span));
}

#[test]
fn inherited_font_size_does_not_change_a_path_icon() {
    let icon = "<path d='M10 10h42v42h-42Z' fill='currentColor'/>\
                <rect x='65' y='10' width='1em' height='1em'/>";
    let regular = paint("body{font-size:16px;color:blue}", "", icon, 1.);
    let large = paint("body{font-size:32px;color:blue}", "", icon, 1.);
    assert!(regular.rgba == large.rgba);
    assert!(regular.rgba.chunks_exact(4).any(|p| p == [0, 0, 255, 255]));
}

#[test]
fn a_reused_label_inherits_from_its_instance() {
    let label = |size: &str, attr: &str| {
        let body = format!(
            "<defs><text x='4' y='32' id='label' {size}>018</text></defs>\
             <use href='#label' {attr}/>"
        );
        paint(
            "",
            "font-family='Arial, Liberation Sans, DejaVu Sans'",
            &body,
            1.,
        )
        .rgba
    };
    let large = label("font-size='24'", "");
    assert!(label("", "font-size='24'") == large);
    assert!(label("font-size='1.2em'", "font-size='20'") == large);
    assert!(label("", "") != large);
}

#[test]
fn stylesheet_family_weight_and_style_reach_the_svg_painter() {
    for scale in [1., 2.] {
        let label = "<text x='4' y='32'>Release 17</text>";
        let explicit = "<text x='4' y='32' font-family='Arial, Liberation Sans, DejaVu Sans' font-weight='bold' font-style='italic'>Release 17</text>";
        let inherited = paint("body{font-family:Arial,Liberation Sans,DejaVu Sans}text{font-weight:bold;font-style:italic}", "", label, scale);
        assert!(inherited.rgba == paint("", "", explicit, scale).rgba);
        assert!(inherited.rgba != paint("", "", label, scale).rgba);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn solid_svg_labels_use_the_same_masks_as_html() {
    for scale in [1., 2.] {
        let css = "body{font:16px/30px Arial}";
        let svg = paint(
            css,
            "",
            "<g transform='translate(6 0)'><text y='32'>Metro 84</text></g>",
            scale,
        );
        let html = paint(
            "body{font:16px/30px Arial}body::before{content:'Metro 84';padding-left:6px}",
            "",
            "",
            scale,
        );
        let ink_rows = |img: Image| {
            let row = (img.width * 4) as usize;
            img.rgba
                .chunks_exact(row)
                .filter(|r| r.iter().any(|&v| v != 255))
                .flatten()
                .copied()
                .collect::<Vec<_>>()
        };
        let expected = ink_rows(html);
        assert!(!expected.is_empty() && ink_rows(svg) == expected);
    }
}
