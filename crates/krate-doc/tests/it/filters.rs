//! Filters, backdrop filters, blend modes, clip paths and masks in the
//! document's raster: pixels of small pages whose colours are known.

use krate_doc::{Doc, Options};

fn doc(body: &str, style: &str) -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (600, 400);
    opts.fonts.system = true;
    let html = format!(
        "<!doctype html><html><head><style>html,body{{margin:0;background:#fff}} div{{position:absolute}} {style}</style></head><body>{body}</body></html>"
    );
    Doc::load(&html, &opts)
}

struct Shot {
    width: u32,
    rgba: Vec<u8>,
}

impl Shot {
    fn of(doc: &mut Doc) -> Shot {
        doc.resolve();
        let image = doc.render_viewport();
        Shot {
            width: image.width,
            rgba: image.rgba,
        }
    }

    fn px(&self, x: u32, y: u32) -> [u8; 3] {
        let at = ((y * self.width + x) * 4) as usize;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2]]
    }
}

fn near(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= tolerance)
}

#[test]
fn blur_spreads_an_edge_and_reaches_outside_the_box() {
    // Black on the left, white on the right, the seam at x = 300: across
    // the tile boundary at 256 and inside the next tile.
    let mut d = doc(
        r#"<div id="f"><div class="l"></div><div class="r"></div></div>"#,
        "#f{left:200px;top:100px;width:200px;height:200px;filter:blur(8px)} .l{left:0;top:0;width:100px;height:200px;background:#000} .r{left:100px;top:0;width:100px;height:200px;background:#00f}",
    );
    let s = Shot::of(&mut d);
    // Far from every edge the colours stand.
    assert!(near(s.px(240, 200), [0, 0, 0], 3), "{:?}", s.px(240, 200));
    assert!(near(s.px(360, 200), [0, 0, 255], 3), "{:?}", s.px(360, 200));
    // At the seam they mix, and the mix rises across it.
    let seam = s.px(300, 200);
    assert!((90..166).contains(&seam[2]) && seam[0] < 4, "{seam:?}");
    assert!(s.px(292, 200)[2] < seam[2] && seam[2] < s.px(308, 200)[2]);
    // The blur leaks outside the box: left of it the white page darkens.
    let outside = s.px(194, 200);
    assert!(outside[0] < 250 && outside[0] > 40, "{outside:?}");
    assert_eq!(s.px(150, 200), [255, 255, 255]);
    // The tile boundary at x = 256 does not show: neighbours are alike.
    for y in [120, 200, 280] {
        let (a, b) = (s.px(255, y), s.px(256, y));
        assert!(near(a, b, 6), "a step at the tile boundary: {a:?} {b:?}");
    }
    let (a, b) = (s.px(300, 255), s.px(300, 256));
    assert!(near(a, b, 6), "a step at the tile boundary: {a:?} {b:?}");
}

#[test]
fn colour_filters() {
    let mut d = doc(
        r#"<div id="a" class="b"></div><div id="g" class="b"></div><div id="o" class="b"></div><div id="c" class="b"></div><div id="i" class="b"></div><div id="two" class="b"></div>"#,
        ".b{top:20px;width:60px;height:60px;background:#c86432} #a{left:20px;filter:brightness(0.5)} #g{left:100px;filter:grayscale(1)} #o{left:180px;filter:opacity(0.5)} #c{left:260px;filter:contrast(0)} #i{left:340px;filter:invert(1)} #two{left:420px;filter:brightness(0.5) invert(1)}",
    );
    let s = Shot::of(&mut d);
    assert!(
        near(s.px(50, 50), [100, 50, 25], 2),
        "brightness {:?}",
        s.px(50, 50)
    );
    let g = s.px(130, 50);
    assert!(
        g[0] == g[1] && g[1] == g[2] && near(g, [118, 118, 118], 4),
        "grayscale {g:?}"
    );
    assert!(
        near(s.px(210, 50), [228, 178, 153], 2),
        "opacity {:?}",
        s.px(210, 50)
    );
    assert!(
        near(s.px(290, 50), [128, 128, 128], 2),
        "contrast {:?}",
        s.px(290, 50)
    );
    assert!(
        near(s.px(370, 50), [55, 155, 205], 2),
        "invert {:?}",
        s.px(370, 50)
    );
    assert!(
        near(s.px(450, 50), [155, 205, 230], 2),
        "two functions {:?}",
        s.px(450, 50)
    );
}

