//! The tile cache must show exactly what the document paints in one piece,
//! and scrolling must reuse tiles.

use krate_doc::tiles::{Target, TileCache, blit_clear, compose};
use krate_doc::{Doc, Options, Scheme};

fn page() -> String {
    let mut body = String::new();
    for i in 0..120 {
        body.push_str(&format!(
            "<p class=\"c{}\">Paragraph {i} with <b>bold</b>, <code>code</code> and a \
             <a href=\"#\">link</a> that wraps over more than one line of text in the column.</p>",
            i % 4
        ));
    }
    format!(
        r#"<!doctype html><html><head><style>
body {{ margin: 0; font: 15px/22px sans-serif; color: #223 }}
header {{ position: sticky; top: 0; height: 40px; background: linear-gradient(90deg, #135, #5a3, #931);
  box-shadow: 0 2px 8px rgba(0,0,0,.4) }}
p {{ margin: 8px 40px; padding: 6.5px 10.25px; border: 1px solid #99a; border-radius: 7px }}
.c1 {{ background: #eef; box-shadow: 0 1px 4px rgba(0,0,0,.3) }}
.c2 {{ background: radial-gradient(circle, #ffe, #fda); transform: rotate(0.4deg) }}
.c3 {{ opacity: .6; overflow: hidden; border-radius: 14px; background: #dfd }}
code {{ background: #ddd; padding: 1px 4px; border-radius: 3px }}
</style></head><body><header></header>{body}</body></html>"#
    )
}

fn doc(scale: f32) -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (700, 500);
    opts.scale = scale;
    opts.fonts.system = true;
    Doc::load(&page(), &opts)
}

/// Pixels with a channel further apart than `tolerance`.
fn differing(a: &[u8], b: &[u8], tolerance: u8) -> usize {
    assert_eq!(a.len(), b.len());
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(x, y)| {
            x.iter()
                .zip(y.iter())
                .any(|(p, q)| p.abs_diff(*q) > tolerance)
        })
        .count()
}

#[test]
fn tiles_equal_the_document_raster() {
    for scale in [1.0, 1.5] {
        let mut d = doc(scale);
        let mut cache = TileCache::new();
        // Back and forth, so that most tiles come from the cache and were
        // rasterized at another scroll offset.
        for scroll in [0.0, 37.0, 256.0, 1000.0, 1333.0, 1000.0, 40.0, 0.0] {
            d.scroll_viewport_to(0.0, scroll);
            d.resolve();
            let frame = d.record();
            let placed = cache.page(&frame);
            let tiles = compose(&placed, frame.width, frame.height);
            let own = d.render_viewport();
            assert_eq!((own.width, own.height), (frame.width, frame.height));
            assert_eq!(
                differing(&tiles, &own.rgba, 0),
                0,
                "scale {scale}, scroll {scroll}"
            );
        }
    }
}

// One raster of the viewport differs from the tiles only by the rounding of
// the rasterizer's 32-bit coordinates: a level or two in a few edge pixels.
// Anything more would be content missing from a tile.
#[test]
fn tiles_agree_with_one_raster_of_the_viewport() {
    let mut d = doc(1.0);
    for scroll in [0.0, 37.0, 1333.0] {
        d.scroll_viewport_to(0.0, scroll);
        d.resolve();
        let own = d.render_viewport();
        let whole = d.render_viewport_whole();
        let pixels = (own.width * own.height) as usize;
        assert_eq!(differing(&own.rgba, &whole.rgba, 3), 0, "scroll {scroll}");
        let off = differing(&own.rgba, &whole.rgba, 0);
        assert!(
            off * 100 < pixels,
            "{off} of {pixels} pixels differ, scroll {scroll}"
        );
    }
}

#[test]
fn scrolling_reuses_tiles() {
    let mut d = doc(1.0);
    let mut cache = TileCache::new();
    // Far enough down that the sticky header is stuck in both frames.
    d.scroll_viewport_to(0.0, 600.0);
    d.resolve();
    let frame = d.record();
    let first = cache.page(&frame).len();
    let before = cache.stats().rasterized;
    assert_eq!(before as usize, first);

    // The same frame again costs nothing.
    let frame = d.record();
    cache.page(&frame);
    assert_eq!(cache.stats().rasterized, before);

    // Ten pixels further: only tiles under the sticky header, which moved
    // over the page, and a new row at most.
    d.scroll_viewport_to(0.0, 610.0);
    d.resolve();
    let frame = d.record();
    let (cols, _) = frame.grid();
    cache.page(&frame);
    let redone = cache.stats().rasterized - before;
    assert!(
        redone <= 2 * cols as u64,
        "{redone} of {first} tiles rasterized again for a 10px scroll"
    );

    // A change in one paragraph redoes the tiles it touches only.
    let before = cache.stats().rasterized;
    let p = (1..120)
        .filter_map(|n| d.select(&format!("p:nth-of-type({n})")))
        .find(|p| d.rect(*p).unwrap()[1] > 800.0)
        .unwrap();
    d.set_attribute(p, "style", "background: #f00");
    d.resolve();
    let frame = d.record();
    cache.page(&frame);
    let redone = cache.stats().rasterized - before;
    assert!(
        redone >= 1 && redone <= cols as u64,
        "{redone} tiles for one paragraph"
    );
}

fn fixed_page() -> String {
    let mut body = String::new();
    for i in 0..80 {
        body.push_str(&format!(
            "<p class=\"c{}\">Paragraph {i} of a page with a fixed header and a fixed panel.</p>",
            i % 4
        ));
    }
    format!(
        r#"<!doctype html><html><head><style>
body {{ margin: 0; font: 15px/22px sans-serif; color: #223 }}
#bar {{ position: fixed; top: 0; left: 0; right: 0; height: 44px; z-index: 10;
  background: rgba(20, 60, 120, .85); color: #fff }}
#side {{ position: fixed; top: 60px; right: 12px; width: 150px; height: 200px;
  background: #fec; border: 1px solid #a80; border-radius: 6px }}
#under {{ position: fixed; inset: 0; z-index: -1; background: linear-gradient(#fff, #cde) }}
p {{ margin: 8px 40px; padding: 6px 10px; border: 1px solid #99a }}
.c1 {{ position: relative; background: #eef }}
.c3 {{ opacity: .7 }}
</style></head><body><div id=under></div><div id=bar>Bar</div><div id=side>Side</div>{body}</body></html>"#
    )
}

fn fixed_doc() -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (700, 500);
    opts.fonts.system = true;
    Doc::load(&fixed_page(), &opts)
}

// Boxes fixed to the viewport are layers of their own, in paint order: the
// frame shows what one raster of the viewport shows.
#[test]
fn fixed_layers_equal_one_raster() {
    let mut d = fixed_doc();
    let mut cache = TileCache::new();
    for scroll in [0.0, 37.0, 600.0, 611.0, 37.0] {
        d.scroll_viewport_to(0.0, scroll);
        d.resolve();
        let frame = d.record();
        assert!(
            frame.layers.iter().filter(|l| l.fixed).count() >= 2,
            "layers at scroll {scroll}: {:?}",
            frame.layers
        );
        let placed = cache.page(&frame);
        let tiles = compose(&placed, frame.width, frame.height);
        let whole = d.render_viewport_whole();
        assert_eq!(differing(&tiles, &whole.rgba, 3), 0, "scroll {scroll}");
    }
}

// A scroll step rasterizes the page tiles that come into view and nothing
// of the fixed boxes, whose tiles are aligned to the viewport.
#[test]
fn scrolling_under_fixed_boxes_reuses_tiles() {
    let mut d = fixed_doc();
    let mut cache = TileCache::new();
    d.scroll_viewport_to(0.0, 600.0);
    d.resolve();
    let frame = d.record();
    cache.page(&frame);
    let (cols, _) = frame.grid();
    for step in 1..=20 {
        let before = cache.stats().rasterized;
        d.scroll_viewport_to(0.0, 600.0 + step as f64 * 10.0);
        d.resolve();
        let frame = d.record();
        let placed = cache.page(&frame);
        let redone = cache.stats().rasterized - before;
        // At most one new row of the canvas and one of the layer the page
        // paints over the backdrop, which is fixed too (a negative z-index).
        assert!(
            redone <= 2 * cols as u64,
            "step {step}: {redone} of {} tiles rasterized",
            placed.len()
        );
    }
}

#[test]
fn raster_threads_change_no_pixel() {
    let mut pictures = Vec::new();
    for threads in [1, 2, 6] {
        let mut doc = doc(1.0);
        doc.scroll_viewport_to(0.0, 333.0);
        doc.resolve();
        let frame = doc.record();
        let mut cache = TileCache::new();
        cache.threads = threads;
        let placed = cache.page(&frame);
        assert_eq!(cache.stats().rasterized as usize, placed.len(), "{threads}");
        pictures.push(compose(&placed, frame.width, frame.height));
    }
    assert!(pictures[0] == pictures[1] && pictures[1] == pictures[2]);
}

fn scrolling_page() -> String {
    let mut body = String::new();
    for i in 0..150 {
        body.push_str(&format!(
            "<h2 id=h{i}>Section {i}</h2><p class=\"c{}\">Paragraph {i}, with <b>bold</b> text and a \
             <a href=\"#\">link</a>, long enough to wrap over two lines of the column.</p>",
            i % 3
        ));
    }
    format!(
        r#"<!doctype html><html><head><style>
body {{ margin: 0; font: 15px/22px sans-serif; color: #223 }}
header {{ position: sticky; top: 0; height: 48px; z-index: 20; background: rgba(255, 255, 255, .7);
  backdrop-filter: blur(8px) saturate(1.4); border-bottom: 1px solid #ccd }}
#side {{ position: fixed; top: 48px; left: 0; bottom: 0; width: 180px; z-index: 10;
  background: #f4f4f8; border-right: 1px solid #ccd }}
main {{ margin-left: 200px; margin-right: 40px }}
h2 {{ font-size: 28px; margin: 18px 0 6px }}
.c1 {{ background: #eef; box-shadow: 0 1px 4px rgba(0,0,0,.3) }}
.c2 {{ filter: blur(1px) }}
</style></head><body><header>Header</header><div id=side>Side</div><main>{body}</main></body></html>"#
    )
}

// What a scroll step may cost: no restyle and no layout, and no page tile
// rasterized again; only the tiles that come into view and those of the
// layers that move over the page (the sticky header with its blurred
// backdrop). The frame benchmark of the old renderer branch checks the same in a window.
#[test]
fn a_scroll_step_restyles_nothing_and_rasterizes_only_new_page_tiles() {
    use krate_doc::profile;
    for scale in [1.0, 2.0] {
        let mut opts = Options::new("/nonexistent", "index.html");
        opts.viewport = (900, 600);
        opts.scale = scale;
        opts.fonts.system = true;
        let mut d = Doc::load(&scrolling_page(), &opts);
        let mut cache = TileCache::new();
        d.resolve();
        cache.page(&d.record());
        let mut exposed = 0;
        for step in 1..=60 {
            d.scroll_viewport_to(0.0, step as f64 * 47.0);
            assert!(
                !d.inner().needs_resolve(),
                "scale {scale} step {step}: a scroll needs style or layout"
            );
            d.resolve();
            let frame = d.record();
            profile::take();
            cache.page(&frame);
            let (_, counts) = profile::take();
            assert!(
                counts.page_rasters <= counts.exposed,
                "scale {scale} step {step}: {} page tiles rasterized, {} came into view",
                counts.page_rasters,
                counts.exposed
            );
            exposed += counts.exposed;
        }
        assert!(exposed > 0);
    }
}

/// A bar that sticks with a blurred backdrop, over text.
fn bar_doc(scale: f32) -> Doc {
    let text = "<p>Words that scroll under the bar, over and over, until the end.</p>".repeat(90);
    let html = format!(
        "<!doctype html><style>body {{ margin: 0; font: 16px/24px sans-serif }}
         nav {{ height: 30.5px }} p {{ margin: 0 }}
         header {{ position: sticky; top: 0; height: 60px; z-index: 5; border-bottom: 1px solid #88a;
           background: rgba(255, 255, 255, .6); backdrop-filter: blur(6px); box-shadow: 0 1px 4px #0003 }}
         #round {{ position: fixed; left: 300px; top: 200px; width: 120px; height: 120px; z-index: 6;
           transform: rotate(45deg); backdrop-filter: invert(1) }}</style>
         <nav>nav</nav><header>The bar</header><div id=round></div>{text}"
    );
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (700, 500);
    opts.scale = scale;
    opts.fonts.system = true;
    Doc::load(&html, &opts)
}

// A box that sticks keeps its tiles while the page scrolls under it, and what
// shows through it is made of the tiles of the page.
#[test]
fn a_bar_that_sticks_keeps_its_tiles() {
    use krate_doc::profile;
    for scale in [1.0, 2.0] {
        let mut d = bar_doc(scale);
        let mut cache = TileCache::new();
        d.scroll_viewport_to(0.0, 100.0);
        d.resolve();
        cache.page(&d.record());
        for step in 1..40 {
            // Also between CSS pixels.
            d.scroll_viewport_to(0.0, 100.0 + f64::from(step) * 7.5);
            d.resolve();
            let frame = d.record();
            profile::take();
            cache.page(&frame);
            let (_, counts) = profile::take();
            assert!(counts.rasters <= counts.exposed, "step {step}: {counts:?}");
            assert_eq!(counts.backdrops, 2, "step {step}");
        }
        // The page stands still: nothing is drawn.
        let frame = d.record();
        profile::take();
        cache.page(&frame);
        let (_, counts) = profile::take();
        assert_eq!((counts.rasters, counts.backdrops), (0, 0));
    }
}

// The backdrop as tiles make it, against one filter run over a picture of the
// page without the bar.
#[test]
fn a_composited_backdrop_is_that_of_the_page() {
    let mut d = bar_doc(1.0);
    let picture = |d: &mut Doc, y: f64| {
        d.scroll_viewport_to(0.0, y);
        d.resolve();
        let frame = d.record();
        compose(&TileCache::new().page(&frame), frame.width, frame.height)
    };
    let with = picture(&mut d, 333.0);
    let round = d.select("#round").unwrap();
    d.set_attribute(round, "style", "display: none");
    let without = picture(&mut d, 333.0);
    let px = |all: &[u8], x: usize, y: usize| {
        let at = (y * 700 + x) * 4;
        [all[at], all[at + 1], all[at + 2]]
    };
    let mut dark = 0;
    // The box stands on its corner, around 360,260.
    for y in 180..340usize {
        for x in 280..440usize {
            if x.abs_diff(360) + y.abs_diff(260) > 82 {
                if x.abs_diff(360) + y.abs_diff(260) > 88 {
                    assert_eq!(px(&with, x, y), px(&without, x, y), "{x},{y}");
                }
                continue;
            }
            let (a, b) = (px(&with, x, y), px(&without, x, y));
            dark += usize::from(b[0] < 100);
            for c in 0..3 {
                assert!(a[c].abs_diff(255 - b[c]) <= 1, "{x},{y}: {a:?} over {b:?}");
            }
        }
    }
    assert!(dark > 100, "no text under the box");
}

#[test]
fn a_cache_at_rest_keeps_what_shows() {
    let mut d = doc(1.0);
    let mut cache = TileCache::new();
    let mut shown = 0;
    for scroll in [0.0, 1000.0, 2000.0] {
        d.scroll_viewport_to(0.0, scroll);
        d.resolve();
        shown = cache.page(&d.record()).len();
    }
    assert!(cache.stats().held > shown);
    cache.rest();
    let before = cache.stats();
    assert!(before.held <= shown, "{before:?}, {shown} tiles shown");
    cache.page(&d.record());
    assert_eq!(cache.stats().rasterized, before.rasterized);
}

// Changes of a line, of a box and of what lies in a layer, each drawn into a copy
// of the tile before it, against a cache that has nothing to start from.
#[test]
fn a_part_drawn_anew_is_as_the_whole() {
    let mut d = doc(1.0);
    let mut cache = TileCache::new();
    d.scroll_viewport_to(0.0, 90.0);
    d.resolve();
    cache.page(&d.record());
    let ps: Vec<_> = (0..12)
        .map(|n| d.select(&format!("p:nth-of-type({})", n + 1)).expect("p"))
        .collect();
    let steps: [(usize, &str); 7] = [
        (3, "color: #c00"),
        (4, "text-decoration: underline"),
        (5, "background: #fdd"),
        (6, "border-color: red; opacity: .8"),
        (3, "color: #223"),
        (4, "outline: 2px solid blue"),
        (5, "visibility: hidden"),
    ];
    let mut patched = 0;
    for (n, style) in steps {
        d.set_attribute(ps[n], "style", style);
        d.resolve();
        let frame = d.record();
        let got = compose(&cache.page(&frame), frame.width, frame.height);
        let want = compose(&TileCache::new().page(&frame), frame.width, frame.height);
        assert_eq!(differing(&got, &want, 2), 0, "{style}");
        patched = cache.stats().patched;
    }
    assert!(patched > 0);
}

// One word costs its line, however much of the tile is text.
#[test]
fn one_word_draws_a_line_and_not_a_tile() {
    let words = "<span>word</span> ".repeat(900);
    let html =
        format!("<!doctype html><style>body{{margin:0;font:15px/22px sans-serif}}</style>{words}");
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (700, 500);
    let mut d = Doc::load(&html, &opts);
    d.resolve();
    let mut cache = TileCache::new();
    let old = cache.page(&d.record());
    let span = d.select("span:nth-of-type(150)").expect("span");
    d.set_attribute(span, "style", "color: red");
    d.resolve();
    let before = cache.stats();
    let placed = cache.page(&d.record());
    let now = cache.stats();
    let made = now.rasterized - before.rasterized;
    assert!((1..=4).contains(&made), "{made}");
    assert_eq!(now.patched - before.patched, made);
    for (a, b) in old.iter().zip(&placed) {
        if a.tile.key != b.tile.key {
            let [x0, y0, x1, y1] = b.tile.since(a.tile.key).expect("made from the old one");
            assert!(x1 - x0 <= 140 && y1 - y0 <= 96, "{x0},{y0} to {x1},{y1}");
        }
    }
}

// A long block of code of which a window shows a part.
#[test]
fn lines_far_from_the_window_are_not_recorded() {
    let lines: String = (0..3000)
        .map(|i| format!("<b>line</b> {i} <i>of</i> many\n"))
        .collect();
    let html = format!(
        "<!doctype html><style>body{{margin:0}}pre{{margin:0;font:14px/20px monospace}}</style><pre>{lines}</pre>"
    );
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (700, 500);
    let mut d = Doc::load(&html, &opts);
    d.resolve();
    let mut pictures = Vec::new();
    for y in [0.0, 30_000.0, 59_500.0] {
        d.scroll_viewport_to(0.0, y);
        d.resolve();
        let frame = d.record();
        assert!(
            frame.items.len() < 500,
            "{y}: {} commands",
            frame.items.len()
        );
        pictures.push(compose(
            &TileCache::new().page(&frame),
            frame.width,
            frame.height,
        ));
    }
    let ink = |p: &Vec<u8>| p.as_chunks::<4>().0.iter().filter(|px| px[0] < 128).count();
    let inks: Vec<_> = pictures.iter().map(ink).collect();
    assert!(
        inks.iter()
            .all(|n| *n > 5000 && n.abs_diff(inks[1]) < inks[1] / 4),
        "{inks:?}"
    );
}

#[test]
fn tiles_of_text_take_a_fraction_of_their_pixels() {
    let mut doc = doc(1.0);
    let frame = doc.record();
    let mut cache = TileCache::new();
    let picture = |cache: &mut TileCache| {
        let placed = cache.page(&frame);
        (compose(&placed, frame.width, frame.height), placed.len())
    };
    let (first, shown) = picture(&mut cache);
    let pixels = shown * 256 * 256 * 4;
    // Two of them with each picture, once they are there for a while.
    for _ in 0..3 + shown / 2 {
        assert!(picture(&mut cache).0 == first);
    }
    let bytes = cache.stats().bytes;
    assert!(bytes * 2 < pixels, "{bytes} of {pixels}");
    // All of them when the window rests.
    let mut cache = TileCache::new();
    picture(&mut cache);
    cache.rest();
    assert_eq!(cache.stats().bytes, bytes);
    assert!(picture(&mut cache).0 == first);
    assert_eq!(cache.stats().rasterized as usize, shown);
}

#[test]
fn root_scheme_canvas_tracks_the_system() {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (300, 40);
    let mut doc = Doc::load(
        "<!doctype html><style>:root{color-scheme:light dark}</style>",
        &opts,
    );
    let root = doc.select("html").unwrap();
    let mut cache = TileCache::new();
    let dark = [18, 18, 18, 255];
    let white = [255; 4];
    for (scheme, expected) in [
        (Scheme::Light, white),
        (Scheme::Dark, dark),
        (Scheme::Light, white),
    ] {
        doc.set_scheme(scheme);
        doc.resolve();
        let frame = doc.record();
        let (w, h) = (frame.width, frame.height);
        let cached = compose(&cache.page(&frame), w, h);
        assert_eq!(&cached[..4], &expected, "{scheme:?}");
        assert!(cached.chunks_exact(4).all(|px| px == expected));
        assert!(doc.render().rgba == cached);
        assert!(doc.render_viewport_whole().rgba == cached);
        assert_eq!(doc.style(root, "background-color"), "rgba(0, 0, 0, 0)");
    }
}

#[test]
fn root_scheme_canvas_sits_behind_author_backgrounds() {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (32, 32);
    for (rule, expected, alpha) in [
        ("", [18, 18, 18, 255], 0),
        ("html{background:#abcdef}", [171, 205, 239, 255], 255),
        ("body{background:#123456}", [18, 52, 86, 255], 255),
        ("body{background:#00000080}", [9, 9, 9, 255], 128),
    ] {
        let mut doc = Doc::load(
            &format!("<!doctype html><style>:root{{color-scheme:dark}}{rule}</style>"),
            &opts,
        );
        assert_eq!(&doc.render_viewport().rgba[..4], &expected, "{rule}");
        let mut frame = doc.record();
        frame.clear = true;
        let mut pixels = vec![0; 32 * 32];
        let mut target = Target {
            pixels: &mut pixels,
            width: 32,
            clip: [0, 0, 32, 32],
        };
        blit_clear(&mut target, &TileCache::new().page(&frame), (0, 0));
        assert_eq!(pixels[0] >> 24, alpha, "{rule}");
    }
}

/// A page of a clear window, put over white, is the page of one that is not:
/// no pixel of its tiles loses its alpha.
#[test]
fn a_clear_page_over_white_is_the_opaque_one() {
    // The last one has a box behind it all over.
    for (mut doc, threads, clear) in [
        (doc(1.0), 1, true),
        (doc(1.5), 4, true),
        (fixed_doc(), 4, false),
    ] {
        doc.scroll_viewport_to(0.0, 170.0);
        doc.resolve();
        let mut frame = doc.record();
        let (width, height) = (frame.width, frame.height);
        let opaque = compose(&TileCache::new().page(&frame), width, height);
        frame.clear = true;
        let mut cache = TileCache::new();
        cache.threads = threads;
        let placed = cache.page(&frame);
        assert!(placed.iter().all(|p| p.alpha));
        // No canvas is made that nobody shows.
        assert!(cache.stats().rasterized as usize <= placed.len());
        let mut pixels = vec![0; (width * height) as usize];
        let mut to = Target {
            pixels: &mut pixels,
            width,
            clip: [0, 0, width as i32, height as i32],
        };
        blit_clear(&mut to, &placed, (0, 0));
        assert_eq!(pixels.iter().any(|px| px >> 24 == 0), clear);
        let over_white = pixels.iter().flat_map(|px| {
            let white = 255 - (px >> 24);
            [16, 8, 0]
                .map(|shift| ((px >> shift & 0xff) + white).min(255) as u8)
                .into_iter()
                .chain([255])
        });
        let over_white: Vec<u8> = over_white.collect();
        assert_eq!(differing(&over_white, &opaque, 3), 0);
    }
}
