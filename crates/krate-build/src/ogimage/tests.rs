//! Go's ogimage tests (internal/ogimage/ogimage_test.go).

use serde_json::{Value, json};

use super::*;

fn el(tag: &str, style: Value, children: Vec<SpecNode>) -> SpecNode {
    SpecNode {
        kind: "element".into(),
        tag: tag.into(),
        style: style.as_object().cloned(),
        children,
        ..SpecNode::default()
    }
}

fn txt(s: &str) -> SpecNode {
    SpecNode {
        kind: "text".into(),
        text: s.into(),
        ..SpecNode::default()
    }
}

fn spec(w: i64, h: i64, tree: SpecNode) -> Spec {
    Spec {
        width: w,
        height: h,
        fonts: Vec::new(),
        tree: Some(tree),
    }
}

fn decode(data: &[u8]) -> image::RgbaImage {
    image::load_from_memory_with_format(data, image::ImageFormat::Png)
        .expect("a PNG")
        .to_rgba8()
}

fn near(a: image::Rgba<u8>, b: [u8; 3], tol: i32) -> bool {
    (0..3).all(|i| (a[i] as i32 - b[i] as i32).abs() <= tol)
}

fn card() -> Spec {
    spec(
        1200,
        630,
        el(
            "div",
            json!({
                "width": "100%", "height": "100%", "flexDirection": "column", "justifyContent": "space-between", "padding": 64,
                "backgroundImage": "linear-gradient(135deg, #0f172a 0%, #1e3a8a 60%, #7c3aed 100%)", "color": "white", "fontFamily": "sans-serif",
            }),
            vec![
                el(
                    "div",
                    json!({"display": "flex", "alignItems": "center", "gap": 16}),
                    vec![
                        el(
                            "div",
                            json!({"width": 56, "height": 56, "borderRadius": 28, "backgroundColor": "#f59e0b"}),
                            vec![],
                        ),
                        el(
                            "div",
                            json!({"fontSize": 28, "fontWeight": 700}),
                            vec![txt("Krate")],
                        ),
                    ],
                ),
                el(
                    "div",
                    json!({"display": "flex", "flexDirection": "column", "gap": 12}),
                    vec![
                        el(
                            "div",
                            json!({"fontSize": 72, "fontWeight": 700, "lineHeight": 1.1}),
                            vec![txt("Metadata routes without a headless browser")],
                        ),
                        el(
                            "div",
                            json!({"fontSize": 30, "color": "rgba(255,255,255,0.75)"}),
                            vec![txt("A real PNG, drawn from a JSX subset.")],
                        ),
                    ],
                ),
                el(
                    "div",
                    json!({"display": "flex", "justifyContent": "space-between", "alignItems": "center", "fontSize": 24}),
                    vec![
                        el(
                            "div",
                            json!({"padding": "10 20", "borderRadius": 999, "border": "2px solid rgba(255,255,255,0.6)"}),
                            vec![txt("krate.js.org")],
                        ),
                        el(
                            "div",
                            json!({"width": 160, "height": 12, "borderRadius": 6, "backgroundImage": "linear-gradient(to right, #34d399, #3b82f6)", "boxShadow": "0 6px 18px rgba(0,0,0,0.5)"}),
                            vec![],
                        ),
                    ],
                ),
            ],
        ),
    )
}

#[test]
fn renders_a_card() {
    let data = render(&card()).unwrap();
    let img = decode(&data);
    assert_eq!((img.width(), img.height()), (1200, 630));
    // The gradient runs from the dark top left to the violet bottom right.
    assert!(
        near(*img.get_pixel(4, 4), [0x0f, 0x17, 0x2b], 28),
        "{:?}",
        img.get_pixel(4, 4)
    );
    assert!(
        near(*img.get_pixel(1195, 625), [0x7c, 0x3a, 0xed], 28),
        "{:?}",
        img.get_pixel(1195, 625)
    );
    // The amber dot sits inside the padding at the top left.
    assert!(
        near(*img.get_pixel(64 + 28, 64 + 28), [0xf5, 0x9e, 0x0b], 6),
        "{:?}",
        img.get_pixel(92, 92)
    );
    // The headline paints light text.
    let mut light = 0;
    for y in 250..420 {
        for x in 64..1100 {
            let p = img.get_pixel(x, y);
            if p[0] > 230 && p[1] > 230 && p[2] > 230 {
                light += 1;
            }
        }
    }
    assert!(light >= 2000, "the headline drew only {light} light pixels");
    if let Ok(dir) = std::env::var("KRATE_OG_OUT") {
        std::fs::write(format!("{dir}/card.png"), &data).unwrap();
    }
}

/// Length stop positions (px, a unitless 0) and hard stops, as in a 16px
/// stripe.
#[test]
fn gradient_length_and_hard_stops() {
    let stripe = |g: &str, w: i64| {
        spec(
            w,
            40,
            el(
                "div",
                json!({"width": "100%", "height": "100%", "backgroundImage": g}),
                vec![],
            ),
        )
    };
    let img = decode(
        &render(&stripe(
            "linear-gradient(to right, #25757e 0, #3c7b9a 16px, #070b0c 16px)",
            200,
        ))
        .unwrap(),
    );
    assert!(near(*img.get_pixel(0, 20), [0x25, 0x75, 0x7e], 8));
    assert!(near(*img.get_pixel(14, 20), [0x3c, 0x7b, 0x9a], 12));
    for x in [17, 100, 199] {
        assert!(
            near(*img.get_pixel(x, 20), [0x07, 0x0b, 0x0c], 2),
            "x={x}: {:?}",
            img.get_pixel(x, 20)
        );
    }
    for g in [
        "linear-gradient(red 0 50%, blue 50% 100%)",
        "linear-gradient(90deg, red 40px, blue 10px)",
        "linear-gradient(red 1em, blue 2rem)",
    ] {
        render(&stripe(g, 200)).unwrap_or_else(|e| panic!("{g}: {e}"));
    }
    // A stop before the previous one clamps to it: a hard edge at 40px.
    let img = decode(&render(&stripe("linear-gradient(90deg, red 40px, blue 10px)", 100)).unwrap());
    assert!(near(*img.get_pixel(60, 5), [0, 0, 255], 2));
}