#[test]
fn drop_shadow_follows_the_shape() {
    let mut d = doc(
        r#"<div id="s"></div>"#,
        "#s{left:100px;top:100px;width:80px;height:80px;background:#00f;filter:drop-shadow(30px 30px 0 #f00)}",
    );
    let s = Shot::of(&mut d);
    assert_eq!(s.px(140, 140), [0, 0, 255]);
    // Beside the box, where only the shadow is.
    assert!(near(s.px(200, 200), [255, 0, 0], 2), "{:?}", s.px(200, 200));
    assert!(near(s.px(195, 150), [255, 0, 0], 2), "{:?}", s.px(195, 150));
    assert_eq!(s.px(90, 90), [255, 255, 255]);
    assert_eq!(s.px(230, 230), [255, 255, 255]);
}

#[test]
fn backdrop_filters_change_what_is_under_the_box() {
    let mut d = doc(
        r#"<div class="l"></div><div class="r"></div><div id="inv"></div><div id="blur"></div>"#,
        ".l{left:0;top:0;width:300px;height:400px;background:#000} .r{left:300px;top:0;width:300px;height:400px;background:#0f0} #inv{left:100px;top:20px;width:400px;height:60px;backdrop-filter:invert(1)} #blur{left:100px;top:150px;width:400px;height:200px;backdrop-filter:blur(10px)}",
    );
    let s = Shot::of(&mut d);
    // Inverted under the first box, untouched beside it.
    assert!(
        near(s.px(200, 50), [255, 255, 255], 2),
        "{:?}",
        s.px(200, 50)
    );
    assert!(near(s.px(400, 50), [255, 0, 255], 2), "{:?}", s.px(400, 50));
    assert_eq!(s.px(50, 50), [0, 0, 0]);
    assert_eq!(s.px(550, 50), [0, 255, 0]);
    assert_eq!(s.px(200, 100), [0, 0, 0]);
    // Blurred under the second: the seam is a ramp inside the box only.
    let seam = s.px(300, 250);
    assert!((90..166).contains(&seam[1]), "{seam:?}");
    assert!(s.px(290, 250)[1] < seam[1] && seam[1] < s.px(310, 250)[1]);
    assert!(near(s.px(200, 250), [0, 0, 0], 3) && near(s.px(400, 250), [0, 255, 0], 3));
    assert_eq!(s.px(299, 120), [0, 0, 0], "no blur outside the box");
    assert_eq!(s.px(300, 120), [0, 255, 0]);
    // No step where the tile boundary (y = 256) crosses the box.
    let (a, b) = (s.px(300, 255), s.px(300, 256));
    assert!(near(a, b, 6), "{a:?} {b:?}");
}

#[test]
fn a_fixed_box_with_a_backdrop_filter_follows_the_page_under_it() {
    let mut d = doc(
        r#"<div class="k"></div><div class="w"></div><div id="bar"></div>"#,
        ".k{position:static;width:600px;height:500px;background:#000} .w{position:static;width:600px;height:2000px;background:#08f} #bar{position:fixed;left:0;top:0;width:600px;height:50px;backdrop-filter:invert(1)}",
    );
    let s = Shot::of(&mut d);
    assert!(
        near(s.px(300, 25), [255, 255, 255], 2),
        "{:?}",
        s.px(300, 25)
    );
    assert_eq!(s.px(300, 100), [0, 0, 0]);
    d.scroll_viewport_to(0.0, 700.0);
    let s = Shot::of(&mut d);
    assert!(
        near(s.px(300, 25), [255, 119, 0], 2),
        "after the scroll: {:?}, below the bar {:?}",
        s.px(300, 25),
        s.px(300, 100)
    );
    assert_eq!(s.px(300, 100), [0, 136, 255]);
}

