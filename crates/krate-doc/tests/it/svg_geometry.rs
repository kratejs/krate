//! Text boxes come from the SVG layout that painted the glyphs.
use krate_doc::{Doc, Options};

fn page(inner: &str, scale: f32) -> Doc {
    let mut opts = Options::new("", "index.html");
    opts.viewport = (600, 400);
    opts.scale = scale;
    let html = format!("<!doctype html><style>body{{margin:0}}svg{{display:block}}</style>{inner}");
    let mut doc = Doc::load(&html, &opts);
    doc.resolve_for_script();
    doc
}

fn bounds(doc: &Doc, selector: &str) -> [f64; 4] {
    doc.rect(doc.select(selector).unwrap()).unwrap()
}

fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 0.01, "got {got}, wanted {want}");
}

#[test]
fn svg_text_anchors_and_nested_transforms() {
    let html = "<svg width='400' height='160' viewBox='0 0 200 80' style='margin:11px 0 0 17px; padding:3px; border:2px solid'>\
                <g transform='translate(5 2)'>\
                <text x='80' y='20' text-anchor='middle'><tspan dy='.5em'>AB</tspan></text>\
                <text x='80' y='50' text-anchor='end'>AB</text></g></svg>";
    for scale in [1., 2.] {
        let doc = page(html, scale);
        let [x, y, w, h] = bounds(&doc, "text:first-child");
        let [right, lower, width, height] = bounds(&doc, "text:last-child");
        assert!(w > 0. && h > 0.);
        near(x + w / 2., 17. + 5. + 2. * (80. + 5.));
        near(right + width, 17. + 5. + 2. * (80. + 5.));
        near(lower - y, 2. * (50. - 20. - 8.));
        near(w, width);
        near(h, height);
        assert!(doc.select("text[id]").is_none());
    }
}

#[test]
fn svg_text_tracks_the_viewport_and_ancestor_transform() {
    let mut doc = page(
        "<div style='transform:translate(10px, 12px)'><svg width='300' height='100' viewBox='0 0 100 50'>\
        <text id='label' x='10' y='30'>ABC</text></svg></div>",
        1.,
    );
    let [x, y, w, h] = bounds(&doc, "text");
    assert!(w > 0. && h > 0.);
    near(x, 10. + 50. + 2. * 10.);
    let label = doc.select("text").unwrap();
    doc.set_attribute(label, "transform", "translate(6 2)");
    doc.resolve_for_script();
    let [x2, y2, w2, h2] = bounds(&doc, "text");
    near(x2 - x, 12.);
    near(y2 - y, 4.);
    near(w2, w);
    near(h2, h);
}

#[test]
fn a_reused_label_never_gives_its_instance_bounds_to_the_definition() {
    let doc = page(
        "<svg width='200' height='80'><defs><text id='label'>A</text></defs>\
        <use href='#label' x='100' y='35'/></svg>",
        1.,
    );
    assert_eq!(bounds(&doc, "#label"), [0.; 4]);
}

#[test]
fn svg_text_rotation_precedes_the_outer_css_transform() {
    let doc = page(
        "<svg width='300' height='150' style='transform:rotate(-30deg)'>\
        <text x='20' y='35'>AB</text><g transform='rotate(30)'>\
        <text x='20' y='35'>AB</text></g></svg>\
        <svg width='300' height='150'><text id='control' x='20' y='35'>AB</text></svg>",
        1.,
    );
    let [_, _, w, h] = bounds(&doc, "#control");
    let [_, _, w2, h2] = bounds(&doc, "g text");
    assert!(w > 0. && h > 0.);
    near(w, w2);
    near(h, h2);
}

#[test]
fn an_omitted_label_cannot_be_measured_as_its_neighbour() {
    let doc = page(
        "<svg width='200' height='80'>\
        <text x='15' y='20'></text><text x='100' y='50'>AB</text></svg>",
        1.,
    );
    assert_eq!(bounds(&doc, "text:first-child"), [0.; 4]);
}

#[test]
fn a_failed_svg_parse_discards_label_bounds_until_recovery() {
    let mut doc = page(
        "<svg width='200' height='80' style='width:200px;height:80px'>\
         <text x='15' y='35'>AB</text></svg>",
        1.,
    );
    let svg = doc.select("svg").unwrap();
    let label = doc.select("text").unwrap();
    let [x, y, w, h] = bounds(&doc, "text");
    assert!(w > 0. && h > 0.);
    near(x, 15.);

    // The zero intrinsic width fails SVG parsing while CSS keeps the box visible.
    doc.set_attribute(svg, "width", "0");
    doc.set_attribute(label, "x", "100");
    doc.resolve_for_script();
    near(bounds(&doc, "svg")[2], 200.);
    assert_eq!(bounds(&doc, "text"), [0.; 4]);

    doc.set_attribute(svg, "width", "200");
    doc.resolve_for_script();
    let [new_x, new_y, new_w, new_h] = bounds(&doc, "text");
    near(new_x, 100.);
    near(new_y, y);
    near(new_w, w);
    near(new_h, h);
}

#[test]
fn inline_svg_without_a_viewbox_keeps_css_user_units() {
    for scale in [1., 2.] {
        let label = "<text x='32' y='24' transform='scale(2)'>Sample</text>";
        let mut explicit = page(
            &format!("<svg width='300' height='150'>{label}</svg>"),
            scale,
        );
        let reference = bounds(&explicit, "text");
        near(reference[0], 64.);
        assert!(reference[2] > 0.);
        for root in ["<svg>", "<svg style='width:250px;height:110px'>"] {
            let mut auto = page(&format!("{root}{label}</svg>"), scale);
            for (found, wanted) in bounds(&auto, "text").into_iter().zip(reference) {
                near(found, wanted);
            }
            assert!(auto.render_viewport().rgba == explicit.render_viewport().rgba);
        }
    }
}

#[test]
fn percentages_use_the_laid_out_viewport_without_scaling_absolute_lengths() {
    for scale in [1., 2.] {
        for attrs in ["", "width='100%' height='100%'", "width='160' height='40'"] {
            let mut doc = page(
                &format!(
                    "<div style='width:320px;height:80px'><svg {attrs} style='width:100%;height:100%'>\
                          <rect width='100%' height='100%' fill='red'/>\
                          <rect x='25%' y='50%' width='15' height='11' fill='blue'/>\
                          <text x='50%' y='75%'>Text</text></svg></div>"
                ),
                scale,
            );
            for (w, h) in [(320, 80), (240, 100), (320, 80)] {
                let parent = doc.select("div").unwrap();
                doc.set_attribute(parent, "style", &format!("width:{w}px;height:{h}px"));
                doc.resolve_for_script();
                let mut control = page(
                    &format!(
                        "<svg width='{w}' height='{h}'>\
                              <rect width='{w}' height='{h}' fill='red'/>\
                              <rect x='{}' y='{}' width='15' height='11' fill='blue'/>\
                              <text x='{}' y='{}'>Text</text></svg>",
                        w / 4,
                        h / 2,
                        w / 2,
                        h * 3 / 4
                    ),
                    scale,
                );
                for (found, wanted) in bounds(&doc, "text")
                    .into_iter()
                    .zip(bounds(&control, "text"))
                {
                    near(found, wanted);
                }
                assert!(
                    doc.render_viewport().rgba == control.render_viewport().rgba,
                    "{attrs} at {w}x{h} scale {scale}"
                );
            }
        }
    }
}
