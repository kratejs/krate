//! Lines under text and faces made bold: what the platform's browser draws.

use krate_doc::{Doc, Options, Source, ORIGIN};
use std::sync::Arc;

struct Site;

impl Source for Site {
    fn read(&self, url: &str) -> Option<Vec<u8>> {
        (url.strip_prefix(ORIGIN) == Some("/own.otf")).then(|| blitz_dom::BULLET_FONT.to_vec())
    }
}

/// Pixels of a page with a white background, row by row.
fn draw(body: &str) -> (usize, Vec<[u8; 4]>) {
    let mut options = Options::new("", "index.html");
    options.viewport = (300, 120);
    options.source = Some(Arc::new(Site));
    let html = format!(
        "<!doctype html><style>@font-face {{ font-family: Own; src: url(/own.otf) }} \
         body {{ margin: 0; background: #fff; font: 18px/30px sans-serif }}</style>{body}"
    );
    let image = Doc::load(&html, &options).render_viewport();
    let pixels = image.rgba.as_chunks::<4>().0.to_vec();
    (image.width as usize, pixels)
}

/// Where pure red is, the colour the lines here are.
fn red(body: &str) -> (Vec<usize>, usize) {
    let (width, pixels) = draw(body);
    let (mut rows, mut right) = (Vec::new(), 0);
    for (y, row) in pixels.chunks_exact(width).enumerate() {
        for (x, [r, g, b, _]) in row.iter().enumerate() {
            // Any trace of the line, pale ones too.
            if *r == 255 && *g == *b && *g < 255 {
                assert_eq!(*g, 0, "a line between two rows of pixels, at {x},{y}");
                right = right.max(x);
                if !rows.contains(&y) {
                    rows.push(y);
                }
            }
        }
    }
    (rows, right)
}

const LINE: &str = "text-decoration: underline; text-decoration-color: #f00; color: #fff";

#[test]
fn an_underline_is_whole_rows_of_pixels() {
    for more in [
        "text-decoration-thickness: 1px; text-underline-offset: .2em",
        // A tenth of 18px, which Chrome draws one pixel thick.
        "",
    ] {
        let (rows, _) = red(&format!("<span style='{LINE}; {more}'>nnnn</span>"));
        assert_eq!(rows.len(), 1, "{more}: {rows:?}");
    }
    let (rows, _) = red(&format!(
        "<span style='{LINE}; text-decoration-thickness: 3px'>nnnn</span>"
    ));
    assert_eq!(rows.len(), 3);
}

#[test]
fn white_space_at_a_line_end_has_no_underline() {
    let (_, word) = red(&format!("<span style='{LINE}'>React</span>"));
    let (rows, wrapped) = red(&format!(
        "<div style='width: 60px'><span style='{LINE}'>React guide</span></div>"
    ));
    assert_eq!(rows.len(), 2, "two lines: {rows:?}");
    // The second line, "guide", is about as long; neither reaches over the space.
    assert!(wrapped <= word + 1, "{wrapped} past {word}");
}

#[test]
fn a_bold_face_is_made_of_a_regular_one() {
    let ink = |weight: u32| {
        let (_, pixels) = draw(&format!(
            "<b style='font: {weight} 60px Own'>\u{2022}\u{2022}</b>"
        ));
        pixels.iter().map(|p| u64::from(255 - p[0])).sum::<u64>()
    };
    let (regular, bold) = (ink(400), ink(700));
    assert!(bold * 100 > regular * 108, "{regular} {bold}");
}

#[test]
fn a_line_colour_mixed_with_the_text_colour_keeps_its_alpha() {
    let (width, pixels) = draw(
        "<span style='color: #f00; text-decoration: underline 2px; \
         text-decoration-color: color-mix(in srgb, currentColor 35%, transparent)'>\
         &#160;&#160;&#160;&#160;</span>",
    );
    let pale = |p: &[u8; 4]| p[0] == 255 && p[1].abs_diff(166) <= 2;
    let lines: Vec<_> = pixels.chunks_exact(width).map(|row| row[2]).collect();
    assert_eq!(lines.iter().filter(|p| pale(p)).count(), 2, "{lines:?}");
}
