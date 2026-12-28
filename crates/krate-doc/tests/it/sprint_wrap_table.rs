//! Chromium 161 comparisons for fractional inline advances and table fixup.

use krate_doc::{Doc, Options};

fn page(html: &str) -> Doc {
    scaled_page(html, 1.0)
}

fn scaled_page(html: &str, scale: f32) -> Doc {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/base-docs-theme/src");
    let mut options = Options::new(root, "index.html");
    options.viewport = (900, 800);
    options.scale = scale;
    let mut doc = Doc::load(html, &options);
    doc.settle();
    assert!(doc.net_log().missing.is_empty());
    doc
}

fn rect(doc: &Doc, selector: &str) -> [f64; 4] {
    doc.rect(doc.select(selector).unwrap()).unwrap()
}

#[test]
fn wrapped_link_only_hits_a_preserved_trailing_space() {
    for scale in [1.0, 2.0] {
        for (white_space, kept) in [
            ("normal", false),
            ("pre-line", false),
            ("pre-wrap", true),
            ("break-spaces", true),
        ] {
            let html = format!(
                "<!doctype html><style>\
                 @font-face{{font-family:Inter;src:url(/fonts/inter.woff2);font-weight:100 900}}\
                 body{{margin:0;font:500 16px/28px Inter}}\
                 div{{width:112px;margin-left:18px;white-space:{white_space}}}</style>\
                 <div>Go <a href='#'>docs platform</a></div>"
            );
            let doc = scaled_page(&html, scale);
            let link = doc.select("a").unwrap();
            let hits = |x, y| doc.inner().element_from_point(x, y) == Some(link);
            assert!(hits(78.0, 14.0));
            assert_eq!(hits(83.0, 14.0), kept, "{white_space} at {scale}x");
            assert!(!hits(88.0, 14.0));
            assert!(hits(24.0, 42.0));
        }
    }
}