#[test]
fn layered_radial_backgrounds_keep_their_centers_and_hues() {
    let bg = "radial-gradient(25% 20% at 25.25% 25.5%, rgba(255, 0, 0, 0.5), transparent 80%), \
              radial-gradient(ellipse 50px 20px at 150.5px 75.5px, lime, transparent), #0000ff";
    let img = decode(
        &render(&spec(
            200,
            100,
            el("div", json!({"background": bg}), vec![]),
        ))
        .unwrap(),
    );
    // Pixel centres sit half a pixel into each cell. The first ellipse
    // fades over 40px horizontally and 16px vertically, preserving red.
    for (x, y, expected) in [
        (50, 25, [128, 0, 128]),
        (70, 25, [64, 0, 191]),
        (50, 33, [64, 0, 191]),
        (90, 25, [0, 0, 255]),
        (150, 75, [0, 255, 0]),
        (100, 50, [0, 0, 255]),
    ] {
        let pixel = *img.get_pixel(x, y);
        assert!(near(pixel, expected, 1), "({x},{y}): {pixel:?}");
    }
}

#[test]
fn radial_extent_and_length_stops_use_the_painted_box() {
    let img = decode(&render(&spec(100, 80, el("div", json!({
        "backgroundImage": "radial-gradient(circle closest-side at 20.5px 30.5px, red, transparent), radial-gradient(40px 20px, blue 10px, white 10px)"
    }), vec![]))).unwrap());
    assert!(near(*img.get_pixel(20, 30), [255, 0, 0], 1));
    assert!(near(*img.get_pixel(20, 40), [255, 124, 124], 1));
    assert!(near(*img.get_pixel(50, 44), [0, 0, 255], 1));
    assert!(near(*img.get_pixel(50, 45), [255, 255, 255], 1));
}

#[test]
fn invalid_radial_geometry_and_misplaced_colors_still_report_errors() {
    for style in [
        json!({"backgroundImage": "linear-gradient(red, blue), black"}),
        json!({"background": "red, radial-gradient(white, blue)"}),
        json!({"background": "radial-gradient(-20% 10%, red, blue)"}),
        json!({"background": "radial-gradient(circle 10px 20px, red, blue)"}),
        json!({"background": "radial-gradient(at 20% nowhere, red, blue)"}),
    ] {
        let spec = spec(20, 20, el("div", style.clone(), vec![]));
        assert!(
            matches!(render(&spec), Err(ImageError::Unsupported(_))),
            "{style}"
        );
    }
}

#[test]
fn reports_what_it_cannot_draw() {
    let s = spec(
        100,
        100,
        el(
            "div",
            json!({"display": "grid", "transform": "rotate(4deg)"}),
            vec![el("table", json!({}), vec![]), txt("\u{4e2d}")],
        ),
    );
    let err = render(&s).unwrap_err();
    let ImageError::Unsupported(list) = err else {
        panic!("{err}")
    };
    assert!(list.iter().any(|m| m.contains("display: grid")), "{list:?}");
    assert!(
        list.iter()
            .any(|m| m.contains("\"transform\" is not supported")),
        "{list:?}"
    );
    assert!(list.iter().any(|m| m.contains("<table>")), "{list:?}");
    assert!(
        render(&spec(5000, 10, txt("x")))
            .unwrap_err()
            .to_string()
            .contains("outside 1 to 4096")
    );
}

#[test]
fn draws_data_uri_images() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let src = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png.into_inner())
    );
    let mut img_node = el("img", json!({"width": 40, "height": 40}), vec![]);
    img_node.src = src;
    let out = decode(&render(&spec(40, 40, el("div", json!({}), vec![img_node]))).unwrap());
    assert!(near(*out.get_pixel(20, 20), [255, 0, 0], 4));
}

#[test]
fn migrate_svg_geometry_and_local_gradient() {
    let mut tree: SpecNode=serde_json::from_value(json!({"tag":"svg","attrs":{"viewBox":"0 0 10 10","width":40,"height":40},"children":[
        {"tag":"defs","children":[{"tag":"linearGradient","attrs":{"id":"a"},"children":[{"tag":"stop","attrs":{"stopColor":"red","offset":"0"}},{"tag":"stop","attrs":{"stopColor":"blue","offset":"1"}}]}]},
        {"tag":"g","attrs":{"transform":"translate(2 2)"},"children":[{"tag":"path","attrs":{"d":"M0 0H6V6H0Z","fill":"url(#a)"}}]}
    ]})).unwrap();
    let pixels = decode(&render(&spec(40, 40, tree.clone())).unwrap());
    assert!(near(*pixels.get_pixel(2, 2), [255, 255, 255], 0));
    assert!(pixels.get_pixel(10, 20)[0] > pixels.get_pixel(10, 20)[2]);
    assert!(pixels.get_pixel(30, 20)[0] < pixels.get_pixel(30, 20)[2]);
    for value in ["image", "script", "foreignObject"] {
        tree.children[1].tag = value.into();
        assert!(render(&spec(40, 40, tree.clone())).is_err());
    }
    tree.children[1].tag = "g".into();
    tree.attrs.insert("width".into(), json!(100000));
    assert!(render(&spec(40, 40, tree)).is_err());
}
