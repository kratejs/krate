//! Compares two build outputs of the same site semantically, for the Go
//! parity gate:
//!
//! ```text
//! cargo run -p krate-build --example compare -- <go-dist> <rust-dist> [--allow <file>]
//! ```
//!
//! - Routes: the HTML files of each side.
//! - Pages: the `#root` content as DOM trees, with comments, scripts,
//!   whitespace-only text and the hydration and navigation attributes of
//!   both implementations (an exact list) removed, island host elements
//!   unwrapped and attributes sorted.
//! - Heads: the titles, every `<meta name|property>` and canonical link, as
//!   a multiset (a duplicated tag is a difference).
//! - Site files: sitemap entries (location, lastmod, changefreq,
//!   priority), robots.txt.
//! - Images: the published variants by format and dimensions.
//!
//! Hashed asset names differ by design and are not compared. Every
//! difference has a key (`page about/index.html`, `only-go llms.txt`, ...);
//! the exit status is 1 when a difference is not listed in the allow-list
//! file (one key per line, `*` matching any run of characters, `#`
//! comments), 0 otherwise.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use scraper::{ElementRef, Html, Node, Selector};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (paths, allow) = match &args[..] {
        [go, rs] => ([go, rs], None),
        [go, rs, flag, file] if flag == "--allow" => ([go, rs], Some(file)),
        _ => {
            eprintln!("usage: compare <go-dist> <rust-dist> [--allow <file>]");
            std::process::exit(2);
        }
    };
    let allow = allow
        .map(|f| {
            std::fs::read_to_string(f).unwrap_or_else(|e| {
                eprintln!("{f}: {e}");
                std::process::exit(2);
            })
        })
        .map(|t| parse_allow(&t))
        .unwrap_or_default();
    let diffs = compare(&PathBuf::from(paths[0]), &PathBuf::from(paths[1]));
    let unexpected: Vec<&Diff> = diffs
        .iter()
        .filter(|d| !allow.iter().any(|a| glob(a, &d.key)))
        .collect();
    println!(
        "\n{} difference(s), {} listed as known, {} unexpected",
        diffs.len(),
        diffs.len() - unexpected.len(),
        unexpected.len()
    );
    for d in &unexpected {
        println!("unexpected: {}", d.key);
    }
    std::process::exit(i32::from(!unexpected.is_empty()));
}

/// A difference between the two outputs: its allow-list key and what it
/// is.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Diff {
    key: String,
    detail: String,
}

fn diff(out: &mut Vec<Diff>, key: String, detail: String) {
    println!("- {key}: {detail}");
    out.push(Diff { key, detail });
}

/// Compares two outputs, printing a report; every difference found.
fn compare(go: &Path, rs: &Path) -> Vec<Diff> {
    let mut out = Vec::new();
    let go_pages = html_files(go);
    let rs_pages = html_files(rs);
    println!("## Routes");
    println!("Go {} pages, Rust {} pages", go_pages.len(), rs_pages.len());
    for p in go_pages.difference(&rs_pages) {
        diff(&mut out, format!("only-go {p}"), "page".into());
    }
    for p in rs_pages.difference(&go_pages) {
        diff(&mut out, format!("only-rust {p}"), "page".into());
    }
    println!("\n## Pages (DOM of #root)");
    let mut same = 0;
    for p in go_pages.intersection(&rs_pages) {
        let (ra, rb) = (root_tree(&read(&go.join(p))), root_tree(&read(&rs.join(p))));
        if ra == rb {
            same += 1;
        } else {
            diff(&mut out, format!("page {p}"), first_difference(&ra, &rb));
        }
    }
    println!("{same} equivalent");
    println!("\n## Heads");
    let mut head_same = 0;
    for p in go_pages.intersection(&rs_pages) {
        let ha = head_tags(&read(&go.join(p)));
        let hb = head_tags(&read(&rs.join(p)));
        if ha == hb {
            head_same += 1;
        } else {
            let (a, b) = multiset_difference(&ha, &hb);
            diff(
                &mut out,
                format!("head {p}"),
                format!("only Go {a:?}; only Rust {b:?}"),
            );
        }
    }
    println!("{head_same} pages with the same head tags");
    println!("\n## Sitemap");
    let (sa, sb) = (
        sitemap(&read(&go.join("sitemap.xml"))),
        sitemap(&read(&rs.join("sitemap.xml"))),
    );
    println!("Go {} URLs, Rust {} URLs", sa.len(), sb.len());
    for (loc, a) in &sa {
        match sb.get(loc) {
            None => diff(&mut out, format!("sitemap-only-go {loc}"), String::new()),
            Some(b) if a != b => diff(
                &mut out,
                format!("sitemap {loc}"),
                format!("Go {a:?} / Rust {b:?}"),
            ),
            Some(_) => {}
        }
    }
    for loc in sb.keys().filter(|l| !sa.contains_key(*l)) {
        diff(&mut out, format!("sitemap-only-rust {loc}"), String::new());
    }
    println!("\n## robots.txt");
    if read(&go.join("robots.txt")) != read(&rs.join("robots.txt")) {
        diff(&mut out, "robots.txt".into(), "different".into());
    }
    println!("\n## Images");
    let (ia, ib) = (image_variants(go), image_variants(rs));
    let (a, b) = multiset_difference(&ia, &ib);
    for v in a {
        diff(&mut out, format!("image-only-go {v}"), String::new());
    }
    for v in b {
        diff(&mut out, format!("image-only-rust {v}"), String::new());
    }
    println!("\n## Other files");
    let fa: BTreeSet<String> = files(go).into_iter().filter(|f| plain_file(f)).collect();
    let fb: BTreeSet<String> = files(rs).into_iter().filter(|f| plain_file(f)).collect();
    for f in fa.difference(&fb) {
        diff(&mut out, format!("only-go {f}"), "file".into());
    }
    for f in fb.difference(&fa) {
        diff(&mut out, format!("only-rust {f}"), "file".into());
    }
    out
}

