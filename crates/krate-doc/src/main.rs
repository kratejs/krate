//! krate-doc: lay out a page of a Krate `dist` directory without a browser.
//!
//!   krate-doc layout --root <dist> --page <path.html> --viewport 1280x800
//!       --out boxes.json [--png page.png] [--scheme light|dark] [--fonts map.txt]
//!       [--scroll X,Y] [--scale FACTOR]
//!   krate-doc pixdiff <a.png> <b.png> [--tolerance 16] [--side out.png]

mod csscheck;
mod pixdiff;

#[cfg(test)]
use krate_doc::Generic;
use krate_doc::{Doc, FontConfig, Options, Scheme};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage:
  krate-doc layout --root <dist dir> --page <path.html> --viewport WxH --out boxes.json
                   [--png page.png] [--scheme light|dark] [--fonts map.txt] [--extra-css file.css]
                   [--scroll X,Y] [--scale FACTOR]
  krate-doc pixdiff <a.png> <b.png> [--tolerance N] [--side out.png]
  krate-doc bench --root <dist dir> --page <path.html> [--viewport WxH] [--fonts map.txt] [--selector CSS]
  krate-doc scene --root <dist dir> --page <path.html> [--viewport WxH] [--scroll Y]
  krate-doc csscheck <dist dir>...";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("layout") => layout(&args[1..]),
        Some("pixdiff") => pixdiff::run(&args[1..]),
        Some("bench") => bench(&args[1..]),
        Some("scene") => scene(&args[1..]),
        Some("csscheck") => csscheck::run(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::from(2)
        }
    }
}

/// Splits `--name value` pairs from positional arguments.
pub fn parse_flags(args: &[String]) -> Result<(HashMap<String, String>, Vec<String>), String> {
    let mut flags = HashMap::new();
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.strip_prefix("--") {
            Some(name) => {
                let value = it.next().ok_or(format!("--{name} needs a value"))?;
                flags.insert(name.to_string(), value.clone());
            }
            None => rest.push(arg.clone()),
        }
    }
    Ok((flags, rest))
}

fn display_scale(value: &str) -> Result<f32, String> {
    value
        .parse::<f32>()
        .ok()
        .filter(|s| s.is_finite() && *s > 0.0)
        .ok_or_else(|| format!("bad --scale {value}, want a positive finite number"))
}

fn layout(args: &[String]) -> Result<(), String> {
    let (flags, _) = parse_flags(args)?;
    let need = |name: &str| flags.get(name).ok_or(format!("missing --{name}\n{USAGE}"));
    let mut opts = Options::new(need("root")?, need("page")?.as_str());
    let out = need("out")?;
    if let Some(value) = flags.get("scale") {
        opts.scale = display_scale(value)?;
    }
    if let Some(v) = flags.get("viewport") {
        opts.viewport = v
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .ok_or(format!("bad --viewport {v}, want WIDTHxHEIGHT"))?;
    }
    if flags.get("scrollbars").map(String::as_str) == Some("classic") {
        opts.scrollbars = krate_doc::ScrollbarPlatform::Classic;
    }
    opts.scheme = match flags.get("scheme").map(String::as_str) {
        None | Some("light") => Scheme::Light,
        Some("dark") => Scheme::Dark,
        Some(other) => return Err(format!("bad --scheme {other}, want light or dark")),
    };
    if let Some(path) = flags.get("fonts") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        opts.fonts = parse_font_map(&text).map_err(|e| format!("{path}: {e}"))?;
    }

    let file = opts.root.join(opts.page.trim_start_matches('/'));
    let mut html =
        std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    if let Some(path) = flags.get("extra-css") {
        // For experiments: the same text the reference tool adds to the page.
        let css = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let at = html.find("</head>").unwrap_or(0);
        html.insert_str(at, &format!("<style>{css}</style>"));
    }
    let mut doc = Doc::load(&html, &opts);
    doc.settle();
    // The viewport scrolled: rectangles stay page coordinates, and the
    // picture is the viewport's instead of the whole page's.
    let scroll = match flags.get("scroll") {
        None => None,
        Some(v) => Some(
            v.split_once(',')
                .and_then(|(x, y)| Some((x.parse::<f64>().ok()?, y.parse::<f64>().ok()?)))
                .ok_or(format!("bad --scroll {v}, want X,Y"))?,
        ),
    }
    .filter(|&offset| offset != (0.0, 0.0));
    if let Some((x, y)) = scroll {
        doc.scroll_viewport_to(x, y);
        doc.resolve();
    }
    let timing = doc.timing();
    let boxes = doc.boxes();
    let (page_w, page_h) = doc.page_size();

    let mut paint_ms = None;
    let mut truncated = false;
    if let Some(png) = flags.get("png") {
        let t = Instant::now();
        let image = if scroll.is_some() {
            doc.render_viewport()
        } else {
            doc.render()
        };
        paint_ms = Some(t.elapsed().as_secs_f64() * 1000.0);
        truncated = image.truncated;
        let file = File::create(png).map_err(|e| format!("{png}: {e}"))?;
        image
            .write_png(BufWriter::new(file))
            .map_err(|e| format!("{png}: {e}"))?;
    }
    let rss = peak_rss_kb();
    let net = doc.net_log();

    let mut json = String::with_capacity(boxes.len() * 600);
    json.push_str("{\"engine\":\"krate-doc\",\"page\":");
    krate_doc::json_str(&opts.page, &mut json);
    json.push_str(&format!(",\"scale\":{}", opts.scale));
    json.push_str(&format!(
        ",\"viewport\":{{\"width\":{},\"height\":{}}},\"scheme\":\"{}\",\"document\":{{\"width\":{page_w},\"height\":{page_h}}}",
        opts.viewport.0,
        opts.viewport.1,
        if opts.scheme == Scheme::Dark { "dark" } else { "light" },
    ));
    json.push_str(&format!(
        ",\"timing\":{{\"parse_ms\":{:.2},\"style_ms\":{:.2},\"layout_ms\":{:.2},\"paint_ms\":{},\"peak_rss_kb\":{rss}}}",
        timing.parse_ms,
        timing.style_ms,
        timing.layout_ms,
        paint_ms.map_or("null".to_string(), |v| format!("{v:.2}")),
    ));
    json.push_str(&format!(",\"png_truncated\":{truncated}"));
    for (name, list) in [("missing", &net.missing), ("blocked", &net.blocked)] {
        json.push_str(&format!(",\"{name}\":["));
        for (i, url) in list.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            krate_doc::json_str(url, &mut json);
        }
        json.push(']');
    }
    json.push_str(",\"elements\":");
    krate_doc::write_json(&boxes, &mut json);
    json.push('}');
    std::fs::write(out, json).map_err(|e| format!("{out}: {e}"))?;

    eprintln!(
        "krate-doc: {} elements, parse {:.1} ms, style {:.1} ms, layout {:.1} ms, paint {} ms, peak RSS {:.1} MiB",
        boxes.len(),
        timing.parse_ms,
        timing.style_ms,
        timing.layout_ms,
        paint_ms.map_or("-".to_string(), |v| format!("{v:.1}")),
        rss as f64 / 1024.0,
    );
    Ok(())
}

