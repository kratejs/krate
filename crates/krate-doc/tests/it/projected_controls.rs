//! A projected control should receive clicks where the renderer shows it.
use krate_doc::{Doc, Options};
use std::{cell::Cell, rc::Rc};

fn page(parent: &str, button: &str, scale: f32) -> Doc {
    let mut options = Options::new("/nonexistent", "index.html");
    options.viewport = (400, 240);
    options.scale = scale;
    Doc::load(
        &format!(
            "<!doctype html><style>body{{margin:0}}\
             section{{position:relative;width:400px;height:240px;overflow:hidden;{parent}}}\
             button{{display:block;position:absolute;appearance:none;border:0;margin:0;\
             padding:0;left:128px;top:79px;width:144px;height:82px;background:#1565dc;{button}}}\
             </style><section><button aria-label=Save></button></section>"
        ),
        &options,
    )
}

fn check(d: &mut Doc, points: &[(u32, u32, bool)]) {
    let node = d.select("button").unwrap();
    let clicked = Rc::new(Cell::new(false));
    let log = clicked.clone();
    let listener = d.add_listener(node, "click", false, move |_, _| log.set(true));
    let image = d.render_viewport();
    let scale = d.scale() as u32;
    for &(x, y, expected) in points {
        let index = ((y * scale * image.width + x * scale) * 4) as usize;
        assert_eq!(image.rgba[index] < 200, expected, "paint at {x},{y}");
        let hit = d.inner().element_from_point(x as f32, y as f32);
        assert_eq!(hit == Some(node), expected, "hit at {x},{y}");
        d.click_at(x as f32, y as f32);
        assert_eq!(clicked.replace(false), expected, "click at {x},{y}");
    }
    d.remove_listener(listener);
}

#[test]
fn shifted_origin_projects_the_button_edges_and_center() {
    for scale in [1., 2.] {
        let mut d = page(
            "perspective:225px;perspective-origin:5% 80%",
            "transform:rotateY(47deg)",
            scale,
        );
        // The projected button is only 16 CSS px wide at y=110.
        check(
            &mut d,
            &[
                (198, 115, true),
                (193, 110, true),
                (202, 110, true),
                (198, 74, true),
                (198, 156, true),
                (187, 110, false),
                (208, 110, false),
                (198, 68, false),
                (198, 162, false),
            ],
        );
    }
}

#[test]
fn backface_visibility_controls_paint_and_clicks_without_erasing_the_box() {
    for transform in ["rotateY(145deg)", "rotateX(180deg)"] {
        let mut d = page(
            "perspective:330px",
            &format!("transform:{transform};backface-visibility:hidden"),
            1.,
        );
        let node = d.select("button").unwrap();
        let rect = d.rect(node).unwrap();
        assert!(rect[2] > 20. && rect[3] > 20.);
        check(&mut d, &[(200, 120, false)]);
        d.set_attribute(node, "style", "backface-visibility:visible");
        d.resolve();
        assert_eq!(d.rect(node), Some(rect));
        check(&mut d, &[(200, 120, true)]);
    }
    let mut mirror = page("", "transform:scaleX(-1);backface-visibility:hidden", 1.);
    check(&mut mirror, &[(200, 120, true)]);
}

#[test]
fn eye_clipping_removes_the_part_behind_the_viewer() {
    let mut d = page("", "transform:perspective(60px) rotateY(60deg)", 1.);
    check(
        &mut d,
        &[(10, 120, true), (200, 120, true), (225, 120, false)],
    );
    let mut behind = page("", "transform:perspective(100px) translateZ(120px)", 1.);
    check(&mut behind, &[(200, 120, false)]);
}

#[test]
fn oversized_gradient_button_stays_visible_under_the_raster_budget() {
    let mut d = page(
        "",
        "left:70px;top:60px;width:16000px;height:5000px;transform-origin:0 0;\
         transform:perspective(5000px) rotateY(1deg) scale(.015);\
         background:linear-gradient(90deg,#1565dc,#16a775)",
        1.,
    );
    check(
        &mut d,
        &[
            (190, 97, true),
            (73, 110, true),
            (306, 110, true),
            (312, 110, false),
        ],
    );
}

#[test]
fn hits_stop_at_the_right_and_bottom_of_the_button_and_its_clip() {
    for scale in [1., 2.] {
        for (parent, button, right, bottom) in [
            ("", "", 272, 161),
            ("", "transform:translate(8px,4px)", 280, 165),
            ("width:245px;height:142px", "", 245, 142),
            (
                "width:175px;height:142px",
                "transform:perspective(60px) rotateY(60deg)",
                175,
                142,
            ),
        ] {
            let mut d = page(parent, button, scale);
            check(
                &mut d,
                &[
                    (right - 1, bottom - 1, true),
                    (right, bottom - 1, false),
                    (right - 1, bottom, false),
                ],
            );
        }
    }
}

#[test]
fn a_mirrored_clip_keeps_its_only_visible_pixel_clickable() {
    for scale in [1., 2.] {
        // The parent's local right edge is now the left edge on screen.
        let mut d = page("width:129px;height:80px;transform:scaleX(-1)", "", scale);
        check(&mut d, &[(0, 79, true), (1, 79, false), (0, 80, false)]);
    }
}