/// The allow-list: one key pattern per line, `#` comments.
fn parse_allow(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `*` matches any run of characters.
fn glob(pat: &str, s: &str) -> bool {
    match pat.split_once('*') {
        None => pat == s,
        Some((head, rest)) => {
            s.starts_with(head)
                && (0..=s.len() - head.len())
                    .any(|i| s.is_char_boundary(head.len() + i) && glob(rest, &s[head.len() + i..]))
        }
    }
}

/// What one side has more of than the other.
fn multiset_difference(
    a: &BTreeMap<String, usize>,
    b: &BTreeMap<String, usize>,
) -> (Vec<String>, Vec<String>) {
    let more = |x: &BTreeMap<String, usize>, y: &BTreeMap<String, usize>| {
        x.iter()
            .filter_map(|(k, n)| {
                let m = y.get(k).copied().unwrap_or(0);
                (*n > m).then(|| {
                    if *n - m > 1 || m > 0 {
                        format!("{k} (x{})", n - m)
                    } else {
                        k.clone()
                    }
                })
            })
            .collect::<Vec<_>>()
    };
    (more(a, b), more(b, a))
}

/// Published image variants by format and dimensions, counted.
fn image_variants(dir: &Path) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let base = dir.join("_krate/images");
    for f in files(&base) {
        let ext = f.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        if !matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "avif" | "gif"
        ) {
            continue;
        }
        let bytes = std::fs::read(base.join(&f)).unwrap_or_default();
        let format = image::guess_format(&bytes)
            .map(|f| format!("{f:?}").to_ascii_lowercase())
            .unwrap_or(ext);
        let dims = image::load_from_memory(&bytes)
            .map(|i| format!("{}x{}", i.width(), i.height()))
            .or_else(|_| avif_dims(&bytes).ok_or(()))
            .unwrap_or_else(|()| "?".into());
        *out.entry(format!("{format} {dims}")).or_default() += 1;
    }
    out
}

/// AVIF dimensions from its `ispe` box (the image crate here encodes AVIF
/// but does not decode it).
fn avif_dims(bytes: &[u8]) -> Option<String> {
    let i = bytes.windows(4).position(|w| w == b"ispe")?;
    let be = |o: usize| Some(u32::from_be_bytes(bytes.get(o..o + 4)?.try_into().ok()?));
    Some(format!("{}x{}", be(i + 8)?, be(i + 12)?))
}