#[test]
fn changing_white_space_rewraps_text_at_the_same_width() {
    let mut doc = page(
        "<!doctype html><style>\
         @font-face{font-family:Inter;src:url(/fonts/inter.woff2);font-weight:100 900}\
         div{font:20px/32px Inter}</style>\
         <div style='width:120px; white-space:normal'>one two three four five six</div>",
    );
    let div = doc.select("div").unwrap();
    let [_, _, width, wrapped] = rect(&doc, "div");
    assert_eq!(width, 120.0);
    assert!(wrapped > 32.0);
    for (value, expected) in [("nowrap", 32.0), ("normal", wrapped)] {
        krate_doc::dom::set_style(doc.inner_mut(), div, "white-space", value);
        doc.resolve_for_script();
        let [_, _, w, height] = rect(&doc, "div");
        assert_eq!((w, height), (width, expected), "white-space: {value}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn thai_wraps_between_words_without_spaces() {
    // With no Thai dictionary the normal paragraph stayed on one line too.
    let phrase = "ภาษาไทย";
    let text = phrase.repeat(4);
    let html = format!(
        "<!doctype html><style>div {{ font:20px/32px Arial,sans-serif; width:120px }}</style>\
         <div lang=th id=normal>{text}</div>\
         <div lang=th id=single style='white-space:nowrap'>{text}</div>"
    );
    for scale in [1.0, 2.0] {
        let doc = scaled_page(&html, scale);
        for selector in ["#single", "#normal"] {
            let node = doc.inner().get_node(doc.select(selector).unwrap()).unwrap();
            let element = node.data.downcast_element().unwrap();
            let layout = &element.inline_layout_data.as_deref().unwrap().layout;
            let mut end = 0;
            for line in layout.lines() {
                let range = line.text_range();
                assert_eq!(range.start, end);
                end = range.end;
                let offset = end % phrase.len();
                assert!(offset == 0 || offset == "ภาษา".len(), "break at byte {end}");
                let mut glyphs = line
                    .runs()
                    .flat_map(|r| r.clusters())
                    .flat_map(|c| c.glyphs())
                    .peekable();
                assert!(glyphs.peek().is_some(), "empty Thai line");
                assert!(glyphs.all(|g| g.id != 0), "missing Thai glyph");
            }
            assert_eq!(end, text.len());
            if selector == "#single" {
                assert_eq!(layout.len(), 1);
            } else {
                assert!(layout.len() > 1, "Thai did not wrap at scale {scale}");
            }
        }
        assert!(rect(&doc, "#normal")[3] > rect(&doc, "#single")[3]);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn thai_system_ui_wraps_differently_from_named_thonburi() {
    let text = "ภาษาไทย".repeat(4);
    let html = format!(
        "<!doctype html><style>div {{ font:20px/32px system-ui; width:240px }}</style>\
         <div lang=th id=ui>{text}</div>\
         <div lang=th id=blink style='font-family:BlinkMacSystemFont'>{text}</div>\
         <div lang=th id=named style='font-family:Thonburi,system-ui'>{text}</div>\
         <div lang=th id=later style='font-family:system-ui,Thonburi'>{text}</div>\
         <div lang=th id=arial style='font-family:Arial,system-ui'>{text}</div>"
    );
    for scale in [1.0, 2.0] {
        let doc = scaled_page(&html, scale);
        // Three repetitions fit in 240px with Thonburi, but the UI
        // variant pushes the last word onto the next line.
        let ui = "ภาษาไทยภาษาไทยภาษา";
        let regular = "ภาษาไทยภาษาไทยภาษาไทย";
        for (selector, first) in [
            ("#ui", ui),
            ("#blink", ui),
            ("#named", regular),
            ("#later", regular),
            ("#arial", regular),
        ] {
            let node = doc.inner().get_node(doc.select(selector).unwrap()).unwrap();
            let element = node.data.downcast_element().unwrap();
            let layout = &element.inline_layout_data.as_deref().unwrap().layout;
            assert_eq!(layout.len(), 2);
            let line = layout.lines().next().unwrap();
            assert_eq!(&text[line.text_range()], first, "{selector} at {scale}x");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn fractional_spans_reserve_whole_layout_units_before_wrapping() {
    // Reduced from mixed-font case 2389. A single run fits in 254px.
    // Spans make the same text occupy two more layout units (1/64 px).
    let html = "<!doctype html><style>\
       @font-face{font-family:Inter;src:url(/fonts/inter.woff2);font-weight:100 900}\
       body{margin:0;font:20px/32px Inter} div{width:254px;text-wrap:pretty}\
       </style><div><span>fycydz</span> <span>gvcvbrsf</span> <span>ywyr</span> <span>xzxe</span></div>\
       <div id=plain>fycydz gvcvbrsf ywyr xzxe</div>";
    for scale in [1.0, 2.0] {
        let doc = scaled_page(html, scale);
        assert_eq!(rect(&doc, "div")[3], 64.0);
        assert_eq!(rect(&doc, "#plain")[3], 32.0);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn measured_padding_does_not_force_an_extra_line() {
    // From the native getting-started guide. Rounding across the code
    // element's padding used to move the final word to a second line.
    let html = "<!doctype html><style>\
       @font-face{font-family:Inter;src:url(/fonts/inter.woff2);font-weight:100 900}\
       @font-face{font-family:Mono;src:url(/fonts/jetbrains-mono.woff2);font-weight:100 800}\
       body{margin:0;font:17px/1.7 Inter} p{margin:0;width:608px;text-wrap:pretty}\
       code{font:450 .875em/1.7 Mono;padding:.15em .35em}\
       </style><p><code>doctor</code> reads the config and reports what the app needs and what is there:</p>";
    for scale in [1.0, 2.0] {
        let doc = scaled_page(html, scale);
        assert!((rect(&doc, "p")[3] - 28.890625).abs() < 0.01);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn link_and_closing_padding_follow_the_reflowed_word() {
    for width in [253, 254, 255] {
        for pad in [0, 3] {
            let doc = page(&format!(
                "<!doctype html><style>\
             @font-face{{font-family:Inter;src:url(/fonts/inter.woff2);font-weight:100 900}}\
             body{{margin:0;font:20px/32px Inter}} div{{width:{width}px;text-wrap:pretty}}\
             a{{font-weight:600;padding-inline-end:{pad}px}}\
             </style><div><span>ytdf</span> <span><a href='#first'>fsvvdxd</a></span> <span>dtbzwbda</span> \
             <span>fycydz</span> <span>gvcvbrsf</span> <span>ywyr</span> <span id=word>xzxe</span> \
             <span><a id=link href='#second'>ufasxatfr</a></span> <span>zg</span> <span>ts</span> \
             <span>dxrsdux</span> <span>rxubwucdas</span></div>"
            ));
            let (x, top) = if width == 255 {
                (0.0, 36.0)
            } else {
                (49.71875, 68.0)
            };
            assert_eq!(rect(&doc, "#word")[1], top);
            let [left, y, w, _] = rect(&doc, "#link");
            let expected = 87.15625 + f64::from(pad);
            assert!(
                (left - x).abs() < 0.02 && y == 68.0 && (w - expected).abs() < 0.02,
                "{width} {pad}: {left} {y} {w}"
            );
            let link = doc.select("#link").unwrap();
            let hit = |at: f64| doc.inner().element_from_point(at as f32, 80.0) == Some(link);
            for at in [x + 2.0, x + expected / 2.0, x + expected - 2.0] {
                assert!(hit(at), "{width} {pad} at {at}");
            }
            assert!(!hit(x - 2.0) && !hit(x + expected + 2.0));
        }
    }
}

#[test]
fn inline_edges_share_the_hit_with_the_following_space() {
    use std::fmt::Write;

    // At the vertical midpoint of each text fragment.
    // The first link's layout box extends from 43.15625 to 120.578125.
    let html = include_str!("inline_edges.html");
    let mut measurements = String::new();
    for scale in [1.0, 2.0] {
        let doc = scaled_page(html, scale);
        let hit = |selector: &str, x: f32, y: f32| {
            doc.inner().element_from_point(x, y) == doc.select(selector)
        };
        for (target, y, points) in [
            ("#one", 16., &[42., 42.15625, 120., 120.1][..]),
            ("#pad", 48., &[42., 42.15625, 123., 123.1]),
            ("#off", 80., &[42.15625]),
            (".word", 111., &[107., 107.1, 108., 108.1, 109.]),
        ] {
            let [left, _, width, _] = rect(&doc, target);
            for &x in points {
                let inside = u8::from(hit(target, x, y));
                writeln!(
                    measurements,
                    "{scale}\t{target}\t{x}\t{y}\t{inside}\t{left}\t{width}"
                )
                .unwrap();
            }
        }
        for (target, y, end) in [("#one", 16.0, 120.0), ("#pad", 48.0, 123.0)] {
            assert!(!hit(target, 42.0, y));
            assert!(hit(target, 42.15625, y));
            assert!(hit(target, end, y));
            assert!(!hit(target, end + 0.1, y));
        }
        assert!(!hit("#off", 42.15625, 80.0));
        // Chromium starts the space at 108.5 on macOS, but at 108.484375
        // on Linux and Windows. The 1/64 px difference crosses a rounding
        // boundary. The desktop workflow also compares every probe live.
        assert!(hit(".word", 107., 111.));
        for x in [107.1, 108.] {
            assert_eq!(
                hit(".word", x, 111.),
                cfg!(target_os = "macos"),
                "x={x}, {scale}x"
            );
        }
        assert!(!hit(".word", 108.1, 111.));
    }
    if let Some(path) = std::env::var_os("KRATE_INLINE_HITS") {
        std::fs::write(path, measurements).unwrap();
    }
}

#[test]
fn positioned_header_reserves_anonymous_row_edges_above_the_body() {
    for (borders, x, y, width, height, table_height) in [
        ("separate", 11.0, 16.0, 278.0, 28.0, 55.0),
        ("collapse", 1.5, 3.0, 297.0, 29.5, 34.0),
    ] {
        for side in ["top", "bottom", "none"] {
            let caption = match side {
                "none" => String::new(),
                _ => format!(
                    "<caption style='caption-side:{side};height:30px;margin:4px'>Cap</caption>"
                ),
            };
            let doc = page(&format!(
                "<!doctype html><style>body{{margin:0;font:14px/28px sans-serif}}\
                 table{{width:300px;position:relative;border:3px solid;padding:3px;\
                 border-spacing:5px;border-collapse:{borders}}}\
                 thead{{position:absolute;overflow:hidden;width:120px;height:1px}} td,th{{padding:0}}\
                 </style><table>{caption}<thead><tr><th>Header</th></tr></thead>\
                 <tbody><tr><td>cell</td></tr></tbody></table>"
            ));
            let top = y + if side == "top" { 38.0 } else { 0.0 };
            let total = table_height + if side == "none" { 0.0 } else { 38.0 };
            assert_eq!(rect(&doc, "table"), [0.0, 0.0, 300.0, total]);
            for selector in ["tbody", "tbody tr", "td"] {
                assert_eq!(
                    rect(&doc, selector),
                    [x, top, width, height],
                    "{borders} {side} {selector}"
                );
            }
            let target = doc.select("td");
            for at in [top + 2.0, top + height / 2.0, top + height - 2.0] {
                assert_eq!(
                    doc.inner().element_from_point(150.0, at as f32),
                    target,
                    "{borders} {side} {at}"
                );
            }
            assert_ne!(
                doc.inner().element_from_point(150.0, (top - 2.0) as f32),
                target
            );
        }
    }
}

#[test]
fn returning_a_header_to_normal_flow_rebuilds_the_table() {
    let mut doc = page(
        "<!doctype html><style>body{margin:0;font:14px/28px sans-serif}\
         table{width:300px;border-spacing:5px}th,td{padding:0}\
         </style><table><thead><tr><th>Header</th></tr></thead>\
         <tbody><tr><td>A</td></tr><tr><td id=last>B</td></tr></tbody></table>",
    );
    let head = doc.select("thead").unwrap();
    for _ in 0..3 {
        assert_eq!(rect(&doc, "tbody"), [5.0, 38.0, 290.0, 61.0]);
        assert_eq!(rect(&doc, "#last"), [5.0, 71.0, 290.0, 28.0]);
        doc.set_attribute(
            head,
            "style",
            "position:absolute;overflow:hidden;height:1px",
        );
        doc.resolve();
        assert_eq!(rect(&doc, "tbody"), [5.0, 10.0, 290.0, 61.0]);
        assert_eq!(rect(&doc, "#last"), [5.0, 43.0, 290.0, 28.0]);
        doc.set_attribute(head, "style", "");
        doc.resolve();
    }
    assert_eq!(rect(&doc, "tbody"), [5.0, 38.0, 290.0, 61.0]);
}

#[cfg(target_os = "macos")]
#[test]
fn han_fallback_respects_language_and_explicit_faces() {
    for scale in [1., 2.] {
        let doc = scaled_page(
            "<!doctype html><style>body{margin:0}div{font:20px/32px Arial,sans-serif;width:120px}\
             #named{font-family:'Heiti SC'}</style>\
             <div lang=zh-CN id=zh>中文排版测试中文排版测试</div>\
             <div lang=zh-TW id=tc>中文排版測試中文排版測試</div>\
             <div lang=zh-CN id=named>中文排版测试中文排版测试</div>\
             <div lang=ja id=ja>東京大阪東京大阪東京大阪</div>",
            scale,
        );
        // With the system's PingFang tracking six Han characters exceed
        // 120 CSS pixels. Named Heiti and Japanese kana/kanji stay full-em.
        for (selector, lines) in [("#zh", 3.), ("#tc", 3.), ("#named", 2.), ("#ja", 2.)] {
            assert_eq!(rect(&doc, selector)[3], 32. * lines, "{selector} at {scale}x");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn native_han_glyphs_survive_transforms_and_direction_changes() {
    for style in ["", "transform:rotate(13deg)", "font-style:italic", "writing-mode:vertical-rl"] {
        for scale in [1., 2.] {
            let mut doc = scaled_page(
                &format!("<!doctype html><style>body{{margin:60px;background:white}}\
                   div{{font:28px/40px Arial;width:140px;height:140px;color:black;{style}}}</style>\
                   <div lang=zh-CN>城市风景</div>"),
                scale,
            );
            let image = doc.render_viewport();
            let ink = image.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] < 150 && p[3] > 0).count();
            assert!(ink > 150, "missing glyphs for {style:?} at {scale}x ({ink})");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn wrapped_punctuation_is_reshaped_only_at_a_line_break() {
    use krate_doc::dom::set_style;
    for scale in [1.0, 2.0] {
        let mut doc = scaled_page(
            "<!doctype html><style>\
             @font-face{font-family:Inter;src:url(/fonts/inter.woff2);font-weight:100 900}\
             body{margin:0;font:500 16px/24px Inter}\
             </style><div>City -> Harbor</div><p>City -> Z</p>\
             <section>City -> Harbor -> Bay</section><aside>Chart -> Point -> I</aside>\
             <nav>A -> B -> C -> D -> E</nav>",
            scale,
        );
        for (selector, style, width, expected, first_width) in [
            ("div", "auto", 42, "City |-> |Harbor", 30.734375),
            ("div", "auto", 43, "City -|> |Harbor", 42.40625),
            ("div", "auto", 51, "City -> |Harbor", 50.265625),
            ("div", "auto", 108, "City -> Harbor", 107.71875),
            ("div", "pretty", 47, "City -|> |Harbor", 42.40625),
            ("div", "pretty", 51, "City -> |Harbor", 50.265625),
            ("p", "auto", 51, "City -> |Z", 50.265625),
            ("p", "auto", 59, "City -> |Z", 50.265625),
            ("p", "pretty", 59, "City -|> Z", 42.40625),
            ("p", "pretty", 66, "City -> Z", 64.796875),
            // Chromium 161. Score the intact first arrow until the second
            // line can take its suffix. Widening again must join both.
            ("section", "pretty", 93, "City -> |Harbor -|> Bay", 50.265625),
            ("section", "pretty", 94, "City -|> Harbor -|> Bay", 42.40625),
            ("section", "pretty", 105, "City -|> Harbor -|> Bay", 42.40625),
            ("section", "pretty", 106, "City -> |Harbor -> Bay", 50.265625),
            ("section", "auto", 94, "City -> |Harbor -> |Bay", 50.265625),
            ("aside", "pretty", 62, "Chart -|> Point |-> I", 54.03125),
            ("nav", "pretty", 67, "A -> B -|> C -> D |-> E", 57.3125),
        ] {
            let id = doc.select(selector).unwrap();
            set_style(doc.inner_mut(), id, "text-wrap-style", style);
            set_style(doc.inner_mut(), id, "width", &format!("{width}px"));
            doc.resolve_for_script();
            let node = doc.inner().get_node(id).unwrap();
            let el = node.data.downcast_element().unwrap();
            let data = el.inline_layout_data.as_deref().unwrap();
            let lines = data
                .layout
                .lines()
                .map(|line| &data.text[line.text_range()])
                .collect::<Vec<_>>();
            let m = data.layout.get(0).unwrap();
            let m = m.metrics();
            let advance = (m.advance - m.hanging_advance) / scale;
            assert_eq!(
                lines.join("|"),
                expected,
                "{selector} {width} {style} {scale}"
            );
            assert!(
                (advance - first_width).abs() <= 1.0 / 64.0,
                "{selector} {width} {style} {scale}: {advance}"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn padded_text_reserves_layout_units_without_splitting_intrinsic_widths() {
    // Pinned Chromium 161. Increasing the available width by one layout
    // unit moves the second hyphen up to the first line at each size.
    for scale in [1.0, 2.0] {
        for (size, word, narrow, wide) in [
            ("14", "b", "82.203125", "82.21875"),
            ("14.875", "b", "86.34375", "86.359375"),
            ("11.7", "bbbbbbbbbbb", "141.34375", "141.359375"),
        ] {
            let row = format!("a <span>{word}</span> c <span>--x</span>");
            let doc = scaled_page(
                &format!(
                    "<!doctype html><style>\
                     @font-face{{font-family:Mono;src:url(/fonts/jetbrains-mono.woff2);font-weight:100 900}}\
                     body{{margin:0;font:450 {size}px/24px Mono}}span{{padding-inline:5px}}\
                     #a{{width:{narrow}px}}#b{{width:{wide}px}}#c{{width:max-content}}\
                     </style><div id=a>{row}</div><div id=b>{row}</div><div id=c>{row}</div>"
                ),
                scale,
            );
            for (selector, two_hyphens) in
                [("#a span:last-child", false), ("#b span:last-child", true)]
            {
                let boxes = doc.inner().node_client_rects(doc.select(selector).unwrap());
                assert_eq!(boxes.len(), 2);
                assert_eq!(
                    boxes[0].width > boxes[1].width,
                    two_hyphens,
                    "{size}px {scale}x {selector}"
                );
            }
            assert_eq!(rect(&doc, "#c")[3], 24.0);
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn contextual_glyphs_do_not_draw_across_line_breaks() {
    for scale in [1.0, 2.0] {
        let paint = |text: &str| {
            let mut doc = scaled_page(
                &format!(
                    "<!doctype html><style>\
                     @font-face{{font-family:Mono;src:url(/fonts/jetbrains-mono.woff2);font-weight:100 900}}\
                     body{{margin:20px;font:450 14px/24px Mono}}div{{width:9px}}\
                     </style><div>{text}</div>"
                ),
                scale,
            );
            assert_eq!(rect(&doc, "div")[3], 48.0);
            doc.render_viewport().rgba
        };
        let wrapped = paint("--");
        let separate = paint("-<br>-");
        assert!(wrapped == separate, "a contextual dash crossed a line break at {scale}x");
    }
}
