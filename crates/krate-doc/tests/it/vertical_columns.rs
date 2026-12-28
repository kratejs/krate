//! The same column must own its visible text, range boxes and pointer events.
use blitz_dom::live::Place;
use krate_doc::{Button, Doc, Options, dom, editing::ranges};

const MODES: [&str; 4] = ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"];

fn page(mode: &str, text: &str, scale: f32) -> Doc {
    let mut options = Options::new("/nonexistent", "index.html");
    options.viewport = (400, 240);
    options.scale = scale;
    Doc::load(
        &format!(
            "<!doctype html><style>body{{margin:0;font:16px/24px sans-serif}}\
             div{{position:absolute;left:12px;top:12px;width:120px;height:180px;\
             border:2px solid black;padding:4px 9px 7px 6px;writing-mode:{mode}}}</style>\
             <div contenteditable=true>{text}</div>"
        ),
        &options,
    )
}

#[test]
fn breaks_have_the_width_of_the_column_font_and_no_advance() {
    for mode in MODES {
        let d = page(
            mode,
            "<span id=a>Try</span><br id=b><span id=c>Next</span><br id=d>More",
            1.,
        );
        let rect = |s| d.rect(d.select(s).unwrap()).unwrap();
        for (span, br) in [("#a", "#b"), ("#c", "#d")] {
            let [x, y, width, height] = rect(span);
            let [bx, by, bw, bh] = rect(br);
            let end = if mode == "sideways-lr" { y } else { y + height };
            assert!(
                (bx - x).abs() <= 1. && (by - end).abs() <= 0.02,
                "{mode} {br}"
            );
            assert!(
                (bw - width).abs() <= 1. && bw > 0. && bh == 0.,
                "{mode} {br}"
            );
        }
    }
}

#[test]
fn vertical_clicks_carets_and_drags_use_the_painted_column() {
    for mode in MODES {
        for scale in [1., 2.] {
            let mut d = page(
                mode,
                "<span id=a>A日本漢B</span><br><span id=b>Try</span>",
                scale,
            );
            let a = d.select("#a").unwrap();
            let text = dom::children(d.inner(), a)[0];
            let place = |offset| Place { node: text, offset };
            let [left, top, width, height] = d.rect(a).unwrap();
            let x = (left + width / 2.) as f32;
            let (start, end) = if mode == "sideways-lr" {
                (top + height - 1., top + 1.)
            } else {
                (top + 1., top + height - 1.)
            };
            let start = start as f32;
            let end = end as f32;
            assert_eq!(d.inner().element_from_point(x, start), Some(a), "{mode}");
            let mut boxes = Vec::new();
            ranges::rects(d.inner_mut(), place(0), place(1), &mut boxes);
            let [rx, ry, rw, rh] = boxes[0];
            assert!((rx..=rx + rw).contains(&f64::from(x)));
            assert!((ry..=ry + rh).contains(&f64::from(start)));
            d.click_at(x, start);
            d.resolve();
            let [cx, cy, w, h] = d.caret().unwrap();
            assert!(
                w > h && (cx..=cx + w).contains(&x) && (cy - start).abs() <= 2.,
                "{mode}"
            );
            assert_eq!(d.text_around().unwrap().selected, 0..0);
            d.pointer_down(x, start, Button::Main, 0);
            d.pointer_move(x, end, 0);
            d.pointer_up(x, end, Button::Main, 0);
            d.resolve();
            let around = d.text_around().unwrap();
            assert_eq!(&around.text[around.selected], "A日本漢B", "{mode}");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn upright_han_uses_vertical_metrics_in_the_latin_span() {
    for scale in [1., 2.] {
        for mode in ["vertical-rl", "vertical-lr"] {
            let mut options = Options::new("/nonexistent", "index.html");
            options.viewport = (400, 240);
            options.scale = scale;
            let mut d = Doc::load(
                &format!(
                    "<!doctype html><style>body{{margin:0;font:16px/24px Arial}}\
                     div{{width:120px;height:180px;writing-mode:{mode}}}</style>\
                     <div contenteditable=true><span>A日本漢B</span></div>"
                ),
                &options,
            );
            let span = d.select("span").unwrap();
            let node = dom::children(d.inner(), span)[0];
            let place = |offset| Place { node, offset };
            for index in 1..4 {
                let mut rects = Vec::new();
                ranges::rects(d.inner_mut(), place(index), place(index + 1), &mut rects);
                let [_, y, w, h] = rects[0];
                assert!((w - 17.).abs() <= 1. && (h - 16.).abs() < 0.02, "{rects:?}");
                let expected = 10.671875 + (index - 1) as f64 * 16.;
                assert!((y - expected).abs() < 0.02, "{rects:?}");
            }
        }
    }
}