/// Files that are not pages, hashed assets, precompressed siblings,
/// source maps, image variants or internal artifacts.
fn plain_file(f: &str) -> bool {
    let hashed = f.starts_with("assets/")
        || f.starts_with("chunks/")
        || f.starts_with("_krate/")
        || f.starts_with(".krate/")
        || f.starts_with("styles.")
        || f.ends_with(".js")
        || f.ends_with(".map");
    !(hashed || f.ends_with(".html") || f.ends_with(".br") || f.ends_with(".gz"))
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.push(
                    p.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn html_files(dir: &Path) -> BTreeSet<String> {
    files(dir)
        .into_iter()
        .filter(|f| {
            f.ends_with(".html") && !f.starts_with(".krate/") && !f.starts_with("pagefind/")
        })
        .collect()
}

/// A normalized DOM node.
#[derive(Clone, Debug, PartialEq, Eq)]
enum N {
    El(String, Vec<(String, String)>, Vec<N>),
    Text(String),
}

/// Attributes of the hydration and navigation protocols of Go and Rust
/// Krate, by exact name (island host elements are unwrapped, so their own
/// attributes need no entry). Any other `data-*` is content.
const PROTOCOL_ATTRS: &[&str] = &[
    "data-k",
    "data-ka",
    "data-kb",
    "data-kc",
    "data-kd",
    "data-kh",
    "data-kz",
    "data-khead",
    "data-kopen",
    "data-krate-action",
    "data-krate-active",
    "data-krate-boot",
    "data-krate-comp",
    "data-krate-dyn",
    "data-krate-external",
    "data-krate-flash",
    "data-krate-hl",
    "data-krate-island",
    "data-krate-island-error",
    "data-krate-island-hydrated",
    "data-krate-island-id",
    "data-krate-island-ssr",
    "data-krate-link",
    "data-krate-loading",
    "data-krate-no-base",
    "data-krate-once",
    "data-krate-page",
    "data-krate-portal",
    "data-krate-props",
    "data-krate-replace",
    "data-krate-rerender",
    "data-krate-scope",
    "data-krate-scroll",
    "data-krate-spa",
    "data-krate-src",
    "data-krate-stream",
    "data-krate-style",
    "data-prefetch",
];

fn protocol_attr(name: &str) -> bool {
    let ignored = std::env::var("COMPARE_IGNORE_ATTRS").unwrap_or_default();
    ignored.split(',').any(|a| a == name)
        || PROTOCOL_ATTRS.contains(&name)
        // Go's per-attribute binding markers.
        || name.starts_with("data-kattr-")
}

fn root_tree(html: &str) -> Vec<N> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("#root").unwrap();
    match doc.select(&sel).next() {
        Some(root) => children(root),
        None => Vec::new(),
    }
}

fn children(el: ElementRef<'_>) -> Vec<N> {
    let mut out: Vec<N> = Vec::new();
    for c in el.children() {
        match c.value() {
            Node::Text(t) => {
                // Adjacent text nodes are one run of text.
                if let Some(N::Text(prev)) = out.last_mut() {
                    prev.push_str(t);
                } else {
                    out.push(N::Text(t.to_string()));
                }
            }
            Node::Element(e) => {
                let child = ElementRef::wrap(c).unwrap();
                let name = e.name().to_owned();
                if matches!(name.as_str(), "script" | "template") {
                    continue;
                }
                if name == "krate-island" {
                    out.extend(children(child));
                    continue;
                }
                let mut attrs: Vec<(String, String)> = e
                    .attrs()
                    .filter(|(k, _)| !protocol_attr(k))
                    .map(|(k, v)| (k.to_owned(), v.trim().to_owned()))
                    .collect();
                attrs.sort();
                out.push(N::El(name, attrs, children(child)));
            }
            _ => {}
        }
    }
    // Whitespace is collapsed; whitespace-only text is dropped.
    out.into_iter()
        .filter_map(|n| match n {
            N::Text(t) => {
                let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                (!t.is_empty()).then_some(N::Text(t))
            }
            el => Some(el),
        })
        .collect()
}

fn show(n: &N) -> String {
    match n {
        N::Text(t) => format!("text {:?}", t.chars().take(60).collect::<String>()),
        N::El(name, attrs, _) => {
            let a: Vec<String> = attrs
                .iter()
                .map(|(k, v)| format!("{k}={:?}", v.chars().take(40).collect::<String>()))
                .collect();
            format!("<{name} {}>", a.join(" "))
        }
    }
}

/// Where two trees first differ, as a path of element names.
fn first_difference(a: &[N], b: &[N]) -> String {
    fn go(a: &[N], b: &[N], path: &mut Vec<String>) -> Option<String> {
        for i in 0..a.len().max(b.len()) {
            match (a.get(i), b.get(i)) {
                (Some(x), Some(y)) if x == y => {}
                (Some(N::El(n1, a1, c1)), Some(N::El(n2, a2, c2))) if n1 == n2 && a1 == a2 => {
                    path.push(n1.clone());
                    let r = go(c1, c2, path);
                    path.pop();
                    if r.is_some() {
                        return r;
                    }
                    let _ = (c1, c2);
                }
                (x, y) => {
                    return Some(format!(
                        "at {} child {i}: Go {} / Rust {}",
                        if path.is_empty() {
                            "#root".to_owned()
                        } else {
                            path.join(" > ")
                        },
                        x.map_or("(none)".into(), show),
                        y.map_or("(none)".into(), show)
                    ));
                }
            }
        }
        None
    }
    go(a, b, &mut Vec::new()).unwrap_or_else(|| "same".into())
}

/// The titles, meta name/property contents and canonical links, counted.
fn head_tags(html: &str) -> BTreeMap<String, usize> {
    let doc = Html::parse_document(html);
    let mut out = BTreeMap::new();
    let mut add = |k: String| *out.entry(k).or_default() += 1;
    for t in doc.select(&Selector::parse("head title").unwrap()) {
        add(format!("title={}", t.text().collect::<String>().trim()));
    }
    for m in doc.select(&Selector::parse("head meta").unwrap()) {
        let e = m.value();
        let key = e
            .attr("name")
            .map(|n| format!("name:{n}"))
            .or_else(|| e.attr("property").map(|p| format!("property:{p}")));
        if let Some(k) = key {
            if k == "name:krate-build" || k == "name:generator" {
                continue;
            }
            add(format!("{k}={}", e.attr("content").unwrap_or("")));
        }
    }
    for l in doc.select(&Selector::parse("head link[rel=canonical]").unwrap()) {
        add(format!(
            "canonical={}",
            l.value().attr("href").unwrap_or("")
        ));
    }
    out
}

/// Sitemap entries by location: (lastmod, changefreq, priority).
fn sitemap(xml: &str) -> BTreeMap<String, (String, String, String)> {
    let field = |entry: &str, tag: &str| {
        entry
            .split(&format!("<{tag}>"))
            .nth(1)
            .and_then(|s| s.split(&format!("</{tag}>")).next())
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    xml.split("<url>")
        .skip(1)
        .map(|e| {
            let e = e.split("</url>").next().unwrap_or("");
            (
                field(e, "loc"),
                (
                    field(e, "lastmod"),
                    field(e, "changefreq"),
                    field(e, "priority"),
                ),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn page(head: &str, body: &str) -> String {
        format!(
            "<!DOCTYPE html><html><head>{head}</head><body><div id=\"root\">{body}</div></body></html>"
        )
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::new(w, h)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn sitemap_xml(lastmod: &str, priority: &str) -> String {
        format!(
            "<urlset><url><loc>https://x.dev/</loc><lastmod>{lastmod}</lastmod><changefreq>weekly</changefreq><priority>{priority}</priority></url></urlset>"
        )
    }

    /// Differences the old comparison hid: a duplicated head tag, a
    /// content `data-*` attribute, sitemap fields and image dimensions.
    #[test]
    fn finds_what_the_old_comparison_hid() {
        let t = tempfile::tempdir().unwrap();
        let (go, rs) = (t.path().join("go"), t.path().join("rs"));
        write(
            &go,
            "index.html",
            page(
                "<title>A</title>",
                "<p data-kind=\"a\" data-krate-link=\"\">x</p>",
            )
            .as_bytes(),
        );
        write(
            &rs,
            "index.html",
            page(
                "<title>A</title><title>A</title>",
                "<p data-kind=\"b\">x</p>",
            )
            .as_bytes(),
        );
        write(
            &go,
            "sitemap.xml",
            sitemap_xml("2026-01-01", "0.5").as_bytes(),
        );
        write(
            &rs,
            "sitemap.xml",
            sitemap_xml("2026-01-02", "0.8").as_bytes(),
        );
        write(&go, "_krate/images/a_q82_10.png", &png(10, 5));
        write(&rs, "_krate/images/b_q82_10.png", &png(10, 6));
        let keys: Vec<String> = compare(&go, &rs).into_iter().map(|d| d.key).collect();
        assert_eq!(
            keys,
            [
                "page index.html",
                "head index.html",
                "sitemap https://x.dev/",
                "image-only-go png 10x5",
                "image-only-rust png 10x6",
            ]
        );
        // Identical outputs: nothing.
        assert!(compare(&go, &go).is_empty());
    }

    #[test]
    fn allow_lists() {
        let allow = parse_allow("# known\npage blog/*  # Stage 8\nonly-go llms.txt\n");
        assert!(allow.iter().any(|a| glob(a, "page blog/x/index.html")));
        assert!(allow.iter().any(|a| glob(a, "only-go llms.txt")));
        assert!(!allow.iter().any(|a| glob(a, "page index.html")));
    }
}