/// Times incremental passes after single mutations against a full pass.
/// Counts the drawing commands of one viewport by what a painter that
/// draws primitives itself could do with them.
fn scene(args: &[String]) -> Result<(), String> {
    use krate_doc::classify::fallback_reason;
    let (flags, _) = parse_flags(args)?;
    let need = |name: &str| flags.get(name).ok_or(format!("missing --{name}\n{USAGE}"));
    let mut opts = Options::new(need("root")?, need("page")?.as_str());
    if let Some(v) = flags.get("viewport") {
        opts.viewport = v
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .ok_or(format!("bad --viewport {v}, want WIDTHxHEIGHT"))?;
    }
    let mut doc = Doc::open(&opts).map_err(|e| format!("{}: {e}", opts.page))?;
    doc.settle();
    if let Some(y) = flags.get("scroll") {
        let y: f64 = y.parse().map_err(|_| format!("bad --scroll {y}"))?;
        doc.scroll_viewport_to(0.0, y);
        doc.resolve();
    }
    let frame = doc.record();
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    let mut primitives = 0;
    for (cmd, item) in frame.scene.commands.iter().zip(&frame.items) {
        if item.bounds.width() <= 0.0 {
            continue;
        }
        match fallback_reason(cmd) {
            None => primitives += 1,
            Some(reason) => match counts.iter_mut().find(|c| c.0 == reason) {
                Some(c) => c.1 += 1,
                None => counts.push((reason, 1)),
            },
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    let fallback: usize = counts.iter().map(|c| c.1).sum();
    println!(
        "{} commands in view: {primitives} primitives, {fallback} for the rasterizer",
        primitives + fallback
    );
    for (reason, n) in counts {
        println!("  {n:6}  {reason}");
    }
    for layer in &frame.layers {
        let items = &frame.items[layer.start as usize..layer.end as usize];
        let shown = items.iter().filter(|i| i.bounds.width() > 0.0);
        let area = shown.map(|i| i.bounds).reduce(|a, b| a.union(b));
        let kind = if layer.fixed { "fixed" } else { "page" };
        println!("  layer {kind}: {} commands in {area:?}", items.len());
    }
    Ok(())
}

fn bench(args: &[String]) -> Result<(), String> {
    let (flags, _) = parse_flags(args)?;
    let need = |name: &str| flags.get(name).ok_or(format!("missing --{name}\n{USAGE}"));
    let mut opts = Options::new(need("root")?, need("page")?.as_str());
    if let Some(v) = flags.get("viewport") {
        opts.viewport = v
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .ok_or(format!("bad --viewport {v}"))?;
    }
    if let Some(path) = flags.get("fonts") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        opts.fonts = parse_font_map(&text).map_err(|e| format!("{path}: {e}"))?;
    }
    let selector = flags.get("selector").map_or("main p", String::as_str);
    let file = opts.root.join(opts.page.trim_start_matches('/'));
    let mut html =
        std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    // A class with an effect on layout, to switch on and off.
    let at = html.find("</head>").unwrap_or(0);
    html.insert_str(at, "<style>.kd-bench{padding-top:7px;color:red}</style>");

    let mut doc = Doc::load(&html, &opts);
    doc.settle();
    let t = doc.timing();
    let elements = doc.boxes().len();
    println!(
        "page {} ({elements} elements), viewport {}x{}",
        opts.page, opts.viewport.0, opts.viewport.1
    );
    println!(
        "first pass: parse {:.2} ms, style {:.2} ms, layout {:.2} ms",
        t.parse_ms, t.style_ms, t.layout_ms
    );

    let node = doc
        .select(selector)
        .ok_or(format!("no element matches {selector}"))?;
    let class = doc
        .inner()
        .get_node(node)
        .and_then(|n| n.attr(krate_doc::local_name!("class")))
        .unwrap_or("")
        .to_string();
    let y_before = doc.page_size().1;
    let time = |doc: &mut Doc, f: &mut dyn FnMut(&mut Doc)| {
        let mut best = f64::MAX;
        let mut all = Vec::new();
        for _ in 0..7 {
            f(doc);
            let t = Instant::now();
            doc.resolve();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            all.push(ms);
            best = best.min(ms);
        }
        all.sort_by(|a, b| a.total_cmp(b));
        (all[all.len() / 2], best)
    };

    let mut on = false;
    let (median, best) = time(&mut doc, &mut |d| {
        on = !on;
        let value = if on {
            format!("{class} kd-bench")
        } else {
            class.clone()
        };
        d.set_attribute(node, "class", &value);
    });
    println!("class change on `{selector}` (page height {y_before} then {}): median {median:.2} ms, best {best:.2} ms", doc.page_size().1);

    let text_node = doc.inner().get_node(node).and_then(|n| {
        n.children
            .iter()
            .copied()
            .find(|c| doc.inner().get_node(*c).is_some_and(|c| c.is_text_node()))
    });
    if let Some(text_node) = text_node {
        let mut i = 0;
        let (median, best) = time(&mut doc, &mut |d| {
            i += 1;
            d.set_text(text_node, &format!("changed text number {i} "));
        });
        println!("text change in `{selector}`: median {median:.2} ms, best {best:.2} ms");
    }

    if let Some(input) = doc.select("input[type=checkbox], input[type=radio]") {
        let mut checked = false;
        let (median, best) = time(&mut doc, &mut |d| {
            checked = !checked;
            d.set_checked(input, checked);
        });
        println!("checked change on the first checkbox or radio: median {median:.2} ms, best {best:.2} ms");
    }

    let (w, h) = opts.viewport;
    let mut narrow = false;
    let (median, best) = time(&mut doc, &mut |d| {
        narrow = !narrow;
        d.set_viewport(if narrow { w - 200 } else { w }, h);
    });
    println!("viewport width change by 200px: median {median:.2} ms, best {best:.2} ms");

    let (median, best) = time(&mut doc, &mut |d| d.restyle_all());
    println!("restyle of every element, then layout: median {median:.2} ms, best {best:.2} ms");
    let (median, best) = time(&mut doc, &mut |_| {});
    println!("nothing changed: median {median:.3} ms, best {best:.3} ms");
    // The same page again in this process: the font and system caches are warm.
    let again = Doc::load(&html, &opts).timing();
    println!(
        "second load in the same process: parse {:.2} ms, style {:.2} ms, layout {:.2} ms",
        again.parse_ms, again.style_ms, again.layout_ms
    );
    println!("peak RSS {:.1} MiB", peak_rss_kb() as f64 / 1024.0);
    Ok(())
}

fn parse_font_map(text: &str) -> Result<FontConfig, String> {
    FontConfig::parse_map(text)
}

/// Peak resident set size of this process in KiB, 0 where unknown.
fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_scale_is_positive_and_finite() {
        assert_eq!(display_scale("1.25").unwrap(), 1.25);
        assert_eq!(display_scale("2").unwrap(), 2.0);
        for bad in ["", "0", "-1", "NaN", "inf", "1e90"] {
            assert!(display_scale(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn font_map() {
        let c = parse_font_map(
            "# x\ngeneric sans-serif = Noto Sans\nalias Arial = Liberation Sans # y\n",
        )
        .unwrap();
        assert_eq!(
            c.generics,
            vec![(Generic::SansSerif, "Noto Sans".to_string())]
        );
        assert_eq!(
            c.aliases,
            vec![("Arial".to_string(), "Liberation Sans".to_string())]
        );
        assert!(parse_font_map("generic nope = X").is_err());
        assert!(parse_font_map("what").is_err());
        assert_eq!(parse_font_map("path = my fonts").unwrap().paths, [std::path::PathBuf::from("my fonts")]);
    }
}