#[test]
fn blend_modes_clip_paths_and_masks() {
    let mut d = doc(
        r#"<div class="base"></div><div id="mul"></div><div id="scr"></div><div id="circle"></div><div id="inset"></div><div id="poly"></div><div id="mask"></div>"#,
        ".base{left:0;top:0;width:200px;height:100px;background:#808000} #mul{left:20px;top:20px;width:60px;height:60px;background:#ff8080;mix-blend-mode:multiply} #scr{left:110px;top:20px;width:60px;height:60px;background:#404040;mix-blend-mode:screen} #circle{left:20px;top:150px;width:100px;height:100px;background:#f00;clip-path:circle(40px at 50px 50px)} #inset{left:150px;top:150px;width:100px;height:100px;background:#f00;clip-path:inset(20px)} #poly{left:280px;top:150px;width:100px;height:100px;background:#f00;clip-path:polygon(0 0,100% 0,0 100%)} #mask{left:420px;top:150px;width:100px;height:100px;background:#00f;mask-image:linear-gradient(to right,#000,transparent)}",
    );
    let s = Shot::of(&mut d);
    // multiply: 0x80 * 0xff, 0x80 * 0x80, 0.
    assert!(
        near(s.px(50, 50), [128, 64, 0], 2),
        "multiply {:?}",
        s.px(50, 50)
    );
    // screen: 1 - (1 - a)(1 - b).
    assert!(
        near(s.px(140, 50), [160, 160, 64], 2),
        "screen {:?}",
        s.px(140, 50)
    );
    // circle: the centre is red, the corners are not.
    assert_eq!(s.px(70, 200), [255, 0, 0]);
    assert_eq!(s.px(24, 154), [255, 255, 255]);
    assert_eq!(s.px(116, 246), [255, 255, 255]);
    // inset: a margin of 20px is cut away.
    assert_eq!(s.px(200, 200), [255, 0, 0]);
    assert_eq!(s.px(160, 200), [255, 255, 255]);
    assert_eq!(s.px(240, 240), [255, 255, 255]);
    // polygon: the upper left triangle.
    assert_eq!(s.px(300, 170), [255, 0, 0]);
    assert_eq!(s.px(370, 240), [255, 255, 255]);
    // mask: opaque on the left, fading to nothing on the right.
    let (left, mid, right) = (s.px(424, 200), s.px(470, 200), s.px(516, 200));
    assert!(left[0] < 20 && left[2] == 255, "mask left {left:?}");
    assert!((100..156).contains(&mid[0]), "mask middle {mid:?}");
    assert!(right[0] > 235, "mask right {right:?}");
}

#[test]
fn a_cache_follows_the_page_under_a_fixed_backdrop_filter() {
    use krate_doc::tiles::{compose, TileCache};
    let mut d = doc(
        r#"<div class="k"></div><div class="w"></div><div id="bar"></div>"#,
        ".k{position:static;width:600px;height:500px;background:#000} .w{position:static;width:600px;height:2000px;background:#08f} #bar{position:fixed;left:0;top:0;width:600px;height:50px;backdrop-filter:invert(1)}",
    );
    // One thread and several must give the same pixels.
    for threads in [1, 4] {
        let mut cache = TileCache::new();
        cache.threads = threads;
        let mut shots = Vec::new();
        for scroll in [0.0, 700.0, 0.0] {
            d.scroll_viewport_to(0.0, scroll);
            d.resolve();
            let frame = d.record();
            let placed = cache.page(&frame);
            let rgba = compose(&placed, frame.width, frame.height);
            let at = (25 * frame.width as usize + 300) * 4;
            shots.push([rgba[at], rgba[at + 1], rgba[at + 2]]);
        }
        assert!(near(shots[0], [255, 255, 255], 2), "{threads}: {shots:?}");
        assert!(near(shots[1], [255, 119, 0], 2), "{threads}: {shots:?}");
        assert_eq!(shots[0], shots[2], "{threads}");
    }
}
